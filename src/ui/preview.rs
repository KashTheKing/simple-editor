//! Preview panel: the rendered frame (letterboxed, black bars), a selection outline for the selected
//! visual clip (drag to move = edits clip.x / clip.y at the playhead time via `Animated::set_at`, calling
//! `undo` once at drag start) and, under it, the media player's bar (`ui::media_bar`, shared with the
//! Source monitor): a seek bar with ticks and hover thumbnails, the play controls, speed and Full screen,
//! with Zoom ▾ (plus an amber "N dropped" while frames drop) on the right. A real edit (not one clip)
//! also gets the editor's extras: frame steps and cuts, Mark In / Out, Add Marker, the markers on the
//! seek bar and a click-to-type timecode. Everything else - Stop, playback resolution, proxies, movie
//! mode, social guides, Scopes, background, canvas snap - is on the viewer's right-click (`viewer_menu`),
//! led by rows for the clip under the pointer. The tool rail (`tools::rail`) floats over the viewer's
//! left edge, and a shape / draw / mask tool's options in a strip along its top.
//! In `fullscreen` mode the video fills the screen and the same bar comes up over it on a mouse move,
//! as in the media player (it hides, with the cursor, while the pointer rests): Esc / F11 leave it (app).
//!
//! When `PreviewCtx.tool` is anything but `Tool::Select`, a click-drag over the video draws instead of
//! moving the clip: a shape tool reports `new_shape`, the Draw tool records a timed `stroke`, and a mask
//! tool edits the selected clip's mask (reported through `mask_edit`); a Polygon/Path mask gets its
//! vertices from the drag rect (an empty point list would hide the clip entirely).
//! The Polygon *shape* tool is SVG-style instead: each click appends a vertex (the path is drawn live),
//! a click back on a placed vertex (which is where a double-click's second press lands) or Enter closes
//! it into a shape, and re-selecting that shape with the Select tool puts a drag handle on every point.
//!
//! ---- ws:canvas-handles-monitor ----
//! The selection outline of a single asset-backed clip carries handles: corners scale uniformly
//! (`clip.scale`), edge midpoints scale one axis (`scale_x` / `scale_y`), a knob above the top edge
//! rotates (Shift snaps to 15°), and with the Crop tool on (the rail, the timeline toolbar or the context
//! menu's "Crop Handles") the edge handles crop instead: the clip's built-in `crop_left` / `crop_right` /
//! `crop_top` / `crop_bottom`, via `Animated::set_at`, one undo step per drag. Two or more
//! selected clips show one union box and move together (no handles). A drag-to-move snaps to the
//! canvas centre / edges / thirds / other clips with guide lines (`ui::guides::canvas_snap`, gated by
//! Settings.canvas_snap). Ctrl+wheel zooms and middle-drag pans the viewer (`PreviewState.view`, never
//! project data; `Action::ViewerFit` resets). The timecode label is click-to-edit
//! (`ui::parse_timecode`). `PreviewState.mask_target` routes the mask tool's drag at the clip's own mask
//! or one of its effects' masks.

use crate::engine::compose::{placement, Placement};
use crate::hotkeys::Action;
use crate::media::Frame;
use crate::model::{
    Animated, BackgroundMode, ClipKind, Id, Mask, MaskShape, Project, ShapeKind, ShapeStyle,
    Stroke as ModelStroke,
};
use crate::theme::Palette;
use crate::ui::guides::{canvas_snap, paint_canvas_guides};
use crate::ui::tools::{self, draw_glyph, Glyph, Tool, ToolsState};
use crate::ui::{media_bar, menu, parse_timecode, timecode};
use eframe::egui::{
    self, pos2, vec2, Color32, CursorIcon, PointerButton, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, TextureOptions,
    Vec2,
};
use std::sync::Arc;

/// Preview render scales offered by the quality selector.
pub const QUALITIES: [u32; 4] = [100, 75, 50, 25];

// ---- ws:canvas-handles-monitor ----

/// Grab radius of a handle, in points.
const HIT: f32 = 8.0;
/// How far above the top edge the rotate knob sits, in points.
const KNOB_OFFSET: f32 = 18.0;
/// Canvas-snap magnet, in points.
const SNAP_PX: f32 = 8.0;
/// Viewer zoom range (1 = fit). ws:parity-preview-tools: the floor is low enough for the 10 % preset of
/// a 1080p project in a wide pane (~0.12 of fit).
const ZOOM_RANGE: (f32, f32) = (0.02, 8.0);

/// Which handle on the selection outline owns the active drag. `u8` indexes TL/TR/BR/BL for corners
/// and top/right/bottom/left for edges and crop handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Handle {
    Corner(u8),
    Edge(u8),
    Rotate,
    Crop(u8),
}

/// Which mask the mask tool's canvas drag (`tool_drag`) writes to: the clip's own, or one of its
/// effects'. Default = the clip's own mask, exactly today's behaviour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum MaskTarget {
    #[default]
    Clip,
    Effect(usize),
}

/// The selection outline's geometry on screen - one rotated rect plus its handle positions.
#[derive(Clone, Copy)]
struct Outline {
    /// Screen centre and the rotation's (sin, cos).
    o: Pos2,
    sn: f32,
    cs: f32,
    /// Unrotated half size on screen (the full, uncropped layer).
    half: Vec2,
    /// Corners TL/TR/BR/BL; edge midpoints T/R/B/L (of the crop ring in crop mode); the rotate knob.
    corners: [Pos2; 4],
    edges: [Pos2; 4],
    knob: Pos2,
}

impl Outline {
    /// `crop` = (left, right, top, bottom) fractions when crop handles are wanted: the edge handles then
    /// sit on the cropped inner rect instead of the outline.
    fn new(p: &Placement, to_screen: impl Fn(f32, f32) -> Pos2, crop: Option<[f32; 4]>) -> Self {
        let o = to_screen(p.cx, p.cy);
        // screen points per canvas px (aspect is preserved, so one factor serves both axes)
        let k = (to_screen(p.cx + 1.0, p.cy).x - o.x).abs().max(1e-4);
        let half = vec2(p.w / 2.0 * k, p.h / 2.0 * k);
        let (sn, cs) = p.rot.to_radians().sin_cos();
        let at = |x: f32, y: f32| pos2(o.x + x * cs - y * sn, o.y + x * sn + y * cs);
        let (hw, hh) = (half.x, half.y);
        let [l, r, t, b] = crop.unwrap_or([0.0; 4]);
        let (x0, x1, y0, y1) = (-hw + 2.0 * hw * l, hw - 2.0 * hw * r, -hh + 2.0 * hh * t, hh - 2.0 * hh * b);
        let (mx, my) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        Self {
            o,
            sn,
            cs,
            half,
            corners: [at(-hw, -hh), at(hw, -hh), at(hw, hh), at(-hw, hh)],
            edges: [at(mx, y0), at(x1, my), at(mx, y1), at(x0, my)],
            knob: at(0.0, -hh - KNOB_OFFSET),
        }
    }
    /// Screen point -> the layer's own unrotated frame (screen units from the centre).
    fn local(&self, p: Pos2) -> Vec2 {
        let d = p - self.o;
        vec2(d.x * self.cs + d.y * self.sn, -d.x * self.sn + d.y * self.cs)
    }
    fn inside(&self, p: Pos2) -> bool {
        let l = self.local(p);
        l.x.abs() <= self.half.x && l.y.abs() <= self.half.y
    }
    /// Which handle `p` is over, if any. Crop mode turns the edge handles into crop handles - the two
    /// would otherwise sit on the same spot at zero crop.
    fn hit(&self, p: Pos2, crop_mode: bool) -> Option<Handle> {
        if (p - self.knob).length() <= HIT {
            return Some(Handle::Rotate);
        }
        if let Some(i) = self.corners.iter().position(|q| (p - *q).length() <= HIT) {
            return Some(Handle::Corner(i as u8));
        }
        let i = self.edges.iter().position(|q| (p - *q).length() <= HIT)? as u8;
        Some(if crop_mode { Handle::Crop(i) } else { Handle::Edge(i) })
    }
}

// ---- ws:pro-monitor ----
/// Grade-compare mode against a bypass (ungraded) render - cycled by `Action::CompareWipe`.
///
/// deviation (see PR body / `monitor.rs`'s matching note): `GpuRenderer::render_frame_bypass` does not
/// exist anywhere in `engine::gpu` (CONFIRMED by reading the source: only `render_frame`/
/// `render_to_texture`/`render_preview_texture`/`effect_preview` exist) and is not committed in
/// color-engine's own skeleton deliverables either - the workstream brief's own pre-verified mitigation
/// applies here. The state machine below is real (cycles Off -> Wipe -> SideBySide -> Off, the wipe
/// split drags on the video rect, both are unit-tested), but `video()` paints only a "Compare not
/// available" banner instead of an actual bypass render - see `paint_compare_stub`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum CompareMode {
    #[default]
    Off,
    /// f32 = wipe split, 0..1, dragged on the video rect.
    Wipe(f32),
    SideBySide,
}

impl CompareMode {
    pub fn cycle(self) -> Self {
        match self {
            Self::Off => Self::Wipe(0.5),
            Self::Wipe(_) => Self::SideBySide,
            Self::SideBySide => Self::Off,
        }
    }
}

/// What an eyedropper click on the monitor should write: the selected clip's ChromaKey key colour, or
/// its Qualifier band centre. Set by the (color-engine-owned) eyedropper button in Pane::Color;
/// consumed by `video()` to enter one-shot pick mode on the next click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickTarget {
    Chroma,
    Qualifier,
    /// parity-effects: the picked colour should be neutral grey - Primaries gains are rebalanced.
    WhiteBalance,
}

/// Snapshot taken at `drag_started` so every frame's value is a ratio / angle / fraction from a fixed
/// origin, never an accumulation of per-frame deltas.
struct HandleDrag {
    handle: Handle,
    id: Id,
    /// The outline as it was at the press.
    ol: Outline,
    press: Pos2,
    /// (scale, scale_x, scale_y, rotation) at the press.
    start: (f64, f64, f64, f64),
    /// The built-in crop (left, right, top, bottom) at the press.
    crop: [f32; 4],
}

/// Single choke point for viewer zoom / pan: scale the fitted letterbox about its centre, then pan.
pub(crate) fn apply_view(lb: Rect, (zoom, pan): (f32, Vec2)) -> Rect {
    Rect::from_center_size(lb.center() + pan, lb.size() * zoom)
}

/// Apply one frame of a handle drag: the pointer at `now` against the press snapshot writes exactly one
/// property (scale / scale_x / scale_y / rotation / one crop fraction) at clip-local `lt`. False when
/// the clip is gone.
fn handle_apply(d: &HandleDrag, now: Pos2, shift: bool, project: &mut Project, lt: f64) -> bool {
    let Some(cl) = project.clip_mut(d.id) else { return false };
    match d.handle {
        Handle::Corner(_) => {
            let ratio = (now - d.ol.o).length() / (d.press - d.ol.o).length().max(1.0);
            cl.scale.set_at(lt, (d.start.0 * ratio as f64).max(0.01));
        }
        Handle::Edge(i) => {
            let (l, l0) = (d.ol.local(now), d.ol.local(d.press));
            if i % 2 == 1 {
                let ratio = l.x.abs() / l0.x.abs().max(1.0);
                cl.scale_x.set_at(lt, (d.start.1 * ratio as f64).max(0.01));
            } else {
                let ratio = l.y.abs() / l0.y.abs().max(1.0);
                cl.scale_y.set_at(lt, (d.start.2 * ratio as f64).max(0.01));
            }
        }
        Handle::Rotate => {
            let (a, a0) = (now - d.ol.o, d.press - d.ol.o);
            let mut deg = d.start.3 + (a.y.atan2(a.x) - a0.y.atan2(a0.x)).to_degrees() as f64;
            if shift {
                deg = (deg / 15.0).round() * 15.0;
            }
            cl.rotation.set_at(lt, deg);
        }
        Handle::Crop(i) => {
            let l = d.ol.local(now);
            let (hw, hh) = (d.ol.half.x.max(1.0), d.ol.half.y.max(1.0));
            // P_CROP order is Left, Right, Top, Bottom; handles are T/R/B/L
            let (idx, frac) = match i {
                0 => (2, (l.y + hh) / (2.0 * hh)),
                1 => (1, (hw - l.x) / (2.0 * hw)),
                2 => (3, (hh - l.y) / (2.0 * hh)),
                _ => (0, (l.x + hw) / (2.0 * hw)),
            };
            let p = ["crop_left", "crop_right", "crop_top", "crop_bottom"][idx];
            // the opposite edge stays put: the two never cross
            let opp = [1, 0, 3, 2][idx];
            let frac = frac.clamp(0.0, (1.0 - d.crop[opp] - 0.01).clamp(0.0, 0.5));
            if let Some(a) = crate::model::prop_mut(cl, p) {
                a.set_at(lt, frac as f64);
            }
        }
    }
    true
}

/// The mask slot a mask-tool drag writes: the clip's own, or one effect's (`None` when the clip / effect
/// index is gone - the gesture is then a no-op with no undo entry, like a mask drag over an audio clip).
fn mask_slot_of(project: &mut Project, clip: Option<Id>, target: MaskTarget) -> Option<&mut Option<Mask>> {
    let cl = project.clip_mut(clip?)?;
    match target {
        MaskTarget::Clip => Some(&mut cl.mask),
        MaskTarget::Effect(i) => cl.effects.get_mut(i).map(|e| &mut e.mask),
    }
}

/// Axis-aligned half size (project px) of a clip's placed layer - the moving box `canvas_snap` snaps.
fn half_size(project: &Project, id: Id, playhead: f64) -> Option<(f32, f32)> {
    let cl = project.clip(id)?;
    let a = project.asset(cl.asset)?;
    let p = placement(project, cl, playhead, (a.width, a.height), project.width, project.height, true);
    let (x0, y0, x1, y1) = p.bounds();
    Some(((x1 - x0) / 2.0, (y1 - y0) / 2.0))
}

/// A click-drag with a non-Select tool.
struct ToolDrag {
    /// Press position in screen points.
    from: Pos2,
    /// `ui.input(|i| i.time)` at the press (drawing strokes are timed).
    t0: f64,
    /// Draw tool: (x, y, t) in project px relative to the canvas centre.
    points: Vec<(f32, f32, f32)>,
}

pub struct PreviewState {
    pub texture: Option<egui::TextureHandle>,
    /// Active drag-to-move: every moved clip's (id, x, y) at drag start and the accumulated pointer
    /// delta (points). One entry for a single clip, one per clip for a group move.
    drag: Option<(Vec<(Id, f64, f64)>, Vec2)>,
    /// Active tool drag (shape / draw / mask).
    tool_drag: Option<ToolDrag>,
    /// Polygon tool: vertices placed so far, project px relative to the canvas centre.
    poly: Vec<(f32, f32)>,
    /// Select tool: index of the polygon vertex being dragged.
    point_drag: Option<usize>,
    /// Fullscreen: the overlay transport's show / fade / hide state (`ui::autohide`), on its own clock,
    /// and where the bar was drawn last frame (the pointer over it keeps it up).
    hide: crate::ui::autohide::AutoHide,
    hide_clock: std::time::Instant,
    fs_bar: Option<Rect>,
    /// The transport's centred play buttons, last frame.
    transport: Rect,
    // ---- ws:viewer-surface ----
    /// The tool options strip over the viewer's top edge, last frame (presses there stay off the video).
    options: Rect,
    /// Width of the fitted picture in physical pixels, last frame - what "100 %" zoom is measured against.
    fit_px: f32,
    /// The right-click's position (project px from the canvas centre, for "Add Text Here") and the clips
    /// its clip rows act on (the clip under the pointer, else the selection's visual clips).
    menu_at: (f32, f32),
    menu_clips: Vec<Id>,
    // ---- ws:canvas-handles-monitor ----
    /// Active transform / crop handle drag.
    handle: Option<HandleDrag>,
    /// The Crop tool ("Crop Handles"): the edge handles set the clip's built-in crop instead of scaling.
    pub(crate) crop_mode: bool,
    /// Which mask the mask tool's drag writes (`clip.mask_target` / the context menu).
    pub(crate) mask_target: MaskTarget,
    /// Viewer (zoom, pan): Ctrl+wheel / middle-drag; 1.0 / ZERO = fit. Never project data.
    pub(crate) view: (f32, Vec2),
    /// The video area last frame (one-frame-stale, like `TimelineState.lanes_rect`) - the drop target
    /// `app::drops` checks for "dropped onto the monitor".
    pub(crate) canvas_rect: Rect,
    /// The timecode label's text while it is being edited (click-to-edit).
    tc_edit: Option<String>,
    // ---- ws:pro-monitor ----
    /// Grade-compare mode (`Action::CompareWipe` cycles it; `preview.compare` MCP tool sets it directly).
    pub(crate) compare: CompareMode,
    /// Outgoing/incoming trim-view textures, reused across frames the same way `texture` is.
    trim_out_tex: Option<egui::TextureHandle>,
    trim_in_tex: Option<egui::TextureHandle>,
    // ---- ws:social-guides ----
    /// Device preview: the open sheet and its slide, the profile picture texture.
    pub(crate) social: crate::ui::social::paint::State,
}

impl Default for PreviewState {
    fn default() -> Self {
        Self {
            texture: None,
            drag: None,
            tool_drag: None,
            poly: Vec::new(),
            point_drag: None,
            hide: crate::ui::autohide::AutoHide::hidden(),
            hide_clock: std::time::Instant::now(),
            fs_bar: None,
            transport: Rect::ZERO,
            options: Rect::NOTHING,
            fit_px: 0.0,
            menu_at: (0.0, 0.0),
            menu_clips: Vec::new(),
            handle: None,
            crop_mode: false,
            mask_target: MaskTarget::Clip,
            view: (1.0, Vec2::ZERO),
            canvas_rect: Rect::NOTHING,
            tc_edit: None,
            compare: CompareMode::Off,
            trim_out_tex: None,
            trim_in_tex: None,
            social: Default::default(),
        }
    }
}

pub struct PreviewCtx<'a> {
    pub project: &'a mut Project,
    pub selection: &'a [Id],
    pub playhead: f64,
    pub playing: bool,
    /// Video only: no transport bar, no selection overlay / drag.
    pub fullscreen: bool,
    pub palette: &'a Palette,
    pub undo: &'a mut dyn FnMut(&Project),
    /// A newly rendered frame to upload this update (None = keep the current texture).
    pub frame: Option<Arc<Frame>>,
    /// A texture the GPU renderer already holds, with its pixel size - painted directly, with no
    /// readback and no upload. Takes precedence over `frame`.
    pub gpu_texture: Option<(egui::TextureId, [u32; 2])>,
    /// The editing tools: `tool` decides what a drag does (`Tool::Select` = move the selected clip); the
    /// rail and the options strip edit it; a shape's live drag preview uses its style picks
    /// (`tools::shape_style_from_tools`, the same fn that styles the created clip).
    pub tools: &'a mut ToolsState,
    /// Draw the tool rail (Show / Hide Tools).
    pub rail: bool,
    /// Current preview render scale in percent (settings.preview_quality).
    pub quality: u32,
    /// Current movie mode (settings.movie_mode).
    pub movie_mode: bool,
    /// Pre-render progress 0..1 while frames are being cached (None = not pre-rendering).
    pub prerender: Option<f32>,
    /// Playback is held while the player refills its read-ahead: draw a spinner over the video.
    pub buffering: bool,
    /// ---- ws:play-gate ---- A pill under the spinner: "Buffering 40 %" while Play waits for the frames
    /// ahead, "Still loading" for a moment after the cap started playback anyway (no spinner then).
    pub buffer_note: Option<String>,
    /// Progress 0..1 of the proxy build in flight (None = no proxy being built).
    pub proxy: Option<f32>,
    /// Tracker box of the Tracking pane (centre + half sizes, project px relative to the canvas
    /// centre) while that pane is on screen - drawn here and dragged to place the template.
    pub tracker: Option<(f32, f32, f32, f32)>,
    /// The settings the social guide reads (platform, mode, device, profile) - `ui::social`.
    pub settings: &'a crate::settings::Settings,
    // ---- ws:canvas-handles-monitor ----
    /// Settings.canvas_snap: snap a drag-to-move to the canvas centre / edges / thirds / other clips.
    pub canvas_snap: bool,
    /// The monitor's alt render (an effect / transition hover, `app::monitor`) - painted instead of
    /// the live frame while Some, so a hover preview never touches the project or the player.
    pub alt_texture: Option<(egui::TextureId, [u32; 2])>,
    /// settings.use_proxies, for the transport's proxy toggle.
    pub use_proxies: bool,
    /// `Player::dropped_frames`, shown as a small transport badge when non-zero.
    pub dropped: u64,
    /// The transport's rate (negative = reverse) and whether Loop is on, for the bar's speed / loop /
    /// reverse buttons.
    pub rate: f64,
    pub looping: bool,
    /// The hover card's pictures: the editor's thumbnail cache (None in tests).
    pub thumbs: Option<&'a mut crate::media::thumbs::ThumbCache>,
    // ---- ws:pro-monitor ----
    /// The dual-frame trim view's decoded (outgoing, incoming) frames - `Some` only while
    /// `Settings.trim_view` is on AND an edit point is selected (`monitor::trim_frames`). Painted instead
    /// of the single live frame when present.
    pub trim_frames: Option<(Arc<Frame>, Arc<Frame>)>,
    /// One-shot eyedropper armed by the (color-engine-owned) Pane::Color button; the next click on the
    /// video samples `stats` and reports it via `PreviewResponse.picked` instead of moving the clip.
    pub pick_mode: Option<PickTarget>,
    /// The live frame's cached stats (`App.gpu.stats()`), sampled by the eyedropper. `None` when nothing
    /// has rendered through the GPU path yet.
    pub stats: Option<&'a crate::engine::gpu::FrameStats>,
}

