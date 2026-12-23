//! GPU renderer: the effect chain as OpenGL shaders, using eframe's existing glow context.
//!
//! Why: the CPU compositor is fine for cuts but blur/VHS/motion-blur at 1080p+ are not. Every round-3
//! effect is a fragment shader here; the CPU path (engine/effects.rs) keeps the older, cheap effects so
//! the app still runs (degraded) when no GL context exists.
//!
//! Threading: GL belongs to the thread that owns the context - the UI thread. So:
//!   * preview  → `render_to_texture` during `App::update`, painted straight into the preview pane
//!                (no CPU readback at all).
//!   * export   → the export thread posts `RenderRequest`s; the UI thread serves them with `render_frame`
//!                (readback via `glReadPixels`) so preview and export run the SAME shaders.
//!   * headless (`--selftest`, no GL) → callers fall back to `engine::compose::Compositor`.
//!
//! Pipeline per frame: decode (CPU, player threads) → upload layer textures (`upload`) → for each visual
//! clip: build its chain (node graph when present, else the linear effect stack) → ping-pong FBOs →
//! transform+blend into the canvas FBO → adjustment layers re-process the canvas → subtitles/markers.
//! All textures are RGBA8 with straight alpha, matching `media::Frame` - except that, in the float
//! processing modes (`settings::ProcessingMode`, `set_mode`), every off-screen target is RGBA16F and, in
//! the linear one, `COMPOSITE` mixes in linear light. Values stay gamma-encoded in every target in every
//! mode, so effects, readback and the preview see what they always did (plans/color-pipeline.md).
//!
//! What the caller owes us (`LayerSet`): one decoded frame per visual clip that is on screen at `t`,
//! keyed by clip id - including both clips of a transition (they are rendered virtually extended past
//! their own bounds), the rendered bitmap of a `Text`/`Shape` clip, a `LayerSet::nested` tree per nested
//! `Sequence` clip, and, under `LayerSet::SUBTITLES`, the subtitle bitmap. Anything missing is skipped.
//! Footage is placed from its asset's native size, so any decode size works; text/shape/subtitle
//! bitmaps are placed 1:1 and must be rasterised for `render_size(w, h, quality)`, not for `w`×`h`.
//!
//! Textures returned by `render_to_texture` / `apply_effect` / `mask_texture` / `eval_graph` stay valid
//! until the next `render_to_texture` / `render_frame` call, which recycles them.

use crate::engine::shaders;
use crate::media::Frame;
use crate::model::{BackgroundMode, BlendMode, Clip, ClipKind, Effect, EffectKind, Id, Mask, MaskShape, NodeGraph};
use crate::model::{NodeKind, Project, Scaler, TrackKind};
use eframe::glow;
use eframe::glow::HasContext;
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::sync::Arc;

/// One reusable off-screen target (texture + FBO).
pub struct Target {
    pub tex: glow::Texture,
    pub fbo: glow::Framebuffer,
    pub w: u32,
    pub h: u32,
    /// ws:parity-color-pipeline: RGBA16F (a float processing mode) rather than RGBA8.
    pub float: bool,
}

/// Compiled shader programs, cached by effect kind (and by source hash for `EffectKind::Shader`).
#[derive(Default)]
pub struct Programs {
    map: HashMap<u64, Prog>,
    /// Keys whose GLSL failed - never retried (and the first log is kept for the UI).
    failed: HashMap<u64, String>,
}

struct Prog {
    p: glow::Program,
    uni: HashMap<&'static str, glow::UniformLocation>,
}

/// Every uniform any of our programs can declare; looked up once per link.
const UNIFORMS: &[&str] = &[
    "tex",
    "u_res",
    "u_time",
    "u_scale",
    "p0",
    "p1",
    "p2",
    "p3",
    "p4",
    "p5",
    "p6",
    "p7",
    // Curves declares p8..p11 itself; a program that does not is simply missing the location.
    "p8",
    "p9",
    "p10",
    "p11",
    "p12",
    "p13",
    // ws:audio-visualizer: a `// @camera` shader's camera
    "u_cam_pos",
    "u_cam_target",
    "u_fov",
    "u_cam_roll",
    // the Waveform style's peaks (`visualizer::wave_at`)
    "u_wave",
    "u_wave_off",
    "u_mask",
    "u_has_mask",
    "u_dst",
    "u_layer",
    "u_inv",
    "u_crop",
    "u_scaler",
    "u_mode",
    "u_opacity",
    "u_linear", // ws:parity-color-pipeline
    "u_b",
    "u_matte_alpha",
    "u_matte_invert",
    "u_prev",
    "u_next",
    "u_frames",
    "u_motion",
    "u_lut3d",
    "u_lut_n",
    "m_shape",
    "m_center",
    "m_radius",
    "m_rot",
    "m_feather",
    "m_expand",
    "m_opacity",
    "m_invert",
    "m_count",
    // ws:shader-library: shader transitions (`shaders::transition_shader`)
    "u_from",
    "u_to",
    "progress",
    "ratio",
    // parity-effects: the gradient wipe's picture (`wipe_image`)
    "u_gradient",
    "u_has_gradient",
];

// Program cache keys. Effects live at EFFECT_BASE + kind index; user shaders at their source hash
// (with the top bit set so they can never collide with the small ids).
const K_COMPOSITE: u64 = 1;
const K_MASK: u64 = 2;
const K_COPY: u64 = 3;
const K_MATTE: u64 = 4;
const K_CHECKER: u64 = 5;
const K_NV12: u64 = 15; // ws:export-pipeline
const EFFECT_BASE: u64 = 16;
const USER_BIT: u64 = 1 << 63;
/// ws:addon-bg-removal: a clip's matte texture is keyed by its id with this bit flipped.
const MATTE_KEY: u64 = 1 << 61;

/// `vec4 effect(..)` bodies that are not per-effect: a pass-through and the two-input matte.
const COPY_BODY: &str = "vec4 effect(vec4 src, vec2 uv) { return src; }";
const MATTE_BODY: &str = r#"
uniform sampler2D u_b;
uniform int u_matte_alpha;
uniform int u_matte_invert;
vec4 effect(vec4 src, vec2 uv) {
    vec4 m = texture(u_b, uv);
    float k = (u_matte_alpha != 0) ? m.a : luma(m.rgb) * m.a;
    if (u_matte_invert != 0) { k = 1.0 - k; }
    return vec4(src.rgb, src.a * clamp(k, 0.0, 1.0));
}
"#;
/// The `BackgroundMode::Checkerboard` preview/export canvas fill: a fixed 2-tone, 16px-tile pattern in
/// canvas pixels (`u_res` here is the canvas size, not a layer's - `clear_checker` sets it that way).
/// `src`/`tex` are unused (there is nothing under the canvas yet, this runs where `clear()` would).
// ponytail: fixed tile size / two greys, not user-configurable - promote to real params if a
// "transparency grid" setting is ever wanted; the shader is already the extension point.
const CHECKER_BODY: &str = r#"
vec4 effect(vec4 src, vec2 uv) {
    vec2 tile = floor(uv * u_res / 16.0);
    float parity = mod(tile.x + tile.y, 2.0);
    return vec4(mix(vec3(0.60), vec3(0.80), parity), 1.0);
}
"#;

// ---- ws:export-pipeline ----
/// Export readback in NV12: drawn into a `W x 3H/2` target whose red channel, read with
/// `glReadPixels(GL_RED)`, is exactly ffmpeg's `nv12` layout - rows `0..H` the Y plane, rows `H..`
/// the interleaved Cb,Cr plane (2x2 box-averaged). BT.709 limited range, the same matrix/range
/// `run_export` declares to ffmpeg with `-colorspace bt709 -color_range tv`. Alpha is ignored, as
/// ffmpeg's own rgba->yuv420p does. `u_res` = the canvas size (W, H); W and H must be even.
/// Canvas GL row y is image row y (see `shaders::VERT`), so no flip.
const NV12_MAIN: &str = r#"
vec3 rgb_at(int x, int y) { return texelFetch(tex, ivec2(x, y), 0).rgb; }
void main() {
    int h = int(u_res.y);
    ivec2 p = ivec2(gl_FragCoord.xy);
    float v;
    if (p.y < h) {
        v = 16.0 + 219.0 * luma(rgb_at(p.x, p.y));
    } else {
        int cx = (p.x / 2) * 2;
        int cy = (p.y - h) * 2;
        vec3 c = 0.25 * (rgb_at(cx, cy) + rgb_at(cx + 1, cy) + rgb_at(cx, cy + 1) + rgb_at(cx + 1, cy + 1));
        float y = luma(c);
        v = (p.x % 2 == 0) ? 128.0 + 224.0 * (c.b - y) / 1.8556 : 128.0 + 224.0 * (c.r - y) / 1.5748;
    }
    v = clamp(v, 0.0, 255.0) / 255.0;
    out_color = vec4(v, v, v, 1.0);
}
"#;

// ---- ws:parity-color-pipeline ----
/// What an export frame is read back as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readout {
    /// 8-bit RGBA, 4 bytes a pixel (ffmpeg `rgba`).
    Rgba,
    /// The `NV12_MAIN` pack, 1.5 bytes a pixel (ffmpeg `nv12`, BT.709 limited).
    Nv12,
    /// 16-bit RGBA, 8 bytes a pixel little-endian (ffmpeg `rgba64le`): a float processing mode's frame
    /// for a 10-bit encode, with nothing rounded to 8 bits on the way.
    Rgba16,
}

impl Readout {
    /// From a `GpuFrameRequest`'s flags (`deep` wins: the 16-bit read is never packed).
    pub fn of(nv12: bool, deep: bool) -> Self {
        match (deep, nv12) {
            (true, _) => Readout::Rgba16,
            (false, true) => Readout::Nv12,
            _ => Readout::Rgba,
        }
    }
    /// `glReadPixels`'s (format, type) and the bytes it writes per pixel of the target read.
    fn gl(self) -> (u32, u32, usize) {
        match self {
            Readout::Rgba => (glow::RGBA, glow::UNSIGNED_BYTE, 4),
            Readout::Nv12 => (glow::RED, glow::UNSIGNED_BYTE, 1),
            Readout::Rgba16 => (glow::RGBA, glow::UNSIGNED_SHORT, 8),
        }
    }
}

/// Pixel-pack buffers in the export readback ring: frame k is read back while k+1 and k+2 render.
pub const READBACK_RING: usize = 3;

/// One export readback in flight in a PBO.
struct PendingRead {
    slot: usize,
    bytes: usize,
    w: u32,
    h: u32,
    t: f64,
}

/// The export readback ring (`render_export_begin` / `render_export_finish`).
#[derive(Default)]
struct Readback {
    /// (buffer, bytes allocated) per slot; created on first use.
    pbos: Vec<(glow::Buffer, usize)>,
    next: usize,
    pending: std::collections::VecDeque<PendingRead>,
    /// A buffer call failed once: every later export frame takes the synchronous path.
    broken: bool,
}

/// Texture units.
const U_TEX: u32 = 0;
const U_MASK: u32 = 1;
const U_DST: u32 = 2;
const U_B: u32 = 3;
const U_PREV: u32 = 4;
const U_NEXT: u32 = 5;
const U_LUT3D: u32 = 6;
const U_GRADIENT: u32 = 7; // parity-effects: a shader transition's `// @image`

/// Texture-cache keys for the neighbouring frames of a motion-blurred clip. Clip ids are small
/// counters (`Project::new_id`), so the top bits are free to tag a variant of the same clip.
const MOTION_PREV: u64 = 1 << 62;
const MOTION_NEXT: u64 = 1 << 61;

/// A layer texture and the revision of the frame currently in it.
struct LayerTex {
    tex: glow::Texture,
    w: u32,
    h: u32,
    rev: (usize, u64),
    /// `GpuRenderer::renders` when it was last drawn.
    used: u64,
    /// ws:parity-color-pipeline: RGBA16 (a `Frame::deep` layer) rather than RGBA8.
    deep: bool,
}

/// RGBA8 bytes of layer textures kept before the least recently drawn are freed. There is one per
/// clip that was ever on screen, and nothing else let go of them: a long session over a big
/// project only ever grew.
/// ponytail: a constant - half a gigabyte is a hundred 1080p layers. Read the adapter's budget
/// (DXGI QueryVideoMemoryInfo) if small GPUs need less.
const LAYER_TEX_BYTES: usize = 512 << 20;
/// Textures drawn within this many renders are never freed, whatever the budget: the frame on
/// screen (and a side render or two between two of its frames) would only upload them again.
const LAYER_TEX_KEEP: u64 = 4;

/// The keys to free so that the rest fits `budget`: least recently drawn first, none drawn at
/// render `keep` or later.
fn stale_textures(textures: &HashMap<u64, LayerTex>, budget: usize, keep: u64) -> Vec<u64> {
    let bytes = |t: &LayerTex| t.w as usize * t.h as usize * if t.deep { 8 } else { 4 };
    let mut total: usize = textures.values().map(bytes).sum();
    let mut old: Vec<(&u64, &LayerTex)> = textures.iter().filter(|(_, t)| t.used < keep).collect();
    old.sort_by_key(|(_, t)| t.used);
    let mut out = Vec::new();
    for (k, t) in old {
        if total <= budget {
            break;
        }
        total -= bytes(t);
        out.push(*k);
    }
    out
}

/// Size-keyed target pool. GL objects are created by the renderer when `take` finds nothing reusable
/// and deleted here when the free list outgrows its budget. Ping-pong falls out of it: `composite`
/// takes a second canvas-sized target, draws into it and returns the old canvas here, so the two keep
/// swapping.
#[derive(Default)]
struct Pool {
    /// The context, so `put` can actually free what it evicts. `None` in the pure-bookkeeping tests.
    gl: Option<Arc<glow::Context>>,
    free: Vec<Target>,
    /// Targets handed out and not yet returned.
    live: usize,
    /// ws:parity-color-pipeline: the format targets are made in now. A target of the other format coming
    /// back (handed out before a mode change) is freed instead of kept.
    float: bool,
}

impl Pool {
    /// How many RGBA8 pixels the free list may hold (~256 MB: 8 × 4K, 30 × 1080p). Without a cap a
    /// preview resize walks through one target per pixel width and never frees any of them.
    const MAX_FREE_PX: usize = 64 << 20;

    /// The free list's budget in pixels: the same bytes in either format (a float pixel is twice as big).
    fn max_free_px(&self) -> usize {
        Self::MAX_FREE_PX >> (self.float as u32)
    }

    /// A free target of exactly this size, if there is one (callers create one otherwise).
    fn take(&mut self, w: u32, h: u32) -> Option<Target> {
        let i = self.free.iter().position(|t| t.w == w && t.h == h && t.float == self.float)?;
        self.live += 1;
        Some(self.free.swap_remove(i))
    }
    /// Count a target the caller just created.
    fn created(&mut self) {
        self.live += 1;
    }
    fn put(&mut self, t: Target) {
        self.live = self.live.saturating_sub(1);
        if t.float != self.float {
            self.free_gl(t); // made before a processing-mode change: never reused
            return;
        }
        self.free.push(t);
        // ponytail: FIFO eviction, not true LRU - the oldest entry is the stale size, and resize
        // churn is the only thing that grows this. Sort by last use if a real workload thrashes.
        let px = |t: &Target| t.w as usize * t.h as usize;
        let mut total: usize = self.free.iter().map(px).sum();
        while total > self.max_free_px() && self.free.len() > 1 {
            let old = self.free.remove(0);
            total -= px(&old);
            self.free_gl(old);
        }
    }

    fn free_gl(&self, t: Target) {
        if let Some(gl) = &self.gl {
            unsafe {
                gl.delete_framebuffer(t.fbo);
                gl.delete_texture(t.tex);
            }
        }
    }

    /// ws:parity-color-pipeline: make targets in the other format from now on; the free list is freed.
    fn set_float(&mut self, float: bool) {
        if float == self.float {
            return;
        }
        self.float = float;
        for t in std::mem::take(&mut self.free) {
            self.free_gl(t);
        }
    }
}

/// The renderer. One per app; lives on the UI thread.
pub struct GpuRenderer {
    gl: Arc<glow::Context>,
    vao: glow::VertexArray,
    vert: glow::Shader,
    programs: Programs,
    pool: Pool,
    /// Uploaded layer textures by caller key.
    textures: HashMap<u64, LayerTex>,
    /// Renders so far (`reclaim` counts) - the clock `LayerTex::used` is read on.
    renders: u64,
    /// 1×1 white texture, bound where a sampler is unused.
    blank: glow::Texture,
    /// Targets handed to the caller; recycled at the start of the next frame.
    loaned: Vec<Target>,
    /// What `NodeKind::Text` rasterises with - the app hands over the same one the player and export
    /// use, so fonts and the glyph cache are shared. None = Text nodes render nothing.
    pub text: Option<Arc<std::sync::Mutex<crate::engine::text::TextRasterizer>>>,
    // ---- ws:color-engine ----
    /// `TEXTURE_3D` LUT uploads, keyed by `Effect.lut` path (no mtime invalidation - see engine::lut).
    lut_textures: HashMap<String, glow::Texture>,
    /// parity-effects: gradient-wipe pictures (`// @image` on a shader transition), by path.
    wipe_textures: HashMap<String, glow::Texture>,
    /// parity-effects: set while rendering an export frame - a gradient image still decoding is waited
    /// for there, where the preview draws the built-in pattern for a frame or two instead.
    wait_for_wipes: bool,
    /// Opt-in gate for `frame_stats`'s readback (default off, so an idle preview never pays for it).
    stats_wanted: bool,
    /// The last computed `FrameStats` and the playhead time it was sampled at, so a repeated call at the
    /// same time (the common "MCP asked twice") does not re-render/re-read anything.
    last_stats: Option<(f64, FrameStats)>,
    // ---- ws:perf-baseline ----
    /// Microseconds spent in `render_canvas` from `render_preview_texture` / in the per-clip `upload`
    /// since the HUD last took them (`ui::hud::Hud::take_gpu` zeroes both once per UI frame).
    pub perf_composite_us: u64,
    pub perf_upload_us: u64,
    /// The Preview's canvas, kept until its next render replaces it: the pane paints it again on every frame that
    /// brings no new layers, and an export (or the Export page's size estimate) renders in between.
    preview_canvas: Option<Target>,
    // ---- ws:play-source-monitor ----
    /// The Source monitor's canvas: owned here, never in `loaned`/`pool`, so the main preview's
    /// `reclaim` cannot recycle (and redraw over) it, and it stays paintable on frames with no new layers.
    source_canvas: Option<Target>,
    /// ORed into every `upload` key: `SOURCE_KEY` while `render_source_texture` runs, else 0, so the
    /// Source's synthetic project (which reuses low clip ids) never shares a texture with the timeline.
    key_tag: u64,
    /// ws:browser-layer: what a browser clip above does to the layers of the track being drawn.
    view: crate::engine::browser::LayerView,
    // ---- ws:export-pipeline ----
    readback: Readback,
    /// ws:gap-alpha-export: the canvas clear for the frames being rendered now, instead of the project's
    /// `preview_bg` (a transparent export renders on `Custom([0, 0, 0, 0])`). Set around one export frame.
    pub bg_override: Option<BackgroundMode>,
    /// #158: D3D11 textures shared into GL for zero-copy decoded layers (`interop`); None = no sharing.
    interop: Option<interop::Interop>,
    // ---- ws:parity-color-pipeline ----
    /// Target format and light model (`set_mode`).
    mode: crate::settings::ProcessingMode,
}

/// High bit of the layer-texture key space reserved for the Source monitor's canvas.
const SOURCE_KEY: u64 = 1 << 62;

