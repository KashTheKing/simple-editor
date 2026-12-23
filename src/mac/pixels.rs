//! `CVPixelBuffer`s: the pictures ScreenCaptureKit, a camera and VideoToolbox pass around (memory both the GPU and
//! we can read). Reading one as NV12 / RGBA, and scaling / converting on the hardware (`Scaler`).

use crate::engine::screen_grab::Frame;
use objc2_core_foundation::{CFDictionary, CFRetained, CFString, CFType};
use objc2_core_video::*;
use objc2_video_toolbox::*;
use std::ptr::NonNull;

/// NV12, video range (16-235): what the encoder takes and the captures deliver.
pub const NV12: u32 = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
pub const BGRA: u32 = kCVPixelFormatType_32BGRA;

/// A shared picture.
#[derive(Clone)]
pub struct Pixels(pub CFRetained<CVPixelBuffer>);
// SAFETY: a CVPixelBuffer is a thread-safe reference-counted object; its bytes are only touched between lock and
// unlock, and a capture's buffer is never written again once it is handed out.
unsafe impl Send for Pixels {}
unsafe impl Sync for Pixels {}

impl Pixels {
    pub fn new(w: usize, h: usize, format: u32) -> Option<Pixels> {
        let mut out: *mut CVPixelBuffer = std::ptr::null_mut();
        // SAFETY: `out` is a valid place for the new (owned) buffer. IOSurface backed, so the hardware scaler
        // writes into it directly.
        unsafe {
            let surface = CFDictionary::<CFString, CFType>::empty();
            let attrs = CFDictionary::<CFString, CFType>::from_slices(&[kCVPixelBufferIOSurfacePropertiesKey], &[surface.as_ref()]);
            if CVPixelBufferCreate(None, w, h, format, Some(attrs.as_opaque()), NonNull::from(&mut out)) != 0 {
                return None;
            }
            NonNull::new(out).map(|p| Pixels(CFRetained::from_raw(p)))
        }
    }

    pub fn size(&self) -> (usize, usize) {
        (CVPixelBufferGetWidth(&self.0), CVPixelBufferGetHeight(&self.0))
    }
    pub fn format(&self) -> u32 {
        CVPixelBufferGetPixelFormatType(&self.0)
    }

    /// Run `f` over the picture's planes: (rows, bytes per row) each. None when it can't be read.
    pub fn read<R>(&self, f: impl FnOnce(&[(&[u8], usize)]) -> R) -> Option<R> {
        // SAFETY: the buffer stays locked while `f` borrows its bytes; every plane is height * stride long
        unsafe {
            if CVPixelBufferLockBaseAddress(&self.0, CVPixelBufferLockFlags::ReadOnly) != 0 {
                return None;
            }
            let planes = self.planes().map(|p| p.into_iter().map(|(a, n, s)| (std::slice::from_raw_parts(a, n), s)).collect::<Vec<_>>());
            let r = planes.map(|p| f(&p));
            CVPixelBufferUnlockBaseAddress(&self.0, CVPixelBufferLockFlags::ReadOnly);
            r
        }
    }

    /// `read` with writable planes. Only for buffers we made and hold alone.
    pub fn write<R>(&mut self, f: impl FnOnce(&mut [(&mut [u8], usize)]) -> R) -> Option<R> {
        // SAFETY: as `read`; the planes don't overlap and `&mut self` keeps other readers of ours out
        unsafe {
            if CVPixelBufferLockBaseAddress(&self.0, CVPixelBufferLockFlags(0)) != 0 {
                return None;
            }
            let planes = self.planes().map(|p| p.into_iter().map(|(a, n, s)| (std::slice::from_raw_parts_mut(a, n), s)).collect::<Vec<_>>());
            let r = planes.map(|mut p| f(&mut p));
            CVPixelBufferUnlockBaseAddress(&self.0, CVPixelBufferLockFlags(0));
            r
        }
    }

    /// (address, bytes, bytes per row) of each plane while locked.
    fn planes(&self) -> Option<Vec<(*mut u8, usize, usize)>> {
        let n = CVPixelBufferGetPlaneCount(&self.0);
        let one = |a: *mut std::ffi::c_void, h: usize, s: usize| (!a.is_null()).then_some((a.cast::<u8>(), h * s, s));
        if n == 0 {
            return Some(vec![one(CVPixelBufferGetBaseAddress(&self.0), CVPixelBufferGetHeight(&self.0), CVPixelBufferGetBytesPerRow(&self.0))?]);
        }
        (0..n)
            .map(|i| {
                one(
                    CVPixelBufferGetBaseAddressOfPlane(&self.0, i),
                    CVPixelBufferGetHeightOfPlane(&self.0, i),
                    CVPixelBufferGetBytesPerRowOfPlane(&self.0, i),
                )
            })
            .collect()
    }

    /// The NV12 picture as ffmpeg reads it: the Y rows, then the interleaved UV rows, no padding. False when this
    /// isn't NV12 or can't be read.
    pub fn pack_nv12(&self, buf: &mut Vec<u8>) -> bool {
        let (w, h) = self.size();
        if self.format() != NV12 {
            return false;
        }
        self.read(|p| {
            let [(y, ys), (uv, uvs)] = p else { return false };
            buf.clear();
            buf.reserve(w * h * 3 / 2);
            for r in 0..h {
                buf.extend_from_slice(&y[r * ys..][..w]);
            }
            for r in 0..h / 2 {
                buf.extend_from_slice(&uv[r * uvs..][..w]);
            }
            true
        })
        .unwrap_or(false)
    }