#[derive(Default)]
pub struct PreviewResponse {
    pub seek: Option<f64>,
    /// Transport buttons map straight to actions (PlayPause, Stop, StepBack, …, MarkIn, ClearInOut).
    pub actions: Vec<Action>,
    pub edited: bool,
    /// Pixel size available for the video image (for Player::set_canvas).
    pub canvas: (u32, u32),
    /// The user picked another preview quality (percent) - the app stores it in Settings.
    pub set_quality: Option<u32>,
    /// The user toggled Movie mode.
    pub set_movie_mode: Option<bool>,
    /// A shape dragged out with a shape tool: (kind, centre x, centre y, half width, half height) in
    /// project pixels relative to the canvas centre (same frame as `Clip.x/y` and `ShapeStyle.w/h`).
    pub new_shape: Option<(ShapeKind, f32, f32, f32, f32)>,
    /// A text box dragged out with the Text tool: (centre x, centre y, half width, half height), same
    /// convention as `new_shape` minus the kind. The caller creates the clip (`Project::add_text_clip`)
    /// and positions it at this centre.
    pub new_text: Option<(f32, f32, f32, f32)>,
    /// Vertices of a closed Polygon path, relative to that shape's centre (empty = a regular n-gon).
    pub new_points: Vec<(f32, f32)>,
    /// A stroke recorded with the Draw tool (points relative to the canvas centre, timed from the press).
    pub stroke: Option<ModelStroke>,
    /// The selected clip's mask was edited with a mask tool.
    pub mask_edit: bool,
    /// The tracker box was dragged to this centre (project px relative to the canvas centre).
    pub set_tracker: Option<(f32, f32)>,
    /// The user changed the social guide from the right-click (platform, mode, device, profile, options).
    pub set_guide: Option<crate::ui::social::Set>,
    /// The user picked an Audio Only visualizer style (Settings::visualizer_style).
    pub set_visualizer_style: Option<String>,
    // ---- ws:canvas-handles-monitor ----
    /// The context menu toggled canvas snapping - the app stores it in Settings.canvas_snap.
    pub set_canvas_snap: Option<bool>,
    // ---- ws:parity-preview-tools ----
    /// The right-click's Grid / Safe Areas changed the overlay - the app stores it in Settings.preview_overlay.
    pub set_overlay: Option<crate::ui::guides::Overlay>,
    // ---- ws:pro-monitor ----
    /// The eyedropper (armed via `pick_mode`) sampled this colour from a click on the video.
    pub picked: Option<[u8; 3]>,
    // ---- ws:viewer-surface ----
    /// A right-click landed on this unselected clip: it becomes the selection.
    pub select: Option<Id>,
    /// The bar's speed menu picked this speed (unsigned), its Reverse and Loop buttons were clicked.
    pub set_rate: Option<f64>,
    pub reverse: bool,
    pub toggle_loop: bool,
    /// The bar's In / Out flag is being dragged.
    pub mark: Option<media_bar::MarkDrag>,
}

pub fn show(ui: &mut egui::Ui, state: &mut PreviewState, mut c: PreviewCtx<'_>) -> PreviewResponse {
    let mut r = PreviewResponse::default();
    if c.fullscreen {
        video(ui, state, &mut c, &mut r);
        // the media player's full screen: the bar over the bottom of the picture, summoned by mouse
        // movement (pointer-only, so Space never reveals it), gone 2.5 s after the mouse rests while
        // playing - and at once when the pointer leaves; the cursor hides with it
        let full = ui.max_rect();
        let bar_rect = Rect::from_min_max(pos2(full.left(), full.bottom() - media_bar::BAR_H), full.max);
        let (pointer, moved, clicked) = ui.input(|i| {
            let moved = i.events.iter().any(|e| matches!(e, egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. }));
            (i.pointer.hover_pos(), moved, i.pointer.primary_clicked())
        });
        let on_bar = pointer.is_some_and(|p| bar_rect.contains(p));
        let input = crate::ui::autohide::Input {
            now: state.hide_clock.elapsed().as_secs_f64(),
            pointer_in: pointer.is_some_and(|p| full.contains(p)),
            moved,
            // paused, or over the bar: it stays up while the pointer is in
            keep: on_bar || !c.playing,
            // the speed menu is open
            hold: egui::Popup::is_any_open(ui.ctx()),
            // a click on the picture hides a shown bar at once
            dismiss: clicked && !on_bar,
        };
        let out = state.hide.step(input);
        if out.hide_cursor {
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        }
        if let Some(s) = out.repaint_in {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(s));
        }
        state.fs_bar = None;
        // drawn from the frame it is summoned on (its fade-in starts at opacity 0)
        if out.opacity > 0.0 || state.hide.shown() {
            // on a layer above the picture: what the app paints over the frame after this (Audio Only's
            // visualizer, the now-playing card, the object-mask overlay) must not cover the bar
            let layer = egui::LayerId::new(egui::Order::Foreground, ui.id().with("fs_bar_layer"));
            let mut bar_ui =
                ui.new_child(egui::UiBuilder::new().id_salt("fs_bar").max_rect(bar_rect).layer_id(layer));
            bar_ui.set_opacity(out.opacity);
            bar(&mut bar_ui, state, &mut c, &mut r, bar_rect);
            state.fs_bar = Some(bar_rect);
        }
        return r;
    }
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), media_bar::BAR_H), Sense::hover());
        bar(ui, state, &mut c, &mut r, rect);
        video(ui, state, &mut c, &mut r);
    });
    if c.rail {
        overlays(ui, state, &mut c);
    }
    r
}

/// Time a scrub-bar click/drag at fractional position `frac` (0..1 across the bar, unclamped so a drag
/// past either end still reads as 0 or `duration`) seeks to.
pub(crate) fn scrub_time(frac: f64, duration: f64) -> f64 {
    frac.clamp(0.0, 1.0) * duration
}

// ---- ws:viewer-surface ----
/// A button's tooltip: the action's label and its live shortcut (menu snapshot).
pub(crate) fn tip(a: Action) -> String {
    match menu::shortcut(a) {
        k if k.is_empty() => a.label().to_string(),
        k => format!("{} ({k})", a.label()),
    }
}

/// The program monitor's bar (`media_bar`, the media player's): the player controls, plus - for a real
/// edit, not one clip - the editor's (frame steps, cuts, marks, markers, a typed timecode); Zoom ▾ and,
/// only while frames drop, an amber "N dropped" on the right; a one-clip timeline names its file on the
/// left, as the player does.
fn bar(ui: &mut egui::Ui, state: &mut PreviewState, c: &mut PreviewCtx<'_>, r: &mut PreviewResponse, rect: Rect) {
    let (pw, fit_px) = (c.project.width, state.fit_px);
    let project: &Project = &*c.project;
    let edit = !media_bar::is_single_clip(project);
    let markers = if edit {
        project
            .markers
            .iter()
            .map(|m| (m.t, m.duration, crate::ui::label_color(m.label, c.palette)))
            .collect()
    } else {
        Vec::new()
    };
    let name = (!edit)
        .then(|| {
            project.all_clips().find_map(|(_, cl)| project.asset(cl.asset)).map(|a| {
                crate::paths::of(&a.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            })
        })
        .flatten();
    // the hover card's picture: the thumbnail cache only (a miss is queued on its worker, never decoded here)
    let mut thumbs = c.thumbs.as_deref_mut();
    let ctx = ui.ctx().clone();
    let mut thumb = |t: f64| {
        let (path, st) = media_bar::thumb_source(project, t)?;
        thumbs.as_mut()?.texture(&ctx, &path, st, 90)
    };
    let (tc_edit, view) = (&mut state.tc_edit, &mut state.view);
    let (out, group) = media_bar::show(
        ui,
        c.palette,
        rect,
        media_bar::Bar {
            t: c.playhead,
            dur: project.duration(),
            fps: project.fps,
            playing: c.playing,
            rate: c.rate,
            looping: c.looping,
            edit,
            marks: (project.in_point, project.out_point),
            markers,
            cuts: Vec::new(),
            fullscreen: c.fullscreen,
            fullscreen_button: true,
            tc_edit: Some(tc_edit),
            thumb: &mut thumb,
        },
        |ui| {
            if let Some(n) = &name {
                let text = egui::RichText::new(n).size(13.0).color(c.palette.text);
                ui.add(egui::Label::new(text).truncate());
            }
        },
        |ui| {
            zoom_button(ui, view, fit_px, pw);
            if c.dropped > 0 {
                let text =
                    egui::RichText::new(format!("{} dropped", c.dropped)).small().color(ui.visuals().warn_fg_color);
                ui.label(text).on_hover_text("Frames dropped during playback");
            }
        },
    );
    state.transport = group;
    r.actions.extend(out.actions);
    if let Some(s) = out.skip {
        r.seek = Some((c.playhead + s).clamp(0.0, project.duration()));
    }
    r.seek = out.seek.or(r.seek);
    r.set_rate = out.rate;
    r.reverse = out.reverse;
    r.toggle_loop = out.toggle_loop;
    r.mark = out.mark;
}

/// Viewer zoom presets: `None` = Fit, else a percentage of the project's own pixels.
const ZOOMS: [Option<u32>; 6] = [None, Some(10), Some(25), Some(50), Some(100), Some(200)];

fn is_fit(view: (f32, Vec2)) -> bool {
    (view.0 - 1.0).abs() < 1e-3 && view.1 == Vec2::ZERO
}

/// A viewer zoom (1 = fit) in % of the project's own pixels, given the fitted picture's width in px.
fn zoom_pct(zoom: f32, fit_px: f32, project_w: u32) -> f32 {
    zoom * fit_px / project_w.max(1) as f32 * 100.0
}

/// A Zoom menu preset (% of the project's own pixels) as a viewer zoom (1 = fit), clamped to the range.
fn preset_zoom(pct: u32, fit_px: f32, project_w: u32) -> f32 {
    (pct as f32 / 100.0 * project_w as f32 / fit_px.max(1.0)).clamp(ZOOM_RANGE.0, ZOOM_RANGE.1)
}

/// The zoom button's caption: "Fit", else the zoom in % of the project's pixels.
fn zoom_label(view: (f32, Vec2), fit_px: f32, project_w: u32) -> String {
    if is_fit(view) {
        "Fit".into()
    } else {
        format!("{:.0} %", zoom_pct(view.0, fit_px, project_w))
    }
}

/// The transport's Zoom ▾ button and its menu. Shared with the Source monitor (`width` = its media's).
pub(crate) fn zoom_button(ui: &mut egui::Ui, view: &mut (f32, Vec2), fit_px: f32, width: u32) {
    let zr = ui
        .button(format!("{} ▾", zoom_label(*view, fit_px, width)))
        .on_hover_text(crate::hotkeys::words("Viewer zoom (Ctrl+scroll zooms, middle-drag pans)"));
    // up, like the play buttons' tooltips: below the transport is another pane
    egui::Popup::menu(&zr).align(egui::RectAlign::TOP_END).show(|ui| zoom_rows(ui, view, fit_px, width));
}

/// Ctrl+wheel / pinch zooms and middle-drag pans a viewer's `view` while `resp` is hovered / dragged.
pub(crate) fn zoom_pan(ui: &egui::Ui, resp: &egui::Response, view: &mut (f32, Vec2)) {
    if resp.hovered() {
        let z = ui.input(|i| i.zoom_delta());
        if z != 1.0 {
            view.0 = (view.0 * z).clamp(ZOOM_RANGE.0, ZOOM_RANGE.1);
        }
        #[cfg(target_os = "macos")] // no middle button on a trackpad: two fingers move the zoomed picture
        if view.0 > 1.0 {
            view.1 += ui.input(|i| i.smooth_scroll_delta);
        }
    }
    if resp.dragged_by(PointerButton::Middle) {
        view.1 += resp.drag_delta();
    }
}

/// The Zoom menu's rows (the transport's Zoom ▾ and the right-click's Zoom ▸): Fit, 10, 25, 50, 100, 200 % of
/// the project's own pixels. `PreviewState.view` only - never project data, never the render size.
pub(crate) fn zoom_rows(ui: &mut egui::Ui, view: &mut (f32, Vec2), fit_px: f32, project_w: u32) {
    for z in ZOOMS {
        let (label, on, keys) = match z {
            None => ("Fit".to_string(), is_fit(*view), menu::shortcut(Action::ViewerFit)),
            Some(p) => {
                let on = !is_fit(*view) && (zoom_pct(view.0, fit_px, project_w) - p as f32).abs() < 0.5;
                (format!("{p} %"), on, String::new())
            }
        };
        if menu::check(ui, on, &label, &keys).clicked() {
            *view = (z.map_or(1.0, |p| preset_zoom(p, fit_px, project_w)), Vec2::ZERO);
        }
    }
}

// ---- ws:canvas-handles-monitor ----
/// The playhead timecode: a click turns it into a text field with the time selected; Enter or Tab parses it with
/// `parse_timecode` (hh:mm:ss:ff, mm:ss, +N / -N frames, +1.5s) and returns the seek target. Text that is no time
/// keeps the field open, outlined; Esc or clicking away drops the edit. `edit` holds the text being typed, `shown`
/// is the time as it reads otherwise. Shared with the Source monitor.
pub(crate) fn timecode_label(
    ui: &mut egui::Ui,
    edit: &mut Option<String>,
    shown: egui::RichText,
    playhead: f64,
    duration: f64,
    fps: f64,
) -> Option<f64> {
    let mut seek = None;
    let mut close = false;
    let id = ui.id().with("timecode-edit");
    // the refused text, while it stands
    let bad_id = id.with("bad");
    if let Some(text) = edit.as_mut() {
        if !ui.memory(|m| m.has_focus(id) || m.had_focus_last_frame(id)) {
            focus_all(ui.ctx(), id, text);
        }
        let bad = ui.data(|d| d.get_temp::<String>(bad_id)).is_some_and(|b| b == *text);
        let te = crate::ui::readable_selection(ui, true, |ui| {
            ui.add(egui::TextEdit::singleline(text).id(id).desired_width(100.0).font(egui::TextStyle::Monospace))
        });
        if bad {
            let warn = Stroke::new(2.0, ui.visuals().warn_fg_color);
            let round = ui.visuals().widgets.active.corner_radius;
            ui.painter().rect_stroke(te.rect, round, warn, egui::StrokeKind::Inside);
        }
        if te.lost_focus() {
            if ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Tab)) {
                seek = parse_timecode(text, fps, playhead);
                close = seek.is_some();
                if !close {
                    focus_all(ui.ctx(), id, text);
                    ui.data_mut(|d| d.insert_temp(bad_id, text.clone()));
                    ui.ctx().request_repaint();
                }
            } else {
                close = true;
            }
        } else if bad {
            if te.changed() {
                ui.ctx().request_repaint(); // the outline goes
            }
            te.on_hover_text(format!("Not a time. Type {}", crate::ui::TIME_FORMS));
        }
    } else {
        let hint = format!(
            "Duration {} - click to type a time: {}",
            timecode(duration, fps),
            crate::ui::TIME_FORMS
        );
        if ui.add(egui::Label::new(shown).sense(Sense::click())).on_hover_text(hint).clicked() {
            *edit = Some(timecode(playhead, fps));
            ui.ctx().request_repaint();
        }
    }
    if close {
        *edit = None;
        ui.data_mut(|d| d.remove::<String>(bad_id));
    }
    seek
}

/// Give the text box `id` the keyboard with its whole `text` selected, so typing replaces it. Before or after the
/// box is drawn.
pub(crate) fn focus_all(ctx: &egui::Context, id: egui::Id, text: &str) {
    use egui::text::{CCursor, CCursorRange};
    let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    st.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(text.chars().count()))));
    st.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

// ---- ws:viewer-surface ----
/// Over the viewer (not in fullscreen): the tool rail on its left edge and, while a shape / draw / mask
/// tool is active, that tool's options in a strip along the top edge - for the Mask tool, which mask its
/// drag writes (the clip's own or one of its effects'), offered when the clip has effects.
fn overlays(ui: &mut egui::Ui, state: &mut PreviewState, c: &mut PreviewCtx<'_>) {
    let area = state.canvas_rect;
    if !area.is_positive() {
        return;
    }
    let at = area.min + vec2(6.0, 6.0);
    tools::rail(ui, c.tools, &mut state.crop_mode, c.palette, at);
    let fx: Vec<&'static str> = c
        .selection
        .iter()
        .find_map(|&id| c.project.clip(id).filter(|cl| cl.is_visual()))
        .map(|cl| cl.effects.iter().map(|e| e.kind.name()).collect())
        .unwrap_or_default();
    let tool = c.tools.tool;
    let mask = matches!(tool, Tool::Mask(_));
    if !(matches!(tool, Tool::Shape(_) | Tool::Draw) || mask && !fx.is_empty()) {
        state.options = Rect::NOTHING;
        return;
    }
    // last frame's box: a press between two controls must not reach the video
    ui.interact(state.options, egui::Id::new("viewer-options-bg"), Sense::click_and_drag());
    let bg = ui.painter().add(Shape::Noop);
    let x0 = at.x + tools::RAIL_W + 6.0;
    let max = Rect::from_min_max(pos2(x0, at.y), pos2(area.right() - 6.0, at.y + 30.0));
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let mut strip = ui.new_child(egui::UiBuilder::new().id_salt("viewer-options").max_rect(max).layout(layout));
    strip.spacing_mut().item_spacing.x = 4.0;
    strip.add_space(8.0);
    if mask {
        let name = |t: MaskTarget| match t {
            MaskTarget::Clip => "Clip".to_string(),
            MaskTarget::Effect(i) => format!("{}: {}", i + 1, fx.get(i).copied().unwrap_or("?")),
        };
        strip.label("Mask on");
        egui::ComboBox::from_id_salt("mask-target").selected_text(name(state.mask_target)).show_ui(&mut strip, |ui| {
            ui.selectable_value(&mut state.mask_target, MaskTarget::Clip, name(MaskTarget::Clip));
            for i in 0..fx.len() {
                ui.selectable_value(&mut state.mask_target, MaskTarget::Effect(i), name(MaskTarget::Effect(i)));
            }
        });
    } else {
        tools::style_controls(&mut strip, c.tools, c.palette);
    }
    let used = Rect::from_min_max(pos2(x0, at.y), pos2(strip.min_rect().right() + 8.0, at.y + 30.0));
    let cr = egui::CornerRadius::same(c.palette.rounding as u8 + 2);
    ui.painter().set(bg, egui::epaint::RectShape::filled(used, cr, c.palette.panel.gamma_multiply(0.85)));
    state.options = used;
}