impl GpuRenderer {
    /// Compile the shader set. Err (with the GLSL log) when the driver rejects something - the caller
    /// falls back to the CPU compositor and shows the message once.
    pub fn new(gl: Arc<glow::Context>) -> Result<Self, String> {
        unsafe {
            let vao = gl.create_vertex_array().map_err(|e| format!("vertex array: {e}"))?;
            let vert = compile(&gl, glow::VERTEX_SHADER, shaders::VERT)?;
            let blank = gl.create_texture().map_err(|e| format!("texture: {e}"))?;
            gl.bind_texture(glow::TEXTURE_2D, Some(blank));
            tex_params(&gl);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                1,
                1,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&[255, 255, 255, 255])),
            );
            let mut r = Self {
                pool: Pool { gl: Some(gl.clone()), ..Pool::default() },
                gl,
                vao,
                vert,
                programs: Programs::default(),
                textures: HashMap::new(),
                renders: 0,
                blank,
                loaned: Vec::new(),
                text: None,
                lut_textures: HashMap::new(),
                wipe_textures: HashMap::new(),
                wait_for_wipes: false,
                stats_wanted: false,
                last_stats: None,
                perf_composite_us: 0,
                perf_upload_us: 0,
                preview_canvas: None,
                source_canvas: None,
                key_tag: 0,
                view: crate::engine::browser::LayerView::NONE,
                readback: Readback::default(), // ws:export-pipeline
                bg_override: None,
                interop: None,
                mode: crate::settings::ProcessingMode::Fast8, // ws:parity-color-pipeline
            };
            r.interop = interop::Interop::open(&r.gl);
            if r.interop.is_some() {
                crate::media::mf::set_zero_copy(true);
            }
            // The composite program is the one nothing works without: fail loudly here instead of
            // silently rendering black later.
            r.ensure(K_COMPOSITE)?;
            Ok(r)
        }
    }

    /// Upload/refresh a decoded layer as a texture keyed by (clip id, source time bucket). Returns the
    /// texture to use; re-uploads only when the frame actually changed (`Frame` pointer/pts).
    pub fn upload(&mut self, key: u64, frame: &Frame) -> glow::Texture {
        let _s = crate::perf::span("gpu_upload");
        if frame.is_empty() {
            return self.blank;
        }
        if let Some(g) = &frame.gpu {
            return self.upload_gpu(key, frame, g); // #158: zero-copy decode, see `interop`
        }
        let key = key | self.key_tag;
        let gl = self.gl.clone();
        let rev = (frame.rgba.as_ptr() as usize, frame.pts.to_bits());
        let (w, h) = (frame.width, frame.height);
        let used = self.renders;
        // An MF video frame arrives as BGRX (`Frame::bgrx`): the driver swaps B and R on upload and
        // the texture's alpha swizzle reads 1 for the undefined X byte, so no shader sees the
        // difference and no CPU loop swizzles it.
        let (format, alpha) = if frame.bgrx { (glow::BGRA, glow::ONE) } else { (glow::RGBA, glow::ALPHA) };
        // ws:parity-color-pipeline: a deep frame is 16 bits a channel, kept at 16 bits on the GPU
        let deep = frame.deep && !frame.bgrx;
        let (internal, ty) = if deep { (glow::RGBA16, glow::UNSIGNED_SHORT) } else { (glow::RGBA8, glow::UNSIGNED_BYTE) };
        unsafe {
            match self.textures.get_mut(&key) {
                Some(lt) if lt.w == w && lt.h == h && lt.deep == deep => {
                    lt.used = used;
                    if lt.rev == rev {
                        return lt.tex;
                    }
                    lt.rev = rev;
                    gl.bind_texture(glow::TEXTURE_2D, Some(lt.tex));
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_SWIZZLE_A, alpha as i32);
                    gl.tex_sub_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        0,
                        0,
                        w as i32,
                        h as i32,
                        format,
                        ty,
                        glow::PixelUnpackData::Slice(Some(&frame.rgba)),
                    );
                    return lt.tex;
                }
                _ => {}
            }
            if let Some(old) = self.textures.remove(&key) {
                gl.delete_texture(old.tex);
            }
            let Ok(tex) = gl.create_texture() else { return self.blank };
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            tex_params(&gl);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_SWIZZLE_A, alpha as i32);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                internal as i32,
                w as i32,
                h as i32,
                0,
                format,
                ty,
                glow::PixelUnpackData::Slice(Some(&frame.rgba)),
            );
            self.textures.insert(key, LayerTex { tex, w, h, rev, used, deep });
            tex
        }
    }

    /// Render the whole timeline at time `t` into an off-screen target and return it, so the preview can
    /// paint it with `eframe::Frame::register_native_glow_texture`. `quality` (0.25..1.0) scales the
    /// internal resolution (see `render_size`); the texture is always presented at `w`×`h`.
    pub fn render_to_texture(
        &mut self,
        project: &Project,
        t: f64,
        w: u32,
        h: u32,
        quality: f32,
        layers: &LayerSet,
    ) -> Option<glow::Texture> {
        self.reclaim();
        let host = self.host_fbo();
        let (rw, rh) = render_size(w, h, quality);
        let canvas = self.render_canvas(project, t, rw, rh, layers);
        self.restore(host);
        let canvas = canvas?;
        let tex = canvas.tex;
        self.loaned.push(canvas);
        Some(tex)
    }

    /// Same, but read back into `out` (export / export-frame / MCP `render.frame`).
    pub fn render_frame(&mut self, project: &Project, t: f64, w: u32, h: u32, layers: &LayerSet, out: &mut Frame) {
        self.reclaim();
        let host = self.host_fbo();
        out.resize(w, h);
        out.pts = t;
        if w == 0 || h == 0 {
            return;
        }
        self.wait_for_wipes = true;
        let canvas = self.render_canvas(project, t, w, h, layers);
        self.wait_for_wipes = false;
        let Some(canvas) = canvas else {
            self.restore(host);
            return;
        };
        let gl = self.gl.clone();
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(canvas.fbo));
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            gl.read_pixels(
                0,
                0,
                w as i32,
                h as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut out.rgba)),
            );
        }
        self.pool.put(canvas);
        self.restore(host);
    }

    // ---- ws:export-pipeline ----
    /// Bytes an export frame reads back: RGBA, NV12 (`w*h*3/2`; `w`, `h` even) or 16-bit RGBA.
    pub fn export_bytes(w: u32, h: u32, read: Readout) -> usize {
        let px = w as usize * h as usize;
        match read {
            Readout::Nv12 => px * 3 / 2,
            Readout::Rgba => px * 4,
            Readout::Rgba16 => px * 8,
        }
    }

    /// Render the canvas for an export frame and, for `nv12`, pack it (see `NV12_MAIN`). The returned
    /// target is what `glReadPixels` reads (`GL_RED` for NV12, `GL_RGBA` otherwise); the caller puts it
    /// back in the pool. Caller does `reclaim`/`host_fbo`/`restore`.
    fn export_target(&mut self, project: &Project, t: f64, w: u32, h: u32, layers: &LayerSet, read: Readout) -> Option<Target> {
        self.wait_for_wipes = true;
        let canvas = self.render_canvas(project, t, w, h, layers);
        self.wait_for_wipes = false;
        let canvas = canvas?;
        if read != Readout::Nv12 {
            return Some(canvas);
        }
        let packed = match self.ensure(K_NV12) {
            Ok(()) => self.acquire(w, h * 3 / 2),
            Err(_) => None,
        };
        let Some(packed) = packed else {
            self.pool.put(canvas);
            return None;
        };
        let gl = self.gl.clone();
        self.draw(K_NV12, &packed, canvas.tex, None, |p| unsafe {
            gl.uniform_2_f32(p.uni.get("u_res"), w as f32, h as f32);
        });
        self.pool.put(canvas);
        Some(packed)
    }

    /// Synchronous export frame: render and `glReadPixels` straight into `out` (RGBA, or NV12 bytes in
    /// `out.rgba` with `out.width/height` the picture size). False when the render failed: `out` then
    /// holds no picture (zeros are green in NV12) and the caller must not send it - reply None so the
    /// export finishes on the CPU from that frame.
    #[allow(clippy::too_many_arguments)]
    pub fn render_export_sync(
        &mut self,
        project: &Project,
        t: f64,
        w: u32,
        h: u32,
        layers: &LayerSet,
        read: Readout,
        out: &mut Frame,
    ) -> bool {
        self.reclaim();
        let host = self.host_fbo();
        out.resize(w, h);
        out.pts = t;
        out.rgba.resize(Self::export_bytes(w, h, read), 0);
        if w == 0 || h == 0 {
            self.restore(host);
            return false;
        }
        let target = self.export_target(project, t, w, h, layers, read);
        let ok = target.is_some();
        if let Some(target) = target {
            let gl = self.gl.clone();
            let (format, ty, _) = read.gl();
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(target.fbo));
                gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
                gl.read_pixels(
                    0,
                    0,
                    target.w as i32,
                    target.h as i32,
                    format,
                    ty,
                    glow::PixelPackData::Slice(Some(&mut out.rgba)),
                );
            }
            self.pool.put(target);
        }
        self.restore(host);
        ok
    }

    /// Asynchronous export frame: render and start its readback into the next pixel-pack buffer of the
    /// ring. False = nothing was queued (ring full, a buffer call failed - then for good - or the render
    /// failed): the caller uses `render_export_sync` instead. Completed in FIFO order by
    /// `render_export_finish`.
    pub fn render_export_begin(&mut self, project: &Project, t: f64, w: u32, h: u32, layers: &LayerSet, read: Readout) -> bool {
        if self.readback.broken || self.readback.pending.len() >= READBACK_RING || w == 0 || h == 0 {
            return false;
        }
        self.reclaim();
        let host = self.host_fbo();
        let ok = match self.export_target(project, t, w, h, layers, read) {
            Some(target) => {
                let ok = self.pbo_read(&target, read, (w, h), t);
                self.pool.put(target);
                ok
            }
            None => false,
        };
        self.restore(host);
        ok
    }

    /// Export frames whose readback is in flight.
    pub fn export_pending(&self) -> usize {
        self.readback.pending.len()
    }

    /// Copy the oldest in-flight readback into `out` (waits only if the GPU has not finished it yet).
    /// False when nothing is pending.
    pub fn render_export_finish(&mut self, out: &mut Frame) -> bool {
        let Some(p) = self.readback.pending.pop_front() else { return false };
        let buf = self.readback.pbos[p.slot].0;
        out.resize(p.w, p.h);
        out.pts = p.t;
        out.rgba.resize(p.bytes, 0);
        unsafe {
            self.gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(buf));
            self.gl.get_buffer_sub_data(glow::PIXEL_PACK_BUFFER, 0, &mut out.rgba);
            self.gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
        }
        true
    }

    /// Queue `glReadPixels` of `target` into the next free ring buffer. False (and the ring marked
    /// broken) when GL reports an error, so the caller degrades to the synchronous read.
    fn pbo_read(&mut self, target: &Target, read: Readout, size: (u32, u32), t: f64) -> bool {
        let gl = self.gl.clone();
        let (format, ty, bpp) = read.gl();
        let bytes = target.w as usize * target.h as usize * bpp;
        let rb = &mut self.readback;
        let slot = unsafe {
            // drop stale error flags so the check below only sees ours (bounded: a lost context repeats)
            for _ in 0..8 {
                if gl.get_error() == glow::NO_ERROR {
                    break;
                }
            }
            if rb.pbos.is_empty() {
                for _ in 0..READBACK_RING {
                    match gl.create_buffer() {
                        Ok(b) => rb.pbos.push((b, 0)),
                        Err(_) => {
                            rb.broken = true;
                            return false;
                        }
                    }
                }
            }
            // FIFO completion + round-robin slots: with fewer than READBACK_RING pending, `next` is free
            let slot = rb.next;
            let (buf, alloc) = &mut rb.pbos[slot];
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(*buf));
            if *alloc != bytes {
                gl.buffer_data_size(glow::PIXEL_PACK_BUFFER, bytes as i32, glow::STREAM_READ);
                *alloc = bytes;
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(target.fbo));
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            gl.read_pixels(
                0,
                0,
                target.w as i32,
                target.h as i32,
                format,
                ty,
                glow::PixelPackData::BufferOffset(0),
            );
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            if gl.get_error() != glow::NO_ERROR {
                rb.broken = true;
                return false;
            }
            rb.next = (slot + 1) % READBACK_RING;
            slot
        };
        rb.pending.push_back(PendingRead { slot, bytes, w: size.0, h: size.1, t });
        true
    }

    /// Apply one effect to a texture (used by the effect-thumbnail grid and the node editor previews).
    /// Render the timeline into an off-screen texture the caller can paint directly (zero-copy preview).
    /// The texture stays owned by the renderer (`preview_canvas`) and is valid until the next call, whatever else is
    /// rendered in between.
    pub fn render_preview_texture(
        &mut self,
        project: &Project,
        t: f64,
        w: u32,
        h: u32,
        layers: &LayerSet,
    ) -> Option<(glow::Texture, u32, u32)> {
        if w == 0 || h == 0 {
            return None;
        }
        self.reclaim();
        if let Some(old) = self.preview_canvas.take() {
            self.pool.put(old);
        }
        let host = self.host_fbo();
        let perf_t0 = std::time::Instant::now(); // ws:perf-baseline
        let canvas = self.render_canvas(project, t, w, h, layers);
        self.perf_composite_us += perf_t0.elapsed().as_micros() as u64; // ws:perf-baseline
        // ---- ws:color-engine ----
        // Guarded stats readback: ONLY here (the live-preview path App::update actually calls), never
        // render_to_texture (dead code) or the shared render_canvas caller render_frame uses (export /
        // render.frame / thumbnails) - export speed must never pay for a readback nobody there asked for.
        if let Some(canvas) = &canvas {
            self.maybe_readback_stats(canvas, t);
        }
        self.restore(host);
        let canvas = canvas?;
        let out = (canvas.tex, canvas.w, canvas.h);
        self.preview_canvas = Some(canvas);
        Some(out)
    }

    // ---- ws:play-source-monitor ----
    /// `render_preview_texture` for the Source monitor: same compositor, but the result is kept in
    /// `source_canvas` (the previous one goes back to the pool). The texture stays valid until the next call
    /// here - the pane repaints it without re-rendering while nothing changed.
    /// Layer textures uploaded here carry `SOURCE_KEY`, so they never collide with the timeline's.
    pub fn render_source_texture(
        &mut self,
        project: &Project,
        t: f64,
        w: u32,
        h: u32,
        layers: &LayerSet,
    ) -> Option<(glow::Texture, u32, u32)> {
        if w == 0 || h == 0 {
            return None;
        }
        let host = self.host_fbo();
        self.key_tag = SOURCE_KEY;
        let canvas = self.render_canvas(project, t, w, h, layers);
        self.key_tag = 0;
        self.restore(host);
        let canvas = canvas?;
        let out = (canvas.tex, canvas.w, canvas.h);
        if let Some(old) = self.source_canvas.replace(canvas) {
            self.pool.put(old);
        }
        Some(out)
    }

    /// Return the Source monitor's canvas to the pool (the Source closed).
    pub fn release_source_texture(&mut self) {
        if let Some(old) = self.source_canvas.take() {
            self.pool.put(old);
        }
    }

    /// Render `effect` over `src` and read the result back into `out` (catalogue thumbnails).
    /// `t` is the clip-local time to sample animated parameters at. False when the effect has no GPU body.
    pub fn effect_preview(&mut self, src: &Frame, effect: &Effect, t: f64, out: &mut Frame) -> bool {
        if src.is_empty() {
            return false;
        }
        let (w, h) = (src.width, src.height);
        let host = self.host_fbo();
        let tex = self.upload(u64::MAX, src);
        let blob = (effect.kind == EffectKind::BlobTrack)
            .then(|| crate::engine::effects::track(src, &param_values(effect, t)))
            .flatten();
        let dst = self.run_effect(tex, (w, h), effect, t, 1.0, None, None, blob);
        let ok = match dst {
            Some(target) => {
                out.resize(w, h);
                let gl = self.gl.clone();
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(target.fbo));
                    gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
                    gl.read_pixels(
                        0,
                        0,
                        w as i32,
                        h as i32,
                        glow::RGBA,
                        glow::UNSIGNED_BYTE,
                        glow::PixelPackData::Slice(Some(&mut out.rgba)),
                    );
                }
                self.pool.put(target);
                true
            }
            None => false,
        };
        self.restore(host);
        ok
    }

    pub fn apply_effect(
        &mut self,
        src: glow::Texture,
        size: (u32, u32),
        effect: &Effect,
        t: f64,
    ) -> Option<glow::Texture> {
        let host = self.host_fbo();
        let dst = self.run_effect(src, size, effect, t, 1.0, None, None, None);
        self.restore(host);
        let dst = dst?;
        let tex = dst.tex;
        self.loaned.push(dst);
        Some(tex)
    }

    /// Rasterise a mask into a single-channel texture (also used by the mask editor overlay).
    pub fn mask_texture(&mut self, mask: &Mask, size: (u32, u32), t: f64, project_w: u32) -> Option<glow::Texture> {
        let scale = size.0 as f32 / project_w.max(1) as f32;
        let centre = (size.0 as f32 / 2.0, size.1 as f32 / 2.0);
        let host = self.host_fbo();
        let target = self.render_mask(mask, size, t, scale, centre);
        self.restore(host);
        let target = target?;
        let tex = target.tex;
        self.loaned.push(target);
        Some(tex)
    }

    /// Evaluate a node graph, returning the output texture.
    pub fn eval_graph(
        &mut self,
        graph: &NodeGraph,
        clip: &Clip,
        t: f64,
        fps: f64,
        layers: &LayerSet,
    ) -> Option<glow::Texture> {
        let input = layers.get(clip.id).map(|f| (self.upload(clip.id, f), f.width, f.height));
        let size = input.map(|(_, w, h)| (w, h)).filter(|s| s.0 > 0 && s.1 > 0)?;
        let host = self.host_fbo();
        let out = self.eval_graph_on(graph, clip, t, fps, layers, input.map(|(tex, ..)| tex), size, 1.0);
        self.restore(host);
        let out = out?;
        let tex = out.tex;
        self.loaned.push(out);
        Some(tex)
    }

    /// Drop cached textures for a clip/asset (source replaced, project closed).
    pub fn invalidate(&mut self, key: Option<u64>) {
        let gl = self.gl.clone();
        unsafe {
            match key {
                Some(k) => {
                    for k in [k, k | SOURCE_KEY] {
                        if let Some(t) = self.textures.remove(&k) {
                            gl.delete_texture(t.tex);
                        }
                    }
                }
                None => {
                    for (_, t) in self.textures.drain() {
                        gl.delete_texture(t.tex);
                    }
                }
            }
        }
    }

    pub fn scaler_supported(&self, _s: Scaler) -> bool {
        true
    }

    // ---- ws:color-engine ----
    /// Opt in/out of `frame_stats`'s per-frame readback - off by default, so the idle preview never
    /// pays a `glReadPixels` it did not ask for.
    pub fn set_stats_wanted(&mut self, on: bool) {
        self.stats_wanted = on;
    }
    /// The most recently computed `frame_stats` snapshot (whichever time `render_preview_texture` last
    /// sampled while `stats_wanted` was on), if any.
    pub fn stats(&self) -> Option<&FrameStats> {
        self.last_stats.as_ref().map(|(_, s)| s)
    }

    /// The GLSL log of the last program that failed to compile, if any.
    pub fn last_error(&self) -> Option<&str> {
        self.programs.failed.values().next().map(|s| s.as_str())
    }

    /// The GLSL log this user shader body was rejected with, if it ever was.
    pub fn shader_error(&self, src: &str) -> Option<&str> {
        self.programs.failed.get(&user_key(src)).map(|s| s.as_str())
    }

    /// Compile + link a user shader body without rendering anything, so the editor can show the log
    /// before the effect is applied. The program lands in the cache the renderer reads.
    pub fn check_shader(&mut self, src: &str) -> Result<(), String> {
        let key = user_key(src);
        if self.programs.map.contains_key(&key) {
            return Ok(());
        }
        if let Some(e) = self.programs.failed.get(&key) {
            return Err(e.clone());
        }
        self.link(key, &shaders::user_shader(src))
    }

    // ---- ws:shader-library ----
    /// Compile + link a shader TRANSITION (`shaders::transition_shader`) once; Err = the driver's log
    /// (kept, so a failing source is never rebuilt per frame - the renderer then cross-fades).
    pub fn check_transition(&mut self, src: &str) -> Result<(), String> {
        let key = transition_key(src);
        if self.programs.map.contains_key(&key) {
            return Ok(());
        }
        if let Some(e) = self.programs.failed.get(&key) {
            return Err(e.clone());
        }
        self.link(key, &shaders::transition_shader(src))
    }

    /// Buffer before playing: build the programs the video clips overlapping `[t0, t1]` will need that
    /// are not built yet (effects, node-graph effects, shader transitions, the mask program), stopping
    /// once `budget` is spent (`None`: build nothing, only count). Returns how many are still to build.
    /// The first one is always built, so a call per frame makes progress on a slow driver, and the UI
    /// thread is never held longer than that one build plus `budget`. A program that failed to link
    /// counts as done (the renderer skips it).
    pub fn warm(&mut self, project: &Project, t0: f64, t1: f64, budget: Option<std::time::Duration>) -> usize {
        let began = std::time::Instant::now();
        let (mut built, mut left) = (0, 0);
        // `build` runs only while the budget lasts; a finished or failed key is not work
        macro_rules! need {
            ($key:expr, $build:expr) => {{
                let key: u64 = $key;
                if !self.programs.map.contains_key(&key) && !self.programs.failed.contains_key(&key) {
                    if budget.is_none_or(|b| built > 0 && began.elapsed() >= b) {
                        left += 1;
                    } else {
                        built += 1;
                        let _ = $build;
                    }
                }
            }};
        }
        let mut effects: Vec<&Effect> = Vec::new();
        let (mut masks, mut graphs) = (false, false);
        for track in project.tracks.iter().filter(|t| t.kind == TrackKind::Video) {
            for c in track.clips.iter().filter(|c| c.enabled && c.start < t1 && c.end() > t0) {
                effects.extend(c.effects.iter());
                effects.extend(project.asset(c.asset).into_iter().flat_map(|a| a.effects.iter()));
                if let Some(g) = &c.graph {
                    graphs = true;
                    effects.extend(g.nodes.iter().filter_map(|n| match &n.kind {
                        NodeKind::Effect(e) => Some(e),
                        _ => None,
                    }));
                }
                masks |= c.mask.is_some();
                // ws:nested-gpu: a nested sequence's clips run their effects here too (one level deep)
                for n in
                    project.sequence_tracks(c.sequence).filter(|_| c.kind == ClipKind::Sequence).into_iter().flatten()
                {
                    effects.extend(n.clips.iter().flat_map(|c| c.effects.iter()));
                    masks |= n.clips.iter().any(|c| c.mask.is_some());
                }
            }
            for tr in track.transitions.iter().filter(|t| t.kind == crate::model::TransitionKind::Shader) {
                if let Some(right) = track.clips.iter().find(|c| c.id == tr.right) {
                    if right.start - tr.duration < t1 && right.start + tr.duration > t0 {
                        need!(transition_key(&tr.shader), self.check_transition(&tr.shader));
                    }
                }
            }
        }
        // (the composite program is built with the renderer; the copy program only by node graphs)
        if graphs {
            need!(K_COPY, self.ensure(K_COPY));
        }
        if masks {
            need!(K_MASK, self.ensure(K_MASK));
        }
        for e in effects.into_iter().filter(|e| e.enabled) {
            let has_body =
                if e.kind == EffectKind::Shader { !e.shader.is_empty() } else { shaders::body(e.kind).is_some() };
            if has_body {
                let key = if e.kind == EffectKind::Shader { user_key(&e.shader) } else { EFFECT_BASE + e.kind as u64 };
                need!(key, self.effect_program(e));
            }
        }
        left
    }

    /// The log a shader transition source was rejected with, if it ever was.
    pub fn transition_error(&self, src: &str) -> Option<&str> {
        self.programs.failed.get(&transition_key(src)).map(|s| s.as_str())
    }

    // ---------------- internals ----------------

    /// The framebuffer eframe/egui had bound when it called us.
    fn host_fbo(&self) -> Option<glow::Framebuffer> {
        unsafe {
            NonZeroU32::new(self.gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING) as u32)
                .map(glow::NativeFramebuffer)
        }
    }

    /// Put back the GL state egui assumes (its framebuffer, unit 0, no program bound).
    fn restore(&self, host: Option<glow::Framebuffer>) {
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, host);
            self.gl.active_texture(glow::TEXTURE0);
            self.gl.bind_texture(glow::TEXTURE_2D, None);
            self.gl.use_program(None);
        }
    }

    // ---- ws:parity-color-pipeline ----
    /// Switch the processing mode. Targets of the old format are freed as they come back (the ones on
    /// loan this frame stay valid until the next `reclaim`), so the next render allocates afresh - one
    /// frame of work, like a preview resize. Call between frames (`App::sync_gpu`).
    pub fn set_mode(&mut self, mode: crate::settings::ProcessingMode) {
        if mode == self.mode {
            return;
        }
        self.mode = mode;
        // the Preview's and the Source's canvas stay: the pane keeps painting it until its next render replaces it, and
        // `Pool::put` frees it then (wrong format)
        self.pool.set_float(mode.is_float());
        self.last_stats = None;
    }

    pub fn mode(&self) -> crate::settings::ProcessingMode {
        self.mode
    }

    /// Take back everything handed out during the previous frame.
    fn reclaim(&mut self) {
        // ponytail: one frame of lag is enough because the UI paints within the frame it asked;
        // a fence/refcount would be needed if a texture ever outlived its frame.
        for t in std::mem::take(&mut self.loaned) {
            self.pool.put(t);
        }
        self.renders += 1;
        let keep = self.renders.saturating_sub(LAYER_TEX_KEEP);
        for k in stale_textures(&self.textures, LAYER_TEX_BYTES, keep) {
            self.invalidate(Some(k));
        }
    }

    fn acquire(&mut self, w: u32, h: u32) -> Option<Target> {
        if w == 0 || h == 0 {
            return None;
        }
        if let Some(t) = self.pool.take(w, h) {
            return Some(t);
        }
        let gl = self.gl.clone();
        let float = self.pool.float;
        let (internal, ty) = target_format(float);
        unsafe {
            let tex = gl.create_texture().ok()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            tex_params(&gl);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                internal as i32,
                w as i32,
                h as i32,
                0,
                glow::RGBA,
                ty,
                glow::PixelUnpackData::Slice(None),
            );
            let fbo = gl.create_framebuffer().ok()?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
            if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                gl.delete_framebuffer(fbo);
                gl.delete_texture(tex);
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                return None;
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            self.pool.created();
            Some(Target { tex, fbo, w, h, float })
        }
    }

    fn clear(&self, t: &Target, c: [f32; 4]) {
        let gl = &self.gl;
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(t.fbo));
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.clear_color(c[0], c[1], c[2], c[3]);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
    }

    /// Fill `t` with the `BackgroundMode::Checkerboard` pattern (`CHECKER_BODY`) instead of a solid
    /// clear. Falls back to a flat mid-grey `clear()` if the tiny program fails to link (a driver that
    /// rejects this rejects everything else too, so the canvas is already about to be blank).
    fn clear_checker(&mut self, t: &Target) {
        if self.ensure(K_CHECKER).is_err() {
            self.clear(t, [0.7, 0.7, 0.7, 1.0]);
            return;
        }
        let gl = self.gl.clone();
        let (w, h) = (t.w as f32, t.h as f32);
        let tex = self.blank;
        self.draw(K_CHECKER, t, tex, None, |p| unsafe {
            gl.uniform_2_f32(p.uni.get("u_res"), w, h);
        });
    }

    /// Ensure a program is compiled and cached. `Err` carries the GLSL log.
    fn ensure(&mut self, key: u64) -> Result<(), String> {
        if self.programs.map.contains_key(&key) {
            return Ok(());
        }
        if let Some(e) = self.programs.failed.get(&key) {
            return Err(e.clone());
        }
        let src = match key {
            K_COMPOSITE => format!("{}{}{}", shaders::PRELUDE, shaders::BLEND, shaders::COMPOSITE),
            K_MASK => format!("{}{}", shaders::PRELUDE, shaders::MASK),
            K_COPY => format!("{}\n{}\n{}", shaders::PRELUDE, COPY_BODY, shaders::MAIN),
            K_MATTE => format!("{}\n{}\n{}", shaders::PRELUDE, MATTE_BODY, shaders::MAIN),
            K_CHECKER => format!("{}\n{}\n{}", shaders::PRELUDE, CHECKER_BODY, shaders::MAIN),
            K_NV12 => format!("{}\n{}", shaders::PRELUDE, NV12_MAIN), // ws:export-pipeline
            object::K_OBJECT => format!("{}\n{}\n{}", shaders::PRELUDE, object::OBJECT_BODY, shaders::MAIN), // sam2
            _ => return Err("no source for this program".into()),
        };
        self.link(key, &src)
    }

    fn link(&mut self, key: u64, src: &str) -> Result<(), String> {
        let gl = self.gl.clone();
        let r = unsafe { build(&gl, self.vert, src) };
        match r {
            Ok(p) => {
                self.programs.map.insert(key, p);
                Ok(())
            }
            Err(e) => {
                // A failed effect program is otherwise a silent no-op: the chain just skips it.
                // `last_error()` is what the UI should toast; this keeps a dev run from guessing.
                if cfg!(debug_assertions) {
                    eprintln!("GLSL program {key:#x} failed to build:\n{e}");
                }
                self.programs.failed.insert(key, e.clone());
                Err(e)
            }
        }
    }

    /// Compile (once) the program for an effect; None when the kind has no GPU body.
    fn effect_program(&mut self, effect: &Effect) -> Option<u64> {
        let key =
            if effect.kind == EffectKind::Shader { user_key(&effect.shader) } else { EFFECT_BASE + effect.kind as u64 };
        if self.programs.map.contains_key(&key) {
            return Some(key);
        }
        if self.programs.failed.contains_key(&key) {
            return None;
        }
        let src = shaders::fragment(effect.kind, &effect.shader)?;
        self.link(key, &src).ok().map(|_| key)
    }

    // ---- ws:color-engine ----
    /// If a caller has asked for `frame_stats` (`set_stats_wanted(true)`) and hasn't already sampled
    /// this exact playhead time, downsample `canvas` to 256x144 and compute `FrameStats` from it.
    fn maybe_readback_stats(&mut self, canvas: &Target, t: f64) {
        if !self.stats_wanted {
            return;
        }
        if let Some((last_t, _)) = &self.last_stats {
            if (*last_t - t).abs() < 1e-9 {
                return;
            }
        }
        const SW: u32 = 256;
        const SH: u32 = 144;
        let Some(small) = self.copy_to(canvas.tex, (SW, SH)) else { return };
        let gl = self.gl.clone();
        let mut buf = vec![0u8; (SW * SH * 4) as usize];
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(small.fbo));
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            gl.read_pixels(
                0,
                0,
                SW as i32,
                SH as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut buf)),
            );
        }
        self.pool.put(small);
        self.last_stats = Some((t, compute_stats(&buf, SW, SH)));
    }

    /// Look up (or create + upload) the `TEXTURE_3D` for a `.cube` path, plus the LUT's size (for the
    /// shader's edge-texel-centring maths). `None` when the file fails to load/parse or GL rejects the
    /// upload - the caller then leaves the effect at its GPU identity (the shader still runs but samples
    /// a stale/blank binding harmlessly; the CPU path's own `lut::load` is what actually gates the
    /// visible effect off when a LUT is unusable).
    fn lut_texture(&mut self, path: &str) -> Option<(glow::Texture, u32)> {
        let lut = crate::engine::lut::load(path).ok()?;
        if let Some(&tex) = self.lut_textures.get(path) {
            return Some((tex, lut.size));
        }
        let gl = self.gl.clone();
        let n = lut.size as i32;
        let mut data = Vec::with_capacity(lut.data.len() * 3);
        for c in &lut.data {
            for v in c {
                data.push((v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            }
        }
        unsafe {
            let tex = gl.create_texture().ok()?;
            gl.bind_texture(glow::TEXTURE_3D, Some(tex));
            gl.tex_parameter_i32(glow::TEXTURE_3D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_3D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_3D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_3D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_3D, glow::TEXTURE_WRAP_R, glow::CLAMP_TO_EDGE as i32);
            gl.tex_image_3d(
                glow::TEXTURE_3D,
                0,
                glow::RGB8 as i32,
                n,
                n,
                n,
                0,
                glow::RGB,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&data)),
            );
            gl.bind_texture(glow::TEXTURE_3D, None);
            self.lut_textures.insert(path.to_string(), tex);
            Some((tex, lut.size))
        }
    }

    /// parity-effects: the texture of a gradient wipe's `// @image`, uploaded once per path. None: no
    /// image, it is still decoding (the preview; export waits - `wait_for_wipes`), or it can't be read -
    /// the shader then uses its built-in pattern.
    fn wipe_texture(&mut self, path: &str) -> Option<glow::Texture> {
        if path.is_empty() {
            return None;
        }
        if let Some(&tex) = self.wipe_textures.get(path) {
            return Some(tex);
        }
        let f = crate::engine::wipe_image::get(path, self.wait_for_wipes)?;
        let gl = self.gl.clone();
        unsafe {
            let tex = gl.create_texture().ok()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                f.width as i32,
                f.height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&f.rgba)),
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
            self.wipe_textures.insert(path.to_string(), tex);
            Some(tex)
        }
    }

    /// Bind `prog`, point the fixed sampler units at `tex`/`mask`, size uniforms, and draw the triangle.
    fn draw(&self, key: u64, dst: &Target, tex: glow::Texture, mask: Option<glow::Texture>, set: impl Fn(&Prog)) {
        let Some(prog) = self.programs.map.get(&key) else { return };
        let gl = &self.gl;
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(dst.fbo));
            gl.viewport(0, 0, dst.w as i32, dst.h as i32);
            gl.disable(glow::BLEND);
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::DEPTH_TEST);
            gl.use_program(Some(prog.p));
            gl.active_texture(glow::TEXTURE0 + U_TEX);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.uniform_1_i32(prog.uni.get("tex"), U_TEX as i32);
            gl.active_texture(glow::TEXTURE0 + U_MASK);
            gl.bind_texture(glow::TEXTURE_2D, Some(mask.unwrap_or(self.blank)));
            gl.uniform_1_i32(prog.uni.get("u_mask"), U_MASK as i32);
            gl.uniform_1_i32(prog.uni.get("u_has_mask"), i32::from(mask.is_some()));
            set(prog);
            gl.bind_vertex_array(Some(self.vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.bind_vertex_array(None);
        }
    }

    /// Copy `src` (stretched to the target) into a fresh target.
    fn copy_to(&mut self, src: glow::Texture, size: (u32, u32)) -> Option<Target> {
        self.ensure(K_COPY).ok()?;
        let dst = self.acquire(size.0, size.1)?;
        let gl = self.gl.clone();
        self.draw(K_COPY, &dst, src, None, |p| unsafe {
            gl.uniform_2_f32(p.uni.get("u_res"), size.0 as f32, size.1 as f32);
        });
        Some(dst)
    }

    /// One effect pass: `src` -> a new target of the same size. None when the effect has no GPU body.
    /// `motion` is the (prev, next, count) sampler set a `needs_motion` kind wants; anything else
    /// passes None.
    #[allow(clippy::too_many_arguments)]
    fn run_effect(
        &mut self,
        src: glow::Texture,
        size: (u32, u32),
        effect: &Effect,
        t: f64,
        scale: f32,
        mask: Option<glow::Texture>,
        motion: Option<(glow::Texture, glow::Texture, f32)>,
        // BlobTrack only: (cx, cy, area) from engine::effects::track, in 0..1 layer coordinates
        blob: Option<(f64, f64, f64)>,
    ) -> Option<Target> {
        let key = self.effect_program(effect)?;
        let dst = self.acquire(size.0, size.1)?;
        let gl = self.gl.clone();
        let mut params = [0.0f32; PARAM_NAMES.len()];
        for (p, v) in params.iter_mut().zip(param_values(effect, t)) {
            *p = v as f32;
        }
        let camera = crate::engine::visualizer::camera_at(effect, t); // ws:audio-visualizer
        let wave = crate::engine::visualizer::wave_at(effect, t);
        // uniforms persist on a cached program, so a motion kind must set these every draw
        let motion = effect.needs_motion().then(|| motion.unwrap_or((self.blank, self.blank, 0.0)));
        // ---- ws:color-engine ----
        let lut_bind =
            (effect.kind == EffectKind::Lut && !effect.lut.is_empty()).then(|| self.lut_texture(&effect.lut)).flatten();
        self.draw(key, &dst, src, mask, |prog| unsafe {
            gl.uniform_2_f32(prog.uni.get("u_res"), size.0 as f32, size.1 as f32);
            gl.uniform_1_f32(prog.uni.get("u_time"), t as f32);
            gl.uniform_1_f32(prog.uni.get("u_scale"), scale);
            for (i, v) in params.iter().enumerate() {
                gl.uniform_1_f32(prog.uni.get(PARAM_NAMES[i]), *v);
            }
            if let Some(c) = &camera {
                let (p, g) = (c.pos, c.target);
                gl.uniform_3_f32(prog.uni.get("u_cam_pos"), p[0], p[1], p[2]);
                gl.uniform_3_f32(prog.uni.get("u_cam_target"), g[0], g[1], g[2]);
                gl.uniform_1_f32(prog.uni.get("u_fov"), c.fov);
                gl.uniform_1_f32(prog.uni.get("u_cam_roll"), c.roll);
            }
            if let Some(w) = &wave {
                gl.uniform_1_f32_slice(prog.uni.get("u_wave"), &w.samples);
                gl.uniform_1_f32(prog.uni.get("u_wave_off"), w.off);
            }
            if let Some((prev, next, frames)) = motion {
                gl.active_texture(glow::TEXTURE0 + U_PREV);
                gl.bind_texture(glow::TEXTURE_2D, Some(prev));
                gl.uniform_1_i32(prog.uni.get("u_prev"), U_PREV as i32);
                gl.active_texture(glow::TEXTURE0 + U_NEXT);
                gl.bind_texture(glow::TEXTURE_2D, Some(next));
                gl.uniform_1_i32(prog.uni.get("u_next"), U_NEXT as i32);
                gl.uniform_1_f32(prog.uni.get("u_frames"), frames);
                // ponytail: no per-frame placement delta yet, so the 0-sample fallback (clip edge)
                // blurs by nothing rather than guessing a direction.
                gl.uniform_2_f32(prog.uni.get("u_motion"), 0.0, 0.0);
            }
            if effect.kind == EffectKind::BlobTrack {
                // zero area = "nothing matched", which the shader reads as "draw no crosshair"
                let (cx, cy, area) = blob.unwrap_or((0.5, 0.5, 0.0));
                gl.uniform_3_f32(prog.uni.get("u_blob"), cx as f32, cy as f32, area as f32);
            }
            if let Some((lt, n)) = lut_bind {
                gl.active_texture(glow::TEXTURE0 + U_LUT3D);
                gl.bind_texture(glow::TEXTURE_3D, Some(lt));
                gl.uniform_1_i32(prog.uni.get("u_lut3d"), U_LUT3D as i32);
                gl.uniform_1_f32(prog.uni.get("u_lut_n"), n as f32);
            }
        });
        Some(dst)
    }

    /// `BlobTrack`: find the target colour's centroid on the clip's decoded frame. The tracking runs on
    /// the CPU copy the decoder already produced, so no readback is needed; the shader only draws it.
    fn track_blob(&self, effect: &Effect, clip: Id, t: f64, layers: &LayerSet) -> Option<(f64, f64, f64)> {
        if effect.kind != EffectKind::BlobTrack {
            return None;
        }
        let frame = layers.get(clip)?;
        crate::engine::effects::track(&frame.to_rgba(), &param_values(effect, t))
    }

    /// The neighbouring frames a `needs_motion` effect wants: (prev, next, how many are real).
    /// `LayerSet::motion` carries whatever the decoder managed to produce - 0, 1 or 2 samples.
    /// `shader` (a `// @needs previous` shader effect): `u_prev` is the earliest sample and `u_next`
    /// the one halfway to the current frame (`library/README.md`); the built-in kinds keep their
    /// own pairing below.
    fn motion_texs(&mut self, id: Id, layers: &LayerSet, shader: bool) -> (glow::Texture, glow::Texture, f32) {
        if shader {
            let mut s: Vec<(f64, &Arc<Frame>)> =
                layers.motion.iter().filter(|(c, _, f)| *c == id && !f.is_empty()).map(|(_, o, f)| (*o, f)).collect();
            s.sort_by(|a, b| a.0.total_cmp(&b.0));
            return match s.as_slice() {
                [] => (self.blank, self.blank, 0.0),
                [(_, p)] => {
                    let tex = self.upload(id | MOTION_PREV, p);
                    (tex, tex, 1.0)
                }
                [(_, p), (_, n), ..] => {
                    let prev = self.upload(id | MOTION_PREV, p);
                    let next = self.upload(id | MOTION_NEXT, n);
                    (prev, next, 2.0)
                }
            };
        }
        let (mut before, mut after) = (None, None);
        let (mut bo, mut ao) = (0.0f64, 0.0f64);
        for (cid, off, f) in &layers.motion {
            if *cid != id || f.is_empty() {
                continue;
            }
            if *off < bo {
                bo = *off;
                before = Some(f);
            } else if *off > ao {
                ao = *off;
                after = Some(f);
            }
        }
        match (before, after) {
            (None, None) => (self.blank, self.blank, 0.0),
            (Some(f), None) => {
                let tex = self.upload(id | MOTION_PREV, f);
                (tex, tex, 1.0)
            }
            (None, Some(f)) => {
                let tex = self.upload(id | MOTION_NEXT, f);
                (tex, tex, 1.0)
            }
            (Some(p), Some(n)) => {
                let prev = self.upload(id | MOTION_PREV, p);
                let next = self.upload(id | MOTION_NEXT, n);
                (prev, next, 2.0)
            }
        }
    }

    /// Rasterise `mask` at `size`; `scale` is canvas px per project px and `centre` the shape origin.
    fn render_mask(&mut self, mask: &Mask, size: (u32, u32), t: f64, scale: f32, centre: (f32, f32)) -> Option<Target> {
        self.ensure(K_MASK).ok()?;
        let dst = self.acquire(size.0, size.1)?;
        let gl = self.gl.clone();
        let mut pts = Vec::with_capacity(mask.points.len().min(MAX_MASK_POINTS) * 2);
        // relative to the layer centre, like the shader's `q` (and like `compose::mask_coverage`):
        // sent absolute, a polygon mask landed a whole layer-centre away from where the CPU drew it
        for (x, y) in mask.points.iter().take(MAX_MASK_POINTS) {
            pts.push(x * scale);
            pts.push(y * scale);
        }
        let n = (pts.len() / 2) as i32;
        let shape = match mask.shape {
            MaskShape::Rect => 0,
            MaskShape::Ellipse => 1,
            // ponytail: Path is rasterised as a polygon through its points - the editor densifies
            // curves, so a real bezier SDF only matters for very sparse paths.
            MaskShape::Polygon | MaskShape::Path => 2,
            // sam2: drawn by `object::layer_mask`; reaching here means no frame - the shape lets all through
            MaskShape::Object => return None,
        };
        // (a polygon's points already say where it is: its centre is the layer's, as on the CPU)
        let (cx, cy) = if shape == 2 {
            centre
        } else {
            (centre.0 + mask.cx.at(t) as f32 * scale, centre.1 + mask.cy.at(t) as f32 * scale)
        };
        let (rx, ry) = (mask.rx.at(t) as f32 * scale, mask.ry.at(t) as f32 * scale);
        self.draw(K_MASK, &dst, self.blank, None, |p| unsafe {
            gl.uniform_2_f32(p.uni.get("u_res"), size.0 as f32, size.1 as f32);
            gl.uniform_1_i32(p.uni.get("m_shape"), shape);
            gl.uniform_2_f32(p.uni.get("m_center"), cx, cy);
            gl.uniform_2_f32(p.uni.get("m_radius"), rx.abs(), ry.abs());
            gl.uniform_1_f32(p.uni.get("m_rot"), mask.rotation.at(t) as f32);
            gl.uniform_1_f32(p.uni.get("m_feather"), (mask.feather.at(t) as f32 * scale).max(0.0));
            gl.uniform_1_f32(p.uni.get("m_expand"), mask.expand.at(t) as f32 * scale);
            gl.uniform_1_f32(p.uni.get("m_opacity"), mask.opacity.at(t).clamp(0.0, 1.0) as f32);
            gl.uniform_1_i32(p.uni.get("m_invert"), i32::from(mask.invert));
            gl.uniform_1_i32(p.uni.get("m_count"), n);
            if !pts.is_empty() {
                gl.uniform_2_f32_slice(p.uni.get("m_points"), &pts);
            }
        });
        Some(dst)
    }

    /// Composite `layer` onto `canvas` through `inv` (canvas px -> layer uv). Consumes and returns the
    /// canvas (ping-pong: you cannot sample the framebuffer you are drawing into).
    #[allow(clippy::too_many_arguments)]
    fn composite(
        &mut self,
        canvas: Target,
        layer: glow::Texture,
        layer_size: (u32, u32),
        inv: [[f32; 3]; 3],
        mode: BlendMode,
        opacity: f32,
        scaler: Scaler,
        mask: Option<glow::Texture>,
    ) -> Target {
        let none = crate::engine::compose::NO_CROP;
        self.composite_cropped(canvas, layer, layer_size, inv, mode, opacity, scaler, mask, none)
    }

    /// `composite` showing only the layer's uv rect left of `1 - right`, right of `left` and so on (a
    /// clip's built-in crop, `Clip::crop_at`): the shader's coverage test narrows, nothing else runs.
    #[allow(clippy::too_many_arguments)]
    fn composite_cropped(
        &mut self,
        canvas: Target,
        layer: glow::Texture,
        layer_size: (u32, u32),
        inv: [[f32; 3]; 3],
        mode: BlendMode,
        opacity: f32,
        scaler: Scaler,
        mask: Option<glow::Texture>,
        crop: [f32; 4],
    ) -> Target {
        let _s = crate::perf::span("gpu_composite");
        if self.ensure(K_COMPOSITE).is_err() {
            return canvas;
        }
        let Some(dst) = self.acquire(canvas.w, canvas.h) else { return canvas };
        let gl = self.gl.clone();
        let canvas_tex = canvas.tex;
        let m = column_major(&inv);
        let (cw, ch) = (canvas.w as f32, canvas.h as f32);
        let mode_i = blend_index(mode);
        let scaler_i = scaler_index(scaler);
        let linear = self.mode.is_linear() as i32; // ws:parity-color-pipeline
        self.draw(K_COMPOSITE, &dst, layer, mask, |p| unsafe {
            gl.uniform_1_i32(p.uni.get("u_linear"), linear);
            gl.uniform_2_f32(p.uni.get("u_res"), cw, ch);
            gl.uniform_2_f32(p.uni.get("u_layer"), layer_size.0 as f32, layer_size.1 as f32);
            gl.uniform_matrix_3_f32_slice(p.uni.get("u_inv"), false, &m);
            gl.uniform_4_f32(p.uni.get("u_crop"), crop[0], crop[1], crop[2], crop[3]);
            gl.uniform_1_i32(p.uni.get("u_scaler"), scaler_i);
            gl.uniform_1_i32(p.uni.get("u_mode"), mode_i);
            gl.uniform_1_f32(p.uni.get("u_opacity"), opacity);
            gl.active_texture(glow::TEXTURE0 + U_DST);
            gl.bind_texture(glow::TEXTURE_2D, Some(canvas_tex));
            gl.uniform_1_i32(p.uni.get("u_dst"), U_DST as i32);
        });
        self.pool.put(canvas);
        dst
    }

    /// The whole timeline at `t` into a fresh canvas target - at the instant `layers` was decoded
    /// for, when it says (`LayerSet::t`), whatever `t` the caller passes.
    fn render_canvas(&mut self, project: &Project, t: f64, w: u32, h: u32, layers: &LayerSet) -> Option<Target> {
        let t = layers.t.unwrap_or(t);
        let mut canvas = self.acquire(w, h)?;
        match clear_color(self.bg_override.unwrap_or(project.preview_bg)) {
            Some(c) => self.clear(&canvas, c),
            None => self.clear_checker(&canvas),
        }
        for (ti, track) in project.tracks.iter().enumerate() {
            // tracks under `layers.base` are covered whole by a layer above them: never drawn
            if track.kind != TrackKind::Video || !project.active(ti) || ti < layers.base {
                continue;
            }
            self.view = crate::engine::browser::layer_view(&project.tracks, ti, t, project.width, w, h);
            if let Some((tr, left, right)) = track.transition_at(t) {
                let p = crate::engine::compose::trans_progress(tr, left, right, t) as f32;
                canvas = self.draw_transition(project, tr, left, right, p, t, canvas, layers);
                continue;
            }
            for clip in &track.clips {
                if !clip.enabled || !clip.contains(t) {
                    continue;
                }
                canvas = self.draw_clip(project, clip, t, canvas, layers, Extra::NONE);
            }
        }
        self.view = crate::engine::browser::LayerView::NONE;
        if project.show_subtitles {
            if let Some(sub) = layers.get(LayerSet::SUBTITLES) {
                canvas = self.draw_subtitles(project, sub, canvas);
            }
        }
        Some(canvas)
    }

    /// Both sides of a transition, per kind (mirrors `compose::render_transition`). Edge transitions
    /// have one side missing (In: no left, Out: no right): that side is nothing - the black canvas.
    #[allow(clippy::too_many_arguments)]
    fn draw_transition(
        &mut self,
        project: &Project,
        tr: &crate::model::Transition,
        left: Option<&Clip>,
        right: Option<&Clip>,
        p: f32,
        t: f64,
        mut canvas: Target,
        layers: &LayerSet,
    ) -> Target {
        use crate::model::TransitionKind::*;
        let (w, h) = (canvas.w as f32, canvas.h as f32);
        match tr.kind {
            CrossFade => {
                if let Some(left) = left {
                    // fading out to nothing, the outgoing clip itself thins; on a cut it stays opaque
                    let op = if right.is_none() { 1.0 - p } else { 1.0 };
                    canvas = self.draw_clip(project, left, t, canvas, layers, Extra { opacity: op, ..Extra::NONE });
                }
                if let Some(right) = right {
                    canvas = self.draw_clip(project, right, t, canvas, layers, Extra { opacity: p, ..Extra::NONE });
                }
                canvas
            }
            FadeToColor => {
                // A→colour for p < 0.5, colour→B after; an edge fades one clip over the whole window
                let (clip, fade) = match (left, right) {
                    (Some(l), Some(r)) => {
                        if p < 0.5 {
                            (l, 2.0 * p)
                        } else {
                            (r, 2.0 * (1.0 - p))
                        }
                    }
                    (Some(l), None) => (l, p),
                    (None, Some(r)) => (r, 1.0 - p),
                    (None, None) => return canvas,
                };
                canvas = self.draw_clip(project, clip, t, canvas, layers, Extra::NONE);
                self.fill_canvas(canvas, tr.color, fade.clamp(0.0, 1.0))
            }
            Push => {
                let (dx, dy) = match tr.direction {
                    0 => (-w, 0.0),
                    1 => (w, 0.0),
                    2 => (0.0, -h),
                    _ => (0.0, h),
                };
                if let Some(left) = left {
                    let a = Extra { dx: -p * dx, dy: -p * dy, ..Extra::NONE };
                    canvas = self.draw_clip(project, left, t, canvas, layers, a);
                }
                if let Some(right) = right {
                    let b = Extra { dx: (1.0 - p) * dx, dy: (1.0 - p) * dy, ..Extra::NONE };
                    canvas = self.draw_clip(project, right, t, canvas, layers, b);
                }
                canvas
            }
            // ws:shader-library: both sides to their own targets, one two-input program blends them
            Shader => self.draw_shader_transition(project, tr, left, right, p, t, canvas, layers),
            Wipe => {
                // on a cut / In edge the incoming clip is limited to the wiped rectangle by a rect
                // mask; on an Out edge black wipes over the clip, so the clip is drawn masked to the
                // complement instead: the opposite direction's rectangle at 1 - p
                let (clip, d, q) = match (left, right) {
                    (l, Some(r)) => {
                        if let Some(l) = l {
                            canvas = self.draw_clip(project, l, t, canvas, layers, Extra::NONE);
                        }
                        (r, tr.direction, p)
                    }
                    (Some(l), None) => (l, tr.direction ^ 1, 1.0 - p),
                    (None, None) => return canvas,
                };
                let (cx, cy, rx, ry) = match d {
                    0 => (w * q / 2.0, h / 2.0, w * q / 2.0, h / 2.0),
                    1 => (w - w * q / 2.0, h / 2.0, w * q / 2.0, h / 2.0),
                    2 => (w / 2.0, h * q / 2.0, w / 2.0, h * q / 2.0),
                    _ => (w / 2.0, h - h * q / 2.0, w / 2.0, h * q / 2.0),
                };
                let mut rect = Mask::new(MaskShape::Rect);
                rect.rx = crate::model::Animated::new(rx as f64);
                rect.ry = crate::model::Animated::new(ry as f64);
                let size = (canvas.w, canvas.h);
                let Some(mask) = self.render_mask(&rect, size, 0.0, 1.0, (cx, cy)) else { return canvas };
                let extra = Extra { mask: Some(mask.tex), ..Extra::NONE };
                let out = self.draw_clip(project, clip, t, canvas, layers, extra);
                self.pool.put(mask);
                out
            }
        }
    }

    // ---- ws:shader-library ----
    /// `TransitionKind::Shader`: the outgoing and the incoming clip each drawn (with their effects,
    /// masks and placement) onto a transparent canvas-sized target - a missing side stays transparent
    /// - then `shaders::transition_shader` blends the two into a third, which is composited over
    /// what is already on the canvas. A source that does not compile cross-fades instead (its log is
    /// `transition_error`).
    #[allow(clippy::too_many_arguments)]
    fn draw_shader_transition(
        &mut self,
        project: &Project,
        tr: &crate::model::Transition,
        left: Option<&Clip>,
        right: Option<&Clip>,
        p: f32,
        t: f64,
        canvas: Target,
        layers: &LayerSet,
    ) -> Target {
        if self.check_transition(&tr.shader).is_err() {
            let fade = crate::model::Transition { kind: crate::model::TransitionKind::CrossFade, ..tr.clone() };
            return self.draw_transition(project, &fade, left, right, p, t, canvas, layers);
        }
        let (w, h) = (canvas.w, canvas.h);
        let side = |me: &mut Self, clip: Option<&Clip>| -> Option<Target> {
            let target = me.transparent((w, h))?;
            Some(match clip {
                Some(c) => me.draw_clip(project, c, t, target, layers, Extra::NONE),
                None => target,
            })
        };
        let (Some(from), Some(to)) = (side(self, left), side(self, right)) else { return canvas };
        let Some(dst) = self.acquire(w, h) else {
            self.pool.put(from);
            self.pool.put(to);
            return canvas;
        };
        let gl = self.gl.clone();
        let knobs = tr.shader_params();
        let scale = w as f32 / project.width.max(1) as f32;
        let to_tex = to.tex;
        let gradient = self.wipe_texture(&crate::engine::shaderlib::parse_meta(&tr.shader).image);
        let blank = self.blank;
        self.draw(transition_key(&tr.shader), &dst, from.tex, None, |prog| unsafe {
            gl.active_texture(glow::TEXTURE0 + U_GRADIENT);
            gl.bind_texture(glow::TEXTURE_2D, Some(gradient.unwrap_or(blank)));
            gl.uniform_1_i32(prog.uni.get("u_gradient"), U_GRADIENT as i32);
            gl.uniform_1_f32(prog.uni.get("u_has_gradient"), if gradient.is_some() { 1.0 } else { 0.0 });
            gl.uniform_1_i32(prog.uni.get("u_from"), U_TEX as i32);
            gl.active_texture(glow::TEXTURE0 + U_B);
            gl.bind_texture(glow::TEXTURE_2D, Some(to_tex));
            gl.uniform_1_i32(prog.uni.get("u_to"), U_B as i32);
            gl.uniform_2_f32(prog.uni.get("u_res"), w as f32, h as f32);
            gl.uniform_1_f32(prog.uni.get("u_scale"), scale);
            gl.uniform_1_f32(prog.uni.get("u_time"), 0.0);
            gl.uniform_1_f32(prog.uni.get("progress"), p.clamp(0.0, 1.0));
            gl.uniform_1_f32(prog.uni.get("ratio"), w as f32 / h.max(1) as f32);
            for (i, v) in knobs.iter().enumerate() {
                gl.uniform_1_f32(prog.uni.get(PARAM_NAMES[i]), *v);
            }
        });
        self.pool.put(from);
        self.pool.put(to);
        let inv = [[1.0 / w as f32, 0.0, 0.0], [0.0, 1.0 / h as f32, 0.0], [0.0, 0.0, 1.0]];
        let out = self.composite(canvas, dst.tex, (w, h), inv, BlendMode::Normal, 1.0, Scaler::Nearest, None);
        self.pool.put(dst);
        out
    }

    /// Mix the whole canvas towards `color` by `f` (FadeToColor).
    fn fill_canvas(&mut self, canvas: Target, color: [u8; 4], f: f32) -> Target {
        if f <= 0.0 {
            return canvas;
        }
        let Some(fill) = self.acquire(1, 1) else { return canvas };
        self.clear(&fill, [color[0] as f32 / 255.0, color[1] as f32 / 255.0, color[2] as f32 / 255.0, 1.0]);
        let inv = [[1.0 / canvas.w as f32, 0.0, 0.0], [0.0, 1.0 / canvas.h as f32, 0.0], [0.0, 0.0, 1.0]];
        let out = self.composite(canvas, fill.tex, (1, 1), inv, BlendMode::Normal, f.min(1.0), Scaler::Nearest, None);
        self.pool.put(fill);
        out
    }

    /// The subtitle bitmap, bottom-centre (mirrors `compose::render`).
    fn draw_subtitles(&mut self, project: &Project, sub: &Arc<Frame>, canvas: Target) -> Target {
        if sub.is_empty() {
            return canvas;
        }
        let (w, h) = (canvas.w, canvas.h);
        let sv = h as f32 / project.height.max(1) as f32;
        let p = crate::engine::compose::Placement {
            cx: w as f32 / 2.0,
            cy: h as f32 - project.subtitle_margin * sv - sub.height as f32 / 2.0,
            w: sub.width as f32,
            h: sub.height as f32,
            rot: 0.0,
            yaw: 0.0,
            pitch: 0.0,
        };
        let Some(inv) = inverse_placement(&p, w as f32, 0.0) else { return canvas };
        let tex = self.upload(LayerSet::SUBTITLES, sub);
        let size = (sub.width, sub.height);
        self.composite(canvas, tex, size, inv, BlendMode::Normal, 1.0, project.scaler, None)
    }

    /// One clip: layer -> chain -> composite. Returns the (possibly new) canvas.
    fn draw_clip(
        &mut self,
        project: &Project,
        clip: &Clip,
        t: f64,
        canvas: Target,
        layers: &LayerSet,
        extra: Extra,
    ) -> Target {
        let lt = clip.local(t);
        let opacity = clip.opacity.at(lt).clamp(0.0, 1.0) as f32 * extra.opacity * clip.fade_mult(lt) as f32;
        if opacity <= 0.0 || clip.kind == ClipKind::Audio {
            return canvas;
        }
        let (cw, ch) = (canvas.w, canvas.h);
        let s = cw as f32 / project.width.max(1) as f32;

        if clip.kind == ClipKind::Adjustment {
            // re-process everything already on the canvas
            let Some(out) = self.run_chain(project, clip, t, project.fps, layers, canvas.tex, (cw, ch), s) else {
                return canvas;
            };
            self.pool.put(canvas);
            return out;
        }
        if clip.kind == ClipKind::Browser {
            return self.draw_browser(project, clip, t, canvas, layers, opacity, extra);
        }

        // ws:nested-gpu: a nested sequence comes as a layer tree of its own, drawn below into a canvas
        let nested = layers.nested.iter().find(|n| n.id == clip.id);
        let frame = layers.get(clip.id).filter(|f| !f.is_empty());
        let lsize = match (nested, frame) {
            (Some(n), _) => (n.w, n.h),
            (None, Some(f)) => (f.width, f.height),
            (None, None) => return canvas,
        };
        let contain = !matches!(clip.kind, ClipKind::Text | ClipKind::Shape);
        let native = self.native_size(project, clip, lsize);
        let mut p = crate::engine::compose::placement(project, clip, t, native, cw, ch, contain);
        if !(p.w.is_finite() && p.h.is_finite() && p.w > 0.0 && p.h > 0.0) {
            return canvas;
        }
        if !contain {
            // ws:browser-layer: text and shapes under a zoomed browser arrive drawn that much bigger
            // (`playback::layer_for`), so they are sharp once the view enlarges them
            let q = crate::engine::browser::draw_boost(&project.tracks, t, project.width, project.height);
            (p.w, p.h) = (p.w / q, p.h / q);
        }
        // geometric effects move the layer instead of touching pixels
        let (mut focal, mut z0) = (cw as f32, 0.0f32);
        let chain_fx = crate::engine::effects::effects_for(project, clip);
        for e in chain_fx.iter().filter(|e| e.on_at(lt) && e.kind.is_geometric()) {
            match e.kind {
                EffectKind::Wobble => {
                    let (dx, dy, roll, yaw, pitch) = crate::engine::effects::wobble(e, lt);
                    p.cx += dx as f32 * s;
                    p.cy += dy as f32 * s;
                    p.rot += roll as f32;
                    p.yaw += yaw as f32;
                    p.pitch += pitch as f32;
                }
                EffectKind::Plane3d => {
                    p.yaw += e.at(0, lt) as f32;
                    p.pitch += e.at(1, lt) as f32;
                    p.rot += e.at(2, lt) as f32;
                    let fov = (e.at(4, lt) as f32).clamp(1.0, 179.0).to_radians();
                    focal = (cw as f32 / 2.0) / (fov / 2.0).tan() * (e.at(3, lt) as f32 / 2.0).max(0.01);
                    z0 = e.at(5, lt) as f32 * cw as f32;
                }
                _ => {}
            }
        }
        p.cx += extra.dx;
        p.cy += extra.dy;
        self.view.apply(&mut p);
        let Some(inv) = inverse_placement(&p, focal, z0) else { return canvas };

        // ws:nested-gpu: the same render_canvas as the top level, at the size it was decoded for
        let view = self.view;
        let sub = nested.and_then(|n| {
            let _s = crate::perf::span("nested_render"); // ws:perf-window
            self.render_canvas(&n.view, n.t, n.w, n.h, &n.set)
        });
        self.view = view;
        let perf_t0 = std::time::Instant::now(); // ws:perf-baseline
        let tex = match (&sub, frame) {
            (Some(c), _) => c.tex,
            (None, Some(f)) => self.upload(clip.id, f),
            (None, None) => return canvas,
        };
        self.perf_upload_us += perf_t0.elapsed().as_micros() as u64; // ws:perf-baseline
        // ---- ws:addon-bg-removal ---- the matte multiplies the layer's alpha before its effects (a
        // chroma key after it keys what is left); Show Matte draws the matte itself
        let keyed = match (layers.mattes.iter().find(|m| m.0 == clip.id), &clip.bg_removal, &sub) {
            (Some((_, m)), Some(bg), None) => {
                let mtex = self.upload(clip.id ^ MATTE_KEY, m);
                if bg.show_matte {
                    self.copy_to(mtex, lsize)
                } else {
                    self.matte(tex, mtex, lsize, false, false)
                }
            }
            _ => None,
        };
        let tex = keyed.as_ref().map_or(tex, |k| k.tex);

        // effect scale: layer px per project px (matches compose::apply_effects' img_scale - footage
        // is decoded at roughly the placed size, text/shape bitmaps arrive at canvas scale already)
        let img_scale = if contain { s * (lsize.0 as f32 / p.w.max(1e-3)) } else { s };
        let processed = {
            let _s = crate::perf::span("effects"); // ws:perf-window
            self.run_chain(project, clip, t, project.fps, layers, tex, lsize, img_scale)
        };
        let (src, size, own) = match &processed {
            Some(target) => (target.tex, (target.w, target.h), true),
            None => (tex, lsize, false),
        };
        // sam2: an object mask is applied to the layer itself (it covers the source frame)
        let object = match (extra.mask, &clip.mask) {
            (None, Some(m)) if object::is_object(m) => self.object_layer(src, size, m, clip, t),
            _ => None,
        };
        let (src, size) = match &object {
            Some(o) => (o.tex, (o.w, o.h)),
            None => (src, size),
        };
        let mask = match (extra.mask, &clip.mask) {
            (Some(m), _) => Some(MaskTex::Borrowed(m)),
            (None, Some(m)) if m.enabled && m.shape != MaskShape::Object => {
                self.render_mask(m, (cw, ch), lt, s, (p.cx, p.cy)).map(MaskTex::Owned)
            }
            _ => None,
        };
        let mask_tex = mask.as_ref().map(|m| m.tex());
        let crop = clip.crop_at(lt);
        let out = self.composite_cropped(canvas, src, size, inv, clip.blend, opacity, project.scaler, mask_tex, crop);
        if let Some(MaskTex::Owned(t)) = mask {
            self.pool.put(t);
        }
        if let Some(o) = object {
            self.pool.put(o);
        }
        if own {
            if let Some(t) = processed {
                self.pool.put(t);
            }
        }
        if let Some(c) = sub {
            self.pool.put(c);
        }
        if let Some(k) = keyed {
            self.pool.put(k);
        }
        out
    }

    // ---- ws:browser-layer ----
    /// A browser clip: what is on the canvas becomes the page inside the window (the steps are listed
    /// in engine/browser.rs; mirrors `compose::render_clip`). Its bitmaps come in `layers` under
    /// `browser::key(clip.id, slot)`.
    #[allow(clippy::too_many_arguments)]
    fn draw_browser(
        &mut self,
        project: &Project,
        clip: &Clip,
        t: f64,
        page: Target,
        layers: &LayerSet,
        opacity: f32,
        extra: Extra,
    ) -> Target {
        use crate::engine::browser as br;
        use crate::engine::compose::Placement;
        let (cw, ch) = (page.w, page.h);
        let Some(b) = &clip.browser else { return page };
        let Some(mut plan) = br::plan(project.width, clip, t, cw, ch) else { return page };
        plan.shift(extra.dx, extra.dy);
        let (lt, s) = (clip.local(t), cw as f32 / project.width.max(1) as f32);
        let (wf, hf) = (cw as f32, ch as f32);
        let full = Placement { cx: wf / 2.0, cy: hf / 2.0, w: wf, h: hf, rot: 0.0, yaw: 0.0, pitch: 0.0 };
        let bitmap = |me: &mut Self, out: Target, slot: u64, p: Option<Placement>, a: f32, scaler: Scaler| {
            let k = br::key(clip.id, slot);
            let (Some(f), Some(p)) = (layers.get(k), p) else { return out };
            let Some(inv) = inverse_placement(&p, wf, 0.0) else { return out };
            let tex = me.upload(k, f);
            me.composite(out, tex, (f.width, f.height), inv, BlendMode::Normal, a, scaler, None)
        };
        let sc = project.scaler;
        // Page only: the canvas is the page as it is; only the mouse and overlays go on top
        let mut out = if plan.page_only {
            bitmap(self, page, br::BG, plan.load_bar(b, lt, s), opacity, Scaler::Nearest)
        } else {
            let Some(mut out) = self.acquire(cw, ch) else { return page };
            self.clear(&out, [b.bg[0] as f32 / 255.0, b.bg[1] as f32 / 255.0, b.bg[2] as f32 / 255.0, 1.0]);
            out = bitmap(self, out, br::BG, Some(full), 1.0, Scaler::Bilinear);
            out = bitmap(self, out, br::WINDOW, Some(plan.window), opacity, sc);
            if let Some(inv) = inverse_placement(&plan.page, wf, 0.0) {
                let mask = self.render_mask(&plan.mask, (cw, ch), 0.0, 1.0, br::MASK_ORIGIN);
                let m = mask.as_ref().map(|m| m.tex);
                out = self.composite(out, page.tex, (cw, ch), inv, BlendMode::Normal, opacity, sc, m);
                if let Some(m) = mask {
                    self.pool.put(m);
                }
            }
            self.pool.put(page);
            out
        };
        out = bitmap(self, out, br::CURSOR, plan.cursor(b, lt, s), opacity, sc);
        // the overlay's opacity rides with its bitmap as a 1x1 companion frame (playback::layer_for)
        let keys = layers.get(br::key(clip.id, br::KEYS));
        let a = layers.get(br::key(clip.id, br::KEYS_ALPHA)).map_or(1.0, |f| f.rgba[3] as f32 / 255.0);
        let p = keys.map(|f| plan.keys(b, (f.width, f.height)));
        bitmap(self, out, br::KEYS, p, a * opacity, sc)
    }

    /// The clip's effect chain (node graph when it has one, else the linear stack, master (Asset)
    /// effects prepended via `effects_for` - see its doc comment). None = unchanged.
    ///
    /// deviation (see PR body): the node-graph branch does NOT run master effects - a node graph fully
    /// replaces the clip's own effect stack (the entire point of switching to one), and threading
    /// `effects_for`'s prepend through `eval_graph_on`'s per-node dispatch as well would touch its own
    /// GPU-resource-lifetime bookkeeping for a capability (`Asset.effects` on a node-graph clip) nothing
    /// in this issue's manual-test checklist exercises. `eval_graph_on`/`eval_graph` are left unchanged
    /// (unlike the plan's original text, which asked for a `project` param there too) - `eval_graph` has
    /// no callers anywhere in the crate besides its own definition (confirmed dead code, same status as
    /// `render_to_texture`), so there is nothing to thread it *to*.
    #[allow(clippy::too_many_arguments)]
    fn run_chain(
        &mut self,
        project: &Project,
        clip: &Clip,
        t: f64,
        fps: f64,
        layers: &LayerSet,
        src: glow::Texture,
        size: (u32, u32),
        scale: f32,
    ) -> Option<Target> {
        let lt = clip.local(t);
        if let Some(g) = clip.graph.as_ref().filter(|_| clip.uses_graph()) {
            return self.eval_graph_on(g, clip, t, fps, layers, Some(src), size, scale);
        }
        let mut cur: Option<Target> = None;
        for e in crate::engine::effects::effects_for(project, clip).iter() {
            if !e.on_at(lt) || e.kind.is_geometric() {
                continue;
            }
            let input = cur.as_ref().map(|t| t.tex).unwrap_or(src);
            let mask = e
                .mask
                .as_ref()
                .filter(|m| m.enabled)
                .and_then(|m| self.layer_mask(m, clip, t, size, scale));
            let motion = e.needs_motion().then(|| self.motion_texs(clip.id, layers, e.kind == EffectKind::Shader));
            let blob = self.track_blob(e, clip.id, lt, layers);
            let next = self.run_effect(input, size, e, lt, scale, mask.as_ref().map(|m| m.tex), motion, blob);
            if let Some(m) = mask {
                self.pool.put(m);
            }
            if let Some(n) = next {
                if let Some(old) = cur.replace(n) {
                    self.pool.put(old);
                }
            }
        }
        cur
    }

    /// Walk `graph` in evaluation order, one target per node. Missing inputs are transparent.
    #[allow(clippy::too_many_arguments)]
    fn eval_graph_on(
        &mut self,
        graph: &NodeGraph,
        clip: &Clip,
        t: f64,
        fps: f64,
        layers: &LayerSet,
        input: Option<glow::Texture>,
        size: (u32, u32),
        scale: f32,
    ) -> Option<Target> {
        let lt = clip.local(t);
        let order = graph.eval_order();
        // the logic half of the graph, resolved once for the whole frame
        let vals = graph.eval_values(lt, fps);
        let mut done: Vec<(Id, Target)> = Vec::with_capacity(order.len());
        let out_id = graph.output()?;
        for id in order {
            let Some(node) = graph.node(id) else { continue };
            let port = |p: usize| graph.input_of(id, p);
            let tex_of = |done: &Vec<(Id, Target)>, nid: Option<Id>| -> Option<glow::Texture> {
                let nid = nid?;
                done.iter().find(|(i, _)| *i == nid).map(|(_, t)| t.tex)
            };
            let a = tex_of(&done, port(0));
            let b = tex_of(&done, port(1));
            let result = if !node.enabled && node.kind.inputs() > 0 {
                a.and_then(|tex| self.copy_to(tex, size))
            } else {
                match &node.kind {
                    NodeKind::Input => match input {
                        Some(tex) => self.copy_to(tex, size),
                        None => self.transparent(size),
                    },
                    NodeKind::Color(c) => {
                        let target = self.acquire(size.0, size.1);
                        if let Some(target) = &target {
                            let a = c[3] as f32 / 255.0;
                            self.clear(target, [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, a]);
                        }
                        target
                    }
                    // an asset layer is decoded by the caller under the asset's own id (ids are unique
                    // project-wide), so both of these are just "someone else's bitmap"
                    NodeKind::Clip(other) | NodeKind::Asset(other) => match layers.get(*other) {
                        Some(f) if !f.is_empty() => {
                            let tex = self.upload(*other, f);
                            self.copy_to(tex, size)
                        }
                        _ => self.transparent(size),
                    },
                    NodeKind::String(style) => self.text_node(id, style, t, lt, fps, scale, size),
                    // a number is a grey card at its value, so logic can be used as a matte as it is
                    NodeKind::Number(_)
                    | NodeKind::Bool(_)
                    | NodeKind::Random { .. }
                    | NodeKind::Math(_)
                    | NodeKind::Compare(_)
                    | NodeKind::Logic(_) => {
                        let v = vals.get(&id).copied().unwrap_or(0.0).clamp(0.0, 1.0) as f32;
                        let target = self.acquire(size.0, size.1);
                        if let Some(target) = &target {
                            self.clear(target, [v, v, v, 1.0]);
                        }
                        target
                    }
                    NodeKind::Select => {
                        let cond = graph.input_of(id, 0).and_then(|f| vals.get(&f).copied()).unwrap_or(0.0);
                        match if cond >= 0.5 { b } else { tex_of(&done, port(2)) } {
                            Some(tex) => self.copy_to(tex, size),
                            None => self.transparent(size),
                        }
                    }
                    NodeKind::Effect(_) if a.is_none() => self.transparent(size),
                    NodeKind::Effect(e) => {
                        let owned = driven(e, graph, id, &vals);
                        let e = &*owned;
                        let src = a.unwrap_or(self.blank);
                        let mask = e.mask.as_ref().filter(|m| m.enabled).and_then(|m| self.layer_mask(m, clip, t, size, scale));
                        let motion = e.needs_motion().then(|| self.motion_texs(clip.id, layers, e.kind == EffectKind::Shader));
                        let blob = self.track_blob(e, clip.id, lt, layers);
                        let r = self.run_effect(src, size, e, lt, scale, mask.as_ref().map(|m| m.tex), motion, blob);
                        if let Some(m) = mask {
                            self.pool.put(m);
                        }
                        // an effect with no GPU body passes its input through
                        match r {
                            Some(target) => Some(target),
                            None => self.copy_to(src, size),
                        }
                    }
                    // Blend / Combine / Merge are all "b onto a" - mode and amount are the only difference
                    NodeKind::Blend { .. } | NodeKind::Combine { .. } | NodeKind::Merge => {
                        let (mode, amount) = match &node.kind {
                            NodeKind::Blend { mode, opacity } => (*mode, opacity.at(lt)),
                            NodeKind::Combine { mode, factor } => (*mode, factor.at(lt)),
                            _ => (BlendMode::Normal, 1.0),
                        };
                        // port 2 (when wired) computes the amount instead
                        let amount = graph.input_of(id, 2).and_then(|f| vals.get(&f).copied()).unwrap_or(amount);
                        let under = match a {
                            Some(tex) => self.copy_to(tex, size),
                            None => self.transparent(size),
                        };
                        match (under, b) {
                            (Some(under), Some(over)) => {
                                let inv =
                                    [[1.0 / size.0 as f32, 0.0, 0.0], [0.0, 1.0 / size.1 as f32, 0.0], [0.0, 0.0, 1.0]];
                                let op = amount.clamp(0.0, 1.0) as f32;
                                Some(self.composite(under, over, size, inv, mode, op, Scaler::Bilinear, None))
                            }
                            (u, _) => u,
                        }
                    }
                    NodeKind::Matte { invert, use_alpha } => match (a, b) {
                        (Some(a), Some(b)) => self.matte(a, b, size, *invert, *use_alpha),
                        (Some(a), None) => self.copy_to(a, size),
                        _ => self.transparent(size),
                    },
                    NodeKind::Mask(m) => self.layer_mask(m, clip, t, size, scale),
                    NodeKind::Output => match a {
                        Some(tex) => self.copy_to(tex, size),
                        None => self.transparent(size),
                    },
                }
            };
            if let Some(r) = result {
                done.push((id, r));
            }
        }
        self.finish_graph(done, out_id)
    }

    /// Keep the output node's target, recycle the rest.
    fn finish_graph(&mut self, mut done: Vec<(Id, Target)>, out_id: Id) -> Option<Target> {
        let idx = done.iter().position(|(i, _)| *i == out_id);
        let out = idx.map(|i| done.swap_remove(i).1);
        for (_, t) in done {
            self.pool.put(t);
        }
        out
    }

    fn transparent(&mut self, size: (u32, u32)) -> Option<Target> {
        let t = self.acquire(size.0, size.1)?;
        self.clear(&t, [0.0; 4]);
        Some(t)
    }

    /// A Text node: expand the format, rasterise it (shared `TextRasterizer`) and centre it on an
    /// otherwise transparent canvas. A counter re-rasterises every frame - that is what it is for.
    #[allow(clippy::too_many_arguments)]
    fn text_node(
        &mut self,
        id: Id,
        style: &crate::model::TextStyle,
        t: f64,
        lt: f64,
        fps: f64,
        scale: f32,
        size: (u32, u32),
    ) -> Option<Target> {
        let rasterizer = self.text.clone()?;
        let mut style = style.clone();
        style.text = crate::model::expand_text(&style.text, t, lt, fps);
        let img = rasterizer.lock().ok()?.render(&style, scale, lt);
        let base = self.transparent(size)?;
        if img.is_empty() || (img.width <= 1 && img.height <= 1) {
            return Some(base);
        }
        let p = crate::engine::compose::Placement {
            cx: size.0 as f32 / 2.0,
            cy: size.1 as f32 / 2.0,
            w: img.width as f32,
            h: img.height as f32,
            rot: 0.0,
            yaw: 0.0,
            pitch: 0.0,
        };
        let Some(inv) = inverse_placement(&p, size.0 as f32, 0.0) else { return Some(base) };
        let tex = self.upload(id, &img);
        let wh = (img.width, img.height);
        Some(self.composite(base, tex, wh, inv, BlendMode::Normal, 1.0, Scaler::Bilinear, None))
    }

    fn matte(
        &mut self,
        a: glow::Texture,
        b: glow::Texture,
        size: (u32, u32),
        invert: bool,
        use_alpha: bool,
    ) -> Option<Target> {
        self.ensure(K_MATTE).ok()?;
        let dst = self.acquire(size.0, size.1)?;
        let gl = self.gl.clone();
        self.draw(K_MATTE, &dst, a, None, |p| unsafe {
            gl.uniform_2_f32(p.uni.get("u_res"), size.0 as f32, size.1 as f32);
            gl.active_texture(glow::TEXTURE0 + U_B);
            gl.bind_texture(glow::TEXTURE_2D, Some(b));
            gl.uniform_1_i32(p.uni.get("u_b"), U_B as i32);
            gl.uniform_1_i32(p.uni.get("u_matte_alpha"), i32::from(use_alpha));
            gl.uniform_1_i32(p.uni.get("u_matte_invert"), i32::from(invert));
        });
        Some(dst)
    }

    /// The layer's "native" size for placement: the asset/sequence size for footage, the bitmap size
    /// for anything the caller rendered for us.
    fn native_size(&self, project: &Project, clip: &Clip, frame: (u32, u32)) -> (u32, u32) {
        let wh = match clip.kind {
            ClipKind::Video | ClipKind::Image => project.asset(clip.asset).map(|a| (a.width, a.height)),
            ClipKind::Sequence => project.sequence(clip.sequence).map(|s| (s.width, s.height)),
            _ => None,
        };
        match wh {
            Some((w, h)) if w > 0 && h > 0 => (w, h),
            _ => (frame.0.max(1), frame.1.max(1)),
        }
    }
}

