//! GL half of zero-copy decode on macOS, the mac side of `interop` (same names, so callers see one module).
//! `CGLTexImageIOSurface2D` makes the IOSurface of a `media::d3d::GpuFrame` - already RGB and already at the
//! layer's size - the storage of a GL texture, and `copy` blits it into the layer's own texture through a
//! framebuffer: no pixel crosses to the CPU.
//!
//! The call takes `GL_TEXTURE_RECTANGLE` only, which the shaders do not sample: hence the blit, as on Windows.
//! Binding is free (no registration, no lock), so one texture is pointed at every frame in turn. What has to be
//! kept is the frame: GL reads it when it gets round to it, and its surface must not go back to the decoder's
//! pool before that - `held` has it until the copy's fence is through.

use super::{tex_params, GpuRenderer, LayerTex};
use crate::media::d3d::GpuFrame;
use crate::media::Frame;
use eframe::glow;
use eframe::glow::HasContext;
use objc2_core_foundation::CFRetained;
use objc2_core_video::CVPixelBuffer;
use objc2_io_surface::IOSurfaceRef;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::Arc;

#[link(name = "OpenGL", kind = "framework")]
extern "C" {
    fn CGLGetCurrentContext() -> *mut c_void;
    fn CGLTexImageIOSurface2D(
        ctx: *mut c_void,
        target: u32,
        internal: u32,
        width: i32,
        height: i32,
        format: u32,
        ty: u32,
        surface: &IOSurfaceRef,
        plane: u32,
    ) -> i32;
}

/// Frames held for GL at most: past this the oldest goes, fence or not (a context that never runs its commands,
/// as behind a hidden window, must not keep every surface of a playing file).
const HELD: usize = 16;

pub struct Interop {
    gl: Arc<glow::Context>,
    /// Pointed at the frame being copied.
    tex: glow::Texture,
    fbos: (glow::Framebuffer, glow::Framebuffer),
    held: VecDeque<(glow::Fence, CFRetained<CVPixelBuffer>)>,
}

impl Interop {
    /// Ready to take `GpuFrame`s in the current GL context. None: zero-copy stays off.
    pub fn open(gl: &Arc<glow::Context>) -> Option<Interop> {
        // SAFETY: `gl` is the current context's; what it creates is deleted in `drop`
        unsafe {
            if CGLGetCurrentContext().is_null() {
                return None;
            }
            let tex = gl.create_texture().ok()?;
            let fbos = match (gl.create_framebuffer(), gl.create_framebuffer()) {
                (Ok(a), Ok(b)) => (a, b),
                _ => {
                    gl.delete_texture(tex);
                    return None;
                }
            };
            Some(Interop { gl: gl.clone(), tex, fbos, held: VecDeque::new() })
        }
    }

    /// Let go of the frames GL is done with.
    fn reclaim(&mut self) {
        while let Some((fence, _)) = self.held.front() {
            // SAFETY: a live fence of this context; asking does not wait
            let done = unsafe { self.gl.get_sync_status(*fence) } == glow::SIGNALED;
            if !done && self.held.len() < HELD {
                break;
            }
            if let Some((fence, _)) = self.held.pop_front() {
                // SAFETY: as above, its last use
                unsafe { self.gl.delete_sync(fence) };
            }
        }
    }

    /// Copy `g` into `dst` (an RGBA8 texture at least `g`'s size). False when the driver would not.
    pub fn copy(&mut self, g: &GpuFrame, dst: glow::Texture) -> bool {
        let (w, h) = (g.size().0 as i32, g.size().1 as i32);
        let Some(surface) = g.surface() else { return false };
        self.reclaim();
        let gl = self.gl.clone();
        // SAFETY: GL calls on this context's own objects; the surface outlives the commands (`held`)
        unsafe {
            gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(self.tex));
            let r = CGLTexImageIOSurface2D(
                CGLGetCurrentContext(),
                glow::TEXTURE_RECTANGLE,
                glow::RGBA8,
                w,
                h,
                glow::BGRA,
                glow::UNSIGNED_INT_8_8_8_8_REV,
                &surface,
                0,
            );
            if r != 0 {
                gl.bind_texture(glow::TEXTURE_RECTANGLE, None);
                return false;
            }
            let (read, draw) = (
                gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING),
                gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING),
            );
            let attach = |fbo: u32, target: u32, tex: Option<glow::Texture>| {
                gl.framebuffer_texture_2d(fbo, glow::COLOR_ATTACHMENT0, target, tex, 0);
            };
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.fbos.0));
            attach(glow::READ_FRAMEBUFFER, glow::TEXTURE_RECTANGLE, Some(self.tex));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(self.fbos.1));
            attach(glow::DRAW_FRAMEBUFFER, glow::TEXTURE_2D, Some(dst));
            let complete = |fbo: u32| gl.check_framebuffer_status(fbo) == glow::FRAMEBUFFER_COMPLETE;
            let ok = complete(glow::READ_FRAMEBUFFER) && complete(glow::DRAW_FRAMEBUFFER);
            if ok {
                // a blit is clipped by the scissor box egui may have left on
                let scissor = gl.is_enabled(glow::SCISSOR_TEST);
                if scissor {
                    gl.disable(glow::SCISSOR_TEST);
                }
                gl.blit_framebuffer(0, 0, w, h, 0, 0, w, h, glow::COLOR_BUFFER_BIT, glow::NEAREST);
                if scissor {
                    gl.enable(glow::SCISSOR_TEST);
                }
                match gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0) {
                    Ok(f) => self.held.push_back((f, g.buffer().clone())),
                    Err(_) => gl.finish(), // no fence: wait instead
                }
            }
            attach(glow::READ_FRAMEBUFFER, glow::TEXTURE_RECTANGLE, None);
            attach(glow::DRAW_FRAMEBUFFER, glow::TEXTURE_2D, None);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, read);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, draw);
            gl.bind_texture(glow::TEXTURE_RECTANGLE, None);
            ok
        }
    }
}

