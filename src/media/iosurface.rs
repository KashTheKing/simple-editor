//! IOSurface half of zero-copy decode, the mac side of `d3d` (same names, so callers see one module). A
//! VideoToolbox-decoded picture is converted to RGB, scaled to the size asked for and turned upright by
//! VideoToolbox's transfer session - on Apple silicon the media engine's own scaler, about 0.3 ms of CPU a
//! frame - straight into a pooled BGRA IOSurface that stays on the GPU (`GpuFrame`). `engine::gpu::interop`
//! binds that surface to GL; `GpuFrame::read` is the way back to the CPU.
//!
//! Why not hand the decoder's own NV12 surface to GL: a read-ahead of a second or two would hold that many
//! full-size pictures (12 MB each at 4K) however small the preview is, and scaling 4K down to a preview in
//! one bilinear step aliases. The transfer gives small, filtered, RGB frames and lets go of the decoder's
//! surface at once.

use super::Frame;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_video::*;
use objc2_io_surface::IOSurfaceRef;
use objc2_video_toolbox::*;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

/// Surfaces one source may have out at once (see `d3d::MAX_LIVE`): past this the caller takes the CPU path
/// for that frame.
pub const MAX_LIVE: usize = 128;

/// What a source's frames share with it: how many are out, and whether GL gave up on them
/// (`GpuFrame::fail`: the source hands out CPU frames from then on).
#[derive(Default)]
struct Shared {
    live: AtomicUsize,
    failed: AtomicBool,
}

/// A decoded, converted and scaled frame in a BGRA8 IOSurface (row 0 = top, alpha 255). Dropped, its
/// surface goes back to the source's pool - once GL has let go of it too (`interop` holds the buffer until
/// its copy ran).
pub struct GpuFrame {
    buf: CFRetained<CVPixelBuffer>,
    shared: Arc<Shared>,
}

// SAFETY: a CVPixelBuffer is a thread-safe Core Foundation object; its pixels are only read once written.
unsafe impl Send for GpuFrame {}
unsafe impl Sync for GpuFrame {}

impl GpuFrame {
    fn new(buf: CFRetained<CVPixelBuffer>, shared: &Arc<Shared>) -> GpuFrame {
        shared.live.fetch_add(1, Ordering::Relaxed);
        GpuFrame { buf, shared: shared.clone() }
    }
    pub fn buffer(&self) -> &CFRetained<CVPixelBuffer> {
        &self.buf
    }
    pub fn surface(&self) -> Option<CFRetained<IOSurfaceRef>> {
        CVPixelBufferGetIOSurface(Some(&self.buf))
    }
    pub fn size(&self) -> (u32, u32) {
        (CVPixelBufferGetWidth(&self.buf) as u32, CVPixelBufferGetHeight(&self.buf) as u32)
    }
    /// GL could not use it: the source hands out CPU frames from now on.
    pub fn fail(&self) {
        self.shared.failed.store(true, Ordering::Relaxed);
    }
    #[cfg(test)]
    pub fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::Relaxed)
    }
    /// Read the pixels back as a `Frame::bgrx` frame (one copy: the memory is the GPU's and the CPU's).
    pub fn read(&self, out: &mut Frame) -> bool {
        let (w, h) = self.size();
        with_pixels(&self.buf, |p, pitch| {
            out.resize_for_overwrite(w, h);
            out.bgrx = true;
            let row = w as usize * 4;
            for (y, d) in out.rgba.chunks_exact_mut(row).enumerate() {
                // SAFETY: the locked buffer holds `h` rows of `pitch` >= `row` bytes
                d.copy_from_slice(unsafe { std::slice::from_raw_parts(p.add(y * pitch), row) });
            }
        })
        .is_some()
    }
}