impl Drop for GpuRenderer {
    fn drop(&mut self) {
        let gl = self.gl.clone();
        unsafe {
            for (_, t) in self.textures.drain() {
                gl.delete_texture(t.tex);
            }
            for (_, t) in self.lut_textures.drain().chain(self.wipe_textures.drain()) {
                gl.delete_texture(t);
            }
            for t in self.loaned.drain(..).chain(self.pool.free.drain(..)).chain(self.preview_canvas.take()).chain(self.source_canvas.take()) {
                gl.delete_framebuffer(t.fbo);
                gl.delete_texture(t.tex);
            }
            for (_, p) in self.programs.map.drain() {
                gl.delete_program(p.p);
            }
            for (b, _) in self.readback.pbos.drain(..) {
                gl.delete_buffer(b); // ws:export-pipeline
            }
            gl.delete_shader(self.vert);
            gl.delete_texture(self.blank);
            gl.delete_vertex_array(self.vao);
        }
    }
}

// ---- ws:parity-color-pipeline ----
/// `(internal format, pixel type)` of an off-screen target: RGBA8, or RGBA16F in a float mode.
fn target_format(float: bool) -> (u32, u32) {
    if float {
        (glow::RGBA16F, glow::HALF_FLOAT)
    } else {
        (glow::RGBA8, glow::UNSIGNED_BYTE)
    }
}