    /// A BGRA picture as an opaque preview frame.
    pub fn to_rgba(&self) -> Option<Frame> {
        let (w, h) = self.size();
        if self.format() != BGRA {
            return None;
        }
        self.read(|p| {
            let (b, s) = p[0];
            let mut rgba = Vec::with_capacity(w * h * 4);
            for r in 0..h {
                for p in b[r * s..][..w * 4].chunks_exact(4) {
                    rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
                }
            }
            Frame { size: [w, h], rgba }
        })
    }
}

/// How a picture of another shape goes into the destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Stretch,
    /// Black bars.
    Letterbox,
    /// Fill it, cutting off what sticks out on both sides.
    Trim,
}

/// VideoToolbox's scaler / converter, out as BT.709.
pub struct Scaler(CFRetained<VTPixelTransferSession>);
// SAFETY: the session is used by one thread at a time (`&mut self`), and may move between them.
unsafe impl Send for Scaler {}

impl Scaler {
    pub fn new(fit: Fit) -> Option<Scaler> {
        let mut out: *mut VTPixelTransferSession = std::ptr::null_mut();
        // SAFETY: `out` is a valid place for the new (owned) session; the properties are the documented ones
        unsafe {
            if VTPixelTransferSession::create(None, NonNull::from(&mut out)) != 0 {
                return None;
            }
            let s = CFRetained::from_raw(NonNull::new(out)?);
            let mode = match fit {
                Fit::Stretch => kVTScalingMode_Normal,
                Fit::Letterbox => kVTScalingMode_Letterbox,
                Fit::Trim => kVTScalingMode_Trim,
            };
            let set = |k: &CFString, v: &CFType| {
                let _ = VTSessionSetProperty(&s, k, Some(v));
            };
            set(kVTPixelTransferPropertyKey_ScalingMode, mode);
            set(kVTPixelTransferPropertyKey_DownsamplingMode, kVTDownsamplingMode_Average);
            set(kVTPixelTransferPropertyKey_DestinationYCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_709_2);
            Some(Scaler(s))
        }
    }
    /// Draw `from` over all of `to`. False when this pair can't be converted.
    pub fn draw(&mut self, from: &Pixels, to: &mut Pixels) -> bool {
        // SAFETY: two live buffers; the call returns when `to` is written
        unsafe { self.0.transfer_image(&from.0, &to.0) == 0 }
    }
}

impl Drop for Scaler {
    fn drop(&mut self) {
        // SAFETY: the last use of the session
        unsafe { self.0.invalidate() };
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// An NV12 picture from `f(x, y) -> (Y, U, V)`, tagged BT.709 as a screen capture is.
    pub fn nv12(w: usize, h: usize, f: impl Fn(usize, usize) -> (u8, u8, u8)) -> Pixels {
        let mut p = Pixels::new(w, h, NV12).unwrap();
        p.write(|pl| {
            let [(y, ys), (uv, uvs)] = pl else { panic!("two planes") };
            for r in 0..h {
                for c in 0..w {
                    let v = f(c, r);
                    y[r * *ys + c] = v.0;
                    if r % 2 == 0 && c % 2 == 0 {
                        uv[r / 2 * *uvs + c] = v.1;
                        uv[r / 2 * *uvs + c + 1] = v.2;
                    }
                }
            }
        })
        .unwrap();
        // SAFETY: attachments with documented keys and values
        unsafe {
            let m = CVAttachmentMode::ShouldPropagate;
            p.0.set_attachment(kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_709_2, m);
        }
        p
    }

    /// Video-range BT.709 of the sRGB colour (200, 40, 40): a red whose hue moves when a matrix or range is wrong.
    pub const RED: (u8, u8, u8) = (80, 112, 198);

    #[test]
    fn packs_without_the_row_padding() {
        let p = nv12(50, 6, |x, y| ((x + y * 50) as u8, x as u8, y as u8));
        let mut b = Vec::new();
        assert!(p.pack_nv12(&mut b));
        assert_eq!(b.len(), 50 * 6 * 3 / 2);
        assert_eq!((b[0], b[49], b[50], b[299]), (0, 49, 50, (299 % 256) as u8));
        assert_eq!(b[300..304], [0, 0, 2, 0]);
        assert_eq!(b[350..352], [0, 2], "the second UV row is the picture's third");
        assert!(!Pixels::new(8, 8, BGRA).unwrap().pack_nv12(&mut b), "only NV12 packs");
    }

    #[test]
    fn the_scaler_keeps_the_colour_and_fits() {
        let src = nv12(320, 180, |_, _| RED);
        let mut out = Pixels::new(160, 90, BGRA).unwrap();
        assert!(Scaler::new(Fit::Stretch).unwrap().draw(&src, &mut out));
        let f = out.to_rgba().unwrap();
        assert_eq!(f.size, [160, 90]);
        let px = &f.rgba[(45 * 160 + 80) * 4..][..4];
        for (got, want) in px.iter().zip([200, 40, 40, 255]) {
            assert!((*got as i32 - want).abs() <= 3, "{px:?}");
        }
        // into a square: bars above and below, or the sides cut off
        let mut sq = Pixels::new(100, 100, NV12).unwrap();
        let y = |p: &Pixels, x: usize, r: usize| p.read(|pl| pl[0].0[r * pl[0].1 + x]).unwrap();
        assert!(Scaler::new(Fit::Letterbox).unwrap().draw(&src, &mut sq));
        assert!(y(&sq, 50, 4) <= 17 && y(&sq, 50, 50) > 70, "{} {}", y(&sq, 50, 4), y(&sq, 50, 50));
        assert!(Scaler::new(Fit::Trim).unwrap().draw(&src, &mut sq));
        assert!(y(&sq, 50, 4) > 70);
    }
}