impl Drop for GpuFrame {
    fn drop(&mut self) {
        self.shared.live.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Run `f` on a packed (one-plane) pixel buffer's first row and row stride, locked for reading.
pub fn with_pixels<R>(buf: &CVPixelBuffer, f: impl FnOnce(*const u8, usize) -> R) -> Option<R> {
    // SAFETY: locked for reading around `f`, which gets the base address valid for that long
    unsafe {
        if CVPixelBufferLockBaseAddress(buf, CVPixelBufferLockFlags::ReadOnly) != 0 {
            return None;
        }
        let p = CVPixelBufferGetBaseAddress(buf) as *const u8;
        let r = (!p.is_null()).then(|| f(p, CVPixelBufferGetBytesPerRow(buf)));
        CVPixelBufferUnlockBaseAddress(buf, CVPixelBufferLockFlags::ReadOnly);
        r
    }
}

/// How a picture has to be turned to stand upright: mirrored left-right first, then by `quarters` x 90
/// degrees clockwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Turn {
    pub quarters: u8,
    pub mirror: bool,
}

impl Turn {
    /// From a track's `preferredTransform` (x' = a x + c y, y' = b x + d y, y down).
    pub fn of(a: f64, b: f64, c: f64, d: f64) -> Turn {
        let mirror = a * d - b * c < 0.0;
        // a mirror goes first: undo it, what is left is the rotation (cos = a, sin = b)
        let (a, b) = if mirror { (-a, -b) } else { (a, b) };
        let quarters = (b.atan2(a) / std::f64::consts::FRAC_PI_2).round().rem_euclid(4.0) as u8;
        Turn { quarters, mirror }
    }
    pub fn is_none(self) -> bool {
        self == Turn::default()
    }
    /// The picture lies on its side: width and height swap.
    pub fn swaps(self) -> bool {
        self.quarters % 2 == 1
    }
    pub fn size(self, (w, h): (u32, u32)) -> (u32, u32) {
        if self.swaps() {
            (h, w)
        } else {
            (w, h)
        }
    }
}

type Pool = ((u32, u32), CFRetained<CVPixelBufferPool>);

/// One source's converter: a decoded picture in, upright BGRA at any size out (the twin of the D3D11
/// video processor).
pub struct Vp {
    transfer: CFRetained<VTPixelTransferSession>,
    /// The rotation pass, for a source that is not upright.
    rotation: Option<CFRetained<VTPixelRotationSession>>,
    turn: Turn,
    /// Output surfaces of the size asked for last, and the ones between scaling and turning.
    pool: Option<Pool>,
    lying: Option<Pool>,
    shared: Arc<Shared>,
}

// SAFETY: a `Vp` is owned by one decoder and used by one thread at a time; the sessions may be used from
// any thread.
unsafe impl Send for Vp {}

/// The YCbCr matrix a picture without a tag is read with (tagged ones keep theirs): HD is BT.709, SD is
/// BT.601, as `mf.rs` reads them.
pub fn matrix_of(bt709: bool) -> &'static CFString {
    // SAFETY: constant strings of CoreVideo
    unsafe {
        if bt709 {
            kCVImageBufferYCbCrMatrix_ITU_R_709_2
        } else {
            kCVImageBufferYCbCrMatrix_ITU_R_601_4
        }
    }
}

fn set(session: &CFType, key: &CFString, value: &CFType) -> bool {
    // SAFETY: a VideoToolbox session, its own property keys and a value of the type they document
    unsafe { VTSessionSetProperty(session, key, Some(value)) == 0 }
}