/// The sRGB decode `COMPOSITE`'s `to_lin` runs per channel in the linear mode (the CPU reference the
/// tests hold the shader to).
#[allow(dead_code)] // the CPU reference the shader is tested against
pub fn to_linear(c: f32) -> f32 {
    let c = c.max(0.0);
    if c < 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// The inverse of `to_linear` (`COMPOSITE`'s `to_enc`).
#[allow(dead_code)] // the CPU reference the shader is tested against
pub fn to_encoded(c: f32) -> f32 {
    let c = c.max(0.0);
    if c < 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Either a mask we rendered (and must recycle) or one the caller owns.
enum MaskTex {
    Owned(Target),
    Borrowed(glow::Texture),
}

impl MaskTex {
    fn tex(&self) -> glow::Texture {
        match self {
            MaskTex::Owned(t) => t.tex,
            MaskTex::Borrowed(t) => *t,
        }
    }
}

/// Per-clip render tweaks used by transitions (mirrors `compose::Extra`).
#[derive(Clone, Copy)]
struct Extra {
    opacity: f32,
    dx: f32,
    dy: f32,
    mask: Option<glow::Texture>,
}

impl Extra {
    const NONE: Extra = Extra { opacity: 1.0, dx: 0.0, dy: 0.0, mask: None };
}

/// One name per parameter any effect can have (`Curves` has 12, everything else 8 or fewer).
const PARAM_NAMES: [&str; 14] =
    ["p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8", "p9", "p10", "p11", "p12", "p13"];

/// `MASK`'s `m_points` array size.
pub const MAX_MASK_POINTS: usize = 64;

/// An effect's parameters at time `t`, in `EffectKind::params()` order.
fn param_values(effect: &Effect, t: f64) -> Vec<f64> {
    (0..effect.specs().len()).map(|i| effect.at(i, t)).collect()
}

/// Decoded layers for one timeline instant, produced by the player/export thread on the CPU and handed
/// to the renderer: (clip id, decoded frame). Motion-blur effects also get the neighbouring frames.
#[derive(Default)]
pub struct LayerSet {
    pub layers: Vec<(crate::model::Id, Arc<Frame>)>,
    /// Extra samples for shutter-based effects: (clip id, offset seconds, frame). `run_effect` binds
    /// the earliest as `u_prev` and the latest as `u_next` (both the same one when only one arrived);
    /// with none at all `u_frames` is 0 and the body falls back to the current frame.
    pub motion: Vec<(crate::model::Id, f64, Arc<Frame>)>,
    /// Index of the lowest track that can be seen: a layer on it repaints the whole canvas
    /// (`compose::covers`, its frame in `layers`), so the tracks below were not decoded and are
    /// not drawn. 0 = draw everything.
    pub base: usize,
    /// ws:nested-gpu: nested sequence clips, each a layer tree drawn into a canvas of its own.
    pub nested: Vec<NestedSet>,
    /// The instant the set was decoded for (`playback::layers_with`), which the renderer draws it at.
    /// The player decodes frame-grid instants (`idx / fps`) and the preview hands in its clock's time:
    /// drawn at the clock, a cut off the grid fell between the two, the set held the outgoing clip's
    /// layer and the drawer looked for the incoming one's - a black frame. None = a hand-made set,
    /// drawn at the caller's time.
    pub t: Option<f64>,
    // ---- ws:addon-bg-removal ----
    /// Cached background-removal mattes (`engine::bgremove::matte_frame`, grey: white = keep), by clip
    /// id. A clip with none draws unkeyed.
    pub mattes: Vec<(crate::model::Id, Arc<Frame>)>,
}

/// ws:nested-gpu: one nested sequence clip's layers (`playback::layer_for`), drawn by the same
/// `render_canvas` as the top level at `w`x`h`, then placed, faded, masked and blended as that clip.
pub struct NestedSet {
    pub id: crate::model::Id,
    /// The sequence as a project of its own (its tracks and size, no subtitles), built once per edit.
    pub view: Arc<Project>,
    /// Sequence time the layers were made at.
    pub t: f64,
    pub w: u32,
    pub h: u32,
    pub set: LayerSet,
}

impl LayerSet {
    /// Reserved id for the subtitle overlay (clip ids are never 0).
    pub const SUBTITLES: crate::model::Id = 0;

    pub fn get(&self, id: crate::model::Id) -> Option<&Arc<Frame>> {
        self.layers.iter().find(|(i, _)| *i == id).map(|(_, f)| f)
    }
}

// ---- ws:color-engine ----
/// Histogram/percentile/mean snapshot of a downsampled frame, for `frame.stats`/`color.auto`/
/// `color.match`. `sample` is the raw downsample itself (`sample_w`x`sample_h`, RGBA) for a future
/// eyedropper/scopes consumer (`canvas-handles-monitor`/`pro-monitor`, out of this workstream's scope).
#[derive(Clone, Debug)]
pub struct FrameStats {
    pub hist: [[u32; 256]; 3],
    pub luma: [u32; 256],
    /// 1st / 99th percentile per channel, normalised 0..1.
    pub p1: [f32; 3],
    pub p99: [f32; 3],
    pub mean: [f32; 3],
    pub sample_w: u32,
    pub sample_h: u32,
    pub sample: Vec<[u8; 4]>,
}

/// Pure CPU histogram/percentile/mean pass over an RGBA8 downsample - no GL context needed, so it is
/// directly unit-testable (`compute_stats_percentiles_on_gradient` below).
pub fn compute_stats(rgba: &[u8], w: u32, h: u32) -> FrameStats {
    let mut hist = [[0u32; 256]; 3];
    let mut luma = [0u32; 256];
    let mut sum = [0u64; 3];
    let n = (w as usize) * (h as usize);
    let mut sample = Vec::with_capacity(n);
    for px in rgba.chunks_exact(4).take(n) {
        for c in 0..3 {
            hist[c][px[c] as usize] += 1;
            sum[c] += px[c] as u64;
        }
        let l = ((px[0] as u32 * 54 + px[1] as u32 * 183 + px[2] as u32 * 19) >> 8).min(255);
        luma[l as usize] += 1;
        sample.push([px[0], px[1], px[2], px[3]]);
    }
    let nf = (n.max(1)) as f64;
    let mean = std::array::from_fn(|c| (sum[c] as f64 / nf / 255.0) as f32);
    let percentile = |h: &[u32; 256], p: f64| -> f32 {
        let target = ((nf * p).round() as u32).max(1);
        let mut acc = 0u32;
        for (v, &count) in h.iter().enumerate() {
            acc += count;
            if acc >= target {
                return v as f32 / 255.0;
            }
        }
        1.0
    };
    let p1 = std::array::from_fn(|c| percentile(&hist[c], 0.01));
    let p99 = std::array::from_fn(|c| percentile(&hist[c], 0.99));
    FrameStats { hist, luma, p1, p99, mean, sample_w: w, sample_h: h, sample }
}

// ---------------- pure helpers (tested without a GL context) ----------------

/// An effect node's parameter ports: a value node wired to port `i + 1` computes parameter `i` for
/// this frame, which is the graph's only way to drive a knob. Untouched effects are not cloned.
pub fn driven<'a>(e: &'a Effect, graph: &NodeGraph, id: Id, vals: &HashMap<Id, f64>) -> std::borrow::Cow<'a, Effect> {
    let mut out = std::borrow::Cow::Borrowed(e);
    for i in 0..e.specs().len() {
        let Some(v) = graph.input_of(id, i + 1).and_then(|f| vals.get(&f).copied()) else { continue };
        let e = out.to_mut();
        while e.params.len() <= i {
            e.params.push(crate::model::Animated::new(0.0));
        }
        e.params[i] = crate::model::Animated::new(v);
    }
    out
}