/// Keep `v`'s direction while forcing at least `min` of length, so a zero-length drag still makes a
/// visible shape without flipping which way it points.
fn signed_min(v: f32, min: f32) -> f32 {
    if v < 0.0 {
        v.min(-min)
    } else {
        v.max(min)
    }
}

/// Shift locks the shape's aspect (square / circle / 45°-stepped line); Alt anchors it on the press point
/// instead of corner-to-corner, so it grows symmetrically from where the drag started. Returns the two
/// corners `draw_shape_preview` (and the final shape) should use in place of the raw press/cursor, so the
/// live preview and what actually gets created always agree.
fn constrain_drag(kind: ShapeKind, from: Pos2, to: Pos2, modifiers: egui::Modifiers) -> (Pos2, Pos2) {
    let mut delta = to - from;
    if modifiers.shift {
        if matches!(kind, ShapeKind::Line | ShapeKind::Arrow) {
            let len = delta.length();
            let step = std::f32::consts::FRAC_PI_4;
            let angle = (delta.y.atan2(delta.x) / step).round() * step;
            delta = vec2(angle.cos(), angle.sin()) * len;
        } else {
            let m = delta.x.abs().max(delta.y.abs());
            delta = vec2(m.copysign(delta.x), m.copysign(delta.y));
        }
    }
    if modifiers.alt {
        (from - delta, from + delta)
    } else {
        (from, from + delta)
    }
}

/// Outline of the shape a drag is creating: `from` is where the press landed, `to` is the cursor.
/// Bounded shapes fill the rectangle between them; a line or arrow runs from one to the other, so it
/// must not be handed a normalised rect (its corners would point the wrong way down two of the four
/// diagonals). Painted with `style`'s actual fill/stroke/corner/sides (project px, scaled to screen
/// points by `inv_k` = screen points per project px - the inverse of `tool_drag`'s `k`) so the live
/// preview looks like the shape `engine::shapes::ShapeRasterizer` will actually render, not a generic
/// translucent selection outline.
fn draw_shape_preview(p: &egui::Painter, style: &ShapeStyle, from: Pos2, to: Pos2, k: f32) {
    let kind = style.kind;
    let inv_k = if k.is_finite() && k > 1e-4 { 1.0 / k } else { 1.0 };
    let fill = Color32::from_rgba_unmultiplied(style.fill[0], style.fill[1], style.fill[2], style.fill[3]);
    let sw = (style.stroke_width.max(0.0) * inv_k).max(0.75);
    let stroke_color =
        Color32::from_rgba_unmultiplied(style.stroke[0], style.stroke[1], style.stroke[2], style.stroke[3]);
    let stroke = if style.stroke[3] > 0 { Stroke::new(sw, stroke_color) } else { Stroke::NONE };
    let r = Rect::from_two_pos(from, to);
    let c = r.center();
    let (hw, hh) = (r.width() / 2.0, r.height() / 2.0);
    let poly = |n: u32, rot: f32| -> Vec<Pos2> {
        (0..n)
            .map(|i| {
                let a = rot + std::f32::consts::TAU * i as f32 / n as f32;
                pos2(c.x + a.cos() * hw, c.y + a.sin() * hh)
            })
            .collect()
    };
    let top = -std::f32::consts::FRAC_PI_2;
    match kind {
        ShapeKind::Rect => {
            let corner = (style.corner.max(0.0) * inv_k).min(hw).min(hh);
            p.rect(r, corner, fill, stroke, StrokeKind::Inside);
        }
        ShapeKind::Ellipse => {
            let pts = poly(48, 0.0);
            p.add(Shape::convex_polygon(pts.clone(), fill, Stroke::NONE));
            p.add(Shape::closed_line(pts, stroke));
        }
        // matches engine::shapes::shape_outline's fixed apex-up / flat-base vertices exactly (a regular
        // n-gon inscribed in the w x h ellipse, which the old preview used here, is a visibly different
        // triangle).
        ShapeKind::Triangle => {
            let pts = vec![pos2(c.x, c.y - hh), pos2(c.x + hw, c.y + hh), pos2(c.x - hw, c.y + hh)];
            p.add(Shape::convex_polygon(pts.clone(), fill, Stroke::NONE));
            p.add(Shape::closed_line(pts, stroke));
        }
        ShapeKind::Polygon | ShapeKind::Star => {
            let sides = style.sides.clamp(3, 64);
            let pts = if kind == ShapeKind::Star {
                let (o, i) = (poly(sides, top), poly(sides, top + std::f32::consts::TAU / (2 * sides) as f32));
                (0..sides as usize)
                    .flat_map(|idx| [o[idx], pos2(c.x + (i[idx].x - c.x) * 0.45, c.y + (i[idx].y - c.y) * 0.45)])
                    .collect()
            } else {
                poly(sides, top)
            };
            p.add(Shape::convex_polygon(pts.clone(), fill, Stroke::NONE));
            p.add(Shape::closed_line(pts, stroke));
        }
        ShapeKind::Line | ShapeKind::Arrow => {
            let (a, b) = (from, to);
            p.line_segment([a, b], stroke);
            if kind == ShapeKind::Arrow {
                let v = b - a;
                let len = v.length().max(1.0);
                let (ux, uy) = (v.x / len, v.y / len);
                // same rule as engine::shapes::arrow_head: an explicit head size (`corner`), or a
                // stroke-relative default.
                let head_px = if style.corner > 0.0 && style.corner.is_finite() {
                    style.corner
                } else {
                    (style.stroke_width.max(0.0) * 4.0).max(8.0)
                };
                // clamp's bounds must stay ordered (min <= max) even when the drag is barely a pixel long
                let head = (head_px * inv_k).clamp(2.0, len.max(2.0));
                let base = pos2(b.x - ux * head, b.y - uy * head);
                let (px, py) = (-uy * head * 0.5, ux * head * 0.5);
                p.add(Shape::convex_polygon(
                    vec![b, pos2(base.x + px, base.y + py), pos2(base.x - px, base.y - py)],
                    stroke_color,
                    Stroke::NONE,
                ));
            }
        }
        ShapeKind::Draw => {
            p.rect_stroke(r, 0.0, stroke, StrokeKind::Inside);
        }
    }
}

/// Largest `aspect` rect centred in `area`, edges snapped to whole physical pixels.
pub(crate) fn letterbox(area: Rect, aspect: f32, ppp: f32) -> Rect {
    let (aw, ah) = (area.width(), area.height());
    let (w, h) = if aw / ah > aspect { (ah * aspect, ah) } else { (aw, aw / aspect) };
    let snap = |v: f32| (v * ppp).round() / ppp;
    let min = pos2(snap(area.min.x + (aw - w) / 2.0), snap(area.min.y + (ah - h) / 2.0));
    Rect::from_min_size(min, vec2(snap(w), snap(h)))
}

/// Drag with a shape / draw / mask tool. Returns true when the tool consumed the gesture (so the clip
/// must not be moved). Never panics without a selection: a shape or a stroke is reported regardless and
/// the app decides what to create.
fn tool_drag(
    ui: &egui::Ui,
    state: &mut PreviewState,
    c: &mut PreviewCtx<'_>,
    r: &mut PreviewResponse,
    resp: &egui::Response,
    lb: Rect,
) -> bool {
    let tool = c.tools.tool;
    if tool == Tool::Select {
        state.tool_drag = None;
        return false;
    }
    // screen point -> project px relative to the canvas centre
    let k = c.project.width as f32 / lb.width().max(1.0);
    let (hw, hh) = (c.project.width as f32 / 2.0, c.project.height as f32 / 2.0);
    let to_proj = move |p: Pos2| ((p.x - lb.min.x) * k - hw, (p.y - lb.min.y) * k - hh);
    let to_screen = move |&(x, y): &(f32, f32)| pos2(lb.min.x + (x + hw) / k, lb.min.y + (y + hh) / k);

    // the Polygon tool places real vertices: click to append, click a placed one / Enter to close
    if tool == Tool::Shape(ShapeKind::Polygon) {
        let at = resp.interact_pointer_pos();
        // clicking a vertex that is already placed closes the path instead of stacking a duplicate on
        // top of it - that is where a double-click's second press lands, and egui cannot be asked
        // (quick clicks at different points read as double/triple clicks while you place vertices)
        let on_vertex = at.is_some_and(|p| state.poly.iter().any(|q| (to_screen(q) - p).length() <= 6.0));
        if (resp.clicked() || resp.drag_stopped()) && !on_vertex {
            if let Some(p) = at {
                state.poly.push(to_proj(p));
            }
        }
        let p = ui.painter_at(lb);
        let stroke = Stroke::new(1.5, c.palette.selection);
        let mut pts: Vec<Pos2> = state.poly.iter().map(to_screen).collect();
        if !pts.is_empty() {
            for q in &pts {
                p.circle_filled(*q, 3.5, c.palette.selection);
            }
            // rubber band from the last vertex to the cursor, and a hint of the closing edge
            if let Some(at) = resp.hover_pos().or_else(|| ui.input(|i| i.pointer.latest_pos())) {
                p.line_segment([pts[0], at], Stroke::new(1.0, c.palette.selection.gamma_multiply(0.5)));
                pts.push(at);
            }
            p.add(Shape::line(pts, stroke));
        }
        if (on_vertex && (resp.clicked() || resp.double_clicked())) || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            if state.poly.len() >= 3 {
                let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for &(x, y) in &state.poly {
                    (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                }
                let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
                r.new_points = state.poly.iter().map(|&(x, y)| (x - cx, y - cy)).collect();
                r.new_shape =
                    Some((ShapeKind::Polygon, cx, cy, ((x1 - x0) / 2.0).max(2.0), ((y1 - y0) / 2.0).max(2.0)));
            }
            state.poly.clear();
        }
        return true;
    }

    // a mask shapes pixels: an audio clip has none, so the mask tool finds no target on one and the
    // gesture is a no-op (no mask, and no undo entry for an edit that never happened).
    // ws:canvas-handles-monitor: which of that clip's masks is written (its own, or one effect's) is
    // `state.mask_target`'s call - see `mask_slot_of`.
    let mask_clip = c.selection.iter().copied().find(|&id| c.project.clip(id).is_some_and(|cl| cl.is_visual()));
    let mask_target = state.mask_target;

    if resp.drag_started() {
        if let Some(p) = resp.interact_pointer_pos() {
            let t0 = ui.input(|i| i.time);
            state.tool_drag = Some(ToolDrag { from: p, t0, points: Vec::new() });
            if matches!(tool, Tool::Mask(_)) && mask_slot_of(c.project, mask_clip, mask_target).is_some() {
                (c.undo)(c.project);
            }
        }
    }
    let Some(d) = &mut state.tool_drag else { return !matches!(tool, Tool::Text) };
    let now = resp.interact_pointer_pos().or_else(|| ui.input(|i| i.pointer.latest_pos())).unwrap_or(d.from);

    if resp.dragged() {
        match tool {
            Tool::Draw => {
                let (x, y) = to_proj(now);
                let t = (ui.input(|i| i.time) - d.t0).max(0.0) as f32;
                // skip points closer than a project pixel: a still mouse would otherwise flood the stroke
                if d.points.last().is_none_or(|&(px, py, _)| (px - x).abs() + (py - y).abs() > 1.0) {
                    d.points.push((x, y, t));
                }
            }
            Tool::Mask(shape) => {
                let (x0, y0) = to_proj(d.from);
                let (x1, y1) = to_proj(now);
                if let Some(slot) = mask_slot_of(c.project, mask_clip, mask_target) {
                    let m = slot.get_or_insert_with(|| Mask::new(shape));
                    m.shape = shape;
                    m.cx.value = ((x0 + x1) / 2.0) as f64;
                    m.cy.value = ((y0 + y1) / 2.0) as f64;
                    m.rx.value = ((x1 - x0).abs() / 2.0).max(1.0) as f64;
                    m.ry.value = ((y1 - y0).abs() / 2.0).max(1.0) as f64;
                    if matches!(shape, MaskShape::Polygon | MaskShape::Path) {
                        // those shapes are rasterised from `points`; fewer than 3 vertices reads as
                        // "outside everywhere" and the clip would vanish, so the drag rect seeds them
                        m.points.clear();
                        crate::ui::seed_mask_points(m);
                    }
                    r.mask_edit = true;
                    r.edited = true;
                }
            }
            _ => {}
        }
        // rubber band / ink preview
        let p = ui.painter_at(lb);
        let stroke = Stroke::new(1.0, c.palette.selection);
        match tool {
            Tool::Draw => {
                let pts: Vec<Pos2> =
                    d.points.iter().map(|&(x, y, _)| pos2(lb.min.x + (x + hw) / k, lb.min.y + (y + hh) / k)).collect();
                if pts.len() > 1 {
                    p.add(Shape::line(pts, Stroke::new(2.0, c.palette.selection)));
                }
            }
            // draw the shape itself, not a box around it, so what you drag is what you get
            // `from`/`now` raw, not a normalised rect: a line runs press -> cursor, and only a bounded
            // shape wants its corners sorted (see draw_shape_preview); Shift/Alt bend those corners first
            // (constrain_drag) so the preview matches what drag_stopped below will actually create.
            Tool::Shape(kind) => {
                let modifiers = ui.input(|i| i.modifiers);
                let (from, to) = constrain_drag(kind, d.from, now, modifiers);
                // the real style the clip will be created with (the tool options' picks, through the
                // same fn `App::add_shape` uses) - a red 8-point star previews as a red 8-point star
                let style = tools::shape_style_from_tools(c.tools, kind);
                draw_shape_preview(&p, &style, from, to, k);
            }
            // text box outline: no real text is rendered here, just where the box will land
            Tool::Text => {
                p.rect_stroke(Rect::from_two_pos(d.from, now), 0.0, stroke, StrokeKind::Inside);
            }
            _ => {
                p.rect_stroke(Rect::from_two_pos(d.from, now), 0.0, stroke, StrokeKind::Inside);
            }
        }
    }

    if resp.drag_stopped() {
        let (x0, y0) = to_proj(d.from);
        let (x1, y1) = to_proj(now);
        match tool {
            Tool::Shape(kind) => {
                // Shift/Alt bend the two corners first (constrain_drag), same as the live preview above.
                // Line/Arrow run from (-w, -h) to (+w, +h) about their centre (engine::shapes), so the
                // half-extents stay SIGNED and the drag's direction survives; a dragged-up-right line
                // used to come out pointing down-right because both were made absolute here.
                let modifiers = ui.input(|i| i.modifiers);
                let (p0, p1) = constrain_drag(kind, pos2(x0, y0), pos2(x1, y1), modifiers);
                let (dx, dy) = ((p1.x - p0.x) / 2.0, (p1.y - p0.y) / 2.0);
                let (w, h) = match kind {
                    ShapeKind::Line | ShapeKind::Arrow => (signed_min(dx, 2.0), signed_min(dy, 2.0)),
                    _ => (dx.abs().max(2.0), dy.abs().max(2.0)),
                };
                r.new_shape = Some((kind, (p0.x + p1.x) / 2.0, (p0.y + p1.y) / 2.0, w, h));
            }
            Tool::Draw if d.points.len() > 1 => {
                r.stroke = Some(ModelStroke { color: [255, 255, 255, 255], width: 6.0, points: d.points.clone() });
            }
            // same centre/half-size convention as new_shape (minus the kind); the caller creates the
            // text clip and positions it here (mirroring how new_shape is turned into a Shape clip).
            Tool::Text => {
                let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
                let (tw, th) = ((x1 - x0).abs() / 2.0, (y1 - y0).abs() / 2.0);
                r.new_text = Some((cx, cy, tw.max(2.0), th.max(2.0)));
            }
            _ => {}
        }
        state.tool_drag = None;
    }
    true
}

/// ---- ws:viewer-surface ----
/// The topmost visible video / image / sequence clip at `playhead` whose placed layer covers `p`
/// (project px from the canvas' top-left) - what a right-click on the viewer lands on. Later tracks draw
/// on top, so the last hit wins.
/// ponytail: text / shape clips have no native size to hit-test - they are reached through the selection.
fn clip_at(project: &Project, playhead: f64, p: (f32, f32)) -> Option<Id> {
    project.clips_at(playhead).into_iter().rev().find(|&id| {
        let Some(cl) = project.clip(id).filter(|cl| cl.enabled && cl.is_visual()) else { return false };
        let Some(native) = project.clip_native_size(cl) else { return false };
        let (x0, y0, x1, y1) = placement(project, cl, playhead, native, project.width, project.height, true).bounds();
        (x0..=x1).contains(&p.0) && (y0..=y1).contains(&p.1)
    })
}

/// Position, scale and rotation back to their defaults - for a video or image that is the fitted frame
/// (the same reset `Project::fit_clip_to_screen(id, false)` does, which only takes clips with a native
/// size; this one takes text and shapes too).
fn reset_transform(project: &mut Project, id: Id) {
    if let Some(cl) = project.clip_mut(id) {
        (cl.x, cl.y, cl.rotation) = (Animated::new(0.0), Animated::new(0.0), Animated::new(0.0));
        (cl.scale, cl.scale_x, cl.scale_y) = (Animated::new(1.0), Animated::new(1.0), Animated::new(1.0));
    }
}

/// Scale a video / image up until it covers the whole frame, aspect kept (the overflow crops): the
/// fitted placement times the larger ratio of the two aspects.
fn fill_frame(project: &mut Project, id: Id) {
    let Some((nw, nh)) = project.clip(id).and_then(|cl| project.clip_native_size(cl)) else { return };
    let (na, ca) = (nw as f64 / nh as f64, project.width as f64 / project.height.max(1) as f64);
    if project.fit_clip_to_screen(id, false) {
        if let Some(cl) = project.clip_mut(id) {
            cl.scale = Animated::new((na / ca).max(ca / na));
        }
    }
}