impl Vp {
    /// `hdr`: a PQ / HLG source, brought down to SDR Rec.709 on the way.
    pub fn new(turn: Turn, hdr: bool) -> Result<Vp, String> {
        // SAFETY: plain VideoToolbox session set-up; the created sessions come back retained
        unsafe {
            let mut p = std::ptr::null_mut();
            let r = VTPixelTransferSession::create(None, NonNull::from(&mut p));
            let transfer = NonNull::new(p).filter(|_| r == 0).ok_or(format!("VideoToolbox: no converter ({r})"))?;
            let transfer = CFRetained::from_raw(transfer);
            set(&transfer, kVTPixelTransferPropertyKey_RealTime, CFBoolean::new(true));
            // (VideoToolbox can also do this on the GPU, "EnableHardwareAcceleratedTransfer" off: 1.6 ms a frame
            // against 2.5 on an idle Mac, but up to 40 ms while something else keeps the GPU busy, which effects and
            // add-ons here do. The scaler's worst was 11 ms with ten sources at once.)
            if hdr {
                set(&transfer, kVTPixelTransferPropertyKey_DestinationColorPrimaries, kCVImageBufferColorPrimaries_ITU_R_709_2);
                set(&transfer, kVTPixelTransferPropertyKey_DestinationTransferFunction, kCVImageBufferTransferFunction_ITU_R_709_2);
            }
            let rotation = if turn.is_none() {
                None
            } else {
                let mut p = std::ptr::null_mut();
                let r = VTPixelRotationSession::create(None, NonNull::from(&mut p));
                let s = NonNull::new(p).filter(|_| r == 0).ok_or(format!("VideoToolbox: no rotation ({r})"))?;
                let s = CFRetained::from_raw(s);
                let by = [kVTRotation_0, kVTRotation_CW90, kVTRotation_180, kVTRotation_CCW90];
                // the session turns first and mirrors after; ours is the other way round. On its side,
                // left-right before the turn is top-bottom after it.
                let flip = if turn.swaps() {
                    kVTPixelRotationPropertyKey_FlipVerticalOrientation
                } else {
                    kVTPixelRotationPropertyKey_FlipHorizontalOrientation
                };
                if !set(&s, kVTPixelRotationPropertyKey_Rotation, by[turn.quarters as usize % 4])
                    || !set(&s, flip, CFBoolean::new(turn.mirror))
                {
                    return Err("VideoToolbox: cannot rotate".into());
                }
                Some(s)
            };
            Ok(Vp { transfer, rotation, turn, pool: None, lying: None, shared: Arc::default() })
        }
    }
    /// GL gave up on this source's frames (`GpuFrame::fail`).
    pub fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::Relaxed)
    }
    /// Frames of this source still out.
    pub fn live(&self) -> usize {
        self.shared.live.load(Ordering::Relaxed)
    }
    /// The decoded picture `src`, upright, at `w` x `h`.
    pub fn frame(&mut self, src: &CVPixelBuffer, w: u32, h: u32) -> Result<GpuFrame, String> {
        if w == 0 || h == 0 {
            return Err("VideoToolbox: empty output".into());
        }
        let out = buffer(&mut self.pool, w, h)?;
        // SAFETY: live sessions and pixel buffers; both calls return once the output is written
        unsafe {
            match &self.rotation {
                None => {
                    let r = self.transfer.transfer_image(src, &out);
                    if r != 0 {
                        return Err(format!("VideoToolbox: converting failed ({r})"));
                    }
                }
                Some(rot) => {
                    // (w, h) lying down: the swap is its own inverse
                    let (lw, lh) = self.turn.size((w, h));
                    let lying = buffer(&mut self.lying, lw, lh)?;
                    let r = self.transfer.transfer_image(src, &lying);
                    let r = if r == 0 { rot.rotate_image(&lying, &out) } else { r };
                    if r != 0 {
                        return Err(format!("VideoToolbox: rotating failed ({r})"));
                    }
                }
            }
        }
        Ok(GpuFrame::new(out, &self.shared))
    }
}

impl Drop for Vp {
    fn drop(&mut self) {
        // SAFETY: the sessions' last use
        unsafe {
            self.transfer.invalidate();
            if let Some(r) = &self.rotation {
                r.invalidate();
            }
        }
    }
}

/// A BGRA surface of `w` x `h` from `pool` (a new pool when the size changed; frames of the old one live on).
fn buffer(pool: &mut Option<Pool>, w: u32, h: u32) -> Result<CFRetained<CVPixelBuffer>, String> {
    if pool.as_ref().is_none_or(|(size, _)| *size != (w, h)) {
        *pool = Some(((w, h), new_pool(w, h)?));
    }
    let Some((_, p)) = pool else { unreachable!() };
    let mut out = std::ptr::null_mut();
    // SAFETY: `out` receives a retained buffer
    let r = unsafe { CVPixelBufferPool::create_pixel_buffer(None, p, NonNull::from(&mut out)) };
    match NonNull::new(out) {
        // SAFETY: as above
        Some(b) if r == 0 => Ok(unsafe { CFRetained::from_raw(b) }),
        _ => Err(format!("CoreVideo: no {w}x{h} surface ({r})")),
    }
}

/// Attributes of an IOSurface-backed BGRA buffer GL can take.
fn attributes(w: u32, h: u32) -> CFRetained<CFDictionary<CFString, CFType>> {
    let (cw, ch) = (CFNumber::new_i32(w as i32), CFNumber::new_i32(h as i32));
    let format = CFNumber::new_i64(kCVPixelFormatType_32BGRA as i64);
    let empty = CFDictionary::<CFString, CFType>::empty();
    let yes: &CFType = CFBoolean::new(true);
    // SAFETY: constant keys of CoreVideo with the value types they document
    unsafe {
        CFDictionary::from_slices(
            &[
                kCVPixelBufferPixelFormatTypeKey,
                kCVPixelBufferWidthKey,
                kCVPixelBufferHeightKey,
                kCVPixelBufferIOSurfacePropertiesKey,
                kCVPixelBufferOpenGLCompatibilityKey,
            ],
            &[&format, &cw, &ch, &empty, yes],
        )
    }
}