/// The canvas size `render_to_texture` actually renders at for a given preview quality. Callers must
/// rasterise text/shape/subtitle layers at *this* size (they are placed 1:1, not fitted).
pub fn render_size(w: u32, h: u32, quality: f32) -> (u32, u32) {
    let q = quality.clamp(0.1, 1.0);
    (((w as f32 * q).round() as u32).max(1), ((h as f32 * q).round() as u32).max(1))
}

/// The GLSL `int mode` for a blend mode: its index in `BlendMode::ALL`, which is the order
/// `engine::blend::blend_channel` matches.
pub fn blend_index(mode: BlendMode) -> i32 {
    BlendMode::ALL.iter().position(|m| *m == mode).unwrap_or(0) as i32
}

pub fn scaler_index(s: Scaler) -> i32 {
    match s {
        Scaler::Nearest => 0,
        Scaler::Bilinear => 1,
        Scaler::Bicubic => 2,
    }
}

/// The solid `clear()` colour for a background mode, or `None` for `Checkerboard` - there is no single
/// colour there, so `render_canvas` draws `CHECKER_BODY` (`clear_checker`) instead.
fn clear_color(mode: BackgroundMode) -> Option<[f32; 4]> {
    match mode {
        BackgroundMode::Checkerboard => None,
        BackgroundMode::Black => Some([0.0, 0.0, 0.0, 1.0]),
        BackgroundMode::White => Some([1.0, 1.0, 1.0, 1.0]),
        BackgroundMode::Custom([r, g, b, a]) => {
            Some([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a as f32 / 255.0])
        }
    }
}