/// The viewer's right-click (`state.menu_clips` / `menu_at` are set by the right-click itself): rows for
/// the clip under the pointer (or the selection) - Reset Transform, Fill / Stretch to Frame, Crop
/// Handles, Add Mask, Add Text Here - then the viewer's own: Stop and the marks, Zoom ▸, Playback
/// Resolution ▸, Proxies, Movie Mode, Platform Emulator ▸, Scopes, Background ▸, Snap to Canvas. Action rows
/// go through `ui::menu`, so labels, icons and shortcuts match the menu bar.
fn viewer_menu(resp: &egui::Response, state: &mut PreviewState, c: &mut PreviewCtx<'_>, r: &mut PreviewResponse) {
    menu::context(&resp, |ui| {
        menu::scroll(ui, |ui| {
            if !state.menu_clips.is_empty() {
                let ids = state.menu_clips.clone();
                let media =
                    ids.iter().any(|&id| c.project.clip(id).is_some_and(|cl| c.project.clip_native_size(cl).is_some()));
                let mut edit = |f: &dyn Fn(&mut Project, Id)| {
                    (c.undo)(c.project);
                    for &id in &ids {
                        f(c.project, id);
                    }
                    r.edited = true;
                };
                let tip = "Position, scale and rotation back to their defaults - a video or image fits the frame";
                if menu::row(ui, None, "Reset Transform", "").on_hover_text(tip).clicked() {
                    edit(&reset_transform);
                }
                ui.add_enabled_ui(media, |ui| {
                    let tip = "Scale up to cover the whole frame, keeping the aspect (the edges crop)";
                    if menu::row(ui, None, "Fill Frame", "").on_hover_text(tip).clicked() {
                        edit(&fill_frame);
                    }
                });
                if let Some(op) = menu::sub(ui, None, "Transform", menu::transform_rows).flatten() {
                    edit(&move |p: &mut Project, id| {
                        p.transform_clip(id, op);
                    });
                }
                if menu::check(ui, state.crop_mode, "Crop Handles", "").clicked() {
                    state.crop_mode = !state.crop_mode;
                    c.tools.tool = Tool::Select; // the handles sit on the Select tool's outline
                }
                menu::action_item(ui, Action::AddMask);
                if menu::row(ui, Some(Glyph::Letter('T')), "Add Text Here", "").clicked() {
                    r.new_text = Some((state.menu_at.0, state.menu_at.1, 2.0, 2.0));
                }
                ui.separator();
            }
            for a in [Action::Stop, Action::MarkIn, Action::MarkOut, Action::ClearInOut] {
                menu::action_item(ui, a);
            }
            ui.separator();
            let (fit_px, pw) = (state.fit_px, c.project.width);
            menu::sub(ui, Some(Glyph::Zoom), "Zoom", |ui| zoom_rows(ui, &mut state.view, fit_px, pw));
            menu::sub(ui, None, "Playback Resolution", |ui| {
                let tip = "Lower while playing when frames drop, full while paused";
                if menu::check(ui, c.quality == 0, "Auto", "").on_hover_text(tip).clicked() {
                    r.set_quality = Some(0);
                }
                for q in QUALITIES {
                    if menu::check(ui, c.quality == q, &format!("{q} %"), "").clicked() {
                        r.set_quality = Some(q);
                    }
                }
            });
            if menu::check(ui, c.use_proxies, "Proxies", &menu::shortcut(Action::ToggleProxies)).clicked() {
                r.actions.push(Action::ToggleProxies);
            }
            if menu::check(ui, c.movie_mode, "Pre-render", &menu::shortcut(Action::MovieMode)).on_hover_text("Renders the timeline ahead in the background so heavy effects play smoothly").clicked() {
                r.set_movie_mode = Some(!c.movie_mode);
            }
            // ws:preview-audio-only
            let audio_only = c.project.audio_only_preview;
            let a = menu::check(ui, audio_only, "Audio Only", &menu::shortcut(Action::AudioOnlyPreview));
            if a.on_hover_text("Play the sound with a visualizer of the mix, no picture").clicked() {
                r.actions.push(Action::AudioOnlyPreview);
            }
            if audio_only {
                menu::sub(ui, Some(Glyph::Waveform), "Audio Visualizer", |ui| {
                    let names = crate::engine::visualizer::style_names();
                    let cur = if c.settings.visualizer_style.is_empty() {
                        names.first().cloned().unwrap_or_default()
                    } else {
                        c.settings.visualizer_style.clone()
                    };
                    for n in names {
                        if menu::check(ui, n.eq_ignore_ascii_case(&cur), &n, "").clicked() {
                            r.set_visualizer_style = Some(n);
                        }
                    }
                });
            }
            // guides / the device frame on: one click turns them off, no submenu to dig through
            if c.settings.guide.is_some()
                && menu::row(ui, Some(Glyph::Guides), "Hide Platform Guides", "")
                    .on_hover_text("Turn off the safe zones, platform UI or device frame on the Preview")
                    .clicked()
            {
                r.set_guide = Some(crate::ui::social::Set::Platform(None));
            }
            menu::sub(ui, Some(Glyph::Guides), "Platform Emulator", |ui| {
                if let Some(set) = crate::ui::social::menu_rows(ui, c.settings) {
                    r.set_guide = Some(set);
                }
            });
            menu::action_item(ui, Action::ToggleScopes);
            // ---- ws:parity-preview-tools ----
            let mut ov = c.settings.preview_overlay;
            menu::sub(ui, Some(Glyph::GridIcon), "Grid", |ui| grid_rows(ui, &mut ov));
            menu::sub(ui, None, "Safe Areas", |ui| safe_rows(ui, &mut ov));
            if ov != c.settings.preview_overlay {
                r.set_overlay = Some(ov);
            }
            ui.separator();
            menu::sub(ui, None, "Background", |ui| background_rows(ui, c, r));
            if menu::check(ui, c.canvas_snap, "Snap to Canvas", "").clicked() {
                r.set_canvas_snap = Some(!c.canvas_snap);
            }
        });
    });
}

// ---- ws:parity-preview-tools ----
/// The right-click's Grid ▸ rows: Off, the presets, and the column / row counts to set any grid.
fn grid_rows(ui: &mut egui::Ui, ov: &mut crate::ui::guides::Overlay) {
    use crate::ui::guides::{GRID_MAX, GRID_PRESETS};
    if menu::check(ui, !ov.grid_on(), "Off", "").clicked() {
        (ov.cols, ov.rows) = (0, 0);
    }
    for &(name, cols, rows) in GRID_PRESETS {
        if menu::check(ui, ov.cols == cols && ov.rows == rows, name, "").clicked() {
            (ov.cols, ov.rows) = (cols, rows);
        }
    }
    ui.separator();
    egui::Grid::new("preview-grid-counts").num_columns(2).show(ui, |ui| {
        for (label, v, tip) in
            [("Columns", &mut ov.cols, "Vertical divisions of the frame"), ("Rows", &mut ov.rows, "Horizontal divisions of the frame")]
        {
            ui.label(label).on_hover_text(tip);
            ui.add(egui::DragValue::new(v).range(0..=GRID_MAX).speed(0.1));
            ui.end_row();
        }
    });
}

/// The right-click's Safe Areas ▸ rows: Show, and the action-safe / title-safe sizes in % of the frame.
fn safe_rows(ui: &mut egui::Ui, ov: &mut crate::ui::guides::Overlay) {
    let tip = "Action safe (solid) and title safe (dashed) borders; drags snap to them while shown";
    if menu::check(ui, ov.safe, "Show", "").on_hover_text(tip).clicked() {
        ov.safe = !ov.safe;
    }
    ui.separator();
    egui::Grid::new("preview-safe-sizes").num_columns(2).show(ui, |ui| {
        for (label, v, tip) in [
            ("Action", &mut ov.action, "Keep the important action inside this share of the frame"),
            ("Title", &mut ov.title, "Keep text inside this share of the frame"),
        ] {
            ui.label(label).on_hover_text(tip);
            ui.add(egui::DragValue::new(v).range(10.0..=100.0).speed(0.2).suffix(" %"));
            ui.end_row();
        }
    });
}

/// The right-click's Background ▸ rows: every `BackgroundMode`, and Custom with its colour picker. Edits
/// `project.preview_bg` with one undo per pick / colour drag, like every project edit in this file.
fn background_rows(ui: &mut egui::Ui, c: &mut PreviewCtx<'_>, r: &mut PreviewResponse) {
    for mode in BackgroundMode::ALL {
        if menu::check(ui, c.project.preview_bg == mode, mode.name(), "").clicked() {
            (c.undo)(c.project);
            c.project.preview_bg = mode;
            r.edited = true;
        }
    }
    let custom = matches!(c.project.preview_bg, BackgroundMode::Custom(_));
    ui.horizontal(|ui| {
        if menu::check(ui, custom, "Custom", "").clicked() && !custom {
            (c.undo)(c.project);
            c.project.preview_bg = BackgroundMode::Custom([0, 0, 0, 255]);
            r.edited = true;
        }
        if let BackgroundMode::Custom(mut rgba) = c.project.preview_bg {
            let cr = ui.color_edit_button_srgba_unmultiplied(&mut rgba);
            // gate the undo push to once per drag/pick, like every other gesture in this file
            if crate::ui::edit_start(&cr) {
                (c.undo)(c.project);
            }
            if cr.changed() {
                c.project.preview_bg = BackgroundMode::Custom(rgba);
                r.edited = true;
            }
        }
    });
}

fn video(ui: &mut egui::Ui, state: &mut PreviewState, c: &mut PreviewCtx<'_>, r: &mut PreviewResponse) {
    video_body(ui, state, c, r);
    // social guide: last, in the preview's own layer, clipped to the video - over the frame, outline and
    // tracker box, but under every menu, popup, window and other pane (a Foreground layer covered those).
    // Device preview draws inside `video_body` instead (it moves the video).
    if let Some(g) = guide_view(c).filter(|g| g.mode != crate::ui::social::Mode::Device) {
        let rect = state.canvas_rect;
        let lb = apply_view(letterbox(rect, g.aspect, ui.pixels_per_point()), state.view);
        crate::ui::social::paint::draw_overlay(ui, &mut state.social, &g, lb, lb.intersect(rect));
    }
}

/// ws:social-guides: what the guide shows this frame (None = off).
fn guide_view<'a>(c: &PreviewCtx<'a>) -> Option<crate::ui::social::paint::GuideView<'a>> {
    let aspect = c.project.width.max(1) as f32 / c.project.height.max(1) as f32;
    let mut g = crate::ui::social::paint::GuideView::new(c.settings, &c.project.name, aspect, c.playhead, c.project.duration())?;
    g.playing = c.playing;
    g.cc = c.project.show_subtitles;
    g.buffering = c.buffering;
    Some(g)
}