fn new_pool(w: u32, h: u32) -> Result<CFRetained<CVPixelBufferPool>, String> {
    let mut p = std::ptr::null_mut();
    // SAFETY: `p` receives a retained pool; the dictionary is what CVPixelBufferPoolCreate documents
    let r = unsafe { CVPixelBufferPool::create(None, None, Some(attributes(w, h).as_opaque()), NonNull::from(&mut p)) };
    match NonNull::new(p) {
        // SAFETY: as above
        Some(p) if r == 0 => Ok(unsafe { CFRetained::from_raw(p) }),
        _ => Err(format!("CoreVideo: no {w}x{h} surfaces ({r})")),
    }
}

/// CPU reference of the conversion (see `d3d::ycbcr_to_rgb`): one limited-range Y'CbCr sample to full-range
/// R'G'B' (BT.709 or BT.601). Tests hold the converter to it.
#[cfg(test)]
pub fn ycbcr_to_rgb(y: u8, cb: u8, cr: u8, bt709: bool) -> [u8; 3] {
    let (kr, kb) = if bt709 { (0.2126, 0.0722) } else { (0.299, 0.114) };
    let kg = 1.0 - kr - kb;
    let y = (y as f64 - 16.0) / 219.0;
    let (pb, pr) = ((cb as f64 - 128.0) / 224.0, (cr as f64 - 128.0) / 224.0);
    let r = y + 2.0 * (1.0 - kr) * pr;
    let b = y + 2.0 * (1.0 - kb) * pb;
    let g = (y - kr * r - kb * b) / kg;
    [r, g, b].map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8)
}