/// The placed layer's four corners (TL, TR, BR, BL) in canvas pixels, projected through the
/// yaw/pitch tilt with focal length `f` and depth offset `z0`. `None` when a corner is behind the
/// camera. Mirrors `compose::draw_layer_perspective` (which uses f = canvas width, z0 = 0).
pub fn placement_quad(p: &crate::engine::compose::Placement, f: f32, z0: f32) -> Option<[[f32; 2]; 4]> {
    let (hw, hh) = (p.w / 2.0, p.h / 2.0);
    let (sy, cy) = p.yaw.to_radians().sin_cos();
    let (sp, cp) = p.pitch.to_radians().sin_cos();
    let (sr, cr) = p.rot.to_radians().sin_cos();
    let f = if f.is_finite() && f > 1.0 { f } else { 1.0 };
    let mut quad = [[0.0f32; 2]; 4];
    for (k, (x, y)) in [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)].into_iter().enumerate() {
        let x1 = x * cy;
        let z1 = -x * sy;
        let y2 = y * cp - z1 * sp;
        let z2 = y * sp + z1 * cp + z0;
        let d = f + z2;
        if d < f * 0.05 {
            return None; // corner (nearly) behind the camera
        }
        let px = f * x1 / d;
        let py = f * y2 / d;
        quad[k] = [p.cx + px * cr - py * sr, p.cy + px * sr + py * cr];
    }
    Some(quad)
}

/// Homography mapping the unit square (0,0)(1,0)(1,1)(0,1) onto `q` (Heckbert).
/// ponytail: copied from `compose::square_to_quad` (private there) so the GPU geometry cannot drift
/// from the CPU one - make that pair `pub(crate)` and this goes away.
pub fn square_to_quad(q: &[[f32; 2]; 4]) -> [[f32; 3]; 3] {
    let [p0, p1, p2, p3] = *q;
    let (dx1, dy1) = (p1[0] - p2[0], p1[1] - p2[1]);
    let (dx2, dy2) = (p3[0] - p2[0], p3[1] - p2[1]);
    let (sx, sy) = (p0[0] - p1[0] + p2[0] - p3[0], p0[1] - p1[1] + p2[1] - p3[1]);
    let (g, h) = if sx.abs() < 1e-6 && sy.abs() < 1e-6 {
        (0.0, 0.0)
    } else {
        let den = dx1 * dy2 - dx2 * dy1;
        if den.abs() < 1e-9 {
            (0.0, 0.0)
        } else {
            ((sx * dy2 - dx2 * sy) / den, (dx1 * sy - sx * dy1) / den)
        }
    };
    [
        [p1[0] - p0[0] + g * p1[0], p3[0] - p0[0] + h * p3[0], p0[0]],
        [p1[1] - p0[1] + g * p1[1], p3[1] - p0[1] + h * p3[1], p0[1]],
        [g, h, 1.0],
    ]
}

/// Inverse of a 3×3 (adjugate / det); None when singular.
pub fn invert3(m: &[[f32; 3]; 3]) -> Option<[[f32; 3]; 3]> {
    let [a, b, c] = [m[0][0] as f64, m[0][1] as f64, m[0][2] as f64];
    let [d, e, f] = [m[1][0] as f64, m[1][1] as f64, m[1][2] as f64];
    let [g, h, i] = [m[2][0] as f64, m[2][1] as f64, m[2][2] as f64];
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if det.abs() < 1e-12 {
        return None;
    }
    let k = 1.0 / det;
    Some([
        [((e * i - f * h) * k) as f32, ((c * h - b * i) * k) as f32, ((b * f - c * e) * k) as f32],
        [((f * g - d * i) * k) as f32, ((a * i - c * g) * k) as f32, ((c * d - a * f) * k) as f32],
        [((d * h - e * g) * k) as f32, ((b * g - a * h) * k) as f32, ((a * e - b * d) * k) as f32],
    ])
}

/// Canvas pixels -> layer uv for a placement (what `COMPOSITE`'s `u_inv` wants).
pub fn inverse_placement(p: &crate::engine::compose::Placement, f: f32, z0: f32) -> Option<[[f32; 3]; 3]> {
    invert3(&square_to_quad(&placement_quad(p, f, z0)?))
}

/// Row-major 3×3 -> the column-major order `glUniformMatrix3fv` expects.
fn column_major(m: &[[f32; 3]; 3]) -> [f32; 9] {
    [m[0][0], m[1][0], m[2][0], m[0][1], m[1][1], m[2][1], m[0][2], m[1][2], m[2][2]]
}

/// Cache key of a user shader body - shared by `effect_program`, `check_shader` and `shader_error`
/// so the editor reads the very program the renderer would build.
fn user_key(src: &str) -> u64 {
    USER_BIT | hash_str(src)
}

/// Cache key of a shader transition source: never the same program as that text as an effect. A
/// `// @image` line (the gradient wipe's picture, a uniform) does not change the program, so picking
/// another image never recompiles.
fn transition_key(src: &str) -> u64 {
    let h = if src.contains("@image") {
        let code: String = src.lines().filter(|l| !crate::engine::shaderlib::is_image_line(l)).flat_map(|l| [l, "\n"]).collect();
        hash_str(&code)
    } else {
        hash_str(src)
    };
    USER_BIT | (h ^ 0x2545_F491_4F6C_DD1D) & !USER_BIT
}

fn hash_str(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish() & !USER_BIT
}

unsafe fn tex_params(gl: &glow::Context) {
    // Sampling is done in the shaders (alpha-weighted, matching the CPU compositor), so the fixed
    // function filter must not interpolate for us.
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
}

unsafe fn compile(gl: &glow::Context, kind: u32, src: &str) -> Result<glow::Shader, String> {
    let sh = gl.create_shader(kind).map_err(|e| format!("create_shader: {e}"))?;
    gl.shader_source(sh, src);
    gl.compile_shader(sh);
    if !gl.get_shader_compile_status(sh) {
        let log = gl.get_shader_info_log(sh);
        gl.delete_shader(sh);
        return Err(log);
    }
    Ok(sh)
}