impl Drop for Interop {
    fn drop(&mut self) {
        // SAFETY: this context's own objects, their last use
        unsafe {
            for (fence, _) in self.held.drain(..) {
                self.gl.delete_sync(fence);
            }
            self.gl.delete_framebuffer(self.fbos.0);
            self.gl.delete_framebuffer(self.fbos.1);
            self.gl.delete_texture(self.tex);
        }
    }
}

impl GpuRenderer {
    /// `upload` for a zero-copy frame: a GPU-side copy into the layer texture; when that fails, the frame is
    /// read back and uploaded as bytes, and its source decodes CPU frames from then on.
    pub(super) fn upload_gpu(&mut self, key: u64, frame: &Frame, g: &Arc<GpuFrame>) -> glow::Texture {
        let key = key | self.key_tag;
        let rev = (Arc::as_ptr(g) as usize, frame.pts.to_bits());
        let (w, h) = g.size();
        let used = self.renders;
        let gl = self.gl.clone();
        let tex = match self.textures.get_mut(&key) {
            Some(lt) if (lt.w, lt.h) == (w, h) && !lt.deep => {
                lt.used = used;
                if lt.rev == rev {
                    return lt.tex;
                }
                lt.tex
            }
            // SAFETY: GL calls on this context's own objects
            _ => unsafe {
                if let Some(old) = self.textures.remove(&key) {
                    gl.delete_texture(old.tex);
                }
                let Ok(tex) = gl.create_texture() else { return self.blank };
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                tex_params(&gl);
                let none = glow::PixelUnpackData::Slice(None);
                let (fmt, wi, hi) = (glow::RGBA8 as i32, w as i32, h as i32);
                gl.tex_image_2d(glow::TEXTURE_2D, 0, fmt, wi, hi, 0, glow::RGBA, glow::UNSIGNED_BYTE, none);
                self.textures.insert(key, LayerTex { tex, w, h, rev: (0, 0), used, deep: false });
                tex
            },
        };
        if self.interop.as_mut().is_some_and(|i| i.copy(g, tex)) {
            if let Some(lt) = self.textures.get_mut(&key) {
                lt.rev = rev;
            }
            return tex;
        }
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| eprintln!("zero-copy decode: GL would not take a frame, that source goes back to CPU frames"));
        g.fail();
        let mut cpu = Frame::default();
        if !g.read(&mut cpu) {
            return self.blank;
        }
        cpu.pts = frame.pts;
        self.upload(key & !self.key_tag, &cpu)
    }
}

#[cfg(test)]
mod tests {
    use super::super::driver_tests::gl;
    use super::*;
    use crate::media::d3d::{test_nv12, ycbcr_to_rgb, Turn, Vp};