/// Tests: a `w` x `h` NV12 picture (the decoder's format), Y'CbCr `top` over its top half and `bottom`
/// under it - a flipped copy shows - read with BT.709 or BT.601.
#[cfg(test)]
pub fn test_nv12(w: u32, h: u32, top: [u8; 3], bottom: [u8; 3], bt709: bool) -> CFRetained<CVPixelBuffer> {
    let empty = CFDictionary::<CFString, CFType>::empty();
    let mut p = std::ptr::null_mut();
    unsafe {
        let attrs: CFRetained<CFDictionary<CFString, CFType>> =
            CFDictionary::from_slices(&[kCVPixelBufferIOSurfacePropertiesKey], &[&empty]);
        let format = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
        CVPixelBufferCreate(None, w as usize, h as usize, format, Some(attrs.as_opaque()), NonNull::from(&mut p));
        let buf = CFRetained::from_raw(NonNull::new(p).expect("NV12 buffer"));
        CVPixelBufferLockBaseAddress(&buf, CVPixelBufferLockFlags(0));
        for plane in 0..2usize {
            let base = CVPixelBufferGetBaseAddressOfPlane(&buf, plane) as *mut u8;
            let pitch = CVPixelBufferGetBytesPerRowOfPlane(&buf, plane);
            let rows = h as usize >> plane;
            for y in 0..rows {
                let c = if y < rows / 2 { top } else { bottom };
                let row = std::slice::from_raw_parts_mut(base.add(y * pitch), w as usize);
                for (x, d) in row.iter_mut().enumerate() {
                    *d = if plane == 0 { c[0] } else { c[1 + x % 2] };
                }
            }
        }
        CVPixelBufferUnlockBaseAddress(&buf, CVPixelBufferLockFlags(0));
        buf.set_attachment(kCVImageBufferYCbCrMatrixKey, matrix_of(bt709), CVAttachmentMode::ShouldPropagate);
        buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_matrix_hits_the_known_points() {
        assert_eq!(ycbcr_to_rgb(16, 128, 128, true), [0, 0, 0]);
        assert_eq!(ycbcr_to_rgb(235, 128, 128, true), [255, 255, 255]);
        // 75% red bars: BT.709 (Y 51, Cb 109, Cr 212) vs BT.601 (Y 65, Cb 100, Cr 212)
        for c in [ycbcr_to_rgb(51, 109, 212, true), ycbcr_to_rgb(65, 100, 212, false)] {
            assert!((c[0] as i32 - 191).abs() <= 2 && c[1] <= 2 && c[2] <= 2, "{c:?}");
        }
    }

    #[test]
    fn a_transform_becomes_a_turn() {
        let t = |a, b, c, d| Turn::of(a, b, c, d);
        assert!(t(1.0, 0.0, 0.0, 1.0).is_none());
        assert_eq!(t(0.0, 1.0, -1.0, 0.0), Turn { quarters: 1, mirror: false });
        assert_eq!(t(-1.0, 0.0, 0.0, -1.0), Turn { quarters: 2, mirror: false });
        assert_eq!(t(0.0, -1.0, 1.0, 0.0), Turn { quarters: 3, mirror: false });
        assert_eq!(t(-1.0, 0.0, 0.0, 1.0), Turn { quarters: 0, mirror: true });
        assert_eq!(t(1.0, 0.0, 0.0, -1.0), Turn { quarters: 2, mirror: true });
        assert_eq!(t(0.0, 1.0, -1.0, 0.0).size((1920, 1080)), (1080, 1920));
    }

    /// NV12 -> RGB (both matrices, limited range) and its scaling, read back, match the CPU reference
    /// within 3 levels; dropped frames free their surfaces.
    #[test]
    fn video_processor_converts_nv12_like_the_reference() {
        for (bt709, (y, cb, cr)) in [(true, (63u8, 102u8, 212u8)), (false, (81, 90, 240)), (true, (145, 54, 34))] {
            let src = test_nv12(64, 32, [y, cb, cr], [y, cb, cr], bt709);
            let mut vp = Vp::new(Turn::default(), false).unwrap();
            for (w, h) in [(64, 32), (20, 10)] {
                let g = vp.frame(&src, w, h).expect("converted");
                assert_eq!((g.size(), vp.live()), ((w, h), 1));
                let mut f = Frame::default();
                assert!(g.read(&mut f) && f.bgrx);
                let want = ycbcr_to_rgb(y, cb, cr, bt709);
                let p = &f.rgba[((h / 2 * w + w / 2) * 4) as usize..][..4];
                let got = [p[2], p[1], p[0]];
                let off = got.iter().zip(want).map(|(a, b)| (*a as i32 - b as i32).abs()).max().unwrap();
                assert!(off <= 3 && p[3] == 255, "bt709 {bt709} {w}x{h}: got {got:?}, want {want:?}, alpha {}", p[3]);
            }
            assert_eq!(vp.live(), 0, "dropped frames are counted out");
        }
    }

    /// Every turn puts the picture's top-left corner where the transform says it goes.
    #[test]
    fn turns_put_every_corner_where_the_transform_does() {
        // top-left quarter bright, the rest dark: one luma plane, made by hand
        let src = test_nv12(64, 32, [16, 128, 128], [16, 128, 128], true);
        unsafe {
            CVPixelBufferLockBaseAddress(&src, CVPixelBufferLockFlags(0));
            let (p, pitch) = (CVPixelBufferGetBaseAddressOfPlane(&src, 0) as *mut u8, CVPixelBufferGetBytesPerRowOfPlane(&src, 0));
            for y in 0..16 {
                std::ptr::write_bytes(p.add(y * pitch), 235, 32);
            }
            CVPixelBufferUnlockBaseAddress(&src, CVPixelBufferLockFlags(0));
        }
        for (a, b, c, d) in [
            (1.0, 0.0, 0.0, 1.0),
            (0.0, 1.0, -1.0, 0.0),
            (-1.0, 0.0, 0.0, -1.0),
            (0.0, -1.0, 1.0, 0.0),
            (-1.0, 0.0, 0.0, 1.0),
            (1.0, 0.0, 0.0, -1.0),
            (0.0, 1.0, 1.0, 0.0),
            (0.0, -1.0, -1.0, 0.0),
        ] {
            let turn = Turn::of(a, b, c, d);
            let (w, h) = turn.size((64, 32));
            let mut f = Frame::default();
            assert!(Vp::new(turn, false).unwrap().frame(&src, w, h).unwrap().read(&mut f));
            // the corner (-1, -1) from the centre, through the transform
            let (x, y) = (-a - c, -b - d);
            for (cx, cy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let at = |v: f64, n: u32| if v < 0.0 { n / 4 } else { n * 3 / 4 };
                let lit = f.rgba[((at(cy, h) * w + at(cx, w)) * 4) as usize] > 128;
                assert_eq!(lit, (cx, cy) == (x, y), "{turn:?}: corner {cx},{cy}");
            }
        }
    }
}