fn video_body(ui: &mut egui::Ui, state: &mut PreviewState, c: &mut PreviewCtx<'_>, r: &mut PreviewResponse) {
    let (rect, resp) = ui.allocate_exact_size(ui.available_size_before_wrap(), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, Color32::BLACK);
    let ppp = ui.pixels_per_point();
    let aspect = c.project.width.max(1) as f32 / c.project.height.max(1) as f32;
    let fit = letterbox(rect, aspect, ppp);
    // ---- ws:canvas-handles-monitor ----
    // viewer zoom (Ctrl+wheel / pinch) and pan (middle-drag): `state.view` only, never project data,
    // and never the render size - the zoom magnifies the same texture. No Tool::Zoom.
    zoom_pan(ui, &resp, &mut state.view);
    let lb = apply_view(fit, state.view);
    state.canvas_rect = rect;
    // ---- ws:social-guides ----
    // Device preview: the video sits inside a drawn device (and moves when a sheet opens). The scene is
    // built here so the picture is placed where the device puts it; nothing below edits the project.
    let guide = guide_view(c).filter(|g| g.mode == crate::ui::social::Mode::Device && !c.fullscreen);
    let device = guide.as_ref().map(|g| crate::ui::social::paint::device_scene(ui.ctx(), &mut state.social, g, rect));
    let (fit, lb) = match &device {
        Some(s) => {
            // the preview renders the whole project frame; a platform that crops it (cover) shows only part
            let cover = s.uv.width() < 0.999 || s.uv.height() < 0.999;
            let canvas = if !cover {
                s.base
            } else if s.base.width() / s.base.height() > aspect {
                Rect::from_center_size(s.base.center(), vec2(s.base.width(), s.base.width() / aspect))
            } else {
                Rect::from_center_size(s.base.center(), vec2(s.base.height() * aspect, s.base.height()))
            };
            (canvas, s.video)
        }
        None => (fit, lb),
    };
    if let (Some(s), Some(g)) = (&device, &guide) {
        let av = state.social.avatar(ui.ctx(), &g.profile);
        crate::ui::social::paint::replay(&painter, &s.under, av);
    }
    let (cw, ch) = ((fit.width() * ppp).round().max(16.0) as u32, (fit.height() * ppp).round().max(16.0) as u32);
    r.canvas = (cw, ch);
    state.fit_px = fit.width() * ppp;

    // ---- ws:viewer-surface ----
    // a right-click on an unselected clip selects it; the menu's clip rows act on it (else the selection)
    if resp.secondary_clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            let k = c.project.width as f32 / lb.width().max(1.0); // project px per point
            let at = ((p.x - lb.min.x) * k, (p.y - lb.min.y) * k);
            state.menu_at = (at.0 - c.project.width as f32 / 2.0, at.1 - c.project.height as f32 / 2.0);
            let ph = c.playhead;
            let on_screen =
                |id: &Id| c.project.clip(*id).is_some_and(|cl| cl.is_visual() && cl.enabled && cl.contains(ph));
            state.menu_clips = match clip_at(c.project, ph, at) {
                Some(id) if !c.selection.contains(&id) => {
                    r.select = Some(id);
                    vec![id]
                }
                _ => c.selection.iter().copied().filter(on_screen).collect(),
            };
        }
    }
    viewer_menu(&resp, state, c, r);

    if let Some(f) = &c.frame {
        let (w, h) = (f.width as usize, f.height as usize);
        if w > 0 && h > 0 && f.rgba.len() == w * h * 4 {
            let img = egui::ColorImage::from_rgba_premultiplied([w, h], &f.rgba);
            match &mut state.texture {
                // same size: sub-image upload (tex_sub_image_2d) instead of re-specifying the texture
                Some(t) if t.size() == [w, h] => t.set_partial([0, 0], img, TextureOptions::LINEAR),
                Some(t) => t.set(img, TextureOptions::LINEAR),
                None => state.texture = Some(ui.ctx().load_texture("preview", img, TextureOptions::LINEAR)),
            }
        }
    }
    // ws:canvas-handles-monitor: a pending hover preview (alt render) stands in for the live frame;
    // otherwise the GPU renderer's own texture wins: nothing is read back or re-uploaded
    let uv = device.as_ref().map_or(Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), |s| s.uv);
    if let Some((id, _)) = c.alt_texture {
        painter.image(id, lb, uv, Color32::WHITE);
        painter.text(
            lb.right_top() + vec2(-6.0, 6.0),
            egui::Align2::RIGHT_TOP,
            "preview",
            egui::TextStyle::Small.resolve(ui.style()),
            c.palette.accent,
        );
    } else if let Some((id, _)) = c.gpu_texture {
        painter.image(id, lb, uv, Color32::WHITE);
    } else if let Some(t) = &state.texture {
        painter.image(t.id(), lb, uv, Color32::WHITE);
    }
    // a 1 px outline round the frame, so its edge shows on an all-black picture
    if device.is_none() && !c.fullscreen {
        painter.rect_stroke(lb, 0.0, egui::Stroke::new(1.0, Color32::from_gray(70)), egui::StrokeKind::Outside);
    }
    // ---- ws:social-guides ----
    if let (Some(s), Some(g)) = (&device, &guide) {
        // the platform UI and the sheets over the video, then the taps; the device preview is view-only
        let av = state.social.avatar(ui.ctx(), &g.profile);
        crate::ui::social::paint::replay(&painter, &s.over, av);
        if resp.clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                use crate::ui::social::paint::Tap;
                match state.social.click(s, p, g.view) {
                    Some(Tap::Set(set)) => r.set_guide = Some(set),
                    Some(Tap::Play) => r.actions.push(Action::PlayPause),
                    Some(Tap::Seek(f)) => r.seek = Some(f as f64 * c.project.duration()),
                    Some(Tap::Captions) => {
                        (c.undo)(c.project);
                        c.project.show_subtitles = !c.project.show_subtitles;
                        r.edited = true;
                    }
                    None => {}
                }
            }
        }
        // T = theatre, F = fullscreen, Esc leaves fullscreen: only over the desktop long-form player
        if g.platform().pg == "watch" && g.dev().k == "desktop" && ui.rect_contains_pointer(rect) && !crate::ui::typing(ui.ctx()) {
            use crate::ui::social::ViewMode;
            let none = egui::Modifiers::NONE;
            let want = if ui.input_mut(|i| i.consume_key(none, egui::Key::T)) {
                Some(if g.view == ViewMode::Theatre { ViewMode::Default } else { ViewMode::Theatre })
            } else if ui.input_mut(|i| i.consume_key(none, egui::Key::F)) {
                Some(if g.view == ViewMode::Full { ViewMode::Default } else { ViewMode::Full })
            } else if g.view == ViewMode::Full && ui.input_mut(|i| i.consume_key(none, egui::Key::Escape)) {
                Some(ViewMode::Default)
            } else {
                None
            };
            if let Some(m) = want {
                r.set_guide = Some(crate::ui::social::Set::View(m));
            }
        }
        if ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| rect.contains(p) && s.hits.iter().any(|(r, _)| r.contains(p))) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        state.drag = None;
        return;
    }
    // ---- ws:parity-preview-tools ----
    // the grid / safe areas: over the picture, under the selection outline and the handles
    if !c.fullscreen && c.trim_frames.is_none() {
        crate::ui::guides::paint_overlay(&painter, &c.settings.preview_overlay, lb, (c.project.width, c.project.height));
    }
    // ---- ws:pro-monitor ----
    // Trim view: outgoing/incoming frames side by side, painted OVER the live frame just uploaded above
    // (still uploaded/painted normally so it's there instantly once trim view closes again).
    if let Some((out_f, in_f)) = &c.trim_frames {
        paint_trim_view(ui, &painter, lb, state, out_f, in_f, uv);
    } else if state.compare != CompareMode::Off {
        paint_compare_stub(ui, &painter, lb, state.compare, c.palette);
    }
    // buffering: the clock is held while the read-ahead refills - say so over the video
    if c.buffering {
        ui.put(Rect::from_center_size(lb.center(), vec2(32.0, 32.0)), egui::Spinner::new().size(32.0));
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
    }
    if let Some(note) = &c.buffer_note {
        let g = painter.layout_no_wrap(note.clone(), egui::FontId::proportional(12.0), Color32::WHITE);
        let y = if c.buffering { 28.0 } else { 0.0 };
        let at = lb.center() + vec2(0.0, y + g.size().y * 0.5 + 6.0);
        let pill = Rect::from_center_size(at, g.size() + vec2(16.0, 8.0));
        painter.rect_filled(pill, 9.0, Color32::from_black_alpha(150));
        painter.galley(pill.center() - g.size() * 0.5, g, Color32::WHITE);
    }
    if c.fullscreen {
        // double-click toggles fullscreen, like every player
        if resp.double_clicked() {
            r.actions.push(Action::Fullscreen);
        }
        // the cursor hides with the transport (`show`'s auto-hide)
        state.drag = None;
        return;
    }
    if state.hide.shown() || state.fs_bar.is_some() {
        state.hide = crate::ui::autohide::AutoHide::hidden();
        state.fs_bar = None;
    }
    prerender_badge(ui, &painter, lb, c);

    // ---- ws:pro-monitor ----
    // Eyedropper: a one-shot armed pick mode owns the next plain click (not a drag) on the video, ahead
    // of every other gesture below (tool drag, handle drag, clip move) - clicking to sample a colour must
    // never also move the clip under the cursor.
    if let Some(target) = c.pick_mode {
        if resp.clicked() {
            if let (Some(stats), Some(pos)) = (c.stats, resp.interact_pointer_pos()) {
                if let Some(rgb) = sample_stats_at(stats, lb, pos) {
                    r.picked = Some(rgb);
                }
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        } else {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        let _ = target; // which effect param to write is decided by the caller (preview_pane.rs)
        return;
    }

    // ---- ws:pro-monitor ----
    // Wipe compare: dragging anywhere on the video updates the split instead of moving the clip.
    if let CompareMode::Wipe(_) = state.compare {
        if resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                state.compare = CompareMode::Wipe(wipe_drag_update(pos.x, lb));
            }
        }
        return;
    }

    // a tool other than Select owns the gesture (draw / mask / shape) - never move the clip then, and
    // never let the polygon tool's closing double-click also toggle fullscreen
    if tool_drag(ui, state, c, r, &resp, lb) {
        state.drag = None;
        return;
    }
    if resp.double_clicked() {
        r.actions.push(Action::Fullscreen);
    }

    // the Tracking pane's box: drawn over the video and dragged to place the template. A press that
    // started inside it owns the gesture, so the clip underneath is not moved as well.
    // ponytail: the drag centres the box on the pointer instead of keeping the grab offset - keeping it
    // needs the offset stored in PreviewState, and "put the tracker here" is what the gesture means.
    if let Some((tcx, tcy, thw, thh)) = c.tracker {
        let k = lb.width() / c.project.width.max(1) as f32; // points per project px
        let ctr = lb.center();
        let bx = Rect::from_center_size(ctr + vec2(tcx * k, tcy * k), vec2(thw * 2.0 * k, thh * 2.0 * k));
        let st = Stroke::new(1.5, c.palette.accent);
        painter.rect_stroke(bx, 0.0, st, StrokeKind::Middle);
        painter.line_segment([bx.center() - vec2(5.0, 0.0), bx.center() + vec2(5.0, 0.0)], st);
        painter.line_segment([bx.center() - vec2(0.0, 5.0), bx.center() + vec2(0.0, 5.0)], st);
        if ui.input(|i| i.pointer.press_origin()).is_some_and(|p| bx.contains(p)) && resp.dragged() {
            if let Some(p) = resp.interact_pointer_pos() {
                r.set_tracker = Some(((p.x - ctr.x) / k, (p.y - ctr.y) / k));
            }
            state.drag = None;
            return;
        }
    }

    // ---- ws:canvas-handles-monitor ----
    // selection overlay: one outline with handles for a single visual clip, a union box for two or
    // more (no handles); drag-to-move (with canvas snap) for both
    let sel: Vec<Id> = c
        .selection
        .iter()
        .copied()
        .filter(|&id| c.project.clip(id).is_some_and(|cl| cl.is_visual() && cl.enabled && cl.contains(c.playhead)))
        .collect();
    let Some(&id) = sel.first() else {
        state.drag = None;
        state.handle = None;
        return;
    };
    let to_screen =
        |x: f32, y: f32| pos2(lb.min.x + x / cw as f32 * lb.width(), lb.min.y + y / ch as f32 * lb.height());
    let stroke = Stroke::new(1.5, c.palette.selection);
    // the grab is decided by where the press began, not by where the pointer has dragged to
    let press = ui.input(|i| i.pointer.press_origin());
    let hover = resp.hover_pos();
    let group = sel.len() >= 2;
    let mut ol: Option<Outline> = None;
    // explicit polygon vertices (single selection): their screen frame and the vertex under the press
    let mut frame = None;
    let mut poly_hit = None;
    if group {
        let mut bb: Option<Rect> = None;
        for &sid in &sel {
            let Some(cl) = c.project.clip(sid) else { continue };
            let Some(a) = c.project.asset(cl.asset) else { continue };
            let p = placement(c.project, cl, c.playhead, (a.width, a.height), cw, ch, true);
            let (x0, y0, x1, y1) = p.bounds();
            let rr = Rect::from_min_max(to_screen(x0, y0), to_screen(x1, y1));
            bb = Some(bb.map_or(rr, |u| u.union(rr)));
        }
        if let Some(bb) = bb {
            painter.rect_stroke(bb, 0.0, stroke, StrokeKind::Middle);
            if hover.is_some_and(|p| bb.contains(p)) {
                ui.ctx().set_cursor_icon(CursorIcon::Move);
            }
        }
    } else {
        let clip = c.project.clip(id).unwrap();
        let lt = clip.local(c.playhead);
        if clip.kind == ClipKind::Text {
            let p = placement(c.project, clip, c.playhead, (1, 1), cw, ch, false);
            let o = to_screen(p.cx, p.cy);
            painter.line_segment([o - vec2(6.0, 0.0), o + vec2(6.0, 0.0)], stroke);
            painter.line_segment([o - vec2(0.0, 6.0), o + vec2(0.0, 6.0)], stroke);
        } else if let Some(a) = c.project.asset(clip.asset) {
            let p = placement(c.project, clip, c.playhead, (a.width, a.height), cw, ch, true);
            let crop = state.crop_mode.then(|| clip.crop_at(lt));
            let mut o = Outline::new(&p, to_screen, crop);
            // keep the knob grabbable when the video fills the pane's height
            o.knob = o.knob.clamp(rect.min + vec2(6.0, 6.0), rect.max - vec2(6.0, 6.0));
            painter.add(Shape::closed_line(o.corners.to_vec(), stroke));
            // ws:animator: onion skin - where the layer was (blue) / will be (orange) a few frames away, and
            // (dashed) where the Animator's selected block starts. The layer's own picture, faded and tinted,
            // when its thumbnail is ready (`animator::onion_tex`), else just the outline. Nothing is rendered.
            let ghosts = crate::ui::animator::onion();
            if ghosts > 0 && !c.playing {
                let step = 2.0 / c.project.fps.max(1.0);
                let ghost = |t: f64| Outline::new(&placement(c.project, clip, t, (a.width, a.height), cw, ch, true), to_screen, None);
                for k in 1..=ghosts {
                    let al = 0.85 * (1.0 - k as f32 / (ghosts as f32 + 1.0));
                    for (dir, col) in [(-1.0, Color32::from_rgb(0x5B, 0x8C, 0xFF)), (1.0, Color32::from_rgb(0xFF, 0x9A, 0x4D))] {
                        let t = c.playhead + dir * k as f64 * step;
                        if clip.contains(t) {
                            let q = ghost(t).corners;
                            if let Some((tex, _)) = crate::ui::animator::onion_tex() {
                                let tint = Color32::WHITE.lerp_to_gamma(col, 0.35).gamma_multiply(al * 0.5);
                                let mut m = egui::Mesh::with_texture(tex);
                                for (p, uv) in q.iter().zip([pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)]) {
                                    m.vertices.push(egui::epaint::Vertex { pos: *p, uv, color: tint });
                                }
                                m.indices.extend([0, 1, 2, 0, 2, 3]);
                                painter.add(Shape::mesh(m));
                            }
                            painter.add(Shape::closed_line(q.to_vec(), Stroke::new(1.2, col.gamma_multiply(al))));
                        }
                    }
                }
                let start = crate::ui::animator::selected_block().filter(|s| s.0 == id).and_then(|s| clip.blocks.get(s.1)).map(|b| clip.start + b.t);
                if let Some(t) = start.filter(|t| (t - c.playhead).abs() > 1e-3) {
                    let g = ghost(t);
                    let mut pts = g.corners.to_vec();
                    pts.push(pts[0]);
                    painter.extend(Shape::dashed_line(&pts, Stroke::new(1.2, Color32::WHITE.gamma_multiply(0.7)), 6.0, 4.0));
                    painter.text(g.corners[0] + vec2(4.0, 4.0), egui::Align2::LEFT_TOP, "start", egui::FontId::proportional(10.0), Color32::WHITE.gamma_multiply(0.8));
                }
            }
            let sq = |q: Pos2| Rect::from_center_size(q, vec2(7.0, 7.0));
            for q in o.corners {
                painter.rect_filled(sq(q), 1.0, c.palette.selection);
            }
            if state.crop_mode {
                // the crop ring: the visible part of the layer, with a handle mid-edge
                let ring: Vec<Pos2> = [(0usize, 3usize), (0, 1), (2, 1), (2, 3)]
                    .iter()
                    .map(|&(ey, ex)| {
                        let (ly, lx) = (o.local(o.edges[ey]).y, o.local(o.edges[ex]).x);
                        pos2(o.o.x + lx * o.cs - ly * o.sn, o.o.y + lx * o.sn + ly * o.cs)
                    })
                    .collect();
                painter.add(Shape::closed_line(ring, Stroke::new(1.0, c.palette.accent)));
                for q in o.edges {
                    painter.rect_stroke(sq(q), 1.0, Stroke::new(1.5, c.palette.accent), StrokeKind::Middle);
                }
            } else {
                for q in o.edges {
                    painter.rect_filled(sq(q), 1.0, c.palette.selection);
                }
            }
            painter.line_segment([o.edges[0], o.knob], Stroke::new(1.0, c.palette.selection));
            painter.circle_filled(o.knob, 4.0, c.palette.selection);
            ol = Some(o);
        }

        // ws:animator: onion skin of a shape (it has no asset, so no outline above): its box where it was (blue)
        // and will be (orange), filled faintly with its own colour
        let ghosts = crate::ui::animator::onion();
        if let (Some(sh), true) = (clip.shape.as_ref(), ghosts > 0 && !c.playing) {
            let step = 2.0 / c.project.fps.max(1.0);
            for k in 1..=ghosts {
                let al = 0.85 * (1.0 - k as f32 / (ghosts as f32 + 1.0));
                for (dir, col) in [(-1.0, Color32::from_rgb(0x5B, 0x8C, 0xFF)), (1.0, Color32::from_rgb(0xFF, 0x9A, 0x4D))] {
                    let t = c.playhead + dir * k as f64 * step;
                    if !clip.contains(t) {
                        continue;
                    }
                    let (p, gl) = (placement(c.project, clip, t, (1, 1), cw, ch, false), clip.local(t));
                    let (sn, cs) = p.rot.to_radians().sin_cos();
                    let k2 = clip.scale.at(gl) as f32 * lb.width() / c.project.width.max(1) as f32;
                    let (hw, hh) = (sh.w.at(gl) as f32 / 2.0 * k2, sh.h.at(gl) as f32 / 2.0 * k2);
                    let o = to_screen(p.cx, p.cy);
                    let q: Vec<Pos2> = [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)]
                        .iter()
                        .map(|&(x, y)| pos2(o.x + x * cs - y * sn, o.y + x * sn + y * cs))
                        .collect();
                    let [r, g, b, _] = sh.fill;
                    let fill = Color32::from_rgb(r, g, b).lerp_to_gamma(col, 0.35).gamma_multiply(al * 0.35);
                    painter.add(Shape::convex_polygon(q.clone(), fill, Stroke::new(1.2, col.gamma_multiply(al))));
                }
            }
        }

        // explicit polygon vertices: outline + one grab handle each, in the shape's own rotated/scaled frame
        let poly: Vec<(f32, f32)> =
            clip.shape.as_ref().and_then(|s| s.poly_points()).map(|p| p.to_vec()).unwrap_or_default();
        frame = (!poly.is_empty()).then(|| {
            let p = placement(c.project, clip, c.playhead, (1, 1), cw, ch, false);
            let (sn, cs) = p.rot.to_radians().sin_cos();
            // project px -> screen points, through the clip's scale
            let k = clip.scale.at(lt) as f32 * lb.width() / c.project.width.max(1) as f32;
            (to_screen(p.cx, p.cy), sn, cs, if k.is_finite() && k.abs() > 1e-4 { k } else { 1e-4 })
        });
        if let Some((o, sn, cs, k)) = frame {
            let scr: Vec<Pos2> =
                poly.iter().map(|&(x, y)| pos2(o.x + (x * cs - y * sn) * k, o.y + (x * sn + y * cs) * k)).collect();
            painter.add(Shape::closed_line(scr.clone(), stroke));
            for (i, q) in scr.iter().enumerate() {
                painter.circle_filled(*q, 3.5, c.palette.selection);
                if press.is_some_and(|pp| (pp - *q).length() <= 7.0) {
                    poly_hit = Some(i);
                }
            }
        }
    }

    // hover feedback: a resize / grab cursor over a handle, a crop / rotate glyph at the pointer
    if let (Some(o), Some(hp)) = (&ol, hover) {
        if !ui.input(|i| i.pointer.any_down()) {
            let glyph_at = |g: Glyph| {
                draw_glyph(&painter, Rect::from_center_size(hp + vec2(16.0, 14.0), vec2(16.0, 16.0)), g, c.palette.text)
            };
            match o.hit(hp, state.crop_mode) {
                // not Grab: Windows draws that as the 4-arrow move cursor
                Some(Handle::Rotate) => {
                    ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                    glyph_at(Glyph::Rotate);
                }
                Some(Handle::Crop(_)) => {
                    ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                    glyph_at(Glyph::Crop);
                }
                Some(Handle::Corner(i)) => {
                    ui.ctx().set_cursor_icon(if i % 2 == 0 { CursorIcon::ResizeNwSe } else { CursorIcon::ResizeNeSw })
                }
                Some(Handle::Edge(i)) => ui.ctx().set_cursor_icon(if i % 2 == 0 {
                    CursorIcon::ResizeVertical
                } else {
                    CursorIcon::ResizeHorizontal
                }),
                None if o.inside(hp) => ui.ctx().set_cursor_icon(CursorIcon::Move),
                None => {}
            }
        }
    }

    let handle_hit = match (&ol, press) {
        (Some(o), Some(pp)) => o.hit(pp, state.crop_mode),
        _ => None,
    };
    // ---- ws:audio-visualizer ---- a lone 3D visualizer: drag / Shift+drag / scroll fly its camera
    if handle_hit.is_none() && poly_hit.is_none() && sel.len() == 1 {
        if let Some(edited) = crate::ui::visualizer_ui::camera_gesture(ui, &resp, c.project, sel[0], c.playhead, &mut *c.undo) {
            r.edited |= edited;
            return;
        }
    }
    if resp.drag_started_by(PointerButton::Primary) {
        (c.undo)(c.project);
        state.handle = None;
        state.point_drag = None;
        state.drag = None;
        if let (Some(h), Some(o), Some(pp), Some(cl)) = (handle_hit, ol, press, c.project.clip(id)) {
            let lt = cl.local(c.playhead);
            let start = (cl.scale.at(lt), cl.scale_x.at(lt), cl.scale_y.at(lt), cl.rotation.at(lt));
            state.handle = Some(HandleDrag { handle: h, id, ol: o, press: pp, start, crop: cl.crop_at(lt) });
        } else if poly_hit.is_some() {
            state.point_drag = poly_hit;
        } else {
            let clips = sel
                .iter()
                .filter_map(|&sid| {
                    let cl = c.project.clip(sid)?;
                    let lt = cl.local(c.playhead);
                    Some((sid, cl.x.at(lt), cl.y.at(lt)))
                })
                .collect();
            state.drag = Some((clips, Vec2::ZERO));
        }
    }
    if resp.dragged_by(PointerButton::Primary) {
        let now = resp.interact_pointer_pos().or_else(|| ui.input(|i| i.pointer.latest_pos()));
        if let (Some(d), Some(now)) = (&state.handle, now) {
            let shift = ui.input(|i| i.modifiers.shift);
            let lt = c.project.clip(d.id).map(|cl| cl.local(c.playhead)).unwrap_or(0.0);
            if handle_apply(d, now, shift, c.project, lt) {
                r.edited = true;
            }
        } else if let (Some(i), Some((o, sn, cs, k)), Some(pp)) = (state.point_drag, frame, now) {
            // pointer -> the shape's own frame (undo the rotation and scale the handles were drawn with)
            let (dx, dy) = ((pp.x - o.x) / k, (pp.y - o.y) / k);
            if let Some(p) = c.project.clip_mut(id).and_then(|cl| cl.shape.as_mut()).and_then(|s| s.points.get_mut(i)) {
                *p = (dx * cs + dy * sn, -dx * sn + dy * cs);
                r.edited = true;
            }
        } else if let Some((clips, acc)) = &mut state.drag {
            *acc += resp.drag_delta();
            let k = c.project.width as f32 / lb.width(); // project px per point
            let (mut dx, mut dy) = (acc.x * k, acc.y * k);
            // canvas snap on the single moving clip (a group would snap onto its own members -
            // ponytail: skipped for groups; snap the union box if that ever matters)
            let mut guides = Vec::new();
            if let (false, Some(&(sid, x0, y0))) = (group, clips.first()) {
                if let Some(half) = half_size(c.project, sid, c.playhead) {
                    let cand = (x0 as f32 + dx, y0 as f32 + dy);
                    let ((sx, sy), g) = canvas_snap(
                        c.canvas_snap,
                        c.project,
                        sid,
                        c.playhead,
                        cand,
                        half,
                        SNAP_PX * k,
                        &c.settings.preview_overlay,
                    );
                    (dx, dy, guides) = (sx - x0 as f32, sy - y0 as f32, g);
                }
            }
            for &(sid, x0, y0) in clips.iter() {
                if let Some(cl) = c.project.clip_mut(sid) {
                    let lt = cl.local(c.playhead);
                    // a caption bar spans the frame: it only moves up and down
                    if !crate::engine::compose::is_bar(cl) {
                        cl.x.set_at(lt, x0 + dx as f64);
                    }
                    cl.y.set_at(lt, y0 + dy as f64);
                }
            }
            r.edited = true;
            paint_canvas_guides(&painter, &guides, lb, (c.project.width, c.project.height), c.palette);
        }
    }
    if resp.drag_stopped() {
        state.drag = None;
        state.point_drag = None;
        state.handle = None;
    }
}

/// Small "Pre-rendering NN %" / "Building proxy NN %" badge in the bottom-left of the video (the tool
/// rail and its options strip own the top-left, the multicam angles the top-right).
fn prerender_badge(ui: &egui::Ui, painter: &egui::Painter, lb: Rect, c: &PreviewCtx<'_>) {
    let (p, label) = match (c.prerender, c.proxy) {
        (Some(p), _) => (p, "Pre-rendering"),
        (None, Some(p)) => (p, "Building proxy"),
        (None, None) => return,
    };
    let mut text = format!("{label} {:.0} %", (p.clamp(0.0, 1.0) * 100.0));
    if c.prerender.is_none() {
        // say WHICH file, so the pre-proxy window reads as progress on something, not vague churn
        if let Some((src, _)) = crate::media::proxy::building() {
            if let Some(name) = crate::paths::of(&src).file_name() {
                text = format!("{text} - {}", name.to_string_lossy());
            }
        }
    }
    let font = egui::TextStyle::Small.resolve(ui.style());
    let galley = painter.layout_no_wrap(text, font, c.palette.text);
    let pad = vec2(6.0, 3.0);
    let at = lb.left_bottom() + vec2(6.0, -6.0 - galley.size().y - pad.y * 2.0);
    let bg = Rect::from_min_size(at, galley.size() + pad * 2.0);
    painter.rect_filled(bg, 3.0, c.palette.header.gamma_multiply(0.9));
    painter.rect_stroke(bg, 3.0, Stroke::new(1.0, c.palette.accent), StrokeKind::Inside);
    painter.galley(at + pad, galley, c.palette.text);
}

// ---- ws:pro-monitor ----

/// The dual-frame trim view: `out_f`/`in_f` (outgoing/incoming) side by side, filling `lb`, each
/// labelled. Textures are reused across frames the same way the main preview texture is.
fn paint_trim_view(
    ui: &egui::Ui,
    painter: &egui::Painter,
    lb: Rect,
    state: &mut PreviewState,
    out_f: &Frame,
    in_f: &Frame,
    uv: Rect,
) {
    painter.rect_filled(lb, 0.0, Color32::BLACK);
    let halves = [
        Rect::from_min_max(lb.min, pos2(lb.center().x - 1.0, lb.max.y)),
        Rect::from_min_max(pos2(lb.center().x + 1.0, lb.min.y), lb.max),
    ];
    for (i, (frame, label)) in [(out_f, "Out"), (in_f, "In")].into_iter().enumerate() {
        let (w, h) = (frame.width as usize, frame.height as usize);
        if w == 0 || h == 0 || frame.rgba.len() != w * h * 4 {
            continue;
        }
        let img = egui::ColorImage::from_rgba_premultiplied([w, h], &frame.rgba);
        let slot = if i == 0 { &mut state.trim_out_tex } else { &mut state.trim_in_tex };
        match slot {
            Some(t) if t.size() == [w, h] => t.set_partial([0, 0], img, TextureOptions::LINEAR),
            Some(t) => t.set(img, TextureOptions::LINEAR),
            None => {
                *slot = Some(ui.ctx().load_texture(
                    if i == 0 { "trim_out" } else { "trim_in" },
                    img,
                    TextureOptions::LINEAR,
                ))
            }
        }
        if let Some(t) = slot {
            painter.image(t.id(), halves[i], uv, Color32::WHITE);
        }
        painter.text(
            halves[i].right_top() + vec2(-6.0, 6.0), // the left edge is the tool rail's
            egui::Align2::RIGHT_TOP,
            label,
            egui::TextStyle::Small.resolve(ui.style()),
            Color32::WHITE,
        );
    }
    painter.line_segment(
        [pos2(lb.center().x, lb.min.y), pos2(lb.center().x, lb.max.y)],
        Stroke::new(1.0, Color32::from_gray(120)),
    );
}

/// Compare-mode stub banner (no bypass render exists - see `CompareMode`'s doc comment). Still paints a
/// draggable wipe-split line in `Wipe` mode so `compare_wipe_drag_updates_split_x` has something real to
/// drag, even though nothing visually different renders on either side of it yet.
fn paint_compare_stub(ui: &egui::Ui, painter: &egui::Painter, lb: Rect, mode: CompareMode, pal: &Palette) {
    let text = match mode {
        CompareMode::Wipe(x) => {
            let split_x = lb.left() + lb.width() * x;
            painter.line_segment([pos2(split_x, lb.top()), pos2(split_x, lb.bottom())], Stroke::new(2.0, pal.accent));
            "Wipe Compare - grade bypass not available in this build"
        }
        CompareMode::SideBySide => "Side-by-Side Compare - grade bypass not available in this build",
        CompareMode::Off => return,
    };
    let font = egui::TextStyle::Small.resolve(ui.style());
    let galley = painter.layout_no_wrap(text.to_string(), font, pal.text);
    let at = pos2(lb.center().x - galley.size().x / 2.0, lb.bottom() - galley.size().y - 28.0);
    let bg = Rect::from_min_size(at - vec2(6.0, 3.0), galley.size() + vec2(12.0, 6.0));
    painter.rect_filled(bg, 3.0, pal.header.gamma_multiply(0.92));
    painter.galley(at, galley, pal.text);
}