    /// The layer texture's pixels, as a shader sees them (its alpha swizzle aside).
    fn pixels(gl: &glow::Context, tex: glow::Texture, w: u32, h: u32) -> Vec<u8> {
        let mut px = vec![0u8; (w * h * 4) as usize];
        unsafe {
            let fbo = gl.create_framebuffer().unwrap();
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
            let to = glow::PixelPackData::Slice(Some(&mut px));
            gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, to);
            assert_eq!(gl.get_error(), glow::NO_ERROR);
        }
        px
    }

    /// NV12 from the decoder -> converter -> IOSurface -> layer texture -> glReadPixels: the colours match the
    /// CPU reference (BT.709 limited range), top stays top, and the layer texture is used again for the next
    /// frame.
    #[test]
    fn gpu_frames_reach_the_layer_texture_through_the_interop() {
        let Some(gl) = gl() else {
            eprintln!("SKIPPED: no OpenGL driver");
            return;
        };
        let gl = Arc::new(gl);
        let mut r = GpuRenderer::new(gl.clone()).expect("renderer");
        assert!(r.interop.is_some() && crate::media::mf::zero_copy(), "an open interop turns zero-copy decode on");
        let (top, bottom) = ([145u8, 54, 34], [63u8, 102, 212]);
        let src = test_nv12(64, 32, top, bottom, true);
        let mut vp = Vp::new(Turn::default(), false).unwrap();
        let (w, h) = (32u32, 16u32);
        let g = Arc::new(vp.frame(&src, w, h).unwrap());
        let frame = Frame { width: w, height: h, pts: 1.0, gpu: Some(g.clone()), ..Frame::default() };
        // a scissor box left on by the UI does not cut the copy
        unsafe {
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(0, 0, 1, 1);
        }
        let tex = r.upload(7, &frame);
        unsafe { gl.disable(glow::SCISSOR_TEST) };
        assert!(!g.failed(), "the interop took it");
        let px = pixels(&gl, tex, w, h);
        for (row, yuv) in [(2u32, top), (h - 3, bottom)] {
            let p = &px[((row * w + w / 2) * 4) as usize..][..4];
            let want = ycbcr_to_rgb(yuv[0], yuv[1], yuv[2], true);
            let off = (0..3).map(|k| (p[k] as i32 - want[k] as i32).abs()).max().unwrap();
            assert!(off <= 3 && p[3] == 255, "texel row {row}: {p:?}, want {want:?}");
        }
        drop((frame, g)); // its surface goes back to the pool for the next frame
        let g2 = Arc::new(vp.frame(&src, w, h).unwrap());
        let next = Frame { width: w, height: h, pts: 2.0, gpu: Some(g2), ..Frame::default() };
        assert_eq!(r.upload(7, &next), tex, "same layer texture");
    }

    /// A surface GL has yet to read is not decoded into again: frames copied and dropped at once, faster than
    /// the GPU works, still arrive with their own colour.
    #[test]
    fn a_dropped_frame_keeps_its_surface_until_gl_has_read_it() {
        let Some(gl) = gl() else {
            eprintln!("SKIPPED: no OpenGL driver");
            return;
        };
        let gl = Arc::new(gl);
        let mut r = GpuRenderer::new(gl.clone()).expect("renderer");
        let mut vp = Vp::new(Turn::default(), false).unwrap();
        let (w, h) = (1280u32, 720u32);
        let mut texs = Vec::new();
        for i in 0..12u8 {
            let yuv = [40 + i * 15, 128, 128];
            let g = Arc::new(vp.frame(&test_nv12(64, 32, yuv, yuv, true), w, h).unwrap());
            let f = Frame { width: w, height: h, pts: i as f64, gpu: Some(g), ..Frame::default() };
            texs.push((r.upload(100 + i as u64, &f), ycbcr_to_rgb(yuv[0], 128, 128, true)));
        }
        assert!(r.interop.as_ref().unwrap().held.len() <= HELD);
        for (tex, want) in texs {
            let px = pixels(&gl, tex, w, h);
            for at in [0, (h / 2 * w + w / 2) as usize, (w * h - 1) as usize] {
                assert!((px[at * 4] as i32 - want[0] as i32).abs() <= 3, "{:?}, want {want:?}", &px[at * 4..][..4]);
            }
        }
        r.interop.as_mut().unwrap().reclaim();
        assert!(r.interop.as_ref().unwrap().held.is_empty(), "all let go once the GPU is done");
    }

    /// Without the interop a GPU frame still arrives: read back and uploaded as bytes, and its source is told
    /// to go back to CPU frames.
    #[test]
    fn without_the_interop_gpu_frames_fall_back_to_a_readback() {
        let Some(gl) = gl() else {
            eprintln!("SKIPPED: no OpenGL driver");
            return;
        };
        let gl = Arc::new(gl);
        let mut r = GpuRenderer::new(gl.clone()).expect("renderer");
        r.interop = None;
        let yuv = [63u8, 102, 212];
        let mut vp = Vp::new(Turn::default(), false).unwrap();
        let g = Arc::new(vp.frame(&test_nv12(64, 32, yuv, yuv, true), 16, 8).unwrap());
        let tex = r.upload(9, &Frame { width: 16, height: 8, pts: 0.0, gpu: Some(g.clone()), ..Frame::default() });
        assert!(g.failed() && vp.failed(), "the source is told");
        let px = pixels(&gl, tex, 16, 8);
        let want = ycbcr_to_rgb(yuv[0], yuv[1], yuv[2], true);
        let off = (0..3).map(|k| (px[k] as i32 - want[k] as i32).abs()).max().unwrap();
        assert!(off <= 3, "{:?} vs {want:?}", &px[..4]);
    }
}