unsafe fn build(gl: &glow::Context, vert: glow::Shader, frag_src: &str) -> Result<Prog, String> {
    let frag = compile(gl, glow::FRAGMENT_SHADER, frag_src)?;
    let p = gl.create_program().map_err(|e| format!("create_program: {e}"))?;
    gl.attach_shader(p, vert);
    gl.attach_shader(p, frag);
    gl.link_program(p);
    gl.detach_shader(p, vert);
    gl.detach_shader(p, frag);
    gl.delete_shader(frag);
    if !gl.get_program_link_status(p) {
        let log = gl.get_program_info_log(p);
        gl.delete_program(p);
        return Err(log);
    }
    let mut uni = HashMap::new();
    for name in UNIFORMS {
        if let Some(l) = gl.get_uniform_location(p, name) {
            uni.insert(*name, l);
        }
    }
    // arrays are reported as "name[0]" by some drivers
    if let Some(l) = gl.get_uniform_location(p, "m_points[0]") {
        uni.entry("m_points").or_insert(l);
    }
    Ok(Prog { p, uni })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::compose::Placement;
    use std::num::NonZeroU32;

    #[test]
    fn a_value_node_drives_an_effect_parameter() {
        let mut next = 0;
        let mut nid = || {
            next += 1;
            next
        };
        let mut g = NodeGraph::new(&mut nid);
        let fx_id = nid();
        let num_id = nid();
        g.nodes.push(crate::model::Node {
            id: fx_id,
            kind: NodeKind::Effect(Effect::new(EffectKind::Blur)),
            x: 0.0,
            y: 0.0,
            enabled: true,
        });
        g.nodes.push(crate::model::Node {
            id: num_id,
            kind: NodeKind::Number(crate::model::Animated::new(42.0)),
            x: 0.0,
            y: 0.0,
            enabled: true,
        });
        let out = g.output().unwrap();
        assert!(g.connect(fx_id, out, 0));
        let fx = Effect::new(EffectKind::Blur);
        // nothing wired: the effect is passed straight through, not cloned
        let vals = g.eval_values(0.0, 30.0);
        assert!(matches!(driven(&fx, &g, fx_id, &vals), std::borrow::Cow::Borrowed(_)));
        // the number on the radius port replaces the radius for this frame
        assert!(g.connect(num_id, fx_id, 1));
        let vals = g.eval_values(0.0, 30.0);
        assert_eq!(driven(&fx, &g, fx_id, &vals).at(0, 0.0), 42.0);
        assert_eq!(fx.at(0, 0.0), Effect::new(EffectKind::Blur).at(0, 0.0), "the stored effect is untouched");
    }

    fn fake_target(w: u32, h: u32, id: u32) -> Target {
        // GL handles are never touched by the pool itself.
        Target {
            tex: glow::NativeTexture(NonZeroU32::new(id).unwrap()),
            fbo: glow::NativeFramebuffer(NonZeroU32::new(id).unwrap()),
            w,
            h,
            float: false,
        }
    }

    #[test]
    fn pool_reuses_only_matching_sizes() {
        let mut p = Pool::default();
        assert!(p.take(16, 16).is_none());
        p.created();
        assert_eq!(p.live, 1);
        p.put(fake_target(16, 16, 1));
        assert_eq!(p.live, 0);
        assert_eq!(p.free.len(), 1);
        // wrong size -> caller must create a new one
        assert!(p.take(32, 16).is_none());
        assert_eq!(p.free.len(), 1);
        let t = p.take(16, 16).expect("reuse");
        assert_eq!((t.w, t.h), (16, 16));
        assert_eq!(p.live, 1);
        assert!(p.free.is_empty());
        p.put(t);
        p.put(fake_target(8, 8, 2));
        assert_eq!(p.free.len(), 2);
        // live never goes negative
        assert_eq!(p.live, 0);
    }

    #[test]
    fn pool_evicts_the_oldest_when_the_free_list_is_over_budget() {
        let mut p = Pool::default();
        // one target of exactly the budget, then a second one: the first must be dropped
        let side = (Pool::MAX_FREE_PX as f64).sqrt() as u32;
        p.put(fake_target(side, side, 1));
        p.put(fake_target(64, 64, 2));
        assert_eq!(p.free.len(), 1, "the oversized free list must shrink");
        assert_eq!((p.free[0].w, p.free[0].h), (64, 64), "the newest target survives");
        // a normal working set is untouched
        let mut p = Pool::default();
        for i in 0..8 {
            p.put(fake_target(1920, 1080, i + 1));
        }
        assert_eq!(p.free.len(), 8, "8 × 1080p is well inside the budget");
    }

    // ---- ws:parity-color-pipeline ----
    #[test]
    fn a_mode_change_never_hands_out_a_target_of_the_old_format() {
        let mut p = Pool::default();
        p.put(fake_target(16, 16, 1));
        p.set_float(true);
        assert!(p.free.is_empty(), "the 8-bit free list is let go");
        assert!(p.take(16, 16).is_none());
        // an 8-bit target on loan during the switch is freed when it comes back, not reused
        p.put(fake_target(16, 16, 2));
        assert!(p.free.is_empty());
        p.put(Target { float: true, ..fake_target(16, 16, 3) });
        assert!(p.take(16, 16).is_some_and(|t| t.float));
    }

    #[test]
    fn the_float_pool_keeps_the_same_bytes() {
        let mut p = Pool::default();
        let px = Pool::MAX_FREE_PX;
        p.set_float(true);
        assert_eq!(p.max_free_px(), px / 2, "RGBA16F pixels are twice the bytes");
        assert_eq!(target_format(true), (glow::RGBA16F, glow::HALF_FLOAT));
        assert_eq!(target_format(false), (glow::RGBA8, glow::UNSIGNED_BYTE));
    }

    #[test]
    fn transfer_curves_round_trip_and_mid_grey_is_where_srgb_puts_it() {
        for i in 0..=1023 {
            let v = i as f32 / 1023.0;
            assert!((to_encoded(to_linear(v)) - v).abs() < 1e-5, "{v}");
        }
        // 50% linear (a 50/50 crossfade of black and white) is 0.735 encoded, not 0.5
        assert!((to_encoded(0.5) - 0.7354).abs() < 1e-3);
        assert!((to_linear(0.5) - 0.2140).abs() < 1e-3);
        assert_eq!(to_linear(0.0), 0.0);
        assert!((to_linear(1.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn the_composite_shader_carries_the_linear_switch() {
        let src = format!("{}{}{}", shaders::PRELUDE, shaders::BLEND, shaders::COMPOSITE);
        assert!(src.contains("uniform int u_linear;"));
        assert!(src.contains("to_lin(") && src.contains("to_enc("));
        assert!(UNIFORMS.contains(&"u_linear"), "located at link time");
        // the constants match the CPU reference
        assert!(src.contains("0.04045") && src.contains("0.0031308") && src.contains("12.92"));
    }

    #[test]
    fn every_effect_parameter_reaches_a_uniform() {
        let most = crate::model::EffectKind::ALL.iter().map(|k| k.params().len()).max().unwrap_or(0);
        assert!(most <= PARAM_NAMES.len(), "{most} params but only {} are uploaded", PARAM_NAMES.len());
        for n in PARAM_NAMES {
            assert!(UNIFORMS.contains(&n), "{n} is never located at link time");
        }
    }

    #[test]
    fn blend_int_mapping_matches_engine_blend() {
        assert_eq!(blend_index(BlendMode::Normal), 0);
        for (i, m) in BlendMode::ALL.iter().enumerate() {
            assert_eq!(blend_index(*m), i as i32, "{}", m.name());
        }
        // the GLSL switch must list the same modes in the same order
        let mut seen = Vec::new();
        for line in shaders::BLEND.lines() {
            let Some(rest) = line.split("mode == ").nth(1) else { continue };
            let Some(n) = rest.split(')').next().and_then(|s| s.trim().parse::<usize>().ok()) else {
                continue;
            };
            let Some(name) = line.split("// ").nth(1) else { continue };
            seen.push((n, name.trim().to_string()));
        }
        seen.dedup();
        assert_eq!(seen.len(), BlendMode::ALL.len() - 1, "expected one branch per non-Normal mode: {seen:?}");
        for (n, name) in seen {
            let want = BlendMode::ALL[n].name().replace(' ', "");
            assert_eq!(name, want, "GLSL branch {n} is {name}, enum says {want}");
        }
    }

    // ---- ws:color-engine ----
    #[test]
    fn compute_stats_percentiles_on_gradient() {
        // 256x1 horizontal gradient: pixel x has value x in every channel, so the histogram is exactly
        // one count per bucket 0..255 and the percentiles land near the extremes.
        let mut rgba = vec![0u8; 256 * 4];
        for (x, px) in rgba.chunks_exact_mut(4).enumerate() {
            let v = x as u8;
            px.copy_from_slice(&[v, v, v, 255]);
        }
        let stats = compute_stats(&rgba, 256, 1);
        for c in 0..3 {
            assert!(stats.p1[c] < 0.03, "p1[{c}] = {} should be near 0", stats.p1[c]);
            assert!(stats.p99[c] > 0.95, "p99[{c}] = {} should be near 255", stats.p99[c]);
            let sum: u32 = stats.hist[c].iter().sum();
            assert_eq!(sum, 256, "hist[{c}] must sum to w*h");
        }
        assert_eq!(stats.sample.len(), 256);
        assert_eq!((stats.sample_w, stats.sample_h), (256, 1));
        // a flat frame: p1 == p99 == mean, and every count lands in one bucket
        let flat = vec![128u8, 128, 128, 255].repeat(9); // 3x3
        let fs = compute_stats(&flat, 3, 3);
        assert_eq!(fs.hist[0][128], 9);
        assert!((fs.p1[0] - fs.p99[0]).abs() < 1e-6);
        assert!((fs.mean[0] - 128.0 / 255.0).abs() < 0.01);
    }

    #[test]
    fn render_size_scales_and_never_collapses() {
        assert_eq!(render_size(1920, 1080, 1.0), (1920, 1080));
        assert_eq!(render_size(1920, 1080, 0.5), (960, 540));
        assert_eq!(render_size(1, 1, 0.0), (1, 1), "quality is clamped, never zero-sized");
        assert_eq!(render_size(640, 480, 2.0), (640, 480), "never upscales past 1.0");
    }

    #[test]
    fn scaler_mapping() {
        assert_eq!(scaler_index(Scaler::Nearest), 0);
        assert_eq!(scaler_index(Scaler::Bilinear), 1);
        assert_eq!(scaler_index(Scaler::Bicubic), 2);
    }

    #[test]
    fn clear_color_matches_background_mode() {
        assert_eq!(clear_color(BackgroundMode::Black), Some([0.0, 0.0, 0.0, 1.0]));
        assert_eq!(clear_color(BackgroundMode::White), Some([1.0, 1.0, 1.0, 1.0]));
        assert_eq!(
            clear_color(BackgroundMode::Custom([10, 20, 30, 128])),
            Some([10.0 / 255.0, 20.0 / 255.0, 30.0 / 255.0, 128.0 / 255.0])
        );
        // no single colour represents a checker fill - render_canvas takes the clear_checker() path
        assert_eq!(clear_color(BackgroundMode::Checkerboard), None);
    }

    /// No headless GL context exists in `cargo test` (see this module's doc comment: "headless
    /// (`--selftest`, no GL) -> callers fall back to the CPU compositor"), so an actual rendered-pixel
    /// smoke test isn't available here; this pins the GLSL source shape instead - it must vary by tile
    /// parity (not collapse to one flat colour under `mod()`) and never sample `tex`, since it runs
    /// where a solid `clear()` would, before any layer is composited under it.
    #[test]
    fn checker_body_is_a_real_two_tone_pattern_and_ignores_the_layer() {
        assert!(CHECKER_BODY.contains("mod("), "must vary by tile parity, not draw one flat colour");
        assert!(!CHECKER_BODY.contains("texture(tex"), "runs before any layer exists under the canvas");
        let tones = CHECKER_BODY.matches("vec3(0.").count();
        assert_eq!(tones, 2, "exactly two distinct tile colours: {CHECKER_BODY}");
    }

    fn map(m: &[[f32; 3]; 3], x: f32, y: f32) -> (f32, f32) {
        let w = m[2][0] * x + m[2][1] * y + m[2][2];
        ((m[0][0] * x + m[0][1] * y + m[0][2]) / w, (m[1][0] * x + m[1][1] * y + m[1][2]) / w)
    }

    #[test]
    fn flat_quad_matches_placement_bounds() {
        let p = Placement { cx: 100.0, cy: 60.0, w: 80.0, h: 40.0, rot: 0.0, yaw: 0.0, pitch: 0.0 };
        let q = placement_quad(&p, 640.0, 0.0).unwrap();
        let (x0, y0, x1, y1) = p.bounds();
        assert_eq!(q, [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]);
        // rotated: the quad's bbox is the placement's bbox
        let r = Placement { rot: 30.0, ..p };
        let q = placement_quad(&r, 640.0, 0.0).unwrap();
        let (bx0, by0, bx1, by1) = r.bounds();
        let xs: Vec<f32> = q.iter().map(|c| c[0]).collect();
        let ys: Vec<f32> = q.iter().map(|c| c[1]).collect();
        let mn = |v: &[f32]| v.iter().cloned().fold(f32::MAX, f32::min);
        let mx = |v: &[f32]| v.iter().cloned().fold(f32::MIN, f32::max);
        for (a, b) in [(mn(&xs), bx0), (mx(&xs), bx1), (mn(&ys), by0), (mx(&ys), by1)] {
            assert!((a - b).abs() < 1e-3, "{a} vs {b}");
        }
    }

    #[test]
    fn yaw_zero_is_the_affine_inverse() {
        let p = Placement { cx: 160.0, cy: 90.0, w: 320.0, h: 180.0, rot: 0.0, yaw: 0.0, pitch: 0.0 };
        let inv = inverse_placement(&p, 320.0, 0.0).unwrap();
        // the placement's corners map to the layer's uv corners
        for ((x, y), (u, v)) in [
            ((0.0f32, 0.0f32), (0.0f32, 0.0f32)),
            ((320.0, 0.0), (1.0, 0.0)),
            ((320.0, 180.0), (1.0, 1.0)),
            ((160.0, 90.0), (0.5, 0.5)),
        ] {
            let (mu, mv) = map(&inv, x, y);
            assert!((mu - u).abs() < 1e-4 && (mv - v).abs() < 1e-4, "({x},{y}) -> ({mu},{mv})");
        }
        // no perspective term
        assert!(inv[2][0].abs() < 1e-6 && inv[2][1].abs() < 1e-6);
    }

    #[test]
    fn yaw_tilts_and_stays_invertible() {
        let p = Placement { cx: 160.0, cy: 90.0, w: 200.0, h: 100.0, rot: 0.0, yaw: 40.0, pitch: 0.0 };
        let q = placement_quad(&p, 320.0, 0.0).unwrap();
        // positive yaw swings the right edge towards the camera, so it projects taller
        let left_h = (q[3][1] - q[0][1]).abs();
        let right_h = (q[2][1] - q[1][1]).abs();
        assert!(right_h > left_h, "{right_h} !> {left_h}");
        // ...and negative yaw does the opposite
        let q2 = placement_quad(&Placement { yaw: -40.0, ..p }, 320.0, 0.0).unwrap();
        assert!((q2[2][1] - q2[1][1]).abs() < (q2[3][1] - q2[0][1]).abs());
        let inv = inverse_placement(&p, 320.0, 0.0).unwrap();
        let (u, v) = map(&inv, p.cx, p.cy);
        assert!((0.0..=1.0).contains(&u) && (v - 0.5).abs() < 1e-3, "centre -> ({u},{v})");
        // a corner behind the camera is refused rather than rendered inside out
        let bad = Placement { w: 4000.0, yaw: 89.0, ..p };
        assert!(placement_quad(&bad, 320.0, 0.0).is_none());
    }

    #[test]
    fn matrix_uploads_column_major() {
        let m = [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0]];
        assert_eq!(column_major(&m), [1.0, 4.0, 7.0, 2.0, 5.0, 8.0, 3.0, 6.0, 9.0]);
    }

    #[test]
    fn user_shader_keys_differ_per_source() {
        assert_ne!(hash_str("a"), hash_str("b"));
        assert_eq!(hash_str("a"), hash_str("a"));
        assert_eq!(hash_str("a") & USER_BIT, 0, "the user bit must be free for tagging");
        assert!((USER_BIT | hash_str("a")) > EFFECT_BASE + 64);
        // check_shader / shader_error look the program up by this key: a fixed source must not read
        // back the broken one's log (that was the whole point of the editor)
        assert_ne!(user_key("a"), user_key("b"));
        assert_eq!(user_key("a"), USER_BIT | hash_str("a"));
    }

    /// The GLSL text of every program the renderer can build (the assembly `ensure`/`effect_program`
    /// do, without a context). Only a driver can answer whether they link - run that from a windowed
    /// harness - but a duplicate `main()` or a missing `effect()` is visible from here.
    #[test]
    fn every_program_source_has_exactly_one_entry_point() {
        let mut sources = vec![
            format!("{}{}{}", shaders::PRELUDE, shaders::BLEND, shaders::COMPOSITE),
            format!("{}{}", shaders::PRELUDE, shaders::MASK),
            format!(
                "{}
{}
{}",
                shaders::PRELUDE,
                COPY_BODY,
                shaders::MAIN
            ),
            format!(
                "{}
{}
{}",
                shaders::PRELUDE,
                MATTE_BODY,
                shaders::MAIN
            ),
            format!("{}\n{}", shaders::PRELUDE, NV12_MAIN), // ws:export-pipeline
        ];
        sources.extend(
            crate::model::EffectKind::ALL.iter().filter_map(|k| shaders::fragment(*k, crate::model::DEFAULT_SHADER)),
        );
        for src in &sources {
            let n = src.matches("void main()").count();
            assert_eq!(n, 1, "{n} entry points in {}", &src[..80.min(src.len())]);
            assert!(src.starts_with("#version 330 core"), "{}", &src[..40.min(src.len())]);
            // `effect()` is only ever called by MAIN, and only bodies that define it get MAIN
            assert_eq!(
                src.contains("effect(src, uv)"),
                src.contains("vec4 effect(vec4 src, vec2 uv)"),
                "{}",
                &src[..80.min(src.len())]
            );
        }
    }
}

/// Real-driver checks: a legacy WGL context on a hidden window (compatibility profiles accept
/// `#version 330 core`). Skips, loudly, on a machine with no OpenGL driver.
#[cfg(windows)]
pub(crate) mod interop; // #158: zero-copy decode, D3D11 textures shared into GL
#[cfg(target_os = "macos")]
#[path = "gpu/interop_iosurface.rs"]
pub(crate) mod interop;
mod object; // sam2: object masks (cached mask frames applied in layer space)
#[cfg(test)]
mod browser_tests; // ws:browser-layer: the browser clip and polygon masks on the real driver
#[cfg(test)]
mod library_tests; // ws:shader-library: every library shader on the real driver
#[cfg(test)]
mod nested_tests; // ws:nested-gpu: nested sequences as layer trees vs the CPU compositor
#[cfg(test)]
mod export_tests; // a see-through HTML render never blacks out an export
#[cfg(test)]
mod seam_tests; // an off-grid cut between two clips never draws black
#[cfg(test)]
mod color_pipeline_tests; // ws:parity-color-pipeline: the processing modes on the real driver

#[cfg(test)]
mod driver_tests {
    use super::*;
    #[cfg(windows)]
    use windows::core::{s, PCSTR};
    #[cfg(windows)]
    use windows::Win32::Graphics::Gdi::GetDC;
    #[cfg(windows)]
    use windows::Win32::Graphics::OpenGL::*;
    #[cfg(windows)]
    use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    #[cfg(windows)]
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExA, WINDOW_EX_STYLE, WS_POPUP};

    /// A core-profile CGL context with no window: every test draws into its own framebuffer.
    #[cfg(target_os = "macos")]
    pub(super) fn gl() -> Option<glow::Context> {
        use std::ffi::c_void;
        #[link(name = "OpenGL", kind = "framework")]
        extern "C" {
            fn CGLChoosePixelFormat(attribs: *const i32, pix: *mut *mut c_void, npix: *mut i32) -> i32;
            fn CGLCreateContext(pix: *mut c_void, share: *mut c_void, ctx: *mut *mut c_void) -> i32;
            fn CGLSetCurrentContext(ctx: *mut c_void) -> i32;
        }
        // kCGLPFAOpenGLProfile = 3.2 core or newer (macOS answers 4.1), kCGLPFAAccelerated, kCGLPFAColorSize 24
        let attribs = [99, 0x3200, 73, 8, 24, 0];
        unsafe {
            let (mut pix, mut n, mut ctx) = (std::ptr::null_mut(), 0, std::ptr::null_mut());
            if CGLChoosePixelFormat(attribs.as_ptr(), &mut pix, &mut n) != 0 || pix.is_null() {
                return None;
            }
            if CGLCreateContext(pix, std::ptr::null_mut(), &mut ctx) != 0 || CGLSetCurrentContext(ctx) != 0 {
                return None;
            }
            Some(glow::Context::from_loader_function(|name| {
                let c = std::ffi::CString::new(name).unwrap();
                libc::dlsym(libc::RTLD_DEFAULT, c.as_ptr()) as *const _
            }))
        }
    }

    #[cfg(windows)]
    pub(super) fn gl() -> Option<glow::Context> {
        unsafe {
            let hwnd =
                CreateWindowExA(WINDOW_EX_STYLE(0), s!("STATIC"), s!(""), WS_POPUP, 0, 0, 8, 8, None, None, None, None)
                    .ok()?;
            let dc = GetDC(Some(hwnd));
            let pfd = PIXELFORMATDESCRIPTOR {
                nSize: std::mem::size_of::<PIXELFORMATDESCRIPTOR>() as u16,
                nVersion: 1,
                dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
                iPixelType: PFD_TYPE_RGBA,
                cColorBits: 32,
                ..Default::default()
            };
            SetPixelFormat(dc, ChoosePixelFormat(dc, &pfd), &pfd).ok()?;
            let rc = wglCreateContext(dc).ok()?;
            wglMakeCurrent(dc, rc).ok()?;
            let dll = GetModuleHandleA(s!("opengl32.dll")).ok()?;
            let gl = glow::Context::from_loader_function(|name| {
                let c = std::ffi::CString::new(name).unwrap();
                let p = PCSTR(c.as_ptr() as _);
                match wglGetProcAddress(p) {
                    Some(f) if f as usize > 3 => f as *const _,
                    _ => GetProcAddress(dll, p).map_or(std::ptr::null(), |f| f as *const _),
                }
            });
            // Windows' own software OpenGL (no graphics driver: a server, a CI machine) is 1.1, without shaders
            let v = gl.version();
            ((v.major, v.minor) >= (3, 3)).then_some(gl)
        }
    }

    /// Compile + link `user_shader(src)` with the real driver, draw it into a 4x4 target at t = 0 and
    /// return the top-left pixel.
    unsafe fn run(gl: &glow::Context, src: &str) -> Result<[u8; 4], String> {
        let px = run_sized(gl, src, 4, 4, 0.0, &[])?;
        Ok([px[0], px[1], px[2], px[3]])
    }

    /// The whole `w`x`h` RGBA8 output at clip time `t` (row 0 = uv.y 0 = top of the image).
    unsafe fn run_sized(gl: &glow::Context, src: &str, w: i32, h: i32, t: f32, params: &[f32]) -> Result<Vec<u8>, String> {
        run_sized_with(gl, shaders::VERT, src, w, h, t, params)
    }

    /// `run_sized` with another vertex shader (the Source monitor's screen-space one).
    unsafe fn run_sized_with(
        gl: &glow::Context,
        vert_src: &str,
        src: &str,
        w: i32,
        h: i32,
        t: f32,
        params: &[f32],
    ) -> Result<Vec<u8>, String> {
        let vert = compile(gl, glow::VERTEX_SHADER, vert_src)?;
        let prog = build(gl, vert, &shaders::user_shader(src))?;
        let tex = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        tex_params(gl);
        let px = [255u8, 0, 0, 255].repeat((w * h) as usize);
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA8 as i32,
            w,
            h,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(&px)),
        );
        let out = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(out));
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA8 as i32,
            w,
            h,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(None),
        );
        let fbo = gl.create_framebuffer()?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(out), 0);
        gl.viewport(0, 0, w, h);
        gl.use_program(Some(prog.p));
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.uniform_1_i32(prog.uni.get("tex"), 0);
        gl.uniform_2_f32(prog.uni.get("u_res"), w as f32, h as f32);
        gl.uniform_1_f32(prog.uni.get("u_time"), t);
        for (i, v) in params.iter().enumerate() {
            gl.uniform_1_f32(prog.uni.get(PARAM_NAMES[i]), *v);
        }
        let vao = gl.create_vertex_array()?;
        gl.bind_vertex_array(Some(vao));
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
        let mut pix = vec![0u8; (w * h * 4) as usize];
        gl.read_pixels(0, 0, w, h, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut pix)));
        Ok(pix)
    }

    #[test]
    fn shadertoy_and_effect_shaders_compile_and_render_on_the_real_driver() {
        let Some(gl) = gl() else {
            eprintln!("SKIPPED: no OpenGL driver for a hidden WGL context");
            return;
        };
        for (name, src) in crate::ui::shader_ui::EXAMPLES {
            let px = unsafe { run(&gl, src) }.unwrap_or_else(|e| panic!("{name} failed to build:\n{e}"));
            assert!(px != [0, 0, 0, 0], "{name} drew nothing");
        }
        // a typical shadertoy paste using every common input
        let toy = r#"
void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec2 uv = fragCoord / iResolution.xy;
    vec2 m = iMouse.xy / iResolution.xy;
    float f = float(iFrame % 2) * 0.0 + sin(iTime) * 0.0;
    fragColor = vec4(texture(iChannel0, uv + m).rgb + f, 1.0);
}
"#;
        assert_eq!(unsafe { run(&gl, toy) }.unwrap(), [255, 0, 0, 255], "iChannel0 is the layer");
        // errors are reported against the user's own line numbers
        let bad = "void mainImage(out vec4 c, in vec2 p) {\n    c = vec4(nope);\n}\n";
        let log = unsafe { run(&gl, bad) }.unwrap_err();
        assert!(log.contains("(2)") || log.contains(":2:"), "error must point at user line 2: {log}");
    }

    /// Every visualizer style (the built-ins and the custom sample) on the real driver: something lit on
    /// a dark void, and loud audio (every audio param at its max) draws more light than quiet audio
    /// (0.1). Writes target/visualizer-<style>-{quiet,loud}.ppm to look at.
    #[test]
    fn visualizer_styles_react_to_audio_on_the_real_driver() {
        let Some(gl) = gl() else {
            eprintln!("SKIPPED: no OpenGL driver for a hidden WGL context");
            return;
        };
        let mut styles: Vec<(&str, &str)> = crate::engine::visualizer::BUILTIN.to_vec();
        styles.push(("Pulse Rings", include_str!("../../tools/visualizer-sample/pulse-rings.glsl")));
        let (w, h) = (480, 270);
        for (style, src) in styles {
            let meta = crate::engine::shaderlib::parse_meta(src);
            let mut light = Vec::new();
            for (name, level) in [("quiet", 0.1f64), ("loud", 1.0)] {
                let params: Vec<f32> = meta
                    .params
                    .iter()
                    .map(|p| {
                        let audio = crate::engine::visualizer::AUDIO_PARAMS.contains(&p.id.as_str());
                        // a black backdrop for styles that offer one, so "void" is comparable
                        let v = if audio { p.min + (p.max - p.min) * level } else if p.id == "background" { 2.0 } else { p.default };
                        v as f32
                    })
                    .collect();
                let px = unsafe { run_sized(&gl, src, w, h, 2.0, &params) }.unwrap();
                let at = |x: i32, y: i32| &px[((y * w + x) * 4) as usize..][..4];
                // (Olympus Storm darkens a background through a soft vignette on purpose: its corners are not empty)
                if style != "Olympus Storm" {
                    assert!(at(2, 2)[..3].iter().all(|&c| c < 8), "{style} {name}: corner stays void: {:?}", at(2, 2));
                }
                let mut ppm = format!("P6 {w} {h} 255
").into_bytes();
                for y in (0..h).rev() {
                    for x in 0..w {
                        ppm.extend_from_slice(&at(x, y)[..3]);
                    }
                }
                let file = crate::engine::library::slug(style);
                let _ = std::fs::write(format!("target/visualizer-{file}-{name}.ppm"), ppm);
                light.push(px.chunks_exact(4).map(|p| p[0] as u64 + p[1] as u64 + p[2] as u64).sum::<u64>());
            }
            assert!(light[0] > 20_000, "{style}: visible even when quiet: {light:?}");
            assert!(light[1] > light[0] * 11 / 10, "{style}: louder = more light: {light:?}");
        }
    }

    /// Each built-in style the right way up, in the renderer's convention (`uv.y = 0` at the top = row 0
    /// of the readback, so these rows read top to bottom): Spectrum Bars' light sits below the
    /// horizon, Voxel Blocks has sky above and ground below. And the Source monitor's screen-space
    /// triangle (`spiky_ball::SCREEN_VERT`) is that image mirrored in y - exactly what a bottom-up
    /// window framebuffer needs to show it the same way up (1.3.0 drew it upside down there).
    #[test]
    fn visualizer_styles_are_the_right_way_up() {
        let Some(gl) = gl() else {
            eprintln!("SKIPPED: no OpenGL driver for a hidden WGL context");
            return;
        };
        let (w, h) = (320, 180);
        let defaults = |src: &str| -> Vec<f32> {
            crate::engine::shaderlib::parse_meta(src).params.iter().map(|p| p.default as f32).collect()
        };
        // (sum of light in the top half, in the bottom half), rows top to bottom
        let halves = |px: &[u8], f: &dyn Fn(&[u8]) -> u64| {
            let row = (w * 4) as usize;
            let top: u64 = px[..row * (h as usize / 2)].chunks_exact(4).map(f).sum();
            let bottom: u64 = px[row * (h as usize / 2)..].chunks_exact(4).map(f).sum();
            (top, bottom)
        };
        let lum = |p: &[u8]| p[0] as u64 + p[1] as u64 + p[2] as u64;
        let bars = crate::engine::visualizer::BUILTIN[2].1;
        let px = unsafe { run_sized(&gl, bars, w, h, 1.0, &defaults(bars)) }.unwrap();
        let (top, bottom) = halves(&px, &lum);
        assert!(bottom > top * 3, "Spectrum Bars stand on a floor below the horizon: top {top} bottom {bottom}");
        let voxel = crate::engine::visualizer::BUILTIN[3].1;
        let px = unsafe { run_sized(&gl, voxel, w, h, 1.0, &defaults(voxel)) }.unwrap();
        let c = |p: &[u8]| (p[0] as i32, p[1] as i32, p[2] as i32);
        let sky = |p: &[u8]| {
            let (r, _, b) = c(p);
            u64::from(b > 200 && b > r + 40) // the light blue of the sky
        };
        let ground = |p: &[u8]| {
            let (r, g, b) = c(p);
            u64::from(g > b + 20 || (r > b + 20 && r > 60)) // grass / dirt
        };
        let (sky_top, sky_bottom) = halves(&px, &sky);
        let (ground_top, ground_bottom) = halves(&px, &ground);
        assert!(sky_top > sky_bottom, "Voxel Blocks: sky above ({sky_top} vs {sky_bottom})");
        assert!(ground_bottom > ground_top, "Voxel Blocks: the island below ({ground_bottom} vs {ground_top})");
        // the screen path: the same pixels, rows in the opposite order
        let screen = unsafe { run_sized_with(&gl, crate::ui::spiky_ball::SCREEN_VERT, voxel, w, h, 1.0, &defaults(voxel)) }.unwrap();
        let row = (w * 4) as usize;
        let flipped: Vec<u8> = screen.chunks_exact(row).rev().flatten().copied().collect();
        let diff = flipped.iter().zip(&px).filter(|(a, b)| (**a as i32 - **b as i32).abs() > 2).count();
        assert!(diff * 100 < px.len(), "the screen triangle is the texture one mirrored in y ({diff} bytes differ)");
    }

    /// No hidden state between frames: a moment rendered cold equals the same moment rendered after a
    /// run of others (a seek, a stall, a buffering pause cannot shift what a time looks like) - and it is
    /// the path the export renders with.
    #[test]
    fn a_visualized_moment_is_the_same_whatever_came_before() {
        let Some(gl) = gl() else {
            eprintln!("SKIPPED: no OpenGL driver for a hidden WGL context");
            return;
        };
        use crate::engine::visualizer;
        let wav = visualizer::tests::song_wav("history");
        let mut p = crate::model::Project::new();
        (p.width, p.height) = (320, 180);
        let asset = visualizer::tests::song_asset(&mut p, &wav);
        visualizer::add_song(&mut p, asset, 0.0, &visualizer::find(Some("Voxel Blocks")).unwrap(), crate::media::Backend::Ffmpeg).unwrap();
        let mut pool = crate::media::DecoderPool::new(crate::media::Backend::Ffmpeg);
        let (mut spare, mut text) = (Vec::new(), crate::engine::text::TextRasterizer::new());
        let (mut shapes, mut comp) = (crate::engine::shapes::ShapeRasterizer::new(), crate::engine::compose::Compositor::new());
        let mut r = GpuRenderer::new(std::sync::Arc::new(gl)).expect("renderer");
        let mut frame = |r: &mut GpuRenderer, t: f64| {
            let layers =
                crate::playback::decode_layers(&p, t, 320, 180, &mut pool, &mut spare, &mut text, &mut shapes, &mut comp);
            let mut out = Frame::default();
            r.render_frame(&p, t, 320, 180, &layers, &mut out);
            out.rgba
        };
        let cold = frame(&mut r, 0.8);
        for t in [1.9, 0.1, 1.5, 0.4, 1.0] {
            frame(&mut r, t);
        }
        let _ = std::fs::remove_file(wav);
        assert!(frame(&mut r, 0.8) == cold, "the same moment renders the same pixels after any history");
    }

    /// The Waveform style through the renderer (preview and export): the test song is loud for 1 s, then
    /// nearly silent. At 1.0 s the loud second has scrolled past into the left half (tall, lit far from the
    /// centre line), the quiet part waits on the right (dark away from the line) - not blank, and the
    /// right way round.
    #[test]
    fn the_waveform_style_draws_the_song() {
        let Some(gl) = gl() else {
            eprintln!("SKIPPED: no OpenGL driver for a hidden WGL context");
            return;
        };
        use crate::engine::visualizer;
        let (w, h) = (320u32, 180u32);
        let wav = visualizer::tests::song_wav("waveform");
        let mut p = crate::model::Project::new();
        (p.width, p.height) = (w, h);
        let asset = visualizer::tests::song_asset(&mut p, &wav);
        visualizer::add_song(&mut p, asset, 0.0, &visualizer::find(Some("Waveform")).unwrap(), crate::media::Backend::Ffmpeg).unwrap();
        let mut pool = crate::media::DecoderPool::new(crate::media::Backend::Ffmpeg);
        let (mut spare, mut text) = (Vec::new(), crate::engine::text::TextRasterizer::new());
        let (mut shapes, mut comp) = (crate::engine::shapes::ShapeRasterizer::new(), crate::engine::compose::Compositor::new());
        let mut r = GpuRenderer::new(std::sync::Arc::new(gl)).expect("renderer");
        let layers = crate::playback::decode_layers(&p, 1.0, w, h, &mut pool, &mut spare, &mut text, &mut shapes, &mut comp);
        let mut out = Frame::default();
        r.render_frame(&p, 1.0, w, h, &layers, &mut out);
        let _ = std::fs::remove_file(wav);
        let lum = |x: u32, y: u32| out.rgba[((y * w + x) * 4) as usize..][..3].iter().map(|&c| c as u32).sum::<u32>();
        // a quarter of the way down: far from the centre line
        let (past, ahead) = (lum(w / 4, h / 4), lum(3 * w / 4, h / 4));
        assert!(past > 150, "the loud second is drawn tall on the left: {past}");
        assert!(ahead < 40, "the quiet part ahead stays low: {ahead}");
        assert!(lum(w / 2, h / 4) > 600, "the playhead line");
    }

    /// A proof picture: `SE_SHOT_SONG` (any audio file) as the Waveform style at `SE_SHOT_T` seconds,
    /// 960x540, written to `SE_SHOTS/waveform.ppm` through the preview / export renderer.
    #[test]
    #[ignore]
    fn shot_waveform_style() {
        let (Ok(song), Ok(dir), Some(gl)) = (std::env::var("SE_SHOT_SONG"), std::env::var("SE_SHOTS"), gl()) else { return };
        let t: f64 = std::env::var("SE_SHOT_T").ok().and_then(|v| v.parse().ok()).unwrap_or(3.0);
        use crate::engine::visualizer;
        let (w, h) = (960u32, 540u32);
        let mut p = crate::model::Project::new();
        (p.width, p.height) = (w, h);
        let asset = visualizer::tests::song_asset(&mut p, std::path::Path::new(&song));
        visualizer::add_song(&mut p, asset, 0.0, &visualizer::find(Some("Waveform")).unwrap(), crate::media::Backend::Ffmpeg).unwrap();
        let mut pool = crate::media::DecoderPool::new(crate::media::Backend::Ffmpeg);
        let (mut spare, mut text) = (Vec::new(), crate::engine::text::TextRasterizer::new());
        let (mut shapes, mut comp) = (crate::engine::shapes::ShapeRasterizer::new(), crate::engine::compose::Compositor::new());
        let mut r = GpuRenderer::new(std::sync::Arc::new(gl)).expect("renderer");
        let layers = crate::playback::decode_layers(&p, t, w, h, &mut pool, &mut spare, &mut text, &mut shapes, &mut comp);
        let mut out = Frame::default();
        r.render_frame(&p, t, w, h, &layers, &mut out);
        let mut ppm = format!("P6 {w} {h} 255
").into_bytes();
        for px in out.rgba.chunks_exact(4) {
            ppm.extend_from_slice(&px[..3]);
        }
        std::fs::write(std::path::Path::new(&dir).join("waveform.ppm"), ppm).unwrap();
    }

    /// The 3D camera through the renderer (what preview and export draw): the default camera is the very
    /// orbit the shader falls back to without one (library thumbnails), a moved camera draws something
    /// else, and the same camera at the same time draws the same pixels again.
    #[test]
    fn the_visualizer_camera_reaches_the_shader() {
        let Some(gl) = gl() else {
            eprintln!("SKIPPED: no OpenGL driver for a hidden WGL context");
            return;
        };
        use crate::engine::visualizer;
        let (w, h) = (320u32, 180u32);
        let voxel = visualizer::BUILTIN[3].1;
        // the shader alone, no camera uniforms: its fallback orbit
        let defaults: Vec<f32> = crate::engine::shaderlib::parse_meta(voxel).params.iter().map(|p| p.default as f32).collect();
        let fallback = unsafe { run_sized(&gl, voxel, w as i32, h as i32, 1.5, &defaults) }.unwrap();
        let mut p = crate::model::Project::new();
        (p.width, p.height) = (w, h);
        let id = p.add_shape_clip(crate::model::ShapeKind::Rect, 0.0, 4.0);
        let c = p.clip_mut(id).unwrap();
        if let Some(s) = c.shape.as_mut() {
            (s.w, s.h) = (crate::model::Animated::new(w as f64 / 2.0), crate::model::Animated::new(h as f64 / 2.0));
        }
        c.effects.push(crate::model::Effect::from_shader(voxel));
        let mut pool = crate::media::DecoderPool::new(crate::media::Backend::Ffmpeg);
        let (mut spare, mut text) = (Vec::new(), crate::engine::text::TextRasterizer::new());
        let (mut shapes, mut comp) = (crate::engine::shapes::ShapeRasterizer::new(), crate::engine::compose::Compositor::new());
        let mut r = GpuRenderer::new(std::sync::Arc::new(gl)).expect("renderer");
        let mut frame = |r: &mut GpuRenderer, p: &crate::model::Project| {
            let layers = crate::playback::decode_layers(p, 1.5, w, h, &mut pool, &mut spare, &mut text, &mut shapes, &mut comp);
            let mut out = Frame::default();
            r.render_frame(p, 1.5, w, h, &layers, &mut out);
            out.rgba
        };
        let diff = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(x, y)| (**x as i32 - **y as i32).abs() > 3).count() as f64 / a.len() as f64;
        let default_cam = frame(&mut r, &p);
        assert!(diff(&default_cam, &fallback) < 0.01, "default camera == the shader's own orbit ({})", diff(&default_cam, &fallback));
        p.clip_mut(id).unwrap().effects[0].camera =
            Some(crate::model::VizCamera { yaw: crate::model::Animated::new(130.0), pitch: crate::model::Animated::new(70.0), ..Default::default() });
        let moved = frame(&mut r, &p);
        assert!(diff(&moved, &default_cam) > 0.2, "a moved camera draws another view");
        assert!(frame(&mut r, &p) == moved, "same camera, same time: same pixels");
    }

    /// What an export draws: `GpuRenderer::render_frame` (the compositor the export's GPU path runs) of a
    /// project holding a song and its linked Neon Orb, at a loud and a quiet moment. Not black, and the
    /// loud frame has clearly more light.
    #[test]
    fn an_exported_visualizer_frame_follows_the_song() {
        let Some(gl) = gl() else {
            eprintln!("SKIPPED: no OpenGL driver for a hidden WGL context");
            return;
        };
        use crate::engine::visualizer;
        let wav = visualizer::tests::song_wav("export");
        let mut p = crate::model::Project::new();
        (p.width, p.height) = (320, 180);
        let asset = visualizer::tests::song_asset(&mut p, &wav);
        visualizer::add_song(&mut p, asset, 0.0, &visualizer::find(None).unwrap(), crate::media::Backend::Ffmpeg).unwrap();
        let mut r = GpuRenderer::new(std::sync::Arc::new(gl)).expect("renderer");
        // the export's GPU path: layers decoded / rasterized like `export::GpuScratch::request`, then
        // composited by `render_frame`
        let mut pool = crate::media::DecoderPool::new(crate::media::Backend::Ffmpeg);
        let (mut spare, mut text) = (Vec::new(), crate::engine::text::TextRasterizer::new());
        let (mut shapes, mut comp) = (crate::engine::shapes::ShapeRasterizer::new(), crate::engine::compose::Compositor::new());
        let mut light = |r: &mut GpuRenderer, t: f64| {
            let layers =
                crate::playback::decode_layers(&p, t, 320, 180, &mut pool, &mut spare, &mut text, &mut shapes, &mut comp);
            let mut out = Frame::default();
            r.render_frame(&p, t, 320, 180, &layers, &mut out);
            out.rgba.chunks_exact(4).map(|c| c[0] as u64 + c[1] as u64 + c[2] as u64).sum::<u64>()
        };
        let (loud, quiet) = (light(&mut r, 0.5), light(&mut r, 1.7));
        let _ = std::fs::remove_file(wav);
        assert!(quiet > 50_000, "the orb shows even when quiet: {quiet}");
        assert!(loud > quiet * 12 / 10, "louder audio, brighter frame: {loud} vs {quiet}");
    }

    /// GPU cost of each visualizer style at 1080p (fastest of 8 runs, minus the same at 16x16 for compile + setup):
    /// `cargo test bench_visualizer_styles -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_visualizer_styles_1080p() {
        let Some(gl) = gl() else { return };
        for (style, src) in crate::engine::visualizer::BUILTIN {
            let params: Vec<f32> = crate::engine::shaderlib::parse_meta(src).params.iter().map(|p| p.default as f32).collect();
            // the fastest of 8 runs: the driver caches the compiled program, so the minimum is the draw
            let time = |w, h| {
                (0..8)
                    .map(|_| {
                        let t0 = std::time::Instant::now();
                        unsafe { run_sized(&gl, src, w, h, 2.0, &params) }.unwrap();
                        t0.elapsed().as_secs_f64() * 1000.0
                    })
                    .fold(f64::MAX, f64::min)
            };
            let (small, big) = (time(16, 16), time(1920, 1080));
            eprintln!("{style}: {:.1} ms per 1080p frame ({big:.1} ms with compile + readback)", big - small);
        }
    }

    /// Shadertoy's default plasma at a 320x240 layer and at 1920x1080: red falls smoothly and
    /// monotonically left to right (no bands or steps), and the two sizes agree.
    #[test]
    fn plasma_is_a_smooth_gradient_at_any_size() {
        let Some(gl) = gl() else {
            eprintln!("SKIPPED: no OpenGL driver for a hidden WGL context");
            return;
        };
        let plasma = crate::ui::shader_ui::EXAMPLES[1].1;
        let mut reds = Vec::new();
        for (w, h) in [(320, 240), (1920, 1080)] {
            let px = unsafe { run_sized(&gl, plasma, w, h, 1.0, &[]) }.unwrap();
            let row = (h / 2 * w * 4) as usize;
            let r: Vec<i32> = (0..w as usize).map(|x| px[row + x * 4] as i32).collect();
            assert!(r.windows(2).all(|p| p[1] <= p[0]), "{w}x{h}: red not monotonic: {r:?}");
            let max_step = r.windows(2).map(|p| p[0] - p[1]).max().unwrap();
            assert!(max_step <= 2, "{w}x{h}: a {max_step}-level jump is a band, not a gradient");
            // cos(1 + x) for x in 0..1 -> red ~0.77 -> ~0.29
            assert!(
                (r[0] - 197).abs() <= 4 && (r[w as usize - 1] - 74).abs() <= 4,
                "{w}x{h}: {} .. {}",
                r[0],
                r[w as usize - 1]
            );
            reds.push((r[0], r[w as usize - 1]));
        }
        // texel centres differ by size, so the ends may round one level apart
        assert!((reds[0].0 - reds[1].0).abs() <= 1 && (reds[0].1 - reds[1].1).abs() <= 1, "{reds:?}");
    }

    /// Layer textures are freed least-recently-drawn first once they outgrow the budget - never
    /// one drawn in the last few renders.
    #[test]
    fn layer_textures_over_budget_free_the_least_recently_drawn() {
        let mut m = HashMap::new();
        for (key, used) in [(1u64, 1u64), (2, 5), (3, 3), (4, 9)] {
            let tex = glow::NativeTexture(NonZeroU32::new(key as u32).unwrap());
            m.insert(key, LayerTex { tex, w: 10, h: 10, rev: (0, 0), used, deep: false }); // 400 bytes each
        }
        assert!(stale_textures(&m, 1600, 10).is_empty(), "within the budget everything stays");
        assert_eq!(stale_textures(&m, 800, 10), [1, 3], "oldest first, down to the budget");
        assert_eq!(stale_textures(&m, 0, 5), [1, 3], "what was drawn at render 5 or later stays, whatever the budget");
    }
}