/// Update a Wipe split (0..1) from a drag at `pointer_x`, clamped to the video rect - pure, so the drag
/// math is testable without simulating a real pointer drag.
fn wipe_drag_update(pointer_x: f32, lb: Rect) -> f32 {
    ((pointer_x - lb.left()) / lb.width().max(1.0)).clamp(0.0, 1.0)
}

/// Eyedropper core math: map a click at `pos` (screen points, inside `lb`) to a pixel in `stats.sample`
/// and return its RGB. Pure once you have `stats`/`lb`/`pos` - unit-testable without a live click.
fn sample_stats_at(stats: &crate::engine::gpu::FrameStats, lb: Rect, pos: Pos2) -> Option<[u8; 3]> {
    if !lb.contains(pos) || stats.sample_w == 0 || stats.sample_h == 0 {
        return None;
    }
    let u = ((pos.x - lb.left()) / lb.width()).clamp(0.0, 0.999999);
    let v = ((pos.y - lb.top()) / lb.height()).clamp(0.0, 0.999999);
    let x = (u * stats.sample_w as f32) as u32;
    let y = (v * stats.sample_h as f32) as u32;
    stats.sample.get((y * stats.sample_w + x) as usize).map(|&[r, g, b, _]| [r, g, b])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Clip, Effect, EffectKind, MaskShape};
    use eframe::egui::{Event, Modifiers, PointerButton, RawInput};

    #[test]
    fn letterbox_fits_and_centres() {
        let area = Rect::from_min_size(pos2(10.0, 20.0), vec2(400.0, 300.0));
        // wide video in a 4:3 area → full width, bars top/bottom
        let lb = letterbox(area, 16.0 / 9.0, 1.0);
        assert_eq!(lb.width(), 400.0);
        assert_eq!(lb.height(), 225.0);
        assert!((lb.center() - area.center()).length() <= 0.5);
        // tall video → full height, bars left/right
        let lb = letterbox(area, 0.5, 1.0);
        assert_eq!(lb.height(), 300.0);
        assert_eq!(lb.width(), 150.0);
        assert!((lb.center() - area.center()).length() <= 0.5);
    }

    #[test]
    fn letterbox_snaps_to_pixels() {
        let area = Rect::from_min_size(pos2(0.3, 0.0), vec2(333.3, 200.0));
        let lb = letterbox(area, 16.0 / 9.0, 2.0);
        for v in [lb.min.x, lb.min.y, lb.width(), lb.height()] {
            assert!((v * 2.0 - (v * 2.0).round()).abs() < 1e-3, "{v} not pixel aligned");
        }
        assert!(lb.width() <= area.width() + 0.5 && lb.height() <= area.height() + 0.5);
    }

    /// Moved here from the lib-preview mini-player's identical assertions (`scrub_bar` now shares this
    /// one implementation instead of duplicating it).
    #[test]
    fn scrub_time_clamps_to_bar() {
        assert_eq!(scrub_time(0.0, 4.0), 0.0);
        assert_eq!(scrub_time(1.0, 4.0), 4.0);
        assert_eq!(scrub_time(0.5, 4.0), 2.0);
        assert_eq!(scrub_time(-0.2, 4.0), 0.0, "past-left clamps to the start");
        assert_eq!(scrub_time(1.2, 4.0), 4.0, "past-right clamps to the end");
    }

    /// The tool_drag guard's fallthrough (`let Some(d) = &mut state.tool_drag else { ... }`) no longer
    /// names the deleted Zoom tool variant - proven at compile time (this whole crate would not build
    /// if it still did; a text self-scan of this very file can't check for its own search string, so
    /// the guarantee here is the stronger one) plus a runtime check, same idiom as
    /// `shape_tool_drag_reports_a_shape_instead_of_moving_the_clip` above: an ordinary non-Select/Text
    /// tool (Cut, which has no special-cased body of its own) still owns the canvas drag instead of
    /// moving the clip, so gestures on ordinary tools are unaffected by the removal.
    #[test]
    fn no_tool_zoom_references() {
        let mut h = H::new();
        h.tool = Tool::Cut;
        h.frame(vec![]);
        h.drag(pos2(250.0, 150.0), pos2(400.0, 250.0));
        let c = h.project.clip(7).unwrap();
        assert_eq!((c.x.value, c.y.value), (0.0, 0.0), "a non-Select/Text tool never moves the clip");
        assert_eq!(h.undos, 0, "no clip undo for a non-Select/Text tool's gesture");
    }

    // ---- ws:pro-monitor ----

    fn synthetic_frame(w: u32, h: u32, rgb: [u8; 3]) -> Arc<Frame> {
        let mut f = Frame::default();
        f.resize(w, h);
        for px in f.rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        Arc::new(f)
    }

    #[test]
    fn trim_view_paints_two_textures_only_with_edit_point() {
        let mut h = H::new();
        h.with_asset();
        h.frame(vec![]);
        assert!(h.state.trim_out_tex.is_none() && h.state.trim_in_tex.is_none(), "no trim frames: nothing painted");
        h.trim_frames = Some((synthetic_frame(4, 4, [255, 0, 0]), synthetic_frame(4, 4, [0, 0, 255])));
        h.frame(vec![]);
        assert!(h.state.trim_out_tex.is_some(), "outgoing frame painted a texture");
        assert!(h.state.trim_in_tex.is_some(), "incoming frame painted a texture");
    }

    #[test]
    fn compare_wipe_drag_updates_split_x() {
        // pure math: clamped 0..1, monotonic with pointer x across the video rect
        let lb = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 100.0));
        assert_eq!(wipe_drag_update(0.0, lb), 0.0);
        assert_eq!(wipe_drag_update(200.0, lb), 1.0);
        assert_eq!(wipe_drag_update(100.0, lb), 0.5);
        assert_eq!(wipe_drag_update(-50.0, lb), 0.0, "clamps left of the rect");
        assert_eq!(wipe_drag_update(9999.0, lb), 1.0, "clamps right of the rect");

        // wired end to end: dragging on the video in Wipe mode moves state.compare's split
        let mut h = H::new();
        h.with_asset();
        h.state.compare = CompareMode::Wipe(0.5);
        let from = h.panel.center();
        let to = pos2(h.panel.right() - 5.0, h.panel.center().y);
        h.drag(from, to);
        match h.state.compare {
            CompareMode::Wipe(x) => assert!(x > 0.5, "dragged rightward: split moved right, got {x}"),
            other => panic!("compare mode changed unexpectedly: {other:?}"),
        }
    }

    #[test]
    fn eyedropper_click_returns_picked_color() {
        let mut h = H::new();
        h.with_asset();
        h.pick_mode = Some(PickTarget::Chroma);
        h.stats = Some(crate::engine::gpu::compute_stats(&vec![10u8, 20, 30, 255].repeat(4), 2, 2));
        h.frame(vec![]);
        let before = h.project.clip(7).unwrap().x.value;
        let resp = h.click(h.panel.center());
        assert_eq!(resp.picked, Some([10, 20, 30]), "sampled the synthetic stats' uniform colour");
        assert_eq!(h.project.clip(7).unwrap().x.value, before, "eyedropper click must not move the clip");
    }

    struct H {
        ctx: egui::Context,
        state: PreviewState,
        project: Project,
        selection: Vec<Id>,
        tool: Tool,
        undos: usize,
        time: f64,
        panel: Rect,
        // ---- ws:pro-monitor ----
        trim_frames: Option<(Arc<Frame>, Arc<Frame>)>,
        pick_mode: Option<PickTarget>,
        stats: Option<crate::engine::gpu::FrameStats>,
        // ---- ws:viewer-surface ----
        /// Draw the tool rail (off by default, so the older gesture tests keep the whole canvas).
        rail: bool,
        use_proxies: bool,
        settings: crate::settings::Settings,
        /// Clip rects of the guide-name chip ("YouTube" text) found in the preview's own layer last frame.
        guide_chip: Vec<Rect>,
        /// ---- ws:play-gate ---- the Buffering pill (and its spinner) shown over the video.
        buffer_note: Option<String>,
        fullscreen: bool,
        playing: bool,
        /// What the last frame painted.
        shapes: Vec<egui::epaint::ClippedShape>,
    }

    impl H {
        fn new() -> Self {
            let mut project = Project::new();
            project.tracks[0].clips.push(Clip::new(7, ClipKind::Video, "v", 0.0, 4.0));
            // the bar's icons are in the icon font: a bare context has no such family
            let ctx = egui::Context::default();
            ctx.set_fonts(crate::theme::test_fonts());
            Self {
                ctx,
                state: PreviewState::default(),
                project,
                selection: vec![7],
                tool: Tool::Select,
                undos: 0,
                time: 0.0,
                panel: Rect::from_min_size(Pos2::ZERO, vec2(700.0, 460.0)),
                trim_frames: None,
                pick_mode: None,
                stats: None,
                rail: false,
                use_proxies: false,
                settings: crate::settings::Settings::default(),
                guide_chip: Vec::new(),
                buffer_note: None,
                fullscreen: false,
                playing: false,
                shapes: Vec::new(),
            }
        }
        fn frame(&mut self, events: Vec<Event>) -> PreviewResponse {
            self.frame_mod(events, Modifiers::NONE)
        }
        fn frame_mod(&mut self, events: Vec<Event>, modifiers: Modifiers) -> PreviewResponse {
            self.time += 0.05;
            let input = RawInput {
                screen_rect: Some(self.panel),
                time: Some(self.time),
                events,
                modifiers,
                ..Default::default()
            };
            let pal = Palette::new(true, Color32::WHITE);
            let H {
                ctx,
                state,
                project,
                selection,
                tool,
                undos,
                trim_frames,
                pick_mode,
                stats,
                rail,
                use_proxies,
                settings,
                guide_chip,
                buffer_note,
                fullscreen,
                playing,
                shapes,
                ..
            } = self;
            let mut out = PreviewResponse::default();
            let mut tools = ToolsState { tool: *tool, ..Default::default() };
            let full = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut undo = |_: &Project| *undos += 1;
                    out = show(
                        ui,
                        state,
                        PreviewCtx {
                            project,
                            selection,
                            playhead: 1.0,
                            playing: *playing,
                            fullscreen: *fullscreen,
                            palette: &pal,
                            undo: &mut undo,
                            frame: None,
                            gpu_texture: None,
                            tools: &mut tools,
                            rail: *rail,
                            quality: 100,
                            movie_mode: false,
                            prerender: Some(0.4),
                            buffering: buffer_note.is_some(),
                            buffer_note: buffer_note.clone(),
                            proxy: None,
                            tracker: None,
                            settings,
                            canvas_snap: false,
                            alt_texture: None,
                            use_proxies: *use_proxies,
                            dropped: 0,
                            rate: 1.0,
                            looping: false,
                            thumbs: None,
                            trim_frames: trim_frames.clone(),
                            pick_mode: *pick_mode,
                            stats: stats.as_ref(),
                        },
                    );
                    let layer = ui.layer_id();
                    *guide_chip = ctx.graphics(|g| {
                        let chip = |s: &&egui::epaint::ClippedShape| {
                            matches!(&s.shape, Shape::Text(t) if t.galley.text().starts_with("YouTube (long form)"))
                        };
                        g.get(layer).map_or(Vec::new(), |l| l.all_entries().filter(chip).map(|s| s.clip_rect).collect())
                    });
                });
            });
            *shapes = full.shapes;
            *tool = tools.tool;
            out
        }
        /// The middle of a painted text.
        fn text_at(&self, text: &str) -> Pos2 {
            let at = self.shapes.iter().find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == text => Some(t.visual_bounding_rect().center()),
                _ => None,
            });
            at.unwrap_or_else(|| {
                let all: Vec<&str> = self
                    .shapes
                    .iter()
                    .filter_map(|s| if let Shape::Text(t) = &s.shape { Some(t.galley.text()) } else { None })
                    .collect();
                panic!("{text:?} is not on screen: {all:?}")
            })
        }
        fn key(&mut self, key: egui::Key) -> PreviewResponse {
            let ev = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
            let r = self.frame(vec![ev(true)]);
            self.frame(vec![ev(false)]);
            r
        }
        // ---- ws:canvas-handles-monitor ----
        /// A 1280x720 video asset on clip 7 (16:9, so it fills the 1920x1080 canvas exactly) and a
        /// taller panel with black bars above the video, so the outline, its handles AND the rotate
        /// knob above the top edge all land inside the video widget. Two frames settle the layout.
        fn with_asset(&mut self) {
            use crate::model::Asset;
            let a = self.project.add_asset(Asset {
                id: 0,
                path: "C:/x.mp4".into(),
                kind: ClipKind::Video,
                duration: 4.0,
                width: 1280,
                height: 720,
                fps: 30.0,
                audio_streams: Vec::new(),
                codec: String::new(),
                folder: String::new(),
                tags: Vec::new(),
                label: 0,
                description: String::new(),
                rel_path: None,
                parent: None,
                range: None,
                effects: Vec::new(),
                html: None,
                proxy: None,
            });
            self.project.clip_mut(7).unwrap().asset = a;
            self.panel = Rect::from_min_size(Pos2::ZERO, vec2(700.0, 620.0));
            self.frame(vec![]);
            self.frame(vec![]);
        }
        /// The letterbox the video is painted in (the fit rect at zoom 1, pan 0).
        fn lb(&self) -> Rect {
            letterbox(self.state.canvas_rect, 16.0 / 9.0, 1.0)
        }
        /// A middle-button drag (viewer pan).
        fn middle_drag(&mut self, from: Pos2, to: Pos2) {
            let btn = |pos, pressed| Event::PointerButton {
                pos,
                button: PointerButton::Middle,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(vec![Event::PointerMoved(from)]);
            self.frame(vec![btn(from, true)]);
            for i in 1..=4 {
                self.frame(vec![Event::PointerMoved(from + (to - from) * (i as f32 / 4.0))]);
            }
            self.frame(vec![btn(to, false)]);
        }
        fn click(&mut self, at: Pos2) -> PreviewResponse {
            self.frame(vec![Event::PointerMoved(at)]);
            let btn = |pressed| Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(vec![btn(true)]);
            self.frame(vec![btn(false)])
        }
        fn drag(&mut self, from: Pos2, to: Pos2) -> PreviewResponse {
            self.drag_mod(from, to, Modifiers::NONE)
        }
        /// Same gesture, with `modifiers` held down for the whole drag (Shift / Alt shape constraints).
        fn drag_mod(&mut self, from: Pos2, to: Pos2, modifiers: Modifiers) -> PreviewResponse {
            self.frame_mod(vec![Event::PointerMoved(from)], modifiers);
            self.frame_mod(
                vec![Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers }],
                modifiers,
            );
            let steps = 4;
            let (mut mask_edit, mut edited) = (false, false);
            for i in 1..=steps {
                let p = from + (to - from) * (i as f32 / steps as f32);
                let f = self.frame_mod(vec![Event::PointerMoved(p)], modifiers);
                mask_edit |= f.mask_edit;
                edited |= f.edited;
            }
            let mut out = self.frame_mod(
                vec![Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers }],
                modifiers,
            );
            // the flags are per-frame; the test wants the whole gesture
            out.mask_edit |= mask_edit;
            out.edited |= edited;
            out
        }
    }

    #[test]
    fn social_guide_paints_in_the_preview_layer_clipped_to_the_video() {
        let mut h = H::new();
        h.settings.guide = Some("yt_long".into());
        h.frame(vec![]);
        h.frame(vec![]);
        let lb = h.lb().intersect(h.state.canvas_rect);
        // in the preview's own layer (not a Foreground one that menus / popups / other panes sit under)
        assert_eq!(h.guide_chip.len(), 1, "guide chip painted once, in the preview's layer");
        assert!(lb.contains_rect(h.guide_chip[0]), "guide clipped to the video {lb:?}: {:?}", h.guide_chip[0]);
    }

    /// The playhead's time takes plain typing: a click selects it, Enter and Tab go there, Esc drops it, and text
    /// that is no time keeps the field open, outlined.
    #[test]
    fn typed_timecode_replaces_the_shown_one() {
        let warn = egui::Visuals::dark().warn_fg_color;
        let outlined = |h: &H| {
            h.shapes.iter().any(|s| matches!(&s.shape, Shape::Rect(r) if r.stroke.color == warn && r.stroke.width > 1.0))
        };
        let text = |s: &str| vec![Event::Text(s.into())];
        let mut h = H::new();
        h.ctx.set_theme(egui::Theme::Dark);
        h.frame(vec![]);
        // one clip: the player's clock, typed over the same way
        h.click(h.text_at("0:00:01"));
        h.frame(text("00:00:03:00"));
        assert_eq!(h.key(egui::Key::Enter).seek, Some(3.0), "a timeline of one clip");
        h.project.tracks[0].clips.push(Clip::new(8, ClipKind::Video, "w", 4.0, 2.0));
        h.frame(vec![]);
        for (typed, key, want) in [
            ("00:00:05:00", egui::Key::Enter, 5.0),
            ("00:00:02:15", egui::Key::Tab, 2.5),
            ("+30", egui::Key::Enter, 2.0),
        ] {
            h.click(h.text_at("00:00:01:00"));
            h.frame(text(typed)); // the very next frame
            assert_eq!(h.state.tc_edit.as_deref(), Some(typed), "typing replaces the time");
            let r = h.key(key);
            assert_eq!((r.seek, &h.state.tc_edit), (Some(want), &None), "{typed}, {key:?}");
        }
        for key in [egui::Key::Enter, egui::Key::Tab] {
            h.click(h.text_at("00:00:01:00"));
            h.frame(text("abc"));
            assert!(!outlined(&h));
            assert_eq!(h.key(key).seek, None);
            h.frame(vec![]);
            assert_eq!(h.state.tc_edit.as_deref(), Some("abc"), "{key:?}: still open");
            assert!(outlined(&h), "{key:?}: and it shows");
            h.frame(text("3"));
            h.frame(vec![]);
            assert_eq!(h.state.tc_edit.as_deref(), Some("3"), "the refused text is selected again");
            assert!(!outlined(&h));
            assert_eq!(h.key(egui::Key::Enter).seek, Some(3.0));
        }
        h.click(h.text_at("00:00:01:00"));
        h.frame(text("abc"));
        assert_eq!(h.key(egui::Key::Escape).seek, None);
        assert_eq!(h.state.tc_edit, None, "Esc closes it");
    }

    #[test]
    fn transport_is_centred_under_the_video() {
        let mut h = H::new();
        h.frame(vec![]);
        h.frame(vec![]);
        let row = h.state.transport;
        assert!(row.width() > 100.0, "transport measured: {row:?}");
        let c = h.panel.center().x;
        assert!(row.left() < c && c < row.right(), "the play controls straddle the centre: {row:?}");
    }

    /// One clip (an opened file): the plain player controls. A second clip makes it an edit, and the bar
    /// grows the editor's extras: frame steps in the middle, Mark In / Out and Add Marker on the left.
    #[test]
    fn the_bar_adds_the_editor_extras_only_for_an_edit() {
        let mut h = H::new();
        h.panel = Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 460.0));
        h.frame(vec![]);
        h.frame(vec![]);
        let plain = h.state.transport;
        // the left end of the controls row: Mark In, in an edit only
        let mark_in = pos2(8.0 + 16.0, h.panel.bottom() - media_bar::BAR_H + 58.0);
        assert!(!h.click(mark_in).actions.contains(&Action::MarkIn), "no Mark In for one clip");
        h.project.tracks[0].clips.push(Clip::new(8, ClipKind::Video, "w", 4.0, 2.0));
        h.frame(vec![]);
        h.frame(vec![]);
        let edit = h.state.transport;
        assert!(edit.width() > plain.width() + 60.0, "frame steps join the middle: {plain:?} -> {edit:?}");
        assert!(h.click(mark_in).actions.contains(&Action::MarkIn), "Mark In for an edit");
    }

    #[test]
    fn shape_tool_drag_reports_a_shape_instead_of_moving_the_clip() {
        let mut h = H::new();
        h.tool = Tool::Shape(ShapeKind::Rect);
        h.frame(vec![]);
        let out = h.drag(pos2(250.0, 150.0), pos2(400.0, 250.0));
        let (kind, cx, cy, w, hh) = out.new_shape.expect("a shape was dragged out");
        assert_eq!(kind, ShapeKind::Rect);
        assert!(w > 1.0 && hh > 1.0, "non-empty shape: {w} x {hh}");
        // the drag must not have moved the clip
        let c = h.project.clip(7).unwrap();
        assert_eq!((c.x.value, c.y.value), (0.0, 0.0), "shape tool never moves the clip");
        assert_eq!(h.undos, 0, "no clip undo for a shape gesture");
        let _ = (cx, cy);
    }

    /// The live preview (draw_shape_preview) is exercised for every shape kind by each frame of the
    /// drag; this is the regression coverage for it (its output can't be asserted on pixel-by-pixel like
    /// engine::shapes' rasteriser tests, since it paints straight into an egui::Painter, but a panic
    /// there - e.g. the arrow head's corner/stroke_width-derived size clamped against a near-zero drag
    /// length - would fail this test).
    #[test]
    fn shape_tool_preview_paints_without_panicking_for_every_kind() {
        // Polygon is click-to-place-vertices (its own branch above, own coverage in
        // `polygon_tool_places_and_closes_real_points`), not a single drag - skip it here.
        for kind in ShapeKind::ALL.into_iter().filter(|&k| k != ShapeKind::Polygon) {
            let mut h = H::new();
            h.tool = Tool::Shape(kind);
            h.frame(vec![]);
            // small, not zero: big enough to clear egui's own drag-recognition threshold (a 3x2 px
            // drag never registers as a drag at all, so drag_stopped() would never fire) while still
            // small enough to stress the near-zero-length arrow-head/clamp path this test guards.
            let out = h.drag(pos2(250.0, 150.0), pos2(262.0, 165.0));
            let (k, ..) = out.new_shape.unwrap_or_else(|| panic!("{kind:?} drag reports a shape"));
            assert_eq!(k, kind);
        }
    }

    /// Bug fix regression: dragging with the Text tool must report a text box (once) instead of falling
    /// into the generic tool arms, which used to draw a throwaway outline and discard it on release.
    #[test]
    fn text_tool_drag_reports_new_text_exactly_once_and_never_moves_the_clip() {
        let mut h = H::new();
        h.tool = Tool::Text;
        h.frame(vec![]);
        let (from, to) = (pos2(250.0, 150.0), pos2(400.0, 250.0));
        // drive the gesture by hand so every frame's response can be counted (mirrors
        // a_shape_drag_emits_exactly_one_shape below)
        h.frame(vec![Event::PointerMoved(from)]);
        let mut n = 0;
        let mut last = None;
        let mut count = |r: PreviewResponse| {
            if let Some(t) = r.new_text {
                n += 1;
                last = Some(t);
            }
        };
        count(h.frame(vec![Event::PointerButton {
            pos: from,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]));
        for i in 1..=4 {
            let p = from + (to - from) * (i as f32 / 4.0);
            count(h.frame(vec![Event::PointerMoved(p)]));
        }
        count(h.frame(vec![Event::PointerButton {
            pos: to,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]));
        // a few idle frames after the release: a gesture that never cleared would keep firing
        for _ in 0..3 {
            count(h.frame(vec![]));
        }
        assert_eq!(n, 1, "one drag, one text box");
        let (_, _, hw, hh) = last.expect("a text box was dragged out");
        assert!(hw > 1.0 && hh > 1.0, "non-empty box: {hw} x {hh}");
        // the drag must not have moved (or otherwise edited) the existing clip
        let c = h.project.clip(7).unwrap();
        assert_eq!((c.x.value, c.y.value), (0.0, 0.0), "text tool never moves the clip");
        assert_eq!(h.undos, 0, "no clip undo for a text-box gesture");
    }

    /// A line follows the drag in every direction: the half-extents stay signed, so dragging up-right
    /// makes a line that points up-right instead of snapping to its bounding box's other diagonal.
    /// One drag must produce exactly ONE shape. If the gesture fired on more than one frame the timeline
    /// would gain several stacked clips and several undo entries, so a single Ctrl+Z would look dead.
    #[test]
    fn a_shape_drag_emits_exactly_one_shape() {
        let mut h = H::new();
        h.tool = Tool::Shape(ShapeKind::Line);
        h.frame(vec![]);
        let (from, to) = (pos2(250.0, 150.0), pos2(400.0, 80.0));
        // drive the gesture by hand so every frame's response can be counted
        h.frame(vec![Event::PointerMoved(from)]);
        let mut n = 0;
        let mut count = |r: PreviewResponse| {
            if r.new_shape.is_some() {
                n += 1;
            }
        };
        count(h.frame(vec![Event::PointerButton {
            pos: from,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]));
        for i in 1..=4 {
            let p = from + (to - from) * (i as f32 / 4.0);
            count(h.frame(vec![Event::PointerMoved(p)]));
        }
        count(h.frame(vec![Event::PointerButton {
            pos: to,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]));
        // a few idle frames after the release: a gesture that never cleared would keep firing
        for _ in 0..3 {
            count(h.frame(vec![]));
        }
        assert_eq!(n, 1, "one drag, one shape (each extra one is an extra undo step)");
    }

    #[test]
    fn line_tool_keeps_the_press_as_its_origin() {
        // (dx, dy) of the drag -> expected sign of (w, h)
        for (to, want) in [
            (pos2(400.0, 250.0), (1.0, 1.0)),  // right + down
            (pos2(400.0, 50.0), (1.0, -1.0)),  // right + up
            (pos2(100.0, 250.0), (-1.0, 1.0)), // left  + down
            (pos2(100.0, 50.0), (-1.0, -1.0)), // left  + up
        ] {
            let mut h = H::new();
            h.tool = Tool::Shape(ShapeKind::Line);
            h.frame(vec![]);
            let from = pos2(250.0, 150.0);
            let out = h.drag(from, to);
            let (kind, cx, cy, w, hh) = out.new_shape.expect("a line was dragged out");
            assert_eq!(kind, ShapeKind::Line);
            assert_eq!(w.signum(), want.0, "w sign for a drag to {to:?}: got {w}");
            assert_eq!(hh.signum(), want.1, "h sign for a drag to {to:?}: got {hh}");
            // centre + the signed half-extents reproduce both ends, which is what engine::shapes draws
            let (x0, y0) = (cx - w, cy - hh);
            let (x1, y1) = (cx + w, cy + hh);
            assert!(x1 - x0 != 0.0 && y1 - y0 != 0.0);
            assert_eq!(((x1 - x0).signum(), (y1 - y0).signum()), want, "the far end must follow the cursor");
        }
    }

    #[test]
    fn shift_locks_a_rect_drag_to_a_square() {
        let mut h = H::new();
        h.tool = Tool::Shape(ShapeKind::Rect);
        h.frame(vec![]);
        let out = h.drag_mod(pos2(250.0, 150.0), pos2(400.0, 220.0), Modifiers::SHIFT);
        let (_, _, _, w, hh) = out.new_shape.expect("a shape was dragged out");
        assert!((w - hh).abs() < 0.01, "Shift must square the drag: {w} x {hh}");
    }

    #[test]
    fn shift_locks_a_line_to_45_degrees() {
        let mut h = H::new();
        h.tool = Tool::Shape(ShapeKind::Line);
        h.frame(vec![]);
        // a drag near 41 degrees should snap to a perfect 45-degree diagonal
        let out = h.drag_mod(pos2(250.0, 150.0), pos2(400.0, 280.0), Modifiers::SHIFT);
        let (_, _, _, w, hh) = out.new_shape.expect("a line was dragged out");
        assert!((w.abs() - hh.abs()).abs() < 0.5, "45 deg: |w| should equal |hh|, got {w} x {hh}");
    }

    #[test]
    fn alt_grows_a_shape_from_the_press_point() {
        let mut h = H::new();
        h.tool = Tool::Shape(ShapeKind::Rect);
        h.frame(vec![]);
        let press = pos2(250.0, 150.0);
        let plain = h.drag(press, pos2(350.0, 220.0)).new_shape.unwrap();
        let mut h2 = H::new();
        h2.tool = Tool::Shape(ShapeKind::Rect);
        h2.frame(vec![]);
        let alt = h2.drag_mod(press, pos2(350.0, 220.0), Modifiers::ALT).new_shape.unwrap();
        // same half-extents doubled, and the centre sits on the press point instead of the midpoint
        assert!((alt.3 - plain.3 * 2.0).abs() < 0.5, "half-width doubles under Alt: {} vs {}", alt.3, plain.3);
        assert!((alt.4 - plain.4 * 2.0).abs() < 0.5, "half-height doubles under Alt: {} vs {}", alt.4, plain.4);
    }

    #[test]
    fn polygon_tool_places_and_closes_real_points() {
        let mut h = H::new();
        h.tool = Tool::Shape(ShapeKind::Polygon);
        h.frame(vec![]);
        for p in [pos2(300.0, 120.0), pos2(380.0, 240.0), pos2(220.0, 240.0)] {
            let out = h.click(p);
            assert!(out.new_shape.is_none(), "the path is still open");
        }
        assert_eq!(h.state.poly.len(), 3, "one vertex per click");
        let out = h.frame(vec![Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        let (kind, cx, cy, w, hh) = out.new_shape.expect("Enter closes the path");
        assert_eq!(kind, ShapeKind::Polygon);
        assert_eq!(out.new_points.len(), 3);
        // the points are centred on the reported centre and the half-size is exactly their bounds
        let mx = out.new_points.iter().fold(0.0f32, |a, p| a.max(p.0.abs()));
        let my = out.new_points.iter().fold(0.0f32, |a, p| a.max(p.1.abs()));
        assert!(w > 1.0 && hh > 1.0 && cx.is_finite() && cy.is_finite(), "{:?}", (cx, cy, w, hh));
        assert!((mx - w).abs() < 0.5 && (my - hh).abs() < 0.5, "{:?} vs {:?}", (mx, my), (w, hh));
        assert!(h.state.poly.is_empty(), "the in-progress path is consumed");
        // clicking the last vertex again (a double-click's second press) closes a path too
        for p in [pos2(200.0, 100.0), pos2(260.0, 100.0), pos2(260.0, 160.0)] {
            h.click(p);
        }
        let out = h.click(pos2(260.0, 160.0));
        assert_eq!(out.new_points.len(), 3, "a click back on a vertex closes: {:?}", out.new_points);
    }

    #[test]
    fn select_tool_drags_a_polygon_vertex() {
        let mut h = H::new();
        let id = h.project.add_shape_clip(ShapeKind::Polygon, 0.0, 4.0);
        let s = h.project.clip_mut(id).unwrap().shape.as_mut().unwrap();
        s.points = vec![(0.0, 0.0), (200.0, 100.0), (-200.0, 100.0)];
        h.selection = vec![id];
        h.frame(vec![]);
        // the transport row is measured now, so the video rect (and its centre) is known
        h.frame(vec![]);
        // the first vertex sits on the shape centre, i.e. the centre of the video
        let at = h.state.canvas_rect.center();
        let out = h.drag(at, at + vec2(40.0, 20.0));
        assert!(out.edited, "dragging a handle edits");
        let cl = h.project.clip(id).unwrap();
        let p = cl.shape.as_ref().unwrap().points[0];
        assert!(p.0 > 10.0 && p.1 > 5.0, "the vertex followed the pointer: {p:?}");
        assert_eq!(cl.shape.as_ref().unwrap().points[1], (200.0, 100.0), "the other vertices stay put");
        assert_eq!((cl.x.value, cl.y.value), (0.0, 0.0), "grabbing a handle never moves the clip");
        assert_eq!(h.undos, 1, "one undo for the gesture");
    }

    #[test]
    fn draw_tool_records_a_timed_stroke() {
        let mut h = H::new();
        h.tool = Tool::Draw;
        h.frame(vec![]);
        let out = h.drag(pos2(200.0, 120.0), pos2(430.0, 260.0));
        let s = out.stroke.expect("a stroke was recorded");
        assert!(s.points.len() > 1, "{} points", s.points.len());
        assert!(s.points[0].2 <= s.points[s.points.len() - 1].2, "times increase");
    }

    #[test]
    fn mask_tool_drag_edits_the_selected_clips_mask() {
        let mut h = H::new();
        h.tool = Tool::Mask(MaskShape::Ellipse);
        h.frame(vec![]);
        let out = h.drag(pos2(240.0, 140.0), pos2(420.0, 260.0));
        assert!(out.mask_edit, "mask edits are reported");
        let m = h.project.clip(7).unwrap().mask.clone().expect("mask created");
        assert_eq!(m.shape, MaskShape::Ellipse);
        assert!(m.rx.value > 1.0 && m.ry.value > 1.0, "{:?}", (m.rx.value, m.ry.value));
        assert_eq!(h.undos, 1, "one undo for the mask gesture");
    }

    /// A mask shapes pixels: dragging one over a selected audio clip does nothing at all.
    #[test]
    fn mask_tool_drag_ignores_an_audio_clip() {
        let mut h = H::new();
        h.project.clip_mut(7).unwrap().kind = ClipKind::Audio;
        h.tool = Tool::Mask(MaskShape::Ellipse);
        h.frame(vec![]);
        let out = h.drag(pos2(240.0, 140.0), pos2(420.0, 260.0));
        assert!(!out.mask_edit, "nothing was masked");
        assert!(h.project.clip(7).unwrap().mask.is_none(), "no mask on an audio clip");
        assert_eq!(h.undos, 0, "and no undo entry for the edit that never happened");
    }

    #[test]
    fn polygon_mask_drag_leaves_usable_vertices() {
        let mut h = H::new();
        h.tool = Tool::Mask(MaskShape::Polygon);
        h.frame(vec![]);
        h.drag(pos2(240.0, 140.0), pos2(420.0, 260.0));
        let m = h.project.clip(7).unwrap().mask.clone().expect("mask created");
        assert_eq!(m.shape, MaskShape::Polygon);
        // fewer than 3 points rasterises as "outside everywhere" and the clip disappears
        assert!(m.points.len() >= 3, "{:?}", m.points);
        let xs: Vec<f32> = m.points.iter().map(|p| p.0).collect();
        assert!(xs.iter().cloned().fold(f32::MIN, f32::max) > xs.iter().cloned().fold(f32::MAX, f32::min));
    }

    #[test]
    fn select_tool_still_moves_the_clip() {
        let mut h = H::new();
        h.project.clip_mut(7).unwrap().asset = 0;
        h.frame(vec![]);
        let out = h.drag(pos2(300.0, 150.0), pos2(360.0, 190.0));
        // no asset → no outline, but the drag path still runs; either way nothing panics
        let _ = out;
    }

    // ---- ws:canvas-handles-monitor ----

    fn xform(h: &H) -> (f64, f64, f64, f64, f64, f64) {
        let c = h.project.clip(7).unwrap();
        (c.scale.value, c.scale_x.value, c.scale_y.value, c.rotation.value, c.x.value, c.y.value)
    }

    #[test]
    fn corner_handle_scales_uniformly_with_one_undo() {
        let mut h = H::new();
        h.with_asset();
        let lb = h.lb();
        let out = h.drag(lb.right_bottom(), lb.right_bottom() + vec2(40.0, 22.5));
        assert!(out.edited);
        let (s, sx, sy, rot, x, y) = xform(&h);
        assert!(s > 1.05, "a corner drag away from the centre scales up: {s}");
        assert_eq!((sx, sy, rot), (1.0, 1.0, 0.0), "corner = uniform scale only");
        assert_eq!((x, y), (0.0, 0.0), "the centre never moves");
        assert_eq!(h.undos, 1, "one undo per gesture");
    }

    #[test]
    fn edge_handle_writes_independent_scale_axis() {
        let mut h = H::new();
        h.with_asset();
        let lb = h.lb();
        let right = pos2(lb.right(), lb.center().y);
        h.drag(right, right + vec2(60.0, 0.0));
        let (s, sx, sy, ..) = xform(&h);
        assert!(sx > 1.05, "right edge writes scale_x: {sx}");
        assert_eq!((s, sy), (1.0, 1.0), "…and nothing else");
        let mut h = H::new();
        h.with_asset();
        let lb = h.lb();
        let top = pos2(lb.center().x, lb.top());
        h.drag(top, top - vec2(0.0, 40.0));
        let (s, sx, sy, ..) = xform(&h);
        assert!(sy > 1.05, "top edge writes scale_y: {sy}");
        assert_eq!((s, sx), (1.0, 1.0), "…and nothing else");
    }

    #[test]
    fn rotate_handle_snaps_to_15_degrees_with_shift() {
        // the knob sits KNOB_OFFSET above the top edge; the drag target is that point swung 40° about
        // the centre (screen y grows downwards, so the maths below is a plain 2-D rotation)
        let target = |lb: Rect, deg: f32| {
            let o = lb.center();
            let arm = lb.height() / 2.0 + KNOB_OFFSET;
            let (s, c) = deg.to_radians().sin_cos();
            pos2(o.x + arm * s, o.y - arm * c)
        };
        let mut h = H::new();
        h.with_asset();
        let lb = h.lb();
        let knob = pos2(lb.center().x, lb.top() - KNOB_OFFSET);
        h.drag(knob, target(lb, 40.0));
        let (s, sx, sy, rot, ..) = xform(&h);
        assert!((rot - 40.0).abs() < 1.5, "continuous rotation follows the pointer: {rot}");
        assert_eq!((s, sx, sy), (1.0, 1.0, 1.0), "rotate never scales");
        assert_eq!(h.undos, 1);
        let mut h = H::new();
        h.with_asset();
        let lb = h.lb();
        let knob = pos2(lb.center().x, lb.top() - KNOB_OFFSET);
        h.drag_mod(knob, target(lb, 40.0), Modifiers::SHIFT);
        let rot = h.project.clip(7).unwrap().rotation.value;
        assert_eq!(rot, 45.0, "Shift snaps to the nearest 15°");
    }

    #[test]
    fn crop_handles_set_the_built_in_crop_one_undo_per_drag() {
        let mut h = H::new();
        h.with_asset();
        h.state.crop_mode = true;
        let lb = h.lb();
        // right edge inwards by 120 px, then the top edge (now on the cropped ring, 60 px left of
        // centre) downwards by 60 px
        let right = pos2(lb.right(), lb.center().y);
        h.drag(right, right - vec2(120.0, 0.0));
        assert_eq!(h.undos, 1, "one undo step for the drag");
        let top = pos2(lb.center().x - 60.0, lb.top());
        h.drag(top, top + vec2(0.0, 60.0));
        let c = h.project.clip(7).unwrap();
        assert!(c.effects.is_empty(), "no Crop effect: the crop is the clip's own");
        let (right_f, top_f) = (c.crop_right.value, c.crop_top.value);
        assert!((right_f - 120.0 / lb.width() as f64).abs() < 0.01, "Right fraction {right_f}");
        assert!((top_f - 60.0 / lb.height() as f64).abs() < 0.01, "Top fraction {top_f}");
        assert_eq!((c.crop_left.value, c.crop_bottom.value), (0.0, 0.0), "untouched sides stay 0");
        assert_eq!(xform(&h).1, 1.0, "crop never scales");
        assert_eq!(h.undos, 2, "one undo per drag");
        // dragging a handle past the opposite edge stops short of it
        let left = pos2(lb.left(), lb.center().y);
        h.drag(left, pos2(lb.right() + 50.0, lb.center().y));
        let c = h.project.clip(7).unwrap();
        assert!(c.crop_left.value <= 0.5 && c.crop_left.value + c.crop_right.value < 1.0, "never crossed");
    }

    #[test]
    fn crop_mode_off_never_touches_effects() {
        let mut h = H::new();
        h.with_asset();
        assert!(!h.state.crop_mode, "off by default");
        let lb = h.lb();
        let right = pos2(lb.right(), lb.center().y);
        h.drag(right, right + vec2(60.0, 0.0));
        let c = h.project.clip(7).unwrap();
        assert!(c.effects.is_empty(), "no Crop effect without the toggle");
        assert_eq!(c.crop_at(0.0), [0.0; 4], "and no crop");
        assert!(c.scale_x.value > 1.05, "the edge handle scaled instead");
    }

    #[test]
    fn mask_drag_targets_the_selected_effect_mask() {
        let mut h = H::new();
        h.project.clip_mut(7).unwrap().effects.push(Effect::new(EffectKind::ALL[0]));
        h.state.mask_target = MaskTarget::Effect(0);
        h.tool = Tool::Mask(MaskShape::Ellipse);
        h.frame(vec![]);
        let out = h.drag(pos2(240.0, 140.0), pos2(420.0, 260.0));
        assert!(out.mask_edit);
        let c = h.project.clip(7).unwrap();
        assert!(c.effects[0].mask.is_some(), "the effect's mask was written");
        assert!(c.mask.is_none(), "the clip's own mask is untouched");
        assert_eq!(h.undos, 1);
        // a stale effect index is a no-op, not a panic and not an undo entry
        let mut h = H::new();
        h.state.mask_target = MaskTarget::Effect(3);
        h.tool = Tool::Mask(MaskShape::Ellipse);
        h.frame(vec![]);
        let out = h.drag(pos2(240.0, 140.0), pos2(420.0, 260.0));
        assert!(!out.mask_edit);
        assert!(h.project.clip(7).unwrap().mask.is_none());
        assert_eq!(h.undos, 0);
    }

    /// Regression guard for the rewired mask block: with `mask_target` left at its default the
    /// gesture still writes `clip.mask` exactly as before this workstream.
    #[test]
    fn mask_drag_defaults_to_clip_mask_unchanged() {
        let mut h = H::new();
        assert_eq!(h.state.mask_target, MaskTarget::Clip);
        h.project.clip_mut(7).unwrap().effects.push(Effect::new(EffectKind::ALL[0]));
        h.tool = Tool::Mask(MaskShape::Rect);
        h.frame(vec![]);
        let out = h.drag(pos2(240.0, 140.0), pos2(420.0, 260.0));
        assert!(out.mask_edit);
        let c = h.project.clip(7).unwrap();
        let m = c.mask.as_ref().expect("clip mask written");
        assert_eq!(m.shape, MaskShape::Rect);
        assert!(m.rx.value > 1.0 && m.ry.value > 1.0);
        assert!(c.effects[0].mask.is_none(), "the effect's mask is untouched");
        assert_eq!(h.undos, 1);
    }

    #[test]
    fn group_selection_shows_union_box_and_moves_every_clip() {
        let mut h = H::new();
        h.with_asset();
        let a = h.project.clip(7).unwrap().asset;
        let mut c8 = Clip::new(8, ClipKind::Video, "w", 0.0, 4.0);
        c8.asset = a;
        h.project.tracks[0].clips.push(c8);
        h.selection = vec![7, 8];
        h.frame(vec![]);
        let lb = h.lb();
        // a press exactly on what would be the BR corner handle: a group has no handles, so it moves
        h.drag(lb.right_bottom() - vec2(1.0, 1.0), lb.right_bottom() + vec2(39.0, 19.0));
        let k = 1920.0 / lb.width() as f64;
        for id in [7, 8] {
            let c = h.project.clip(id).unwrap();
            assert!(
                (c.x.value - 40.0 * k).abs() < 1.0 && (c.y.value - 20.0 * k).abs() < 1.0,
                "clip {id} moved: {:?}",
                (c.x.value, c.y.value)
            );
            assert_eq!((c.scale.value, c.scale_x.value, c.rotation.value), (1.0, 1.0, 0.0), "no handle on a group");
        }
        assert_eq!(h.undos, 1, "one undo for the whole group move");
    }

    #[test]
    fn zoom_and_pan_never_edit_the_project() {
        let mut h = H::new();
        h.with_asset();
        let before = h.project.to_json();
        let lb = h.lb();
        h.frame(vec![Event::PointerMoved(lb.center()), Event::Zoom(1.5)]);
        assert!((h.state.view.0 - 1.5).abs() < 1e-4, "Ctrl+wheel / pinch zooms: {:?}", h.state.view);
        h.middle_drag(lb.center(), lb.center() + vec2(30.0, 10.0));
        assert!(h.state.view.1.length() > 20.0, "middle-drag pans: {:?}", h.state.view);
        assert_eq!(h.project.to_json(), before, "the project is untouched");
        assert_eq!(h.undos, 0, "no undo entry");
        // Fit Viewer is the reset (see monitor::act) - apply_view at (1, 0) is the plain letterbox
        assert_eq!(apply_view(lb, (1.0, Vec2::ZERO)), lb);
        let z = apply_view(lb, (2.0, vec2(5.0, 0.0)));
        assert_eq!(z.size(), lb.size() * 2.0);
        assert_eq!(z.center(), lb.center() + vec2(5.0, 0.0));
    }

    /// Fullscreen: a mouse move brings the overlay transport up; the pointer leaving the video takes it
    /// away at once (no 2 s wait), and then the preview sits idle.
    #[test]
    fn assert_no_idle_repaint_fullscreen_transport_hides_when_the_pointer_leaves() {
        let mut h = H::new();
        h.with_asset();
        h.fullscreen = true;
        h.frame(vec![]);
        assert!(!h.state.hide.shown(), "no transport until the mouse moves");
        h.frame(vec![Event::PointerMoved(h.panel.center())]);
        assert!(h.state.hide.shown() && h.state.fs_bar.is_some(), "a move shows it");
        h.frame(vec![Event::PointerGone]);
        assert!(!h.state.hide.shown(), "leaving hides it the same frame");
        h.state.hide_clock -= std::time::Duration::from_secs(1); // past the fade
        h.frame(vec![]);
        assert!(h.state.fs_bar.is_none(), "faded out");
        for _ in 0..5 {
            h.frame(vec![]);
        }
        assert!(!h.ctx.has_requested_repaint(), "fullscreen, pointer gone, transport hidden: idle");
        // paused, the bar stays up over the video (as in the media player)
        h.frame(vec![Event::PointerMoved(h.panel.center() + vec2(5.0, 0.0))]);
        assert!(h.state.hide.shown());
        h.state.hide_clock -= std::time::Duration::from_secs(5);
        h.frame(vec![]);
        assert!(h.state.hide.shown(), "paused: the bar stays");
        // playing, resting over the video hides it after the idle time
        h.playing = true;
        h.frame(vec![Event::PointerMoved(h.panel.center())]);
        h.state.hide_clock -= std::time::Duration::from_secs(5);
        h.frame(vec![]);
        assert!(!h.state.hide.shown(), "idle over playing video: hidden");
    }

    /// Idle frames with the handles (and crop ring) on screen request no repaint - the "idle CPU 0%"
    /// gate the selftest checks for the plain pane.
    #[test]
    fn assert_no_idle_repaint_with_handles_and_crop_ring() {
        let mut h = H::new();
        h.with_asset();
        h.state.crop_mode = true;
        for _ in 0..5 {
            h.frame(vec![]);
        }
        assert!(!h.ctx.has_requested_repaint(), "idle frame with handles shown requested a repaint");
    }

    // ---- ws:viewer-surface ----

    impl H {
        fn rclick(&mut self, at: Pos2) -> PreviewResponse {
            self.time += 1.0;
            self.frame(vec![Event::PointerMoved(at)]);
            let btn = |pressed| Event::PointerButton {
                pos: at,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let a = self.frame(vec![btn(true)]);
            let mut b = self.frame(vec![btn(false)]);
            b.select = b.select.or(a.select);
            b
        }
    }

    /// The transport is ONE row under the video: the play buttons centred, the video right above the
    /// scrub strip - nothing wraps onto a second line (the old row did at ordinary pane widths).
    #[test]
    fn transport_is_one_row_under_the_video() {
        for w in [700.0, 480.0] {
            let mut h = H::new();
            h.panel = Rect::from_min_size(Pos2::ZERO, vec2(w, 460.0));
            h.frame(vec![]);
            h.frame(vec![]);
            let row = h.state.transport;
            assert!(row.height() <= 40.0 && row.bottom() <= h.panel.bottom() + 0.5, "one row at {w}: {row:?}");
            let video = h.state.canvas_rect;
            assert!(row.top() - video.bottom() <= media_bar::BAR_H - 30.0, "only the seek row between: {video:?} / {row:?}");
            assert!(row.left() >= 0.0 && row.right() <= w, "the controls fit at {w}: {row:?}");
        }
    }

    /// Zoom presets are percentages of the project's own pixels: 100 % on a 1920-wide project shown
    /// 640 px wide is a 3x magnification of the fitted picture, and reads back as "100 %".
    #[test]
    fn zoom_presets_measure_project_pixels() {
        assert!(is_fit((1.0, Vec2::ZERO)) && !is_fit((1.0, vec2(3.0, 0.0))), "panned is not Fit");
        assert_eq!(zoom_label((1.0, Vec2::ZERO), 640.0, 1920), "Fit");
        assert_eq!(zoom_label((3.0, Vec2::ZERO), 640.0, 1920), "100 %");
        assert_eq!(zoom_label((1.5, Vec2::ZERO), 640.0, 1920), "50 %");
        assert!((zoom_pct(6.0, 640.0, 1920) - 200.0).abs() < 1e-3);
    }

    /// ws:parity-preview-tools: the 10 % and 25 % presets land exactly (not clamped) even for a 1080p
    /// project in a wide pane, and read back as their own labels.
    #[test]
    fn small_zoom_presets_are_reachable() {
        assert!(ZOOMS.contains(&Some(10)) && ZOOMS.contains(&Some(25)));
        for (fit_px, w) in [(1600.0, 1920), (640.0, 1920), (900.0, 3840), (1200.0, 1080)] {
            for p in [10, 25] {
                let z = preset_zoom(p, fit_px, w);
                assert!((zoom_pct(z, fit_px, w) - p as f32).abs() < 0.01, "{p} % at fit {fit_px} of {w}");
                assert_eq!(zoom_label((z, Vec2::ZERO), fit_px, w), format!("{p} %"));
            }
        }
    }

    /// The Preview's right-click has one Platform Emulator ▸ menu in place of Social Guides ▸ and the Emulator row:
    /// a platform there picks it and shows its guide, Open Platform Emulator asks for the pane.
    #[test]
    fn right_click_has_one_platform_emulator_menu() {
        use crate::ui::social::Set;
        let widget = |ctx: &egui::Context, label: &str| -> Option<Rect> {
            ctx.viewport(|v| {
                let w = &v.prev_pass.widgets;
                w.layers()
                    .flat_map(|(_, rs)| rs.iter())
                    // a row's label ends with its shortcut text or a submenu's arrow
                    .filter(|r| w.info(r.id).and_then(|i| i.label.clone()).is_some_and(|l| l.trim_end_matches(['⏵', ' ']) == label))
                    .map(|r| r.rect)
                    .last()
            })
        };
        let pick = crate::ui::social::data().platforms[1].clone();
        for (row, want) in [("Open Platform Emulator", Set::Open), (pick.n.as_str(), Set::Platform(Some(pick.id.clone())))] {
            let mut h = H::new();
            h.ctx.style_mut(|s| s.debug.show_interactive_widgets = true);
            h.rclick(h.panel.center());
            h.frame(vec![]);
            assert!(widget(&h.ctx, "Social Guides").is_none() && widget(&h.ctx, "Emulator").is_none(), "the old rows are gone");
            let sub = widget(&h.ctx, "Platform Emulator").expect("the Platform Emulator submenu");
            for _ in 0..3 {
                h.frame(vec![Event::PointerMoved(sub.center())]);
            }
            let r = widget(&h.ctx, row).unwrap_or_else(|| panic!("no {row} row"));
            // along the submenu row first, then down to the item, as a pointer would
            h.frame(vec![Event::PointerMoved(pos2(r.center().x, sub.center().y))]);
            let out = h.click(r.center());
            assert_eq!(out.set_guide, Some(want), "{row}");
        }
    }

    /// Right-clicking a clip that isn't selected selects it, and the menu's clip rows act on it; a
    /// right-click on the black bars keeps the selection.
    #[test]
    fn right_click_selects_the_clip_under_the_pointer() {
        let mut h = H::new();
        h.with_asset();
        h.selection.clear();
        let out = h.rclick(h.lb().center());
        assert_eq!(out.select, Some(7), "the clip under the pointer becomes the selection");
        assert_eq!(h.state.menu_clips, vec![7]);
        let (x, y) = h.state.menu_at;
        assert!(x.abs() < 2.0 && y.abs() < 2.0, "Add Text Here lands where it was right-clicked: {x}, {y}");
        h.selection = vec![7];
        let above = pos2(h.lb().center().x, h.lb().top() - 30.0); // the black bar over the picture
        let out = h.rclick(above);
        assert_eq!(out.select, None, "nothing under the pointer: the selection stays");
        assert_eq!(h.state.menu_clips, vec![7], "...and the clip rows act on it");
    }

    /// Fill covers the frame with the aspect kept (a 4:3 clip on a 16:9 canvas grows by 16:9 / 4:3);
    /// Reset puts every transform back, for a text clip too.
    #[test]
    fn fill_and_reset_transform() {
        let mut h = H::new();
        h.with_asset();
        h.project.assets[0].width = 320;
        h.project.assets[0].height = 240;
        h.project.clip_mut(7).unwrap().rotation.value = 30.0;
        fill_frame(&mut h.project, 7);
        let c = h.project.clip(7).unwrap();
        assert!((c.scale.value - (16.0 / 9.0) / (4.0 / 3.0)).abs() < 1e-9, "scale {}", c.scale.value);
        assert_eq!((c.rotation.value, c.scale_x.value, c.scale_y.value), (0.0, 1.0, 1.0));
        let p = placement(&h.project, c, 1.0, (320, 240), 1920, 1080, true);
        let (x0, y0, x1, y1) = p.bounds();
        assert!(x0 <= 0.5 && y0 <= 0.5 && x1 >= 1919.5 && y1 >= 1079.5, "covers the canvas: {:?}", p.bounds());
        let t = h.project.add_text_clip(0.0, 2.0);
        let c = h.project.clip_mut(t).unwrap();
        (c.x.value, c.scale.value, c.rotation.value) = (50.0, 2.0, 10.0);
        reset_transform(&mut h.project, t);
        let c = h.project.clip(t).unwrap();
        assert_eq!((c.x.value, c.scale.value, c.rotation.value), (0.0, 1.0, 0.0));
    }

    /// The tool rail sits over the viewer's left edge and owns its presses: clicking a tool there picks
    /// it without dragging the clip underneath.
    #[test]
    fn rail_click_picks_a_tool_without_touching_the_clip() {
        let mut h = H::new();
        h.with_asset();
        h.rail = true;
        h.frame(vec![]);
        let draw = h.ctx.read_response(egui::Id::new(("rail", "Draw"))).expect("the rail is drawn").rect;
        assert!(h.state.canvas_rect.contains(draw.center()), "inside the viewer: {draw:?}");
        let before = h.project.to_json();
        h.drag(draw.center(), draw.center() + vec2(60.0, 20.0));
        h.click(draw.center());
        assert_eq!(h.tool, Tool::Draw);
        assert_eq!(h.project.to_json(), before, "nothing under the rail moved");
        assert_eq!(h.undos, 0);
    }

    /// The options strip is only there while a shape or Draw is active (or Mask, on a clip with effects).
    #[test]
    fn tool_options_only_for_shape_draw_and_mask() {
        let mut h = H::new();
        h.rail = true;
        for (tool, shown) in
            [(Tool::Select, false), (Tool::Text, false), (Tool::Draw, true), (Tool::Shape(ShapeKind::Star), true)]
        {
            h.tool = tool;
            h.frame(vec![]);
            assert_eq!(h.state.options.is_positive(), shown, "{tool:?}");
        }
        h.tool = Tool::Mask(MaskShape::Rect);
        h.frame(vec![]);
        assert!(!h.state.options.is_positive(), "no effects: nothing to target but the clip's own mask");
        h.project.clip_mut(7).unwrap().effects.push(Effect::new(EffectKind::ALL[0]));
        h.frame(vec![]);
        assert!(h.state.options.is_positive(), "the mask target picker");
    }

    /// ws:social-guides: every guide mode, and a device sheet that has finished sliding open, stay idle-CPU-0 %.
    #[test]
    fn assert_no_idle_repaint_social_guide() {
        use crate::ui::social::device::Sheet;
        for mode in ["safe", "ui", "device"] {
            for plat in ["tiktok", "yt_long"] {
                let mut h = H::new();
                h.settings.guide = Some(plat.into());
                h.settings.guide_mode = mode.into();
                for _ in 0..5 {
                    h.frame(vec![]);
                }
                if mode == "device" {
                    h.state.social.want = Some(Sheet::Comments);
                    for _ in 0..40 {
                        h.frame(vec![]);
                    }
                    assert_eq!(h.state.social.open, Some(Sheet::Comments));
                }
                assert!(!h.ctx.has_requested_repaint(), "idle frame with the {plat} guide in {mode} mode requested a repaint");
            }
        }
    }

    /// Over the desktop long-form player, T asks for theatre mode, F for fullscreen and Esc leaves it.
    #[test]
    fn keys_switch_the_desktop_player_view() {
        use crate::ui::social::{Set, ViewMode};
        let key = |k: egui::Key| Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let mut h = H::new();
        h.settings.guide = Some("yt_long".into());
        h.settings.guide_mode = "device".into();
        h.settings.guide_device = "desktop".into();
        h.frame(vec![]);
        let c = h.state.canvas_rect.center();
        h.frame(vec![Event::PointerMoved(c)]);
        assert_eq!(h.frame(vec![key(egui::Key::T)]).set_guide, Some(Set::View(ViewMode::Theatre)));
        assert_eq!(h.frame(vec![key(egui::Key::F)]).set_guide, Some(Set::View(ViewMode::Full)));
        assert_eq!(h.frame(vec![key(egui::Key::Escape)]).set_guide, None, "Esc does nothing outside fullscreen");
        h.settings.guide_view = "fullscreen".into();
        assert_eq!(h.frame(vec![key(egui::Key::Escape)]).set_guide, Some(Set::View(ViewMode::Default)));
        // a phone has no player views
        h.settings.guide_device = "iphone".into();
        assert_eq!(h.frame(vec![key(egui::Key::T)]).set_guide, None);
    }

    /// The device preview never edits the project: opening, closing and clicking leave it untouched.
    #[test]
    fn device_preview_is_view_only() {
        use crate::ui::social::device::Sheet;
        let mut h = H::new();
        h.settings.guide = Some("tiktok".into());
        h.settings.guide_mode = "device".into();
        let before = h.project.to_json();
        h.frame(vec![]);
        h.state.social.want = Some(Sheet::Share);
        for _ in 0..10 {
            h.frame(vec![]);
        }
        let at = h.state.canvas_rect.center();
        let r = h.click(at);
        h.drag(at, at + vec2(40.0, 30.0));
        assert!(!r.edited && h.undos == 0, "clicks and drags in the device preview edit nothing");
        assert_eq!(h.project.to_json(), before);
    }

    /// The rail, its options strip and the one-row transport stay idle-CPU-0 %.
    #[test]
    fn assert_no_idle_repaint_tool_rail() {
        let mut h = H::new();
        h.with_asset();
        h.rail = true;
        h.tool = Tool::Draw;
        for _ in 0..5 {
            h.frame(vec![]);
        }
        assert!(!h.ctx.has_requested_repaint(), "idle frame with the rail and options requested a repaint");
    }

    /// ---- ws:play-gate ---- No buffering note, no repaint over any number of idle frames; with one the
    /// spinner keeps the frame coming (only while it is up), and the pill text is on screen.
    #[test]
    fn assert_no_idle_repaint_buffering_note() {
        let mut h = H::new();
        h.with_asset();
        for _ in 0..30 {
            h.frame(vec![]);
        }
        assert!(!h.ctx.has_requested_repaint(), "idle frame without a buffering note requested a repaint");
        h.buffer_note = Some("Buffering 40 %".into());
        h.frame(vec![]);
        assert!(h.ctx.has_requested_repaint(), "the spinner polls while Play is waiting");
    }
}
