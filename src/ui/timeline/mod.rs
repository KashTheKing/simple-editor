//! Timeline widget (custom painted). Header column (track name, M/S buttons, height drag handle at the
//! bottom edge), ruler (ticks, in/out markers, click/drag scrubs), track lanes (video tracks top→bottom =
//! Vn..V1, then A1..An), clips (name, waveform for audio via WaveformCache, keyframe diamonds, disabled
//! = dimmed, selected = accent outline), playhead (drag by ruler or line).
//!
//! Interaction: click select (Ctrl toggles), drag clip body = move (linked clips follow; Project::move_clips
//! all-or-nothing; up/down across tracks of the same kind), drag clip edges = trim (Clip::trim_start /
//! trim_end with Project::max_clip_duration), snapping (playhead, clip edges, in/out, 0; ~8 px) when
//! `snap`, right-click context menu (Split, Delete, Ripple Delete, Link/Unlink, Enable/Disable, Add
//! Video/Audio Track, Remove Track (on headers), Mute/Solo). Ctrl+Scroll = zoom around the cursor,
//! Shift+Scroll = horizontal pan, Alt+Scroll = height of the track under the cursor, plain scroll =
//! vertical pan. Accepts egui dnd payloads `DragPayload` (Asset → Project::insert_asset_clips at the drop
//! time/track; Path → returned in `dropped_files`; Effect / Transition → the clip under the pointer is
//! outlined while dragging and reported in `dropped_other`, so a card lands straight on that clip).
//! Every mutation calls `c.undo(&project)` with the project as
//! it was before the gesture (once per gesture, only if it changed something) and sets `edited`. While `playing`,
//! auto-scroll keeps the playhead visible unless the user panned away (resumes once the playhead re-enters the
//! view or playback pauses).
//!
//! Round 2: horizontal/vertical scrollbars (thumb drag + click-to-page), edge auto-scroll during drags,
//! linked selection (click = link group, Alt+click = single, linked clips get a thin outline), audio
//! volume line (dB mapped, draggable) + fade handles, video track V/S headers, full-width track resize
//! handles, draggable keyframe diamonds with an easing context menu, transition bands (edge drag = duration,
//! right-click = remove), colour labels / sequence tint, speed badges, thumbnail filmstrips (ThumbCache),
//! auto-cut keep-range shading and Sequence open-on-double-click.
//!
//! Round 3: rubber-band select on empty lane space (Shift adds; dragging any selected clip moves the whole
//! selection as one undo step), drag past the top video / bottom audio row to drop onto a freshly created
//! track (gutter preview, Esc cancels the gesture), keyframe diamonds in a value lane on tall clips (y =
//! value, x = time, tooltip, one undo per gesture), project markers on the ruler and clip markers inside
//! clips (click selects, double-click seeks, drag moves, right-click = Rename / Delete / Label),
//! clip colours from `Project.labels`, hatched Adjustment layers with an "adj" badge, and the Add Marker /
//! Copy & Paste Attributes / Add Mask / Nest context-menu entries.
//!
//! Round 4: right-click quick-changes, additive to the menus above - selected transitions get "Change
//! Type" / "Change Easing" submenus on their band's context menu (absolute-overwrite every selected
//! transition, one undo for the whole bulk pick), and 2+ selected clips sharing an effect kind get an
//! "Effects" submenu on the clip context menu to toggle that shared effect on/off across the selection.
//! Any clip with a native size (video/image/sequence) also gets a "Transform" submenu - "Stretch to
//! Screen" / "Fit to Screen" (`Project::fit_clip_to_screen`), applied to every such clip in the
//! selection as one undo step.

use crate::media::thumbs::ThumbCache;
use crate::media::waveform::{WaveDetail, WaveformCache};
use crate::model::ops::tracks::TrackFlag;
use crate::model::{
    Asset, Clip, ClipKind, Ease, EffectKind, Id, Label, Project, TrackKind, TransitionKind, ABUT_EPS, MIN_CLIP,
};
use crate::settings::TimelineView;
use crate::theme::Palette;
use crate::ui::menu;
use crate::ui::tools::{draw_glyph, Glyph, Tool};

/// What a header toggle paints: a picture, or a plain character.
#[derive(Clone, Copy)]
enum Cap {
    Icon(Glyph),
    Text(&'static str),
}
use crate::ui::DragPayload;
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, FontId, Pos2, Rangef, Rect, Sense, Shape, Stroke,
    StrokeKind,
};
use std::path::PathBuf;

const RULER_H: f32 = 22.0;
/// Height of the subtitle lane pinned under the ruler (shown only when the project has cues).
const SUB_LANE_H: f32 = 20.0;
/// Trim-handle width (ws:simplicity change 15: 6 -> 10 pt; narrow clips get a third of their width each).
const EDGE_W: f32 = 10.0;
const HANDLE_H: f32 = 4.0;
/// How far a press on a volume line or a fade handle travels before it is a drag and not a click. Well under
/// egui's own 6 pt: one point of the line is over 1 dB, so a short drag has to count.
const GRAB_SLOP: f32 = 2.0;
const SNAP_PX: f32 = 8.0;
/// Scrollbar strip thickness (points).
const HBAR_H: f32 = 10.0;
const VBAR_W: f32 = 10.0;
/// Edge auto-scroll kicks in within this many points of the lanes edge.
const SCROLL_MARGIN: f32 = 16.0;
/// Volume line dB range: +12 dB at the top of the clip, -60 dB at the bottom, 0 dB at 70 % height.
const DB_TOP: f32 = 12.0;
const DB_BOT: f32 = -60.0;
pub(crate) const MIN_TRACK_H: f32 = 24.0;
const MAX_TRACK_H: f32 = 300.0;
/// Inset of the value lane inside the clip rect (points), top and bottom.
const KEY_PAD: f32 = 3.0;
/// ws:html-layer: the body colour of a clip made from HTML source (a label still wins).
const HTML_CLIP: Color32 = Color32::from_rgb(104, 82, 184);

/// Height of the inline mini-graph panel dropped below a clip whose toggle is on.
const MINI_GRAPH_H: f32 = 48.0;
/// Insertion gutter shown when clips are dragged past the first/last row.
const GUTTER_H: f32 = 5.0;
/// Seconds an empty timeline shows.
const EMPTY_FIT: f64 = 30.0;
/// Marker flag size on the ruler / inside clips.
const FLAG_W: f32 = 7.0;
/// (major tick, minor tick) seconds; the first major that spans >= 80 px wins.
const TICKS: [(f64, f64); 16] = [
    (0.05, 0.01),
    (0.1, 0.02),
    (0.2, 0.05),
    (0.5, 0.1),
    (1.0, 0.2),
    (2.0, 0.5),
    (5.0, 1.0),
    (10.0, 2.0),
    (15.0, 5.0),
    (30.0, 10.0),
    (60.0, 15.0),
    (120.0, 30.0),
    (300.0, 60.0),
    (600.0, 120.0),
    (1800.0, 300.0),
    (3600.0, 600.0),
];

/// ws:forum-ui: the track-name column's default width, also its minimum: room for about 10 characters
/// of name beside the solo / lock / eye buttons.
pub const HEADER_W: f32 = 150.0;
/// The widest the track-name column can be dragged.
pub const HEADER_MAX_W: f32 = 420.0;

pub struct TimelineState {
    /// Pixels per second.
    pub zoom: f32,
    /// Horizontal scroll in seconds at the left edge of the lanes.
    pub scroll_x: f64,
    /// Vertical scroll in points.
    pub scroll_y: f32,
    /// Width of the header column in points.
    pub header_w: f32,
    /// A Gallery card being dragged over the lanes: how long the clip it would place is (seconds, for the
    /// hover ghost), and the key of the payload it was measured for. Set by the app (`timeline_pane`).
    pub drag_len: f64,
    pub drag_key: String,
    /// Content rect (lanes area, excluding header & ruler) from the last frame - used by the app for file drops.
    pub lanes_rect: egui::Rect,
    /// An empty timeline still to be fitted to the first clips it gets: Some(it was drawn empty), None = done.
    first_fit: Option<bool>,
    /// Active move/trim gesture.
    drag: Option<Drag>,
    /// A volume line or fade handle pressed, and where: a click until the pointer moves `GRAB_SLOP`.
    grab: Option<(Id, Handle, Pos2)>,
    /// The user panned/zoomed while playing: stop following the playhead until it is back in view.
    user_panned: bool,
    /// Rubber band in progress: (press origin, add to the selection instead of replacing it).
    band: Option<(Pos2, bool)>,
    /// Marker picked by the last click (drawn highlighted).
    pub selected_marker: Option<Id>,
    /// Rename buffer for the marker context menu.
    rename: Option<(Id, String)>,
    /// Track under the last press on the lanes - where Ctrl+V pastes.
    /// ponytail: an index, not an id, so removing a track just makes the next paste land on its neighbour.
    pub last_track: Option<usize>,
    /// Subtitle lane height (Alt+scroll over the lane resizes it, like tracks).
    pub sub_h: f32,
    /// Selected cues on the subtitle lane (band drag / Ctrl+click) - bulk convert/delete targets.
    pub sub_sel: Vec<Id>,
    /// Band-select in progress on the subtitle lane: press-origin time and "Shift held" (add to selection).
    sub_band: Option<(f64, bool)>,
    /// Active subtitle-cue gesture (trim or move) - undo pushed on release, only if changed.
    cue_drag: Option<cue_lane::CueDrag>,
    /// Clip ids whose inline keyframe mini-graph (toggled by the corner icon) is open.
    mini_graph_open: Vec<Id>,
    /// Edit point selected by a seam click (`Zone::Seam` in `arm.rs`) - consumed by trim-model's
    /// keyboard trim actions (U / Shift+U / extend / etc.) in a different, already-existing file.
    pub edit_point: Option<EditPoint>,
    /// ws:timeline-trim-gestures - empty-lane gap picked by a plain click: (track, from, to). Painted
    /// hatched; Delete closes it (`Project::close_gap_at`, ripple tracks only). Dropped by any clip
    /// click / band / Esc, and whenever it stops being a gap.
    pub gap_sel: Option<(usize, f64, f64)>,
    /// Track ids selected by clicking their headers (Ctrl/Shift+click adds); Delete removes them.
    pub sel_tracks: Vec<Id>,
    // ---- ws:pro-timeline ----
    /// Header inline-rename buffer: (track index, in-progress name). `header::draw_header` owns the
    /// TextEdit; commits on Enter, cancels on a click elsewhere.
    pub track_rename: Option<(usize, String)>,
    /// Active index into `Settings.timeline_views` (the toolbar preset combo); clamped where read.
    pub view_idx: usize,
    /// Asymmetric multi-roller trim: edges armed by a Shift-click on a seam, consumed (and cleared) the
    /// next time a plain edge-drag starts a `Gesture::Trim`.
    rollers: Vec<(Id, bool)>,
    // ---- ws:timeline-surface ----
    /// Track under the pointer this frame (lanes or header; None anywhere else, or while a popup
    /// covers it) - the "track under cursor" the track Actions target (`trim_actions::target_track`).
    pub hover_track: Option<usize>,
    /// Timeline time under the pointer this frame, by the same rule (`Player::hint` warms it).
    pub hover_time: Option<f64>,
    /// (video, audio) rows shown - view only, set each frame from `Settings::track_kinds` (per page).
    pub show_kinds: (bool, bool),
    /// tools-panel: the Marker tool's press time while a drag is out - a range marker on release.
    marker_from: Option<f64>,
    // ---- ws:forum-ui ----
    /// The playhead line's width in points (Settings ▸ Appearance ▸ Playhead width; set by the pane).
    pub playhead_w: f32,
    /// The header column was just resized to this width (on release): the pane saves it to Settings.
    pub header_w_done: Option<f32>,
    // ---- ws:mcp-context ----
    /// Clips an agent's undo group just changed, outlined at `flash_alpha` (faded by
    /// `ui::app::tools_context::tick`; 0 = nothing drawn).
    pub flash: Vec<Id>,
    pub flash_alpha: f32,
    // ---- ws:simplicity ----
    /// `Settings.timeline_wheel_zoom`, set by the pane each frame: the plain wheel zooms (change 1).
    pub wheel_zoom: bool,
    /// The view refits itself while true: on until the user zooms by hand, back on with Zoom to Fit
    /// (`Shift+Z`) or a double-click on the ruler (changes 3, 8).
    pub auto_fit: bool,
    /// (content length, lanes width) the last auto-fit was made for; a change refits.
    fit_for: (f64, f32),
    /// The view before the last Zoom to Selection and the span that one framed: pressing it again with the same
    /// span goes back (change 5).
    view_back: Option<((f32, f64), (f64, f64))>,
    /// The keys held when the wheel last turned, until egui has spread that turn over its frames: what is left of
    /// an Alt+wheel after Alt was let go is still track height, not a zoom.
    wheel_mods: Option<egui::Modifiers>,
}

/// Where a timeline is looked at from, and whether it still fits itself: what each timeline tab keeps.
#[derive(Clone, Copy, Default)]
pub struct View {
    zoom: f32,
    scroll_x: f64,
    scroll_y: f32,
    auto_fit: bool,
    back: Option<((f32, f64), (f64, f64))>,
}

impl Default for TimelineState {
    fn default() -> Self {
        Self {
            zoom: 40.0,
            scroll_x: 0.0,
            scroll_y: 0.0,
            header_w: HEADER_W,
            playhead_w: 1.5,
            header_w_done: None,
            drag_len: 3.0,
            drag_key: String::new(),
            lanes_rect: egui::Rect::NOTHING,
            first_fit: Some(false),
            drag: None,
            grab: None,
            user_panned: false,
            band: None,
            selected_marker: None,
            rename: None,
            last_track: None,
            sub_h: SUB_LANE_H,
            sub_sel: Vec::new(),
            sub_band: None,
            cue_drag: None,
            mini_graph_open: Vec::new(),
            edit_point: None,
            gap_sel: None,
            sel_tracks: Vec::new(),
            track_rename: None,
            view_idx: 0,
            rollers: Vec::new(),
            hover_track: None,
            hover_time: None,
            show_kinds: (true, true),
            marker_from: None,
            // ---- ws:mcp-context ----
            flash: Vec::new(),
            flash_alpha: 0.0,
            wheel_zoom: true,
            auto_fit: true,
            fit_for: (-1.0, -1.0),
            view_back: None,
            wheel_mods: None,
        }
    }
}

/// The clips a click on `ids` selects once clip groups count: every member of their groups, plus the
/// members' A/V partners when `linked` (Linked Selection on).
pub(crate) fn group_unit(p: &Project, ids: &[Id], linked: bool) -> Vec<Id> {
    let g = p.expand_groups(ids);
    if linked { p.expand_links(&g) } else { g }
}

/// Paste a copied group (relative times, the way `presets::capture_template` stores one) at `at`, with
/// fresh clip / link / marker ids. `Project::place_clips` picks the first track of each kind with room
/// (adding one when nothing is free); `target` then pulls the group onto the row the user last clicked,
/// if the whole group fits there.
pub fn paste_clips(p: &mut Project, clips: Vec<Clip>, assets: Vec<Asset>, at: f64, target: Option<usize>) -> Vec<Id> {
    let ids = p.place_clips(clips, assets, at);
    if let Some(ti) = target.filter(|&i| i < p.tracks.len()) {
        let kind = p.tracks[ti].kind;
        let list = if kind == TrackKind::Video { p.video_tracks() } else { p.audio_tracks() };
        let row = |t: usize| list.iter().position(|&x| x == t);
        let from = ids.iter().filter_map(|&id| p.track_of(id)).filter_map(row).min();
        if let (Some(to), Some(from)) = (row(ti), from) {
            p.move_clips(&ids, 0.0, to as i32 - from as i32, Some(kind));
        }
    }
    ids
}

impl TimelineState {
    pub fn view(&self) -> View {
        View { zoom: self.zoom, scroll_x: self.scroll_x, scroll_y: self.scroll_y, auto_fit: self.auto_fit, back: self.view_back }
    }
    /// Back to a view kept with `view`. One that fits itself is fitted again (the window may have another size).
    pub fn set_view(&mut self, v: View) {
        (self.zoom, self.scroll_x, self.scroll_y, self.auto_fit, self.view_back) = (v.zoom, v.scroll_x, v.scroll_y, v.auto_fit, v.back);
        self.fit_for = (-1.0, -1.0);
    }
    /// Timeline time at an absolute x position (points).
    pub fn time_at(&self, x: f32) -> f64 {
        self.scroll_x + ((x - self.lanes_rect.left()) / self.zoom) as f64
    }
    pub fn x_at(&self, t: f64) -> f32 {
        self.lanes_rect.left() + ((t - self.scroll_x) as f32) * self.zoom
    }
    /// Track index under an absolute y position (points), given the project (for track heights).
    pub fn track_at(&self, y: f32, project: &Project) -> Option<usize> {
        if y < self.lanes_rect.top() {
            return None;
        }
        let mut top = self.lanes_rect.top() - self.scroll_y;
        for i in row_order(project, self.show_kinds) {
            let h = project.tracks[i].height;
            if y >= top && y < top + h {
                return Some(i);
            }
            top += h;
        }
        None
    }
    /// Fit [0, duration] into `avail_w` points; `EMPTY_FIT` seconds with nothing to fit.
    pub fn zoom_to_fit(&mut self, duration: f64, avail_w: f32) {
        let d = if duration > 0.0 { duration.max(1.0) } else { EMPTY_FIT } as f32;
        self.first_fit = (duration <= 0.0).then_some(false);
        self.zoom = ((avail_w - 20.0).max(50.0) / d).clamp(0.5, 2000.0);
        self.scroll_x = 0.0;
        // ws:simplicity: an explicit fit turns auto-fit back on
        self.auto_fit = true;
        self.fit_for = (duration, avail_w);
        self.view_back = None;
    }
    /// ws:simplicity (change 3): refit while `auto_fit` is on and the content length or the lanes'
    /// width changed since the last fit, never under a drag (what is held would slide away). Returns true when it
    /// refitted.
    pub fn auto_fit_tick(&mut self, duration: f64) -> bool {
        let w = self.lanes_rect.width();
        if !self.auto_fit || self.drag.is_some() || !w.is_finite() || w < 50.0 {
            return false;
        }
        let (d0, w0) = self.fit_for;
        if (d0 - duration).abs() < 1e-6 && (w0 - w).abs() < 0.5 {
            return false;
        }
        self.zoom_to_fit(duration, w);
        true
    }
    /// ws:simplicity (change 5): frame `[a, b]` with a 10 % margin each side; a second call with the same
    /// span returns to the view before it.
    pub fn zoom_to_range(&mut self, a: f64, b: f64) {
        let before = self.view_back.take();
        if let Some(((z, x), _)) = before.filter(|(_, s)| *s == (a, b)) {
            self.zoom = z;
            self.scroll_x = x;
            self.auto_fit = false;
            return;
        }
        let w = self.lanes_rect.width();
        if !w.is_finite() || w < 50.0 || b <= a {
            return;
        }
        // (from one selection to the next, back is still the view before the first)
        self.view_back = Some((before.map_or((self.zoom, self.scroll_x), |b| b.0), (a, b)));
        let span = (b - a).max(0.05);
        let pad = span * 0.1;
        self.zoom = (w / (span + 2.0 * pad) as f32).clamp(0.5, 2000.0);
        self.scroll_x = (a - pad).max(0.0);
        self.auto_fit = false;
    }
    /// The visible span of time, in seconds (for the toolbar's readout, change 6).
    pub fn visible_span(&self) -> (f64, f64) {
        let w = (self.lanes_rect.width() / self.zoom.max(0.01)) as f64;
        (self.scroll_x, self.scroll_x + w.max(0.0))
    }
    /// Multiply zoom, keeping the time under `anchor_x` (absolute points) fixed if given. A manual zoom:
    /// auto-fit stops until the next Zoom to Fit, and the Zoom to Selection "back" step is forgotten.
    pub fn zoom_by(&mut self, factor: f32, anchor_x: Option<f32>) {
        self.auto_fit = false;
        self.view_back = None;
        let anchor_t = anchor_x.map(|x| self.time_at(x));
        self.zoom = (self.zoom * factor).clamp(0.5, 2000.0);
        if let (Some(t), Some(x)) = (anchor_t, anchor_x) {
            self.scroll_x = (t - ((x - self.lanes_rect.left()) / self.zoom) as f64).max(0.0);
        }
    }
    /// Scroll so `t` is visible (used when the playhead runs off-screen while playing). Suspended after a
    /// user pan until `t` is back in view.
    /// Scroll `t` into view unconditionally (an explicit seek: Home/End, prev/next cut, a subtitle
    /// click, an MCP `playback.seek`). Unlike `ensure_visible` a previous user pan does not suppress it.
    pub fn follow_playhead(&mut self, t: f64) {
        self.user_panned = false;
        self.ensure_visible(t);
    }
    pub fn ensure_visible(&mut self, t: f64) {
        let w = (self.lanes_rect.width() / self.zoom) as f64;
        if w <= 0.0 {
            return;
        }
        if t >= self.scroll_x && t <= self.scroll_x + w {
            self.user_panned = false;
        } else if !self.user_panned {
            self.scroll_x = (t - w * 0.1).max(0.0);
        }
    }
}

// `EditPoint`/`Side` (which side of a seam a click targets - plain=Both, Ctrl=Left/outgoing,
// Alt=Right/incoming, see `arm.rs`'s Seam zone) live in `model::ops::trim` - trim-model's keyboard
// actions (`app/trim_actions.rs`) build the same primitives, so this is the one shared type rather
// than a structurally-identical duplicate.
pub use crate::model::ops::trim::{EditPoint, Side};

pub struct TimelineCtx<'a> {
    pub project: &'a mut Project,
    pub selection: &'a mut Vec<Id>,
    /// Selected transition ids (timeline bands) - separate from the clip selection: clicking one
    /// kind of thing deselects the other, Ctrl adds within its own kind.
    pub sel_transitions: &'a mut Vec<Id>,
    pub playhead: &'a mut f64,
    /// Call with the project *before* mutating it (once per gesture) - pushes an undo snapshot. The
    /// label names the History row ("Ripple trim", "Roll edit", …); "" keeps the derived label.
    pub undo: &'a mut dyn FnMut(&Project, &'static str),
    pub waveforms: &'a mut WaveformCache,
    pub palette: &'a Palette,
    pub snap: bool,
    /// `Settings.snap_markers`: whether markers count as snap candidates (transitions/edges/in-out
    /// always do). ws:snap-engine.
    pub snap_markers: bool,
    /// `Settings.linked_selection`: a click picks the whole link group (Alt+click: just the clip). Off,
    /// the other way round.
    pub linked: bool,
    pub playing: bool,
    /// Thumbnail cache for video/image filmstrips. None = no filmstrips (e.g. headless tests).
    pub thumbs: Option<&'a mut ThumbCache>,
    /// Timeline ranges shaded in `palette.selection` at 15 % alpha (auto-cut "keep" preview). Empty = nothing.
    pub keep_ranges: &'a [(f64, f64)],
    /// Movie-mode pre-render coverage: merged `(from, to, ready)` runs, drawn as a bar along the top
    /// of the ruler. Empty = movie mode is off / nothing requested.
    pub prerender: &'a [(f64, f64, bool)],
    /// Active tool strip tool. Cut splits a clicked clip, Marker drops a marker, Stretch retimes an
    /// edge drag instead of trimming it; everything else behaves as Select.
    pub tool: crate::ui::tools::Tool,
    /// ws:timeline-trim-gestures - the one asset selected in the Library (None when zero or 2+ are):
    /// gates the clip menu's "Replace with Library Selection".
    pub library_selected: Option<Id>,
    // ---- ws:pro-timeline ----
    /// Active `TimelineView` preset (resolved from `Settings.timeline_views[state.view_idx]` by
    /// `app/timeline_pane.rs`, clamped) - gates the waveform/filmstrip/keyframe/clip-text paint passes.
    pub view: &'a TimelineView,
    /// `Settings.overview`: paint the inline overview minimap strip above the ruler.
    pub overview: bool,
    /// `Settings.boring_thr` (short_s, long_s): pacing tint thresholds.
    pub boring_thr: (f32, f32),
    /// Movie-mode pre-render coverage plus a realtime-safety flag per run: `(from, to, ready, heavy)`
    /// from `PreRender::segments_with_heavy` (export-deliver). Empty = movie mode off.
    pub realtime: &'a [(f64, f64, bool, bool)],
    // ---- ws:timeline-surface ----
    /// Every `Settings.timeline_views` preset, for the ruler's View ▸ menu (`view` is the active one).
    pub views: &'a [TimelineView],
    /// `Settings.timeline_waveform == "detailed"` (a track's `wave_detailed` overrides it).
    pub wave_detailed: bool,
    /// The Animator pane is on screen (the clip menu's Show / Hide Animations).
    pub animator_shown: bool,
}

#[derive(Default)]
pub struct TimelineResponse {
    /// The project was mutated (app marks dirty & re-renders).
    pub edited: bool,
    /// The playhead was moved by the user.
    pub seeked: bool,
    /// Files dropped via dnd `DragPayload::Path` - (path, timeline time, track index).
    pub dropped_files: Vec<(PathBuf, f64, Option<usize>)>,
    /// Other dnd payloads (Sequence / Template / Effect / Transition) dropped on the lanes - the app
    /// places them; an Effect or a Transition goes onto the clip that contains the reported time.
    pub dropped_other: Vec<(DragPayload, f64, Option<usize>)>,
    /// One entry per `dropped_other` one: where a Gallery card (`gallery_drop::drop_kind`) landed - the clip(s),
    /// the cut or the track it resolved to. None for any other payload, or when the pointer was not on a
    /// valid target (the app then says so instead of swallowing the gesture).
    pub dropped_aims: Vec<Option<gallery_drop::Aim>>,
    /// ws:preview-audio-only: media dropped with Ctrl+Shift - each song placed at the time with a linked
    /// audio visualizer (anything that is not audio is placed as usual).
    pub dropped_with_visualizer: Vec<(DragPayload, f64)>,
    /// Actions requested from the timeline's context menus (Retime, AddTransition, FreezeFrame, AutoCut, …).
    pub actions: Vec<crate::hotkeys::Action>,
    /// Container media replacement request - (clip id, pair mode).
    pub replace_container: Option<(Id, bool)>,
    /// A Sequence clip was double-clicked - the app calls `Project::open_sequence` with this sequence id.
    pub open_sequence: Option<Id>,
    /// "Edit labels…" was picked in a clip's colour submenu - the app opens its label editor.
    pub edit_labels: bool,
    /// "Import Subtitles…" from the subtitle lane's right-click - the app runs the file dialog.
    pub import_subtitles: bool,
    /// Clips dragged and let go where they could not go, so they are back where they were - the app says so.
    pub no_room: bool,
}

/// The parts of a clip that change its sound or picture level when dragged.
#[derive(Clone, Copy, PartialEq)]
enum Handle {
    Volume,
    FadeIn,
    FadeOut,
}

struct Drag {
    /// Pointer position where the gesture started.
    origin: Pos2,
    /// Project at gesture start - pushed as the undo snapshot on release, only if something changed.
    before: Project,
    g: Gesture,
    /// The candidate this gesture is currently snapped to (if any) - paints the accent guide line for
    /// the whole gesture and disappears once the pointer drifts out of threshold or the gesture ends.
    snapped: Option<f64>,
}

enum Gesture {
    /// Move `ids` (selection + links). `orig` = start time of each id at drag start; `tr` = track of the pressed
    /// clip; `dt`/`dtrack` = applied so far. `new_track` = the pointer is past the first/last row of `kind`,
    /// so releasing here adds a track and drops the clips on it. `magnetic` (the pressed track's flag):
    /// a blocked move is retried once on release through `Project::magnetic_move`, which shoves the
    /// neighbours instead of refusing; `want` = the last requested (dt, dtrack) even when refused.
    Move {
        ids: Vec<Id>,
        orig: Vec<f64>,
        kind: TrackKind,
        tr: usize,
        dt: f64,
        dtrack: i32,
        new_track: bool,
        magnetic: bool,
        want: (f64, i32),
    },
    /// Trim one or more edges by the SAME delta, each from its own press-time position - plain
    /// single-edge trim is the `ids.len() == 1` case; ws:pro-timeline's asymmetric multi-roller trim
    /// (Shift-click additional seams onto `TimelineState.rollers` first) is the general case. Each
    /// `(Id, bool)` pair is (clip, is-start-edge); `edge0` is that same clip's edge time at drag start.
    Trim { ids: Vec<(Id, bool)>, edge0: Vec<f64>, changed: bool },
    /// Rate-stretch one clip by dragging an edge: the source window (`src_len` source seconds) is kept
    /// and the speed follows the new duration.
    Stretch { id: Id, start: bool, edge: f64, src_len: f64, changed: bool },
    /// Drag the volume line of an audio clip vertically. `off` = how far from the line it was pressed, so
    /// the line moves with the pointer instead of jumping to it.
    Volume { id: Id, off: f32, changed: bool },
    /// Drag a fade handle horizontally (`out` = fade-out, else fade-in); `off` as in `Volume`, in seconds.
    Fade { id: Id, out: bool, off: f64, changed: bool },
    /// Drag the keyframe diamond(s) at clip-local time `t`: horizontally = time (every property keyed there),
    /// vertically = the value of curve-editor property `prop` (value-lane mode only), mapped through the
    /// value `range` captured at press so the diamond does not chase the pointer as the range grows.
    Keys { id: Id, t: f64, prop: Option<usize>, range: (f64, f64), changed: bool },
    /// ws:keyframe-blocks - drag an applied block's bar (`stretch` = its right edge): re-times block `i`
    /// of clip `id` from its press-time start/length, carrying its keys (`Project::retime_key_block`).
    Block { id: Id, i: usize, stretch: bool, t0: f64, dur0: f64, changed: bool },
    /// Drag a transition band edge (duration changes symmetrically around the cut).
    TransDur { track: usize, id: Id, changed: bool },
    /// Drag a marker: project marker (`clip` = None) or clip-local marker.
    Marker { id: Id, clip: Option<Id>, changed: bool },
    /// Spacer tool: shift every clip starting at or after the press time. `room` = how far left the
    /// group can go before it hits the clip in front of it (or 0).
    Spacer { ids: Vec<Id>, dt: f64, room: f64 },
    /// Drag a ruler in/out handle (`out` = the out point, else the in point); snapped, clamped so
    /// in <= out.
    InOut { out: bool, changed: bool },
    // ---- ws:timeline-trim-gestures: arm()-routed trims. Roll/Slip/Slide touch <= 3 clips and edit
    // the live project per frame like Trim; RippleTrim/Segment only carry a delta and ghost-paint,
    // the single model call happens on release (a live ripple would evict every downstream span
    // per frame on a long timeline). ----
    /// Alt+edge: move the shared cut between `left` and `right` (`Project::roll_edit`); `cut0` = the
    /// cut at press.
    Roll { left: Id, right: Id, cut0: f64, changed: bool },
    /// Alt+body: slide the source window under a fixed rect (`Project::slip`); `src0` = each id's
    /// `src_in` at press, so a clamped clip never drifts from the pointer.
    Slip { ids: Vec<Id>, src0: Vec<f64>, changed: bool },
    /// Ctrl+Alt+body: move one clip while its abutting neighbours absorb the change
    /// (`Project::slide`); `start0` = its start at press.
    Slide { id: Id, start0: f64, changed: bool },
    /// Ctrl+edge (or a plain edge on a magnetic track): trim `ids`' `start` edge from `edge0` by `dt`
    /// and shift everything downstream on the ripple tracks - ghost only until release, then one
    /// `Project::ripple_trim` per id (the first ripples, linked followers plain-trim into the room it
    /// made). `multi` (Ctrl+Alt+edge) = the selection's same-side edges via `Project::trim_edges`
    /// instead: all-or-nothing, no downstream shift.
    RippleTrim { ids: Vec<Id>, start: bool, edge0: f64, dt: f64, multi: bool },
    /// Ctrl+Shift+body: Premiere-style insert move of the pressed clip's link group. `spans` = each
    /// id's (track, start, end) at press; on release each is extracted from its own track and
    /// re-inserted `dt` later (`gestures::segment_move`). Ghost only until then.
    Segment { ids: Vec<Id>, spans: Vec<(usize, f64, f64)>, dt: f64 },
}

/// Deferred project mutation (collected while the project is borrowed for drawing). Only for what an
/// `Action` can't express - a clicked id, time or track (ws:timeline-surface: Split / Delete / Link /
/// Enable / Add Track / container make-unmake push their Action instead, one code path each).
enum Act {
    RemoveTrack(usize),
    RemoveTracks(Vec<Id>),
    Mute(usize),
    Solo(usize),
    /// A library asset dropped at (time, track under the pointer); the `GestureKind` is `arm()`'s
    /// Drop-zone row for the modifiers held at release (Ctrl = splice, Alt = overwrite, Shift = place
    /// on a new track on top, else the plain free placement). ws:timeline-trim-gestures.
    DropAsset(Id, f64, Option<usize>, GestureKind),
    /// ws:timeline-trim-gestures - Delete with a gap selected: `Project::close_gap_at(track, t)`.
    CloseGap(usize, f64),
    /// ws:timeline-trim-gestures - clip menu "Un-nest": `Project::unnest`.
    Unnest(Id),
    /// ws:timeline-trim-gestures - clip menu "Replace with Library Selection": `Project::replace_clip`
    /// with `TimelineCtx::library_selected`.
    ReplaceClip(Id),
    /// Colour label for the selection (0 = none / inherit asset).
    Label(u8),
    /// Copy the selection's effective labels onto their assets.
    LabelToAsset,
    /// Right-click quick-change: toggle a shared effect kind's enabled state across the selection.
    /// The new state is the opposite of the first selected clip carrying that kind (mirrors the
    /// Inspector's "first sets the baseline" convention, just with nothing to diff since the menu
    /// only offers one action - toggle - rather than a value picker).
    ToggleEffect(EffectKind),
    /// Right-click quick-change: "Stretch to Screen" on every selected clip with a native size -
    /// `Project::fit_clip_to_screen(id, true)`, applied per clip (each against its own native size).
    StretchToScreen,
    /// Right-click ▸ Transform: flip / rotate / fit every selected visual clip.
    Transform(crate::model::ops::Xf),
    /// Right-click quick-change: "Fit to Screen" on every selected clip with a native size -
    /// `Project::fit_clip_to_screen(id, false)`.
    FitToScreen,
    /// Set the easing of every property keyed at clip-local time `t`.
    SetEase(Id, f64, Ease),
    /// Delete every keyframe at clip-local time `t`.
    DelKeys(Id, f64),
    /// ws:keyframe-blocks - re-ease / delete applied block `i` of a clip (its bar's menu).
    EaseBlock(Id, usize, Ease),
    DelBlock(Id, usize),
    RemoveTransition(Id),
    /// "Save to Gallery…" on a transition band: select it, then ask the app for the dialog.
    SaveTransition(Id),
    RemoveTransitions(Vec<Id>),
    /// Right-click quick-change: absolute-overwrite every listed transition's kind. Unlike
    /// `inspector.rs`'s `transition_section` (diff-against-first, only fields the user actually
    /// touched get written), a menu click IS the new value, so there's nothing to diff against.
    SetTransitionsKind(Vec<Id>, TransitionKind),
    /// Right-click quick-change: absolute-overwrite every listed transition's ease (see
    /// `SetTransitionsKind`).
    SetTransitionsEase(Vec<Id>, Ease),
    /// Re-anchor one transition relative to its clip (`menus::TransPos`), keeping its settings.
    MoveTransition(Id, menus::TransPos),
    /// Add a project marker at this timeline time.
    AddMarker(f64),
    /// tools-panel: the Marker tool's drag - a range marker (start, duration).
    AddRangeMarker(f64, f64),
    /// tools-panel: the Pen tool's click - a keyframe holding the current value on the clip's opacity
    /// (volume on an audio track) at clip-local time t.
    PenKey(Id, f64, bool),
    /// Razor tool: split every clip crossing this timeline time.
    SplitAt(f64),
    RenameMarker(Id, String),
    DelMarker(Id),
    MarkerLabel(Id, u8),
    /// ws:zones-markers: set a marker's category ("" = none).
    MarkerCategory(Id, String),
    /// ws:zones-markers: lay an empty effect zone (None = whole timeline, Some = that track) and pick it.
    AddZone(Option<Id>),
    /// Route the selected audio clips to a bus (0 = inherit the track's).
    Bus(Id),
    /// Replace media of a container clip.
    ReplaceContainerMedia(Id),
    /// Replace media of a container clip and linked audio.
    ReplaceContainerPair(Id),
    // ---- ws:pro-timeline ----
    /// Header inline rename commit -> `Project::rename_track` (trim-model).
    RenameTrack(usize, String),
    /// Header colour swatch / context-menu pick -> `Project::set_track_color` (trim-model).
    SetTrackColor(usize, Option<[u8; 3]>),
    /// Header drag-grip release -> `Project::move_track` (trim-model). `true` = up.
    ReorderTrack(usize, bool),
    /// Track menu ▸ Waveform -> `Project::set_track_waveform` (None = follow the setting).
    SetTrackWaveform(usize, Option<bool>),
    // ---- ws:forum-ui ----
    /// Track menu ▸ Duplicate Track -> `Project::duplicate_track`.
    DuplicateTrack(usize),
    /// Clip menu ▸ Layout -> `Project::apply_layout` over the selection.
    Layout(crate::model::ops::findability::Layout),
    /// Clip menu ▸ Censor -> `Project::censor` over In/Out, else the selection's span.
    Censor(crate::model::ops::findability::Censor),
    // ---- ws:parity-audio ----
    /// Track menu ▸ Auto Fade / Smooth Seams -> `Project::set_track_audio_edges`.
    SetTrackAudioEdges(usize, Option<f32>, Option<bool>),
}

impl Act {
    /// History row of the Acts that push their undo step up front; the others set theirs once they worked.
    fn label(&self, p: &Project) -> &'static str {
        match self {
            Act::SplitAt(_) => "Split",
            Act::RemoveTrack(_) => "Delete track",
            Act::RemoveTracks(_) => "Delete tracks",
            Act::Mute(ti) => match p.tracks.get(*ti).map(|t| (t.kind, t.muted)) {
                Some((TrackKind::Video, false)) => "Hide track",
                Some((TrackKind::Video, true)) => "Show track",
                Some((_, true)) => "Unmute track",
                _ => "Mute track",
            },
            Act::Solo(_) => "Solo track",
            Act::DropAsset(..) => "Place media",
            Act::Label(_) | Act::LabelToAsset => "Label",
            Act::ToggleEffect(_) => "Toggle effect",
            Act::StretchToScreen => "Stretch to screen",
            Act::FitToScreen => "Fit to screen",
            Act::Transform(_) => "Transform",
            Act::SetEase(..) | Act::EaseBlock(..) => "Easing",
            Act::DelKeys(..) => "Delete keyframe",
            Act::DelBlock(..) => "Delete keyframe block",
            Act::PenKey(..) => "Add keyframe",
            Act::RemoveTransition(_) => "Remove transition",
            Act::RemoveTransitions(_) => "Remove transitions",
            Act::SetTransitionsKind(..) => "Transition type",
            Act::SetTransitionsEase(..) => "Transition easing",
            Act::MoveTransition(..) => "Move transition",
            Act::AddMarker(_) | Act::AddRangeMarker(..) => "Add marker",
            Act::RenameMarker(..) => "Rename marker",
            Act::DelMarker(_) => "Delete marker",
            Act::MarkerLabel(..) | Act::MarkerCategory(..) => "Marker label",
            Act::AddZone(_) => "Add effect zone",
            Act::Bus(_) => "Audio bus",
            Act::ReplaceContainerMedia(_) | Act::ReplaceContainerPair(_) => "Replace media",
            Act::CloseGap(..)
            | Act::Unnest(_)
            | Act::ReplaceClip(_)
            | Act::SaveTransition(_)
            | Act::RenameTrack(..)
            | Act::SetTrackColor(..)
            | Act::ReorderTrack(..)
            | Act::SetTrackWaveform(..)
            | Act::DuplicateTrack(_)
            | Act::Layout(_)
            | Act::Censor(_)
            | Act::SetTrackAudioEdges(..) => "",
        }
    }
}

mod arm;
mod cue_lane;
mod zone_lane; // ws:zones-markers
mod marker_range; // ws:zones-markers
pub(crate) mod gallery_drop;
mod gestures;
mod header;
mod menus;
mod paint;
mod snap;
#[cfg(test)]
mod tests;

/// tools-panel: the pointer over the lanes for each tool (None = whatever the widget under it says).
fn tool_cursor(tool: Tool, alt: bool) -> Option<CursorIcon> {
    Some(match tool {
        Tool::TrackForward => CursorIcon::ResizeEast,
        Tool::TrackBackward => CursorIcon::ResizeWest,
        Tool::Ripple => CursorIcon::ResizeColumn,
        Tool::Rolling | Tool::Stretch | Tool::Spacer => CursorIcon::ResizeHorizontal,
        Tool::Slip => CursorIcon::AllScroll,
        Tool::Slide => CursorIcon::Move,
        Tool::Cut | Tool::Marker => CursorIcon::Crosshair,
        Tool::Pen => CursorIcon::Cell,
        Tool::Hand => CursorIcon::Grab,
        Tool::Zoom if alt => CursorIcon::ZoomOut,
        Tool::Zoom => CursorIcon::ZoomIn,
        _ => return None,
    })
}

/// tools-panel: a Zoom (Alt: out) or Track Select (Shift: that track only) click at `pos`.
fn tool_click(
    tool: Tool,
    state: &mut TimelineState,
    project: &Project,
    sel: &mut Vec<Id>,
    pos: Pos2,
    mods: egui::Modifiers,
) {
    match tool {
        Tool::Zoom => state.zoom_by(if mods.alt { 0.5 } else { 2.0 }, Some(pos.x)),
        Tool::TrackForward | Tool::TrackBackward => {
            let track = if mods.shift { state.track_at(pos.y, project) } else { None };
            *sel = project.clips_from(state.time_at(pos.x).max(0.0), track, tool == Tool::TrackBackward);
        }
        _ => {}
    }
}

// `arm()` is the single source of truth for what a press becomes (gestures.rs routes every body/edge/
// lane/drop press through it - ws:timeline-trim-gestures); SnapKind is consumed by timeline.snap_query
// in tools_timeline.rs, a sibling module, not by mod.rs itself.
#[allow(unused_imports)]
pub(crate) use arm::{arm, GestureKind, TrackFlags, Zone};
use gestures::gap_at;
// ws:timeline-trim-gestures - App-level Delete/RippleDelete (actions.rs) routes through this, so the
// key and the clip menu (which pushes that Action) respect a magnetic track's "Delete closes the gap".
pub(crate) use gestures::{close_all_gaps, delete_clips_magnetic};
#[allow(unused_imports)] // label_menu: called directly by the test module
use menus::{clip_menu, key_menu, label_menu, paste_menu, shared_effect_kinds, transition_menu, ClipMenu};
pub(crate) use paint::{row_top, LIMIT};
// ---- ws:pro-timeline ---- pure grouping/classification fns, reused by tools_timeline_pro.rs's
// `timeline.dupes`/`timeline.pacing` MCP tools (a sibling module tree, so `pub(crate)` re-export here).
use paint::*;
pub(crate) use paint::{dupe_groups, pacing_spans};
// `nearest` is only used by the test module's `nearest_within_threshold` (via this glob import);
// selftest/release builds never call it directly.
#[allow(unused_imports)]
use snap::nearest;
use snap::{snap_playhead, snap_target};
#[allow(unused_imports)]
pub(crate) use snap::{snap_thr, snap_time, target, SnapKind};

pub fn show(ui: &mut egui::Ui, state: &mut TimelineState, mut c: TimelineCtx<'_>) -> TimelineResponse {
    let mut out = TimelineResponse::default();
    let pal = *c.palette;
    let full = ui.available_rect_before_wrap();
    ui.allocate_rect(full, Sense::hover());
    let id = ui.id().with("timeline");
    let content_h: f32 = row_order(c.project, state.show_kinds).map(|i| c.project.tracks[i].height).sum();
    let sub_h = if c.project.subtitles.is_empty() { 0.0 } else { state.sub_h };
    let zone_h = zone_lane::height(c.project); // ws:zones-markers: the effect-zone lane (0 without a zone)
    // ---- ws:pro-timeline: inline overview minimap (Settings.overview). ws:timeline-surface: the
    // sequence tab strip that sat above it is gone - the Timeline pane's own tab carries the sequence. ----
    let overview_h: f32 = if c.overview { 28.0 } else { 0.0 };
    let top_strip_h = overview_h;
    let vbar_w = if content_h > full.height() - top_strip_h - RULER_H - zone_h - sub_h - HBAR_H { VBAR_W } else { 0.0 };
    let ruler = Rect::from_min_max(
        pos2(full.left() + state.header_w, full.top() + top_strip_h),
        pos2(full.right(), full.top() + top_strip_h + RULER_H),
    );
    let zones_lane =
        Rect::from_min_max(pos2(ruler.left(), ruler.bottom()), pos2(full.right() - vbar_w, ruler.bottom() + zone_h));
    let subs_lane =
        Rect::from_min_max(pos2(ruler.left(), zones_lane.bottom()), pos2(full.right() - vbar_w, zones_lane.bottom() + sub_h));
    let lanes =
        Rect::from_min_max(pos2(ruler.left(), subs_lane.bottom()), pos2(full.right() - vbar_w, full.bottom() - HBAR_H));
    let header = Rect::from_min_max(pos2(full.left(), lanes.top()), pos2(lanes.left(), full.bottom()));
    let body = Rect::from_min_max(pos2(full.left(), lanes.top()), lanes.max);
    state.lanes_rect = lanes;
    // the first clips of an empty timeline come into view whole; after that the zoom is the user's
    if let Some(was_empty) = state.first_fit {
        // (a file still being read has no length yet)
        let reading = |cl: &Clip| c.project.asset(cl.asset).is_some_and(|a| crate::engine::import::is_probing(&a.path));
        if c.project.tracks.iter().all(|t| t.clips.is_empty()) {
            state.first_fit = Some(true);
        } else if !was_empty || !c.project.all_clips().any(|(_, cl)| reading(cl)) {
            state.first_fit = None;
            if was_empty && state.x_at(c.project.duration()) > lanes.right() {
                let auto = state.auto_fit; // (off: the user has zoomed the empty timeline by hand)
                state.zoom_to_fit(c.project.view_len().max(EMPTY_FIT), lanes.width());
                state.auto_fit = auto;
            }
        }
    }
    if c.playing {
        state.ensure_visible(*c.playhead);
    } else {
        state.user_panned = false;
    }
    let (mods, pointer, primary_down, escape) =
        ui.input(|i| (i.modifiers, i.pointer.latest_pos(), i.pointer.primary_down(), i.key_pressed(egui::Key::Escape)));
    // `rect_contains_pointer` respects layers: a popup or window over the rows is not "the cursor on a track"
    state.hover_track =
        if ui.rect_contains_pointer(body) { pointer.and_then(|p| state.track_at(p.y, c.project)) } else { None };
    state.hover_time = pointer.filter(|_| ui.rect_contains_pointer(body)).map(|p| state.time_at(p.x));
    // Esc aborts the gesture: put the project back as it was at press time and drop the band.
    if escape {
        state.band = None;
        state.gap_sel = None;
        state.grab = None;
        if let Some(d) = state.drag.take() {
            *c.project = d.before;
        }
    }
    // a selected gap only lives while it still is one (an edit, undo or project swap can fill it)
    if let Some((ti, a, b)) = state.gap_sel {
        if gap_at(c.project, ti, (a + b) * 0.5) != Some((a, b)) {
            state.gap_sel = None;
        }
    }

    // ---- scroll / zoom (only when hovered) ----
    if ui.rect_contains_pointer(full) {
        if let Some(pos) = pointer {
            let sx = state.scroll_x;
            let (mut delta, zoom) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta()));
            // ws:simplicity (change 1): with `wheel_zoom` the plain wheel zooms around the pointer and
            // Ctrl+wheel (egui's zoom modifier) scrolls up and down; a trackpad pinch (Event::Zoom) zooms
            // either way. Shift+wheel stays horizontal (egui folds it into delta.x), Alt+wheel stays
            // track height (below). Two fingers on a Mac's trackpad are no wheel: they always pan, and zoom with
            // Command as a pinch does.
            #[cfg(windows)]
            let wheel_zoom = state.wheel_zoom;
            #[cfg(target_os = "macos")]
            let wheel_zoom = state.wheel_zoom && !crate::mac::keys::touch_scroll();
            #[cfg(target_os = "macos")]
            crate::mac::keys::wheel_zooms_here(ui.ctx(), state.wheel_zoom);
            let pinch: f32 = ui.input(|i| i.events.iter().map(|e| if let egui::Event::Zoom(f) = e { *f } else { 1.0 }).product());
            let mut zoom = zoom;
            // the whole of a turn is what it was when the wheel moved, whatever is let go meanwhile
            let turned = ui.input(|i| i.events.iter().rev().find_map(|e| if let egui::Event::MouseWheel { modifiers, .. } = e { Some(*modifiers) } else { None }));
            if turned.is_some() || (delta == egui::Vec2::ZERO && zoom == 1.0) {
                state.wheel_mods = turned;
            }
            let mods = state.wheel_mods.unwrap_or(mods);
            if wheel_zoom && zoom != 1.0 && !mods.alt && pinch == 1.0 {
                // Ctrl+wheel: vertical scroll, sized like a plain wheel notch (egui spreads a notch over some frames:
                // the last ones come after the key was let go)
                delta.y += zoom.ln() * 400.0;
                zoom = 1.0;
            } else if wheel_zoom && !mods.alt && !mods.shift && !mods.command && delta.y != 0.0 && delta.x.abs() < 0.5 {
                zoom *= (delta.y * 0.0035).exp();
                delta.y = 0.0;
            }
            if zoom != 1.0 {
                state.zoom_by(zoom.clamp(0.5, 2.0), Some(pos.x));
            }
            if delta != egui::Vec2::ZERO {
                if mods.alt {
                    if sub_h > 0.0 && subs_lane.contains(pos) {
                        state.sub_h = (state.sub_h + delta.y * 0.25).clamp(SUB_LANE_H, 80.0);
                    } else if let Some(ti) = state.track_at(pos.y, c.project) {
                        let t = &mut c.project.tracks[ti];
                        t.height = (t.height + delta.y * 0.25).clamp(MIN_TRACK_H, MAX_TRACK_H);
                    }
                } else {
                    state.scroll_x = (state.scroll_x - (delta.x / state.zoom) as f64).max(0.0);
                    state.scroll_y -= delta.y;
                }
            }
            if state.scroll_x != sx {
                state.user_panned = true;
                state.auto_fit = false;
            }
        }
    }
    state.scroll_y = state.scroll_y.clamp(0.0, (content_h - lanes.height()).max(0.0));

    let small = egui::TextStyle::Small.resolve(ui.style());
    let font = egui::TextStyle::Body.resolve(ui.style());
    let painter = ui.painter().clone();
    let bp = painter.with_clip_rect(body);
    let lp = painter.with_clip_rect(lanes);
    let rp = painter.with_clip_rect(ruler);
    painter.rect_filled(full, 0, pal.bg);
    painter.rect_filled(Rect::from_min_max(full.min, pos2(header.right(), full.bottom())), 0, pal.header);
    painter.rect_filled(ruler, 0, pal.header);
    // ---- inline overview minimap (Settings.overview): fit-to-window clip strip, click/drag scrubs ----
    if c.overview {
        let ov = Rect::from_min_max(
            pos2(full.left() + state.header_w, full.top()),
            pos2(full.right(), full.top() + overview_h),
        );
        let op = painter.with_clip_rect(ov);
        op.rect_filled(ov, 0, pal.header);
        let dur = c.project.view_len().max(1.0); // ws:max-duration: the strip spans the limit too
        for (_, cl) in c.project.all_clips() {
            let x0 = ov.left() + (cl.start / dur) as f32 * ov.width();
            let x1 = (ov.left() + (cl.end() / dur) as f32 * ov.width()).max(x0 + 1.0);
            let color = label_color(c.project, c.project.clip_label(cl), pal.clip_color(cl.kind));
            op.rect_filled(Rect::from_min_max(pos2(x0, ov.top() + 2.0), pos2(x1, ov.bottom() - 2.0)), 0, color);
        }
        if let Some(m) = c.project.limit() {
            op.vline(ov.left() + (m / dur) as f32 * ov.width(), ov.y_range(), Stroke::new(1.5, LIMIT));
        }
        let phx = ov.left() + (*c.playhead / dur) as f32 * ov.width();
        op.vline(phx, ov.y_range(), Stroke::new(1.5, pal.playhead));
        let ov_resp = ui.interact(ov, id.with("overview"), Sense::click_and_drag());
        if let Some(pos) = ov_resp.interact_pointer_pos().filter(|_| ov_resp.clicked() || ov_resp.dragged()) {
            let frac = ((pos.x - ov.left()) / ov.width()).clamp(0.0, 1.0) as f64;
            *c.playhead = c.project.snap_frame(frac * dur);
            out.seeked = true;
        }
    }
    // ws:pro-timeline: boring-detector pacing bands (short/long clips), under the ticks
    paint_pacing(&rp, c.project, state, ruler, c.boring_thr, &pal);

    // in/out shading (ruler + lanes)
    let (ip, op) = (c.project.in_point, c.project.out_point);
    if ip.is_some() || op.is_some() {
        let xa = ip.map(|t| state.x_at(t)).unwrap_or(lanes.left()).max(lanes.left());
        let xb = op.map(|t| state.x_at(t)).unwrap_or(lanes.right()).min(lanes.right());
        if xb > xa {
            painter.rect_filled(
                Rect::from_min_max(pos2(xa, ruler.top()), pos2(xb, lanes.bottom())),
                0,
                pal.in_out.gamma_multiply(0.12),
            );
        }
        // each mark a line with a flag at the bottom of the ruler pointing into the range (drag it; marker
        // flags keep the top)
        for (t, dir) in [(ip, 1.0f32), (op, -1.0)].into_iter().filter_map(|(t, d)| Some((t?, d))) {
            let x = state.x_at(t);
            rp.vline(x, ruler.y_range(), Stroke::new(1.5, pal.in_out));
            let bot = ruler.bottom() - 1.0;
            let flag = vec![pos2(x, bot - 9.0), pos2(x + dir * 7.0, bot - 6.0), pos2(x + dir * 7.0, bot), pos2(x, bot)];
            rp.add(egui::Shape::convex_polygon(flag, pal.in_out, Stroke::NONE));
        }
    }

    // lanes background response first so clips (added later) win hit-testing
    let lanes_resp = ui.interact(lanes, id.with("lanes"), Sense::click_and_drag());
    let ruler_resp = ui.interact(ruler, id.with("ruler"), Sense::click_and_drag());
    // ws:simplicity (change 8): double-click the ruler to fit the whole project
    if ruler_resp.double_clicked() {
        out.actions.push(crate::hotkeys::Action::ZoomFit);
    }
    // playhead line: registered before the clips so egui's thin-widget tie-break lets the 6 px edge handles
    // beat the 8 px playhead, which still beats clip bodies
    let px = state.x_at(*c.playhead);
    let ph_resp = ui
        .interact(
            Rect::from_x_y_ranges(px - 4.0..=px + 4.0, lanes.y_range()).intersect(lanes),
            id.with("ph"),
            Sense::click_and_drag(),
        )
        .on_hover_cursor(CursorIcon::ResizeHorizontal);

    // the row under the press is where Ctrl+V pastes - right-click counts, so the context menu's
    // Paste lands on the row you opened it over
    if ui.input(|i| i.pointer.primary_pressed() || i.pointer.secondary_pressed()) {
        if let Some(ti) = pointer.filter(|p| lanes.contains(*p)).and_then(|p| state.track_at(p.y, c.project)) {
            state.last_track = Some(ti);
        }
    }

    let mut act: Option<Act> = None;
    let mut click: Option<Id> = None;
    let mut trans_click: Option<Id> = None;
    // drop selected transitions that no longer exist (removed, pruned, project swapped)
    c.sel_transitions.retain(|id| c.project.tracks.iter().any(|t| t.transitions.iter().any(|x| x.id == *id)));
    // spacer tool: a press on empty lane space opens a gap instead of rubber-banding
    let mut start_spacer = false;
    let mut start_move: Option<Id> = None;
    let mut start_trim: Option<(Id, bool)> = None;
    // the pressed volume line / fade handle: `start_grab` once it is dragged, `tapped` when it was only clicked
    let mut start_grab: Option<(Id, Handle, Pos2)> = None;
    let mut tapped: Option<(Id, Handle)> = None;
    if let Some((cid, h, origin)) = state.grab {
        let moved = pointer.map_or(0.0, |p| p.distance(origin));
        // held still for a while first (egui then calls it a drag too): one point is enough
        let held = ui.input(|i| i.pointer.is_decidedly_dragging());
        if moved > GRAB_SLOP || (held && moved >= 1.0) {
            start_grab = state.grab.take();
        } else if !primary_down {
            tapped = Some((cid, h));
            state.grab = None;
        }
    }
    let grabbing =
        start_grab.is_some() || matches!(&state.drag, Some(Drag { g: Gesture::Volume { .. } | Gesture::Fade { .. }, .. }));
    let mut start_key: Option<(Id, f64, Option<usize>)> = None;
    let mut start_block: Option<(Id, usize, bool)> = None;
    let block_hits: Vec<(Id, usize, Rect)> = Vec::new(); // ws:animator: no bars on clips
    let mut start_trans: Option<(usize, Id)> = None;
    let mut start_marker: Option<(Id, Option<Id>)> = None;
    let mut resize: Option<(usize, f32)> = None;
    // header Lock/Ripple/Magnetic toggles: deferred like `resize`, applied after the Act match with no
    // undo push (every Act pushes one unconditionally) - ws:timeline-trim-gestures
    let mut track_toggle: Option<(usize, TrackFlag)> = None;
    let mut divider_y: Option<f32> = None;
    // track-resize handle rects, collected as they're laid out below so the rubber-band-start check
    // (near the end of this function) can tell a resize press from an empty-lane press
    let mut handle_rects: Vec<Rect> = Vec::new();
    let key_hits: Vec<(Id, f64, Pos2, Option<usize>)> = Vec::new(); // ws:animator: no keys on clips
    let mut marker_hits: Vec<(Id, Id, Rect)> = Vec::new();
    let linked_sel = c.project.expand_links(c.selection);
    let thin = Stroke::new(1.0, pal.border);
    // rubber band: hit-tested while the rows are painted, applied on release
    let band_rect = state.band.map(|(o, _)| Rect::from_two_pos(o, pointer.unwrap_or(o)).intersect(lanes));
    let mut band_ids: Vec<Id> = Vec::new();
    let mut band_trans: Vec<Id> = Vec::new();
    // marker rename buffer, moved out of `state` so the menu closures can borrow it while `state` paints
    let mut rename = state.rename.take();
    let mut seek_marker: Option<f64> = None;
    let labels: &[Label] = &c.project.labels;
    let cats: &[Label] = &c.project.marker_categories; // ws:zones-markers
    let buses: &[crate::model::Bus] = &c.project.buses;
    // multi-clip right-click "Effects" quick-toggle: only offered when 2+ selected clips share a kind
    let shared_effects = shared_effect_kinds(c.project, c.selection);

    // ---- ws:forum-ui: drag the track-name column's right edge to resize it ----
    {
        let edge = Rect::from_min_max(pos2(header.right() - 5.0, header.top()), pos2(header.right() - 0.5, header.bottom()));
        let r = ui
            .interact(edge, id.with("header-resize"), Sense::drag())
            .on_hover_cursor(CursorIcon::ResizeHorizontal)
            .on_hover_text("Drag to widen the track names");
        if r.dragged() {
            state.header_w = (state.header_w + r.drag_delta().x).clamp(HEADER_W, HEADER_MAX_W);
        }
        if r.drag_stopped() {
            state.header_w_done = Some(state.header_w);
        }
        if r.hovered() || r.dragged() {
            painter.vline(header.right() - 0.5, header.y_range(), Stroke::new(2.0, pal.accent));
        }
    }
    // ---- rows ----
    let mut y = lanes.top() - state.scroll_y;
    for ti in row_order(c.project, state.show_kinds) {
        let track = &c.project.tracks[ti];
        let row = Rect::from_min_max(pos2(lanes.left(), y), pos2(lanes.right(), y + track.height));
        y += track.height;
        if track.kind == TrackKind::Video {
            divider_y = Some(row.bottom());
        }
        if row.bottom() < lanes.top() || row.top() > lanes.bottom() {
            continue;
        }
        bp.hline(body.x_range(), row.bottom() - 0.5, thin);

        let tid = id.with(track.id);
        let active = c.project.active(ti);
        if let Some(a) = header::draw_header(
            ui,
            &bp,
            header,
            row,
            id,
            &pal,
            &font,
            &small,
            track,
            ti,
            active,
            &mut track_toggle,
            &mut state.track_rename,
            state.show_kinds,
            &mut state.sel_tracks,
        ) {
            act = Some(a);
        }
        // ws:pro-timeline - track/bus volume automation line, audio tracks only (a video track's
        // volume stays at the wave-0 default unity gain; painting a flat line for every one would be
        // pure visual noise with nothing to show).
        if track.kind == TrackKind::Audio {
            let hcell = Rect::from_min_max(pos2(header.left(), row.top()), pos2(header.right(), row.bottom()));
            paint_automation(&bp, track, hcell, &pal);
        }
        // ws:timeline-trim-gestures - a locked lane reads as "hands off": hatched under its clips
        if track.locked {
            hatch(&lp, row.intersect(lanes), pal.text_dim.gamma_multiply(0.25));
        }
        // and the selected gap (see `gap_sel`) is hatched in the accent so Delete's target is obvious
        if let Some((_, ga, gb)) = state.gap_sel.filter(|&(gti, _, _)| gti == ti) {
            let gr =
                Rect::from_min_max(pos2(state.x_at(ga), row.top() + 1.0), pos2(state.x_at(gb), row.bottom() - 1.0))
                    .intersect(lanes);
            if gr.is_positive() {
                hatch(&lp.with_clip_rect(gr), gr, pal.accent.gamma_multiply(0.6));
                lp.rect_stroke(gr, 0, Stroke::new(1.0, pal.accent), StrokeKind::Inside);
            }
        }

        // ws:simplicity (change 54): a locked track reads at a glance - its lane is lightly hatched
        if track.locked {
            let lr = Rect::from_x_y_ranges(lanes.x_range(), row.y_range()).intersect(lanes);
            if lr.is_positive() {
                hatch(&lp.with_clip_rect(lr), lr, pal.text.gamma_multiply(0.07));
            }
        }

        // clips
        for clip in &track.clips {
            let (x0, x1) = (state.x_at(clip.start), state.x_at(clip.end()));
            if x1 < lanes.left() || x0 > lanes.right() {
                continue;
            }
            let rect = Rect::from_min_max(pos2(x0, row.top() + 1.0), pos2(x1, row.bottom() - 1.0));
            let vis = rect.intersect(lanes);
            if let Some(br) = band_rect {
                if br.intersects(rect) {
                    band_ids.push(clip.id);
                }
            }
            // custom labels win over the per-kind fill (Shape / Adjustment have their own)
            let clip_label = c.project.clip_label(clip);
            // ws:html-layer: a layer made from HTML source has its own colour, a </> mark and no filmstrip
            // (its picture is a cache of the code, not footage)
            let is_html = clip.uses_asset() && c.project.asset(clip.asset).is_some_and(|a| a.html.is_some());
            let mut slow_tip: Option<(Rect, String)> = None;
            let mut color = label_color(c.project, clip_label, if is_html { HTML_CLIP } else { pal.clip_color(clip.kind) });
            let dimmed = !clip.enabled || !active;
            if dimmed {
                color = color.gamma_multiply(0.5);
            }
            let cr = CornerRadius::same(pal.clip_rounding as u8);
            if crate::theme::aero() && vis.width() >= 2.0 {
                // ws:simplicity: Aero clips are glossy gels with a clear edge (painted over the visible
                // part only, so a long clip zoomed in costs the same as a short one)
                crate::theme::gloss(&lp, vis, pal.clip_rounding, color, false);
            } else {
                lp.rect_filled(rect, cr, color);
                lp.rect_stroke(rect, cr, thin, StrokeKind::Inside);
            }
            if clip.container {
                lp.rect_stroke(rect, cr, Stroke::new(1.5, pal.accent), StrokeKind::Inside);
            }
            // sub-pixel clips (zoomed way out): fill only - no text, waveform, diamonds or hit-testing.
            // ponytail: 4 pt is well under the ~18 pt a clip needs for its trim handles, and the rubber
            // band still catches them; give them their own interact if that ever bites.
            let detailed = vis.width() >= 4.0;
            if clip.kind == ClipKind::Adjustment && detailed {
                hatch(&lp.with_clip_rect(vis), vis, pal.text.gamma_multiply(0.25));
            } else if clip.is_empty_container() && detailed {
                hatch(&lp.with_clip_rect(vis), vis, pal.accent.gamma_multiply(0.35));
            } else if is_html && detailed {
                hatch(&lp.with_clip_rect(vis), vis, Color32::WHITE.gamma_multiply(0.10)); // ws:html-layer
            }
            if !detailed {
                if c.selection.contains(&clip.id) {
                    selected_outline(&lp, rect, cr, &pal);
                }
                continue;
            }
            // ws:pro-timeline: the active TimelineView preset gates waveform/filmstrip/keyframe/text
            let seq_audio = clip.kind == ClipKind::Sequence && track.kind == TrackKind::Audio;
            if (clip.kind == ClipKind::Audio || seq_audio) && c.view.waves {
                let path = if seq_audio { None } else { c.project.asset(clip.asset).map(|a| a.path.as_str()) };
                let d = match path {
                    None if seq_audio => c.waveforms.sequence_detail(c.project, clip.sequence),
                    None => None,
                    Some(path) => c.waveforms.detail(path, clip.audio_stream),
                };
                if let Some(d) = d {
                    let detailed = track.wave_detailed.unwrap_or(c.wave_detailed);
                    let mut area = vis.shrink(1.0);
                    // a tall clip in detailed mode gives its lower part to the spectrogram heat map
                    if let Some(path) = path.filter(|_| detailed && !d.spec.is_empty() && area.height() >= 70.0) {
                        let split = area.top() + area.height() * 0.55;
                        let spec = Rect::from_x_y_ranges(area.x_range(), split + 1.0..=area.bottom());
                        draw_spectrogram(&lp, c.waveforms, path, clip.audio_stream, &d, clip, spec, state);
                        area.set_bottom(split);
                    }
                    draw_waveform(&lp, &d, clip, area, state, wave_color(color, clip_label, &pal), detailed);
                }
            } else if matches!(clip.kind, ClipKind::Video | ClipKind::Image | ClipKind::Sequence) && c.view.thumbs && !is_html {
                let p: &Project = c.project;
                let path_at = |t: f64| {
                    let (a, t) = if clip.kind == ClipKind::Sequence {
                        p.sequence_picture_at(clip.sequence, t)?
                    } else {
                        (clip.asset, t)
                    };
                    Some((p.asset(a)?.path.as_str(), t))
                };
                let aspect = if clip.kind == ClipKind::Sequence {
                    p.width as f32 / p.height.max(1) as f32
                } else {
                    p.asset(clip.asset)
                        .filter(|a| a.height > 0)
                        .map_or(16.0 / 9.0, |a| a.width as f32 / a.height as f32)
                };
                if let Some(th) = c.thumbs.as_deref_mut() {
                    let tint = Color32::WHITE.gamma_multiply(if dimmed { 0.4 } else { 1.0 });
                    draw_filmstrip(&lp, ui.ctx(), state, clip, aspect, &path_at, rect, vis.shrink(1.0), th, tint);
                }
            } else if c.view.thumbs && clip.text.as_ref().is_some_and(|t| !t.text.trim().is_empty()) {
                // a text clip's picture: its own words in its own colour on a dark strip, under the name row
                let t = clip.text.as_ref().unwrap();
                let area = Rect::from_min_max(pos2(vis.left() + 1.0, rect.top() + 17.0), vis.shrink(1.0).max);
                if area.height() >= 10.0 {
                    let tp = lp.with_clip_rect(area);
                    tp.rect_filled(area, 0.0, Color32::from_black_alpha(140));
                    let [r, g, b, _] = t.color;
                    let ink = Color32::from_rgb(r, g, b);
                    let line = t.text.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim();
                    let size = (area.height() * 0.62).clamp(9.0, 22.0);
                    tp.text(pos2(area.left() + 4.0, area.center().y), Align2::LEFT_CENTER, line, FontId::proportional(size), ink);
                }
            } else if c.view.thumbs && clip.shape.is_some() && clip.link != 0 && is_visualizer_clip(clip) {
                // an audio visualizer's picture: the song it follows, as a waveform over a dark strip
                let song = c.project.all_clips().map(|(_, s)| s).find(|s| s.link == clip.link && s.kind == ClipKind::Audio);
                let d = song.and_then(|s| Some((s, c.project.asset(s.asset)?.path.as_str())))
                    .and_then(|(s, path)| Some((s, c.waveforms.detail(path, s.audio_stream)?)));
                let area = Rect::from_min_max(pos2(vis.left() + 1.0, rect.top() + 17.0), vis.shrink(1.0).max);
                if let Some((s, d)) = d.filter(|_| area.height() >= 10.0) {
                    lp.rect_filled(area, 0.0, Color32::from_black_alpha(140));
                    draw_waveform(&lp.with_clip_rect(area), &d, s, area, state, pal.accent, false);
                }
            }
            let name_pc = lp.with_clip_rect(vis.shrink(1.0));
            let mut name_pos = pos2(vis.left() + 4.0, rect.top() + 2.0);
            if !clip.enabled {
                // switched off by itself (a hidden track says so in its header)
                draw_glyph(&name_pc, Rect::from_min_size(name_pos, vec2(15.0, 15.0)), Glyph::EyeOff, pal.text);
                name_pos.x += 18.0;
            }
            if clip.kind == ClipKind::Sequence {
                let badge = Rect::from_min_size(name_pos, vec2(15.0, 15.0));
                draw_glyph(&name_pc, badge, Glyph::Sequence, pal.text);
                if c.view.clip_text {
                    name_pc.text(pos2(badge.right(), name_pos.y), Align2::LEFT_TOP, &clip.name, font.clone(), pal.text);
                }
            } else if clip.container {
                let badge = Rect::from_min_size(name_pos, vec2(15.0, 15.0));
                draw_glyph(&name_pc, badge, Glyph::Container, pal.accent);
                if c.view.clip_text {
                    let label = if clip.is_empty_container() {
                        if !clip.container_label.is_empty() {
                            format!("[{}] (Empty)", clip.container_label)
                        } else {
                            "Container (Empty)".to_string()
                        }
                    } else if !clip.container_label.is_empty()
                        && !clip.name.contains(&format!("[{}]", clip.container_label))
                    {
                        format!("{} [{}]", clip.name, clip.container_label)
                    } else {
                        clip.name.clone()
                    };
                    name_pc.text(
                        pos2(badge.right() + 2.0, name_pos.y),
                        Align2::LEFT_TOP,
                        &label,
                        font.clone(),
                        pal.text,
                    );
                }
            } else if is_html {
                // ws:html-layer: the </> mark says "code", wherever the clip sits
                let pill = Rect::from_min_size(name_pos, vec2(25.0, 14.0));
                name_pc.rect_filled(pill, CornerRadius::same(3), Color32::from_black_alpha(130));
                name_pc.text(pill.center(), Align2::CENTER_CENTER, "</>", small.clone(), Color32::WHITE);
                let mut text_x = pill.right() + 4.0;
                // a ⚠ mark when the layer needs the slow, frame-by-frame render; hover says why
                let why = c.project.asset(clip.asset).and_then(|a| a.html.as_ref()).map(crate::engine::html::slow_reasons);
                if let Some(why) = why.filter(|w| !w.is_empty() && vis.width() > 60.0) {
                    let mark = Rect::from_min_size(pos2(text_x, name_pos.y), vec2(16.0, 14.0));
                    name_pc.rect_filled(mark, CornerRadius::same(3), Color32::from_rgb(196, 132, 20));
                    name_pc.text(mark.center(), Align2::CENTER_CENTER, "!", small.clone(), Color32::BLACK);
                    text_x = mark.right() + 4.0;
                    let tip = format!(
                        "Rendered frame by frame - may be slower to render\n\n{}\n\nPlayback is not affected once it is rendered.",
                        why.iter().map(|w| format!("• {w}")).collect::<Vec<_>>().join("\n")
                    );
                    slow_tip = Some((mark, tip));
                }
                if c.view.clip_text {
                    name_pc.text(pos2(text_x, name_pos.y), Align2::LEFT_TOP, &clip.name, font.clone(), pal.text);
                }
            } else if c.view.clip_text {
                name_pc.text(name_pos, Align2::LEFT_TOP, &clip.name, font.clone(), pal.text);
            }
            // ws:mixed-footage: a 50p clip in a 25p project says "50" (right-click > Speed for every-frame slow motion)
            if let Some(b) = crate::ui::inspector_footage::badge(c.project, clip) {
                name_pc.text(pos2(rect.right() - 3.0, rect.top() + 2.0), Align2::RIGHT_TOP, b, small.clone(), pal.accent);
            }
            if clip.is_retimed() {
                if clip.freeze.is_some() {
                    // a snowflake, painted: the frozen clip has no rate to print
                    let f = Rect::from_min_size(pos2(rect.right() - 17.0, rect.top() + 1.0), vec2(16.0, 16.0));
                    draw_glyph(&name_pc, f, Glyph::Snowflake, pal.text);
                } else {
                    let mut s = String::new();
                    if (clip.speed - 1.0).abs() > 1e-9 {
                        s = if clip.speed < 1.0 {
                            format!("{:.0} %", clip.speed * 100.0)
                        } else if clip.speed.fract().abs() < 1e-6 {
                            format!("{}x", clip.speed as i64)
                        } else {
                            format!("{:.2}x", clip.speed)
                        };
                    }
                    if clip.reverse {
                        if !s.is_empty() {
                            s.push(' ');
                        }
                        s.push_str("rev");
                    }
                    name_pc.text(
                        pos2(rect.right() - 3.0, rect.top() + 2.0),
                        Align2::RIGHT_TOP,
                        s,
                        small.clone(),
                        pal.text,
                    );
                }
            }
            // retime preview: while the Stretch tool drags this clip's edge, show the rate it is landing on
            // big in the middle - the corner badge is easy to miss mid-drag
            if matches!(&state.drag, Some(Drag { g: Gesture::Stretch { id, .. }, .. }) if *id == clip.id) {
                name_pc.text(
                    vis.center(),
                    Align2::CENTER_CENTER,
                    format!("{:.2}x", clip.speed),
                    font.clone(),
                    pal.accent,
                );
            }
            if clip.kind == ClipKind::Adjustment {
                name_pc.text(
                    pos2(rect.right() - 3.0, rect.bottom() - 2.0),
                    Align2::RIGHT_BOTTOM,
                    "adj",
                    small.clone(),
                    pal.text,
                );
            }
            // ws:simplicity (change 66): the volume line and the fade handles show on the clip under the
            // pointer or in the selection (a changed volume always shows), so a resting timeline is calm
            // (and everywhere while "Keep controls visible" is on)
            let near = crate::ui::always_show() || c.selection.contains(&clip.id) || pointer.is_some_and(|p| vis.contains(p));
            let vol_changed = clip.volume.is_animated() || (clip.volume.value - 1.0).abs() > 1e-6;
            if clip.kind == ClipKind::Audio && (near || vol_changed) {
                // volume line (dB mapped) + fade ramps/handles over the waveform
                let vs = Stroke::new(1.0, pal.accent);
                if clip.volume.is_animated() {
                    let mut last: Option<Pos2> = None;
                    let mut x = vis.left();
                    while x <= vis.right() + 4.0 {
                        let lt = (state.time_at(x) - clip.start).clamp(0.0, clip.duration);
                        let y = rect.bottom() - db_frac(gain_db(clip.volume.at(lt) as f32)) * rect.height();
                        let pnt = pos2(x.min(vis.right()), y);
                        if let Some(l) = last {
                            name_pc.line_segment([l, pnt], vs);
                        }
                        last = Some(pnt);
                        x += 4.0;
                    }
                } else {
                    let y = rect.bottom() - db_frac(gain_db(clip.volume.value as f32)) * rect.height();
                    name_pc.hline(vis.x_range(), y, vs);
                }
            }
            if clip.kind != ClipKind::Adjustment {
                // fade ramps + handles: audio gain fades, opacity fades on visual clips
                let fs = Stroke::new(1.0, pal.text);
                let fi_x = (rect.left() + clip.fade_in as f32 * state.zoom).min(rect.right());
                let fo_x = (rect.right() - clip.fade_out as f32 * state.zoom).max(rect.left());
                if clip.fade_in > 0.0 {
                    name_pc.line_segment([pos2(rect.left(), rect.bottom()), pos2(fi_x, rect.top())], fs);
                }
                if clip.fade_out > 0.0 {
                    name_pc.line_segment([pos2(fo_x, rect.top()), pos2(rect.right(), rect.bottom())], fs);
                }
                if near {
                    for hx in [fi_x, fo_x] {
                        lp.rect_filled(Rect::from_center_size(pos2(hx, rect.top() + 3.0), vec2(6.0, 6.0)), 0, pal.text);
                    }
                }
            }
            // ws:animator: keyframes live in the Animator / curve editor, not on the clip. A clip that is animated
            // shows one quiet 2 pt strip along its bottom: each block's span in its colour, loose keys as a faint
            // line - nothing to grab, nothing to misclick.
            if c.view.keys && (has_keys(clip) || !clip.blocks.is_empty()) && rect.height() >= 12.0 {
                let y = rect.bottom() - 3.0;
                let span = |a: f64, b: f64| (state.x_at(clip.start + a).max(rect.left() + 1.0), state.x_at(clip.start + b).min(rect.right() - 1.0));
                if clip.blocks.is_empty() {
                    let (x0, x1) = span(0.0, clip.duration);
                    lp.rect_filled(Rect::from_min_max(pos2(x0, y), pos2(x1, y + 2.0)), 1, pal.keyframe.gamma_multiply(0.45));
                }
                for b in &clip.blocks {
                    let (x0, x1) = span(b.t, b.end());
                    if x1 > x0 {
                        let col = crate::ui::animator::block_kind(b).1; // the kind's colour, as in the Animator
                        lp.rect_filled(Rect::from_min_max(pos2(x0, y), pos2(x1, y + 2.0)), 1, col);
                    }
                }
            }
            // clip markers (clip-local time), drawn from the top of the clip down
            for m in &clip.markers {
                let mx = state.x_at(clip.start + m.t);
                if mx < vis.left() - FLAG_W || mx > vis.right() {
                    continue;
                }
                let sel = state.selected_marker == Some(m.id);
                // ws:mcp-context: a ticked-off comment is drawn dimmed
                let col = marker_color(c.project, m, pal.text); // ws:zones-markers: label, else category
                let col = if m.done { col.gamma_multiply(0.35) } else { col };
                flag(&lp.with_clip_rect(vis), mx, rect.top() + 1.0, rect.bottom(), col, sel);
                // interaction is registered after the clip bodies (below) so the small flags win hit-testing
                let mr = Rect::from_min_size(pos2(mx - 2.0, rect.top()), vec2(FLAG_W + 4.0, 10.0)).intersect(lanes);
                if mr.is_positive() {
                    marker_hits.push((clip.id, m.id, mr));
                }
            }
            let selected = c.selection.contains(&clip.id);
            // a grouped clip wears its group's colour as a thin outer edge, so the members read as one
            if clip.group != 0 {
                let (_, col) = crate::model::LABEL_COLORS[(clip.group as usize) % crate::model::LABEL_COLORS.len()];
                let col = egui::Color32::from_rgb(col[0], col[1], col[2]).gamma_multiply(0.8);
                lp.rect_stroke(rect, cr, Stroke::new(1.5, col), StrokeKind::Outside);
            }
            if selected {
                selected_outline(&lp, rect, cr, &pal);
            } else if linked_sel.contains(&clip.id) {
                lp.rect_stroke(rect, cr, Stroke::new(1.0, pal.selection), StrokeKind::Inside);
            }
            // ws:mcp-context: the clips an agent's edit just changed, a fading outline
            if state.flash_alpha > 0.0 && state.flash.contains(&clip.id) {
                let s = Stroke::new(2.0, pal.accent.gamma_multiply(state.flash_alpha));
                lp.rect_stroke(rect, cr, s, StrokeKind::Outside);
            }

            // interaction: body, then volume line, then edges, then fade handles on top
            let cid = id.with(clip.id);
            // ws:timeline-surface: the body is one zone (the old bottom-half split zone is gone - the
            // Blade is on the toolbar now); with the Blade active a hairline shows where a click cuts.
            // The later marker_hits registration still wins hit-testing over it.
            let br = ui.interact(vis, cid, Sense::click_and_drag());
            if br.drag_started_by(egui::PointerButton::Primary) {
                start_move = Some(clip.id);
            }
            // a click on the volume line is a click on the clip: only dragging it changes the level
            let vol = (clip.kind == ClipKind::Audio)
                .then_some(pointer)
                .flatten()
                .filter(|p| p.x >= vis.left() && p.x <= vis.right())
                .and_then(|p| {
                    let lt = (state.time_at(p.x) - clip.start).clamp(0.0, clip.duration);
                    let y = rect.bottom() - db_frac(gain_db(clip.volume.at(lt) as f32)) * rect.height();
                    let vr = Rect::from_x_y_ranges(vis.x_range(), (y - 4.0)..=(y + 4.0)).intersect(vis);
                    vr.is_positive().then(|| ui.interact(vr, cid.with("vol"), Sense::click_and_drag()))
                })
                .map(|r| r.on_hover_cursor(CursorIcon::ResizeVertical));
            let mut clicked = br.clicked() || tapped == Some((clip.id, Handle::Volume));
            let mut double_clicked = br.double_clicked();
            let br = match vol {
                Some(r) => {
                    if let Some(p) = pressed_at(ui, &r) {
                        state.grab = Some((clip.id, Handle::Volume, p));
                    }
                    clicked |= r.clicked() && !grabbing;
                    double_clicked |= r.double_clicked() && !grabbing;
                    br.union(r)
                }
                None => br,
            };
            // ws:parity-editing: a commented clip gets a folded corner, and hovering shows the note
            if !clip.comment.is_empty() {
                let (tr, s) = (rect.right_top(), 7.0_f32.min(rect.height() * 0.4));
                if rect.width() > s * 2.0 {
                    lp.add(egui::Shape::convex_polygon(
                        vec![tr, tr + vec2(0.0, s), tr - vec2(s, 0.0)],
                        pal.text.gamma_multiply(0.8),
                        Stroke::NONE,
                    ));
                }
            }
            if let Some((mark, tip)) = slow_tip.take().filter(|(m, _)| br.hover_pos().is_some_and(|p| m.contains(p))) {
                br.clone().on_hover_text(tip);
            } else if !clip.comment.is_empty() && br.hovered() {
                br.clone().on_hover_text(format!("{}\n{}", clip.name, clip.comment));
            }
            if c.tool == Tool::Cut {
                let br = br.clone().on_hover_cursor(CursorIcon::Crosshair);
                if let Some(pos) = pointer.filter(|_| br.hovered()) {
                    let t = snap_time(state.time_at(pos.x), c.snap, state.zoom, c.project, *c.playhead, &[]);
                    lp.vline(state.x_at(t).clamp(vis.left(), vis.right()), vis.y_range(), Stroke::new(1.0, pal.accent));
                }
            }
            if clicked {
                // razor / marker tools act where the pointer is instead of selecting
                let (snap_on, zoom, ph) = (c.snap, state.zoom, *c.playhead);
                match c.tool {
                    Tool::Cut => {
                        let x = ui.input(|i| i.pointer.latest_pos()).unwrap_or(vis.center()).x;
                        let t = snap_time(state.time_at(x), snap_on, zoom, c.project, ph, &[]);
                        act = Some(Act::SplitAt(t));
                    }
                    Tool::Marker => {
                        let x = ui.input(|i| i.pointer.latest_pos()).unwrap_or(vis.center()).x;
                        let t = snap_time(state.time_at(x), snap_on, zoom, c.project, ph, &[]);
                        act = Some(Act::AddMarker(t.max(0.0)));
                    }
                    Tool::Pen => {
                        let x = ui.input(|i| i.pointer.latest_pos()).unwrap_or(vis.center()).x;
                        let lt = clip.local(state.time_at(x)).clamp(0.0, clip.duration);
                        act = Some(Act::PenKey(clip.id, lt, track.kind == TrackKind::Audio));
                    }
                    Tool::Zoom | Tool::TrackForward | Tool::TrackBackward => {
                        if let Some(p) = br.interact_pointer_pos() {
                            tool_click(c.tool, state, c.project, c.selection, p, mods);
                        }
                    }
                    _ => click = Some(clip.id),
                }
            }
            if double_clicked {
                c.selection.clear();
                c.selection.push(clip.id);
                let html = clip.uses_asset() && c.project.asset(clip.asset).is_some_and(|a| a.html.is_some());
                if clip.kind == ClipKind::Sequence {
                    out.open_sequence = Some(clip.sequence);
                } else if html {
                    crate::ui::html_ui::request_edit(ui.ctx(), clip.id); // ws:html-layer: opens the HTML editor
                } else if let Some(p) = br.interact_pointer_pos() {
                    *c.playhead = snap_playhead(state.time_at(p.x).max(0.0), c.snap, state.zoom, c.project);
                    out.seeked = true;
                }
            }
            let cm = ClipMenu {
                id: clip.id,
                container: clip.container,
                // by track, not kind: a nested sequence's audio twin is a Sequence clip on an audio track
                audio: track.kind == TrackKind::Audio,
                native_size: c.project.clip_native_size(clip).is_some(),
                under_playhead: c.selection.iter().chain([&clip.id]).any(|&id| c.project.clip(id).is_some_and(|x| *c.playhead >= x.start && *c.playhead <= x.end())),
                sequence: clip.kind == ClipKind::Sequence,
                library_selected: c.library_selected,
                graph_open: None, // ws:animator: keys are shown in the Animator, not on the clip
                labels,
                buses,
                shared_effects: &shared_effects,
                // ---- ws:html-layer ----
                html: clip.uses_asset() && c.project.asset(clip.asset).is_some_and(|a| a.html.is_some()),
                shape: clip.shape.is_some(),
                // ---- ws:ai-enhancer ----
                zoom: clip.scale.keys.iter().map(|k| k.v).fold(clip.scale.value, f64::max)
                    * clip.scale_x.value.max(clip.scale_y.value),
                animator_shown: c.animator_shown,
                every_frame: crate::ui::inspector_footage::every_frame_for(c.project, clip), // ws:mixed-footage
                keep_pitch: clip.keep_pitch,
            };
            let mut toggle_graph = false;
            let mut rclick = br.secondary_clicked();
            menu::context(&br, |ui| clip_menu(ui, &cm, &mut act, &mut toggle_graph, &mut out.edit_labels));
            if toggle_graph {
                match state.mini_graph_open.iter().position(|&x| x == clip.id) {
                    Some(i) => {
                        state.mini_graph_open.remove(i);
                    }
                    None => state.mini_graph_open.push(clip.id),
                }
            }
            // a third of the clip each side at most, so a short clip keeps a body to move it by
            let ew = EDGE_W.min(rect.width() / 3.0);
            if ew >= 3.0 {
                let le = Rect::from_min_max(rect.min, pos2(rect.left() + ew, rect.bottom())).intersect(lanes);
                let re = Rect::from_min_max(pos2(rect.right() - ew, rect.top()), rect.max).intersect(lanes);
                for (er, is_start, salt) in [(le, true, "l"), (re, false, "r")] {
                    if !er.is_positive() {
                        continue;
                    }
                    let r = ui
                        .interact(er, cid.with(salt), Sense::click_and_drag())
                        .on_hover_cursor(CursorIcon::ResizeHorizontal);
                    if r.clicked() {
                        // ws:pro-timeline: Shift-click a seam toggles it into the asymmetric multi-roller
                        // trim set (Shift+DRAG on an edge is RateStretch per the frozen modifier table -
                        // a plain click never starts a drag, so this claims no chord).
                        if mods.shift {
                            match state.rollers.iter().position(|&(id, s)| id == clip.id && s == is_start) {
                                Some(i) => {
                                    state.rollers.remove(i);
                                }
                                None => state.rollers.push((clip.id, is_start)),
                            }
                        } else {
                            click = Some(clip.id);
                        }
                    }
                    if r.drag_started_by(egui::PointerButton::Primary) {
                        start_trim = Some((clip.id, is_start));
                    }
                    rclick |= r.secondary_clicked();
                    menu::context(&r, |ui| clip_menu(ui, &cm, &mut act, &mut false, &mut out.edit_labels));
                }
            }
            if clip.kind != ClipKind::Adjustment {
                let fi_x = (rect.left() + clip.fade_in as f32 * state.zoom).min(rect.right());
                let fo_x = (rect.right() - clip.fade_out as f32 * state.zoom).max(rect.left());
                for (hx, h, salt) in [(fi_x, Handle::FadeIn, "fi"), (fo_x, Handle::FadeOut, "fo")] {
                    let fr = Rect::from_center_size(pos2(hx, rect.top() + 3.0), vec2(10.0, 10.0)).intersect(lanes);
                    if !fr.is_positive() {
                        continue;
                    }
                    let r = ui
                        .interact(fr, cid.with(salt), Sense::click_and_drag())
                        .on_hover_cursor(CursorIcon::ResizeHorizontal);
                    if let Some(p) = pressed_at(ui, &r) {
                        state.grab = Some((clip.id, h, p));
                    }
                    if tapped == Some((clip.id, h)) || (r.clicked() && !grabbing) {
                        click = Some(clip.id);
                    }
                    rclick |= r.secondary_clicked();
                    menu::context(&r, |ui| clip_menu(ui, &cm, &mut act, &mut false, &mut out.edit_labels));
                }
            }
            // the menu's Actions run on the selection: a right-click retargets it, like a click would
            if rclick && !selected {
                *c.selection = group_unit(c.project, &[clip.id], true);
                c.sel_transitions.clear();
            }
        }

        // seams (ws:snap-engine): adjacent same-track clips whose end/start times coincide get a thin
        // 6 pt hit strip straddling the cut; click selects an EditPoint (plain=Both, Ctrl=Left/outgoing,
        // Alt=Right/incoming - arm.rs's Seam zone). Registered after every clip in this row so it wins
        // hit-testing over the (broader) edge-trim handles at the same cut.
        {
            let mut ordered: Vec<&Clip> = track.clips.iter().collect();
            ordered.sort_by(|a, b| a.start.total_cmp(&b.start));
            for w in ordered.windows(2) {
                let (left, right) = (w[0], w[1]);
                if (left.end() - right.start).abs() >= ABUT_EPS {
                    continue;
                }
                let sx = state.x_at(left.end());
                let sr = Rect::from_min_max(pos2(sx - 3.0, row.top() + 1.0), pos2(sx + 3.0, row.bottom() - 1.0))
                    .intersect(lanes);
                if !sr.is_positive() {
                    continue;
                }
                let r = ui.interact(sr, id.with(("seam", left.id, right.id)), Sense::click());
                if r.clicked() {
                    // ws:pro-timeline: Shift-click a seam arms BOTH abutting edges into the asymmetric
                    // multi-roller trim set (same arm/dearm toggle as the edge-handle loop above, run
                    // once per side) -- otherwise the seam's own hit-strip (registered after every clip
                    // so it wins hit-testing at an exact cut) would swallow the click and a Shift-click
                    // could never arm a roller at the abutting-neighbor seam scenario the feature is for.
                    if mods.shift {
                        for (rid, is_start) in [(left.id, false), (right.id, true)] {
                            match state.rollers.iter().position(|&(rrid, s)| rrid == rid && s == is_start) {
                                Some(i) => {
                                    state.rollers.remove(i);
                                }
                                None => state.rollers.push((rid, is_start)),
                            }
                        }
                    } else {
                        let side = if mods.ctrl {
                            Side::Left
                        } else if mods.alt {
                            Side::Right
                        } else {
                            Side::Both
                        };
                        state.edit_point = Some(EditPoint { track: ti, t: left.end(), side });
                    }
                }
                // ws:timeline-surface: right-click = this edit point (both sides) with its incoming clip
                // selected, which is exactly what the two Actions below act on
                if r.secondary_clicked() {
                    state.edit_point = Some(EditPoint { track: ti, t: left.end(), side: Side::Both });
                    *c.selection = vec![right.id];
                    c.sel_transitions.clear();
                }
                menu::context(&r, |ui| {
                    let roll = menu::shortcut(crate::hotkeys::Action::ExtendEdit);
                    if menu::row(ui, Some(Glyph::RollCursor), "Roll Edit to Playhead", &roll).clicked() {
                        out.actions.push(crate::hotkeys::Action::ExtendEdit);
                    }
                    menus::acts(ui, &[Some(crate::hotkeys::Action::AddTransition)]);
                });
            }
        }

        // the edit point the trim keys act on, while an edge is still there: ] the end before it, [ the start after
        if let Some(ep) = state.edit_point.filter(|e| e.track == ti) {
            let near = |t: f64| (t - ep.t).abs() < ABUT_EPS;
            if track.clips.iter().any(|cl| near(cl.start) || near(cl.end())) {
                // (clear of the duplicate-source bar along the clip's bottom)
                let y = Rangef::new(row.top() + 2.0, row.bottom() - 6.0);
                edit_bracket(&lp, state.x_at(ep.t), y, ep.side, &pal);
            }
        }

        // transitions: an overlapping band on each valid cut / clip edge
        for tr in &track.transitions {
            let Some((left, right)) = track.transition_clips(tr) else { continue };
            // the played window is clamped to the clip(s) (an over-long transition can't reach past them)
            let Some((cut, half)) = tr.cut_half(left, right) else { continue };
            let (wa, wb) = (cut - half, cut + half);
            let (xa, xb) = (state.x_at(wa), state.x_at(wb));
            if xb < lanes.left() || xa > lanes.right() {
                continue;
            }
            let band = Rect::from_min_max(pos2(xa, row.top() + 1.0), pos2(xb, row.bottom() - 1.0));
            let bvis = band.intersect(lanes);
            if let Some(br) = band_rect {
                if br.intersects(band) {
                    band_trans.push(tr.id);
                }
            }
            let selected = c.sel_transitions.contains(&tr.id);
            lp.rect_filled(band, 0, pal.bg.gamma_multiply(0.5));
            if selected {
                lp.rect_filled(band, 0, pal.selection.gamma_multiply(0.25));
            }
            let (bs, bc) = if selected { (2.0, pal.selection) } else { (1.0, pal.accent) };
            lp.rect_stroke(band, 0, Stroke::new(bs, bc), StrokeKind::Inside);
            if bvis.is_positive() {
                lp.with_clip_rect(bvis).text(
                    band.center(),
                    Align2::CENTER_CENTER,
                    tr.name(), // ws:shader-library: a shader transition shows its `@name`
                    small.clone(),
                    pal.text,
                );
                let br = ui.interact(bvis, id.with(tr.id), Sense::click());
                if br.clicked() {
                    trans_click = Some(tr.id);
                }
                if br.secondary_clicked() && !selected {
                    c.sel_transitions.clear();
                    c.sel_transitions.push(tr.id);
                    c.selection.clear();
                }
                // bulk-edits every selected transition (or just this one if it wasn't already part of
                // the selection - `sel_transitions` was reset to just `tr.id` above in that case)
                menu::context(&br, |ui| transition_menu(ui, tr, c.sel_transitions, &mut act));
            }
            for (er, salt) in [
                (Rect::from_min_max(band.min, pos2(band.left() + EDGE_W, band.bottom())), "a"),
                (Rect::from_min_max(pos2(band.right() - EDGE_W, band.top()), band.max), "b"),
            ] {
                let er = er.intersect(lanes);
                if !er.is_positive() {
                    continue;
                }
                let r = ui
                    .interact(er, id.with(tr.id).with(salt), Sense::click_and_drag())
                    .on_hover_cursor(CursorIcon::ResizeHorizontal);
                if r.drag_started_by(egui::PointerButton::Primary) {
                    start_trans = Some((ti, tr.id));
                }
                // the band's own menu, for just this transition
                menu::context(&r, |ui| transition_menu(ui, tr, &[tr.id], &mut act));
            }
        }

        // track resize handle: spans the full width (header + lanes), registered after the clips so it wins
        let handle = Rect::from_min_max(pos2(body.left(), row.bottom() - HANDLE_H), pos2(body.right(), row.bottom()));
        let hd = ui.interact(handle, tid.with("h"), Sense::drag()).on_hover_cursor(CursorIcon::ResizeVertical);
        if hd.dragged() {
            resize = Some((ti, hd.drag_delta().y));
        }
        handle_rects.push(handle);
    }

    // ws:keyframe-blocks: block bars - body drag moves, the right 5 pt stretch; right-click to re-ease or
    // delete. Registered before the diamonds so a key sitting on a bar still wins.
    for &(bcid, bi, br) in &block_hits {
        let r = ui.interact(br.expand2(vec2(0.0, 2.0)), id.with(("kblock", bcid, bi)), Sense::click_and_drag());
        let edge = r.hover_pos().or(r.interact_pointer_pos()).is_some_and(|p| p.x > br.right() - 5.0);
        let r = r.on_hover_cursor(if edge { CursorIcon::ResizeHorizontal } else { CursorIcon::Grab });
        if r.drag_started_by(egui::PointerButton::Primary) {
            start_block = Some((bcid, bi, edge));
        }
        let name = c.project.clip(bcid).and_then(|cl| cl.blocks.get(bi)).map(|b| (b.name.clone(), b.dur));
        let r = match name {
            Some((n, d)) => r.on_hover_text(format!("{n} · {d:.2} s - drag to move, drag the end to stretch")),
            None => r,
        };
        menu::context(&r, |ui| {
            menu::sub(ui, Some(Glyph::CurveIcon), "Easing", |ui| {
                for (name, e) in Ease::ALL.iter().map(|e| (e.name(), *e)).chain(Ease::PRESETS) {
                    if menu::row(ui, None, name, "").clicked() {
                        act = Some(Act::EaseBlock(bcid, bi, e));
                    }
                }
            });
            if menu::row(ui, Some(Glyph::Cross), "Delete Block", "").clicked() {
                act = Some(Act::DelBlock(bcid, bi));
            }
        });
    }

    // keyframe diamonds: registered after everything in the rows so the small targets win hit-testing
    for (i, &(kcid, kt, kp, kprop)) in key_hits.iter().enumerate() {
        let cursor = if kprop.is_some() { CursorIcon::Move } else { CursorIcon::ResizeHorizontal };
        let r = ui
            .interact(Rect::from_center_size(kp, vec2(10.0, 10.0)), id.with(("key", i)), Sense::click_and_drag())
            .on_hover_cursor(cursor);
        if r.drag_started_by(egui::PointerButton::Primary) {
            start_key = Some((kcid, kt, kprop));
        }
        let clip = c.project.clip(kcid);
        let r = r.on_hover_ui(|ui| {
            // built only while hovered - a per-frame format! per diamond is not worth it
            match (clip, kprop) {
                (Some(cl), Some(pi)) => {
                    let v = crate::ui::curves::prop_ref(cl, pi).map(|a| a.at(kt)).unwrap_or(0.0);
                    ui.label(format!("{} {:.3}\n{:.2} s", crate::ui::curves::prop_label(cl, pi), v, cl.start + kt));
                }
                (Some(cl), None) => {
                    ui.label(format!("{:.2} s", cl.start + kt));
                }
                _ => {}
            }
        });
        menu::context(&r, |ui| key_menu(ui, kcid, kt, &mut act));
    }

    // clip markers, on top of the clip bodies
    for &(cid, mid, mr) in &marker_hits {
        let Some((cl, m)) = c.project.clip(cid).and_then(|cl| Some((cl, cl.markers.iter().find(|m| m.id == mid)?)))
        else {
            continue;
        };
        let r = ui.interact(mr, id.with(("cmk", mid)), Sense::click_and_drag());
        marker_hit(
            r,
            m,
            Some(cid),
            cl.start,
            &mut state.selected_marker,
            &mut start_marker,
            &mut act,
            &mut rename,
            &mut seek_marker,
            labels,
            cats,
        );
    }

    // auto-cut preview: shade the kept ranges over the lanes
    for &(ka, kb) in c.keep_ranges {
        let xa = state.x_at(ka).max(lanes.left());
        let xb = state.x_at(kb).min(lanes.right());
        if xb > xa {
            lp.rect_filled(
                Rect::from_min_max(pos2(xa, lanes.top()), pos2(xb, lanes.bottom())),
                0,
                pal.selection.gamma_multiply(0.15),
            );
        }
    }
    if let Some(dy) = divider_y {
        if c.project.tracks.iter().any(|t| t.kind == TrackKind::Audio) {
            bp.hline(body.x_range(), dy - 1.0, Stroke::new(2.0, pal.border));
        }
    }

    // ---- ws:timeline-trim-gestures: ghost of the release-applied trims + the roll/slip cursor glyphs ----
    gestures::paint_ghost(&lp, state, &pal, c.project, lanes);
    if let (Some(pos), Some(g)) = (
        pointer,
        match &state.drag {
            Some(Drag { g: Gesture::Roll { .. }, .. }) => Some(Glyph::RollCursor),
            Some(Drag { g: Gesture::Slip { .. }, .. }) => Some(Glyph::SlipCursor),
            _ => None,
        },
    ) {
        draw_glyph(&lp, Rect::from_center_size(pos + vec2(14.0, 14.0), vec2(16.0, 16.0)), g, pal.accent);
    }

    // ---- empty-timeline hint (ws:snap-engine) ----
    if c.project.tracks.iter().all(|t| t.clips.is_empty()) {
        let hint = lanes.shrink(24.0);
        if hint.is_positive() {
            let dash = pal.text_dim;
            for [a, b] in [
                [hint.left_top(), hint.right_top()],
                [hint.right_top(), hint.right_bottom()],
                [hint.right_bottom(), hint.left_bottom()],
                [hint.left_bottom(), hint.left_top()],
            ] {
                for s in Shape::dashed_line(&[a, b], Stroke::new(1.0, dash), 6.0, 5.0) {
                    lp.add(s);
                }
            }
            let open = menu::shortcut(crate::hotkeys::Action::OpenFile);
            let text = if open.is_empty() {
                "Drop video, audio or images here".to_string()
            } else {
                format!("Drop video, audio or images here - or {open}")
            };
            lp.text(hint.center(), Align2::CENTER_CENTER, text, font.clone(), dash);
        }
    }

    // ---- rubber band ----
    if let (Some(br), Some((_, add))) = (band_rect, state.band) {
        lp.rect_filled(br, 0, pal.accent.gamma_multiply(0.15));
        lp.rect_stroke(br, 0, Stroke::new(1.0, pal.accent), StrokeKind::Inside);
        if !primary_down {
            if !add {
                c.selection.clear();
                c.sel_transitions.clear();
            }
            for cid in band_ids.drain(..) {
                if !c.selection.contains(&cid) {
                    c.selection.push(cid);
                }
            }
            for tid in band_trans.drain(..) {
                if !c.sel_transitions.contains(&tid) {
                    c.sel_transitions.push(tid);
                }
            }
            state.band = None;
        }
    }
    // ---- insertion gutter: dragging clips past the first/last row of their kind ----
    if let Some(Drag { g: Gesture::Move { kind, new_track: true, .. }, .. }) = &state.drag {
        let g = if *kind == TrackKind::Video {
            Rect::from_min_max(lanes.min, pos2(lanes.right(), lanes.top() + GUTTER_H))
        } else {
            Rect::from_min_max(pos2(lanes.left(), lanes.bottom() - GUTTER_H), lanes.max)
        };
        lp.rect_filled(g, 0, pal.accent);
    }

    // ---- pre-render bar: a thin strip along the very top of the ruler ----
    for &(a, b, ready) in c.prerender {
        let (xa, xb) = (state.x_at(a), state.x_at(b));
        let seg = Rect::from_min_max(pos2(xa.max(ruler.left()), ruler.top()), pos2(xb, ruler.top() + 3.0));
        if seg.is_positive() {
            let col = if ready { pal.selection } else { pal.text_dim };
            rp.rect_filled(seg, 0, col);
        }
    }
    // ws:pro-timeline: realtime-safety tint just under the pre-render bar (paint only)
    paint_realtime_bar(&rp, state, ruler, c.realtime, &pal);
    // ws:pro-timeline: duplicate-source colour bars (dupe_groups is already O(n), same budget as the
    // per-clip passes above - no extra `detailed` gate needed, headless_1000_clips_stays_fast covers it)
    paint_dupes(&lp, c.project, state, lanes);

    // ---- ruler ticks ----
    let (major, minor) = tick_step(state.zoom);
    let ratio = (major / minor).round() as i64;
    let t_end = state.time_at(ruler.right());
    let mut i = (state.scroll_x / minor).floor() as i64;
    loop {
        let t = i as f64 * minor;
        if t > t_end {
            break;
        }
        let x = state.x_at(t);
        if i % ratio == 0 {
            rp.vline(x, Rangef::new(ruler.bottom() - 8.0, ruler.bottom()), Stroke::new(1.0, pal.text_dim));
            rp.text(
                pos2(x + 3.0, ruler.top() + 1.0),
                Align2::LEFT_TOP,
                tick_label(t, major),
                small.clone(),
                pal.text_dim,
            );
        } else {
            rp.vline(x, Rangef::new(ruler.bottom() - 4.0, ruler.bottom()), thin);
        }
        i += 1;
    }
    painter.hline(ruler.x_range(), ruler.bottom() - 0.5, thin);
    painter.vline(header.right() - 0.5, full.y_range(), thin);

    // ---- project markers on the ruler (only the open sequence's - same filter as markers_ui::rows;
    // an unfiltered ruler let another timeline's markers be dragged/deleted from the wrong context) ----
    for m in &c.project.markers {
        if m.sequence != c.project.editing {
            continue;
        }
        let mx = state.x_at(m.t);
        // ws:mcp-context: a range marker is a translucent span with the flag at its start (so it is
        // still drawn while only its tail is in view); a ticked-off comment is dimmed
        let end_x = state.x_at(m.t + m.duration.max(0.0));
        if end_x.max(mx) < ruler.left() - FLAG_W || mx > ruler.right() {
            continue;
        }
        let sel = state.selected_marker == Some(m.id);
        let col = marker_color(c.project, m, pal.accent); // ws:zones-markers: label, else category
        let col = if m.done { col.gamma_multiply(0.35) } else { col };
        if m.duration > 0.0 {
            let span = Rect::from_min_max(
                pos2(mx.max(ruler.left()), ruler.top() + 1.0),
                pos2(end_x.min(ruler.right()), ruler.bottom()),
            );
            if span.is_positive() {
                rp.rect_filled(span, 0, col.gamma_multiply(0.25));
            }
        }
        flag(&rp, mx, ruler.top() + 1.0, ruler.bottom(), col, sel);
        let mr = Rect::from_min_size(pos2(mx - 2.0, ruler.top()), vec2(FLAG_W + 4.0, RULER_H)).intersect(ruler);
        if mr.is_positive() {
            let r = ui.interact(mr, id.with(("mk", m.id)), Sense::click_and_drag());
            marker_hit(
                r,
                m,
                None,
                0.0,
                &mut state.selected_marker,
                &mut start_marker,
                &mut act,
                &mut rename,
                &mut seek_marker,
                labels,
                cats,
            );
        }
    }
    // ws:zones-markers: a range marker's ends, and a Markers panel row dropped on the timeline
    marker_range::draw(ui, &mut c, state, &mut out, ruler, lanes, id, pointer, primary_down);
    // ---- ruler in/out handles (ws:snap-engine): draggable, snapped, clamped in <= out; right-click
    // clears that mark. Registered after the ruler markers loop so a handle wins hit-testing over a
    // marker flag sitting at the same x, and after ruler_resp/ph_resp (both registered near the top)
    // so a handle wins over the ruler scrub / playhead-line drag at that exact spot.
    for (is_out, t_opt) in [(false, c.project.in_point), (true, c.project.out_point)] {
        let Some(t) = t_opt else { continue };
        let hx = state.x_at(t);
        if hx < ruler.left() - 4.0 || hx > ruler.right() + 4.0 {
            continue;
        }
        // the lower half of the ruler around the mark grabs it (the top half is the markers')
        let hr = Rect::from_min_max(pos2(hx - 5.0, ruler.center().y), pos2(hx + 5.0, ruler.bottom())).intersect(ruler);
        if !hr.is_positive() {
            continue;
        }
        let r = ui
            .interact(hr, id.with(("inout", is_out)), Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::ResizeHorizontal)
            .on_hover_text(if is_out { "Out: drag to move · right-click clears it" } else { "In: drag to move · right-click clears it" });
        if r.drag_started_by(egui::PointerButton::Primary) && state.drag.is_none() {
            state.drag = Some(Drag {
                origin: pointer.unwrap_or(hr.center()),
                before: c.project.clone(),
                g: Gesture::InOut { out: is_out, changed: false },
                snapped: None,
            });
        }
        if r.secondary_clicked() {
            (c.undo)(c.project, if is_out { "Clear Out point" } else { "Clear In point" });
            if is_out {
                c.project.out_point = None;
            } else {
                c.project.in_point = None;
            }
            out.edited = true;
        }
    }
    // ws:timeline-surface: marks, paste, and the view options that used to be a toolbar row
    let (view_idx, nested) = (state.view_idx, c.project.editing.is_some());
    let mut pick_view = None;
    menu::context(&ruler_resp, |ui| {
        use crate::hotkeys::Action::*;
        menus::acts(ui, &[Some(AddMarker), Some(AddEffectZone), None, Some(MarkIn), Some(MarkOut), Some(ClearInOut)]);
        // ---- ws:assistant-pane ----
        crate::ui::assistant_ui::add_to_assistant_row(ui, crate::ui::assistant_data::Pin::Range);
        ui.separator();
        paste_menu(ui);
        menu::sub(ui, Some(Glyph::Rows), "View", |ui| {
            for (i, v) in c.views.iter().enumerate() {
                if menu::check(ui, i == view_idx.min(c.views.len() - 1), &v.name, "").clicked() {
                    pick_view = Some(i);
                }
            }
            if !c.views.is_empty() {
                ui.separator();
            }
            if menu::check(ui, c.overview, "Overview Strip", &menu::shortcut(ToggleOverview)).clicked() {
                out.actions.push(ToggleOverview);
            }
            ui.separator();
            for (a, on, name) in [
                (WaveformsSimple, !c.wave_detailed, "Simple Waveforms"),
                (WaveformsDetailed, c.wave_detailed, "Detailed Waveforms"),
            ] {
                if menu::check(ui, on, name, "").clicked() {
                    out.actions.push(a);
                }
            }
            ui.separator();
            menus::track_kind_checks(ui, state.show_kinds);
        });
        if nested {
            menus::acts(ui, &[None, Some(OpenParentSequence)]);
        }
    });
    if let Some(i) = pick_view {
        state.view_idx = i;
    }

    // ---- ws:zones-markers ----
    zone_lane::draw(ui, &mut c, state, &mut out, &painter, zones_lane, &pal, &small, thin, full, id, pointer, primary_down);
    cue_lane::draw(
        ui,
        &mut c,
        state,
        &mut out,
        &painter,
        sub_h,
        subs_lane,
        &pal,
        &small,
        thin,
        full,
        id,
        mods,
        pointer,
        primary_down,
    );

    paint_limit(&painter, state, c.project.limit(), ruler, lanes); // ws:max-duration
    // ---- playhead (recomputed: a double-click seek above moves it this frame) ----
    let px = state.x_at(*c.playhead);
    if px >= lanes.left() - 1.0 && px <= lanes.right() + 1.0 {
        let pp = painter.with_clip_rect(Rect::from_min_max(ruler.min, lanes.max));
        pp.vline(px, Rangef::new(ruler.top(), lanes.bottom()), Stroke::new(state.playhead_w, pal.playhead));
        pp.add(Shape::convex_polygon(
            vec![pos2(px - 5.0, ruler.top()), pos2(px + 5.0, ruler.top()), pos2(px, ruler.top() + 7.0)],
            pal.playhead,
            Stroke::NONE,
        ));
    }
    // ---- snap guide line: an accent hairline at whatever candidate the active gesture is snapped to
    // (set last frame by gestures::handle) - one line for the whole gesture, gone once nothing is in
    // range or the gesture ends. Also lit for the dnd asset-drop ghost, painted separately below.
    if let Some(gx) = state.drag.as_ref().and_then(|d| d.snapped).map(|t| state.x_at(t)) {
        if gx >= lanes.left() - 1.0 && gx <= lanes.right() + 1.0 {
            let gp = painter.with_clip_rect(Rect::from_min_max(ruler.min, lanes.max));
            gp.vline(gx, Rangef::new(ruler.top(), lanes.bottom()), Stroke::new(1.5, pal.accent));
            // ws:simplicity (change 19): name what it snapped to, in a small tag at the top of the line
            if let Some(t) = state.drag.as_ref().and_then(|d| d.snapped) {
                let name = snap::kind_name(c.project, t, *c.playhead);
                let ink = crate::ui::tools::on_accent(pal.accent);
                let galley = gp.layout_no_wrap(name.to_string(), small.clone(), ink);
                let r = Rect::from_min_size(pos2(gx + 3.0, ruler.top() + 2.0), galley.size() + vec2(8.0, 2.0));
                gp.rect_filled(r, 3.0, pal.accent);
                gp.galley(r.min + vec2(4.0, 1.0), galley, ink);
            }
        }
    }
    // scrub: ruler press/drag or playhead line drag
    let scrub_x = if primary_down && (ruler_resp.is_pointer_button_down_on() || ruler_resp.dragged()) {
        ruler_resp.interact_pointer_pos()
    } else if ph_resp.dragged_by(egui::PointerButton::Primary) {
        ph_resp.interact_pointer_pos()
    } else {
        None
    };
    if let Some(p) = scrub_x {
        *c.playhead = snap_playhead(state.time_at(p.x).max(0.0), c.snap, state.zoom, c.project);
        out.seeked = true;
    }

    // ---- lanes background: deselect / rubber band / context menu / dnd ----
    if lanes_resp.clicked() && !mods.ctrl {
        // the marker tool also works on empty lanes; everything else just deselects
        match (c.tool, lanes_resp.interact_pointer_pos()) {
            (Tool::Marker, Some(pp)) => {
                let t = snap_time(state.time_at(pp.x), c.snap, state.zoom, c.project, *c.playhead, &[]);
                act = Some(Act::AddMarker(t.max(0.0)));
            }
            (Tool::Zoom | Tool::TrackForward | Tool::TrackBackward, Some(pp)) => {
                tool_click(c.tool, state, c.project, c.selection, pp, mods);
            }
            (_, pp) => {
                c.selection.clear();
                c.sel_transitions.clear();
                // ws:simplicity (change 10): a single click on empty space only deselects; a DOUBLE-click on
                // a real gap selects it (arm()'s Lane row; Shift = band-add, not a gap), so Delete never acts
                // on a selection nobody saw being made
                state.gap_sel = pp
                    .filter(|_| lanes_resp.double_clicked() || lanes_resp.triple_clicked())
                    .filter(|_| arm(mods, Zone::Lane, TrackFlags::default(), c.tool) == Some(GestureKind::GapSelect))
                    .and_then(|pp| {
                        let ti = state.track_at(pp.y, c.project)?;
                        let (a, b) = gap_at(c.project, ti, state.time_at(pp.x))?;
                        Some((ti, a, b))
                    });
            }
        }
    }
    // Delete with a gap selected closes it (ripple tracks only - `close_gap_at`'s own scope). Consumed
    // here so the app's late Delete poll doesn't also fire; curves.rs claims Delete the same way.
    // ponytail: Backspace (Lift) and a hidden Timeline pane fall through to the app's
    // clip delete - route this through an ACT_HANDLERS entry if either ever matters.
    // a click in the lanes leaves track selection; Delete on selected track headers removes them
    // (a confirm first when any of them holds clips)
    if lanes_resp.clicked() || lanes_resp.drag_started() {
        state.sel_tracks.clear();
    }
    state.sel_tracks.retain(|id| c.project.tracks.iter().any(|t| t.id == *id));
    if !state.sel_tracks.is_empty()
        && !crate::ui::typing(ui.ctx())
        && ui.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, egui::Key::Delete) || i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)
        })
    {
        let ids = std::mem::take(&mut state.sel_tracks);
        let clips: usize = c.project.tracks.iter().filter(|t| ids.contains(&t.id)).map(|t| t.clips.len()).sum();
        if clips == 0 {
            act = Some(Act::RemoveTracks(ids));
        } else {
            let n = ids.len();
            crate::ui::confirm::ask_app(
                format!("Delete {n} track{}?", if n == 1 { "" } else { "s" }),
                format!("{clips} clip{} on {} will be deleted too. You can undo this.", if clips == 1 { "" } else { "s" }, if n == 1 { "it" } else { "them" }),
                move |app| app.delete_tracks(&ids),
            );
        }
    }
    if let Some((ti, a, b)) = state.gap_sel {
        if !crate::ui::typing(ui.ctx()) && ui.input_mut(|i| crate::hotkeys::take_delete(i))
        {
            act = Some(Act::CloseGap(ti, (a + b) * 0.5));
        }
    }
    // middle-mouse pan (ws:snap-engine): drags the lanes without starting a gesture or selection.
    // tools-panel: the Hand tool pans with the primary button too, from any press inside the lanes
    let pressed_in_lanes =
        ui.input(|i| i.pointer.primary_down() && i.pointer.press_origin().is_some_and(|p| lanes.contains(p)));
    let hand = c.tool == Tool::Hand && pressed_in_lanes;
    if state.drag.is_none() && ui.rect_contains_pointer(lanes) {
        if let Some(icon) = if hand { Some(CursorIcon::Grabbing) } else { tool_cursor(c.tool, mods.alt) } {
            ui.ctx().set_cursor_icon(icon);
        }
    }
    // tools-panel: a Marker-tool drag across the lanes lays down a range marker (a click drops a point)
    if c.tool != Tool::Marker || !(pressed_in_lanes || state.marker_from.is_some()) {
        state.marker_from = None;
    } else if let Some(p) = pointer {
        let snap_at = |x: f32| snap_time(state.time_at(x), c.snap, state.zoom, c.project, *c.playhead, &[]).max(0.0);
        let now = snap_at(p.x);
        let origin_x = ui.input(|i| i.pointer.press_origin()).map_or(p.x, |o| o.x);
        let from = state.marker_from.unwrap_or_else(|| snap_at(origin_x));
        state.marker_from = Some(from);
        let (a, b) = (from.min(now), from.max(now));
        let wide = (state.x_at(b) - state.x_at(a)).abs() > 4.0;
        if !primary_down {
            state.marker_from = None;
            if wide {
                act = Some(Act::AddRangeMarker(a, b - a));
            }
        } else if wide {
            let r = Rect::from_x_y_ranges(state.x_at(a)..=state.x_at(b), lanes.y_range());
            ui.painter().rect_filled(r, 0.0, pal.accent.gamma_multiply(0.2));
        }
    }
    if state.drag.is_none() && (hand || lanes_resp.dragged_by(egui::PointerButton::Middle)) {
        let d = if hand { ui.input(|i| i.pointer.delta()) } else { lanes_resp.drag_delta() };
        state.scroll_x = (state.scroll_x - (d.x / state.zoom) as f64).max(0.0);
        state.scroll_y = (state.scroll_y - d.y).clamp(0.0, (content_h - lanes.height()).max(0.0));
        state.user_panned = true;
        state.auto_fit = false;
    }
    // a press that missed every clip starts a rubber band (Shift adds to the selection)
    if state.drag.is_none() && lanes_resp.drag_started_by(egui::PointerButton::Primary) {
        // a vertical resize drag can cross HANDLE_H's few px before egui recognizes the drag as
        // started, so lanes_resp can still see this as a drag-start too; use where the press actually
        // began (not the possibly-drifted current pointer pos) to tell a resize press from an
        // empty-lane one, and let the handle keep the gesture instead of also opening a rubber band.
        let press_origin = ui.input(|i| i.pointer.press_origin()).or(pointer);
        let on_resize_handle = press_origin.is_some_and(|p| handle_rects.iter().any(|r| r.contains(p)));
        if !on_resize_handle {
            if c.tool == Tool::Spacer {
                start_spacer = true;
            } else if matches!(c.tool, Tool::Hand | Tool::Zoom | Tool::TrackForward | Tool::TrackBackward) {
                // no rubber band: these tools click (or pan) instead
            } else if let Some(o) = lanes_resp.interact_pointer_pos().or(pointer) {
                state.band = Some((o, mods.shift));
            }
        }
    }
    // ws:timeline-surface: a right-click in a gap selects it (hatched, like a click) and its menu offers
    // Close Gap - the same `close_gap_at` Delete runs on a selected gap
    if lanes_resp.secondary_clicked() {
        state.gap_sel = lanes_resp.interact_pointer_pos().and_then(|pp| {
            let ti = state.track_at(pp.y, c.project)?;
            let (a, b) = gap_at(c.project, ti, state.time_at(pp.x))?;
            Some((ti, a, b))
        });
    }
    let (gap, kinds) = (state.gap_sel, state.show_kinds);
    menu::context(&lanes_resp, |ui| {
        use crate::hotkeys::Action::*;
        if let Some((ti, a, b)) = gap {
            if menu::row(ui, Some(Glyph::Cross), "Close Gap", &menu::shortcut(Delete)).clicked() {
                act = Some(Act::CloseGap(ti, (a + b) * 0.5));
            }
            ui.separator();
        }
        paste_menu(ui);
        menus::acts(ui, &[None, Some(AddVideoTrack), Some(AddAudioTrack), None]);
        menus::track_kind_checks(ui, kinds);
    });
    if let Some(pos) = pointer {
        let (snap_on, ph) = (c.snap, *c.playhead);
        let drop_t = move |state: &TimelineState, p: &Project| {
            snap_time(state.time_at(pos.x), snap_on, state.zoom, p, ph, &[]).max(0.0)
        };
        if let Some(payload) = lanes_resp.dnd_hover_payload::<DragPayload>() {
            let t = drop_t(state, c.project);
            // snap guide for the dnd ghost: only lit when a real tier actually hit (not just the
            // frame-quantisation snap_time always applies), same accent line every other gesture uses
            if snap_on {
                let thr = snap::snap_thr(state.zoom, c.project.fps);
                let hit = snap::target(c.project, state.time_at(pos.x), thr, ph, &[], &[], None, c.snap_markers);
                if let Some((gx, _)) = hit {
                    let gxp = state.x_at(gx);
                    painter.with_clip_rect(Rect::from_min_max(ruler.min, lanes.max)).vline(
                        gxp,
                        Rangef::new(ruler.top(), lanes.bottom()),
                        Stroke::new(1.5, pal.accent),
                    );
                }
            }
            // a Gallery card lights what it would land on (clips / a cut / a ghost clip - see `gallery_drop`);
            // anything else (media) shows the ghost clip of its length
            let ti = state.track_at(pos.y, c.project);
            let below = ti.is_none() && pos.y > gallery_drop::row_end(state, c.project) && pos.y <= lanes.bottom();
            let thr = (gallery_drop::EDGE_PX / state.zoom) as f64;
            if gallery_drop::drop_kind(&payload).is_some() {
                let aim = gallery_drop::aim(c.project, c.selection, &payload, t, ti, below, thr);
                if let Some(a) = aim {
                    gallery_drop::paint(&lp, &pal, state, c.project, &a, state.drag_len);
                }
            } else {
                let dur = match &*payload {
                    DragPayload::Asset(aid) => {
                        c.project.asset(*aid).map(|a| if a.kind == ClipKind::Image { 5.0 } else { a.duration })
                    }
                    DragPayload::Sequence(sid) => Some(c.project.sequence_duration(*sid)),
                    _ => None,
                }
                .unwrap_or(2.0);
                let ti = ti.or_else(|| c.project.video_tracks().first().copied());
                if let Some((ti, top)) = ti.and_then(|ti| Some((ti, row_top(state, c.project, ti)?))) {
                    let h = c.project.tracks[ti].height;
                    let ghost =
                        Rect::from_min_max(pos2(state.x_at(t), top + 1.0), pos2(state.x_at(t + dur), top + h - 1.0));
                    lp.rect_filled(ghost, 0, pal.selection.gamma_multiply(0.3));
                    lp.rect_stroke(ghost, 0, Stroke::new(1.0, pal.selection), StrokeKind::Inside);
                }
                let slot = match &*payload {
                    DragPayload::Asset(aid) if arm(mods, Zone::Drop, TrackFlags::default(), c.tool).unwrap_or(GestureKind::DropDefault) == GestureKind::DropDefault => {
                        slot_under(c.project, ti, t, *aid)
                    }
                    _ => None,
                };
                // ws:preview-audio-only: a song can come with its visualizer - say how
                if slot.is_some() || has_song(&payload, c.project) {
                    let hint = if slot.is_some() {
                        "Replaces the slot's footage"
                    } else if vis_drop(mods) {
                        "Adds an audio visualizer"
                    } else {
                        crate::hotkeys::words("Ctrl+Shift: add with audio visualizer")
                    };
                    let font = egui::TextStyle::Small.resolve(ui.style());
                    let g = lp.layout_no_wrap(hint.into(), font, pal.text);
                    let at = pos + egui::vec2(14.0, 18.0);
                    lp.rect_filled(Rect::from_min_size(at, g.size() + egui::vec2(10.0, 4.0)), 3, pal.panel);
                    lp.galley(at + egui::vec2(5.0, 2.0), g, pal.text);
                }
                // Ctrl held = splice: show the gap it will open on the ripple tracks (ws:timeline-trim-gestures)
                if arm(mods, Zone::Drop, TrackFlags::default(), c.tool) == Some(GestureKind::DropSplice) {
                    let ripple = c.project.ripple_tracks();
                    gestures::paint_offsets(&lp, state, &pal, c.project, lanes, |ti, cl| {
                        (ripple.contains(&ti) && cl.start >= t - ABUT_EPS).then_some(dur)
                    });
                }
            }
        }
        if let Some(payload) = lanes_resp.dnd_release_payload::<DragPayload>() {
            let t = drop_t(state, c.project);
            let ti = state.track_at(pos.y, c.project);
            match &*payload {
                p if vis_drop(mods) && has_song(p, c.project) => out.dropped_with_visualizer.push((p.clone(), t)),
                DragPayload::Asset(aid) => {
                    let kind = arm(mods, Zone::Drop, TrackFlags::default(), c.tool).unwrap_or(GestureKind::DropDefault);
                    act = Some(Act::DropAsset(*aid, t, ti, kind));
                }
                DragPayload::Path(p) => out.dropped_files.push((PathBuf::from(p), t, ti)),
                other => {
                    // (a Gallery card also reports where it resolved to - the same `aim` the hover lit)
                    let below = ti.is_none() && pos.y > gallery_drop::row_end(state, c.project) && pos.y <= lanes.bottom();
                    let thr = (gallery_drop::EDGE_PX / state.zoom) as f64;
                    out.dropped_aims.push(gallery_drop::aim(c.project, c.selection, other, t, ti, below, thr));
                    out.dropped_other.push((other.clone(), t, ti));
                }
            }
        }
    }

    // ---- scrollbars ----
    {
        let hbar = Rect::from_min_max(pos2(lanes.left(), lanes.bottom()), pos2(full.right(), full.bottom()));
        painter.rect_filled(hbar, 0, pal.panel);
        let vis_w = (lanes.width() / state.zoom) as f64;
        let total = (c.project.view_len() * 1.1).max(state.scroll_x + vis_w).max(1e-6);
        let max_sx = (total - vis_w).max(0.0);
        let bw = lanes.width().max(1.0);
        let tw = ((vis_w / total) as f32 * bw).clamp(20.0f32.min(bw), bw);
        let tx = lanes.left() + ((state.scroll_x / total) as f32 * bw).min(bw - tw).max(0.0);
        let thumb = Rect::from_min_max(pos2(tx, hbar.top() + 2.0), pos2(tx + tw, full.bottom() - 2.0));
        let hb = ui.interact(
            Rect::from_min_max(hbar.min, pos2(lanes.right(), full.bottom())),
            id.with("hbar"),
            Sense::click(),
        );
        let ht = ui.interact(thumb, id.with("hthumb"), Sense::drag());
        if ht.dragged() {
            state.scroll_x = (state.scroll_x + (ht.drag_delta().x / bw) as f64 * total).clamp(0.0, max_sx);
            state.user_panned = true;
            state.auto_fit = false;
        }
        if hb.clicked() {
            if let Some(p) = hb.interact_pointer_pos() {
                let dir = if p.x < thumb.left() {
                    -1.0
                } else if p.x > thumb.right() {
                    1.0
                } else {
                    0.0
                };
                state.scroll_x = (state.scroll_x + dir * vis_w).clamp(0.0, max_sx);
                state.user_panned = true;
                state.auto_fit = false;
            }
        }
        let fill = if ht.dragged() {
            pal.accent
        } else if ht.hovered() {
            pal.text_dim
        } else {
            pal.border
        };
        painter.rect_filled(thumb, CornerRadius::same(3), fill);
        if vbar_w > 0.0 {
            let vbar = Rect::from_min_max(pos2(lanes.right(), lanes.top()), pos2(full.right(), lanes.bottom()));
            painter.rect_filled(vbar, 0, pal.panel);
            let bh = vbar.height().max(1.0);
            let max_sy = (content_h - lanes.height()).max(0.0);
            let th = (lanes.height() / content_h * bh).clamp(20.0f32.min(bh), bh);
            let ty = vbar.top() + (state.scroll_y / content_h * bh).min(bh - th).max(0.0);
            let vthumb = Rect::from_min_max(pos2(vbar.left() + 2.0, ty), pos2(vbar.right() - 2.0, ty + th));
            let vb = ui.interact(vbar, id.with("vbar"), Sense::click());
            let vt = ui.interact(vthumb, id.with("vthumb"), Sense::drag());
            if vt.dragged() {
                state.scroll_y = (state.scroll_y + vt.drag_delta().y / bh * content_h).clamp(0.0, max_sy);
            }
            if vb.clicked() {
                if let Some(p) = vb.interact_pointer_pos() {
                    let dir = if p.y < vthumb.top() {
                        -1.0
                    } else if p.y > vthumb.bottom() {
                        1.0
                    } else {
                        0.0
                    };
                    state.scroll_y = (state.scroll_y + dir * lanes.height()).clamp(0.0, max_sy);
                }
            }
            let vfill = if vt.dragged() {
                pal.accent
            } else if vt.hovered() {
                pal.text_dim
            } else {
                pal.border
            };
            painter.rect_filled(vthumb, CornerRadius::same(3), vfill);
        }
    }

    // ---- apply deferred bits ----
    if let Some((ti, dy)) = resize {
        // ponytail: track height is cosmetic - no undo snapshot, not marked as an edit
        let t = &mut c.project.tracks[ti];
        t.height = (t.height + dy).clamp(MIN_TRACK_H, MAX_TRACK_H);
    }
    if let Some((ti, flag)) = track_toggle {
        // ponytail: lock/ripple/magnetic are organisational track state, not an edit of the cut - no
        // undo entry (the palette's Action::ToggleTrack* twins push a labelled one), but they are
        // saved with the project, so it is marked dirty. Flags never widen video_dirty_spans to a full
        // clear (playback's flags_do_not_dirty_video pins it).
        if let Some(t) = c.project.tracks.get(ti) {
            let on = match flag {
                TrackFlag::Locked => t.locked,
                TrackFlag::Ripple => t.ripple.unwrap_or(false),
                TrackFlag::Magnetic => t.magnetic,
            };
            c.project.set_track_flag(ti, flag, !on);
            out.edited = true;
        }
    }
    if let Some(tid) = trans_click {
        // transitions select like clips: click replaces, Ctrl toggles; the clip selection makes way
        if mods.ctrl {
            match c.sel_transitions.iter().position(|&x| x == tid) {
                Some(i) => {
                    c.sel_transitions.remove(i);
                }
                None => c.sel_transitions.push(tid),
            }
        } else {
            *c.sel_transitions = vec![tid];
            c.selection.clear();
        }
    }
    if let Some(cid) = click {
        state.gap_sel = None;
        if !mods.ctrl && !mods.shift {
            c.sel_transitions.clear();
        }
        // click = whole link group, Alt+click = just this clip (the other way round with Linked Selection
        // off), Ctrl toggles the group, Shift adds it
        let group = if mods.alt == c.linked { vec![cid] } else { c.project.expand_links(&[cid]) };
        // a clip group (Clip ▸ Group) comes along with a plain click; Alt+click still picks one clip
        let group = if mods.alt { group } else { group_unit(c.project, &group, c.linked) };
        if mods.ctrl {
            if c.selection.contains(&cid) {
                c.selection.retain(|x| !group.contains(x));
            } else {
                for g in group {
                    if !c.selection.contains(&g) {
                        c.selection.push(g);
                    }
                }
            }
        } else if mods.shift {
            // AUDIT FIX (snap-engine, wave 1): additive, distinct from Ctrl's toggle-out - the
            // modifier table's Body/Shift row ("click = add link group to selection") had no matching
            // code before this; Shift+click was indistinguishable from a plain click.
            for g in group {
                if !c.selection.contains(&g) {
                    c.selection.push(g);
                }
            }
        } else {
            *c.selection = group;
        }
    }
    if let Some(a) = act {
        let p = &mut *c.project;
        // the trim-model ops below can refuse (locked track, no gap, not a sequence): those snapshot
        // first and only push undo if they actually changed something; every other Act pushes up front
        let refusable = matches!(
            a,
            Act::CloseGap(..)
                | Act::Unnest(_)
                | Act::ReplaceClip(_)
                | Act::RenameTrack(..)
                | Act::SetTrackColor(..)
                | Act::ReorderTrack(..)
                | Act::SetTrackWaveform(..)
                | Act::DuplicateTrack(_)
                | Act::Layout(_)
                | Act::Censor(_)
                | Act::SetTrackAudioEdges(..)
                | Act::SaveTransition(_)
        );
        let before = refusable.then(|| p.clone());
        let mut changed = true;
        let mut label: &'static str = "";
        if !refusable {
            (c.undo)(p, a.label(p));
        }
        let ids = p.expand_links(c.selection);
        match a {
            Act::SplitAt(t) => {
                p.split_at(t, None);
            }
            Act::CloseGap(ti, t) => {
                label = "Close gap";
                changed = p.close_gap_at(ti, t);
                state.gap_sel = None;
            }
            Act::Unnest(cid) => {
                label = "Un-nest sequence";
                let new_ids = p.unnest(cid);
                changed = !new_ids.is_empty();
                if changed {
                    *c.selection = new_ids;
                }
            }
            Act::ReplaceClip(cid) => {
                label = "Replace clip";
                changed = c.library_selected.is_some_and(|aid| p.replace_clip(cid, aid));
            }
            Act::RemoveTrack(ti) => p.remove_track(ti),
            Act::RemoveTracks(ids) => {
                remove_tracks(p, &ids);
            }
            Act::Mute(ti) => p.tracks[ti].muted = !p.tracks[ti].muted,
            Act::Solo(ti) => p.tracks[ti].solo = !p.tracks[ti].solo,
            Act::DropAsset(aid, t, ti, kind) => {
                // the row under the pointer is honoured for whichever kind it is: a video row places
                // the video part there, an audio row the (first) audio stream (was: video rows only)
                let (vt, at) = match ti.map(|i| (i, p.tracks[i].kind)) {
                    Some((i, TrackKind::Video)) => (Some(i), None),
                    Some((i, TrackKind::Audio)) => (None, Some(i)),
                    None => (None, None),
                };
                // ponytail: the trim-model primitives are called directly rather than through
                // `App::place_asset` - edit_ops.rs is source-monitor's file this wave and its stub
                // still ignores `DropMode`; fold these arms into it once that lands.
                match kind {
                    GestureKind::DropSplice => {
                        p.splice_in(aid, t, vt, at, None);
                    }
                    GestureKind::DropOverwrite => {
                        p.overwrite_asset(aid, t, vt, at, None);
                    }
                    GestureKind::DropPlaceOnTop => {
                        let (vt, at) = if p.asset(aid).is_some_and(|a| a.has_video()) {
                            (Some(p.add_track(TrackKind::Video)), None)
                        } else {
                            (None, Some(p.add_track(TrackKind::Audio)))
                        };
                        p.insert_asset_clips_ranged(aid, t, vt, at, None);
                    }
                    // footage dropped on a slot (a container) fills it; slots linked to it change with it
                    _ if slot_under(p, ti, t, aid).is_some() => {
                        p.replace_slot_media(slot_under(p, ti, t, aid).unwrap_or(0), aid, true);
                    }
                    _ => {
                        p.insert_asset_clips_ranged(aid, t, vt, at, None);
                    }
                }
            }
            Act::Label(l) => {
                for id in &ids {
                    if let Some(cl) = p.clip_mut(*id) {
                        cl.label = l;
                    }
                }
            }
            Act::LabelToAsset => {
                let pairs: Vec<(Id, u8)> = ids
                    .iter()
                    .filter_map(|&id| p.clip(id).filter(|cl| cl.uses_asset()).map(|cl| (cl.asset, p.clip_label(cl))))
                    .collect();
                for (aid, l) in pairs {
                    if let Some(a) = p.asset_mut(aid) {
                        a.label = l;
                    }
                }
            }
            Act::ToggleEffect(k) => {
                // absolute overwrite: everyone gets the opposite of what the first selected clip
                // carrying this effect kind currently has (there's nothing to diff, it's a toggle)
                let target = !ids
                    .iter()
                    .find_map(|&id| p.clip(id)?.effects.iter().find(|e| e.kind == k).map(|e| e.enabled))
                    .unwrap_or(true);
                for &id in &ids {
                    if let Some(cl) = p.clip_mut(id) {
                        if let Some(e) = cl.effects.iter_mut().find(|e| e.kind == k) {
                            e.enabled = target;
                        }
                    }
                }
            }
            // ---- ws:forum-ui ----
            Act::DuplicateTrack(ti) => {
                label = "Duplicate track";
                changed = p.duplicate_track(ti).is_some();
            }
            Act::Layout(l) => {
                label = "Layout";
                changed = p.apply_layout(&ids, l);
            }
            Act::Censor(what) => {
                label = "Censor";
                changed = match p.censor_range(&ids) {
                    Some((t0, t1)) => p.censor(what, &ids, t0, t1).is_some(),
                    None => false,
                };
            }
            Act::StretchToScreen => {
                for &id in &ids {
                    p.fit_clip_to_screen(id, true);
                }
            }
            Act::FitToScreen => {
                for &id in &ids {
                    p.fit_clip_to_screen(id, false);
                }
            }
            Act::Transform(op) => {
                for &id in &ids {
                    p.transform_clip(id, op);
                }
            }
            Act::SetEase(cid, t, e) => {
                if let Some(cl) = p.clip_mut(cid) {
                    for a in cl.all_animated_mut() {
                        a.set_ease_at(t, e);
                    }
                }
            }
            Act::EaseBlock(cid, i, e) => {
                p.ease_key_block(cid, i, e);
            }
            Act::DelBlock(cid, i) => {
                p.remove_key_block(cid, i);
            }
            Act::DelKeys(cid, t) => {
                if let Some(cl) = p.clip_mut(cid) {
                    for a in cl.all_animated_mut() {
                        if a.has_key_at(t) {
                            a.toggle_key(t);
                        }
                    }
                }
            }
            Act::SaveTransition(tid) => {
                changed = false;
                c.sel_transitions.clear();
                c.sel_transitions.push(tid);
                c.selection.clear();
                out.actions.push(crate::hotkeys::Action::SaveToGallery);
            }
            Act::RemoveTransition(tid) => p.remove_transition(tid),
            Act::MoveTransition(tid, pos) => {
                menus::move_transition(p, tid, pos);
            }
            Act::RemoveTransitions(tids) => {
                for tid in tids {
                    p.remove_transition(tid);
                }
                c.sel_transitions.clear();
            }
            Act::SetTransitionsKind(tids, k) => {
                for tid in tids {
                    if let Some(t) = p.transition_mut(tid) {
                        t.kind = k;
                    }
                }
            }
            Act::SetTransitionsEase(tids, e) => {
                for tid in tids {
                    if let Some(t) = p.transition_mut(tid) {
                        t.ease = e;
                    }
                }
            }
            Act::AddMarker(t) => {
                let mid = p.add_marker(t, "Marker");
                state.selected_marker = Some(mid);
            }
            Act::AddRangeMarker(t, d) => {
                let mid = p.add_marker(t, "Marker");
                if let Some(m) = p.marker_mut(mid) {
                    m.duration = d;
                }
                state.selected_marker = Some(mid);
            }
            Act::PenKey(cid, lt, audio) => {
                if let Some(cl) = p.clip_mut(cid) {
                    let a = if audio { &mut cl.volume } else { &mut cl.opacity };
                    if !a.has_key_at(lt) {
                        a.toggle_key(lt);
                    }
                }
            }
            Act::RenameMarker(mid, name) => {
                if let Some(m) = p.marker_mut(mid) {
                    m.name = name;
                }
            }
            Act::DelMarker(mid) => {
                p.remove_marker(mid);
                state.selected_marker = None;
            }
            Act::MarkerLabel(mid, l) => {
                if let Some(m) = p.marker_mut(mid) {
                    m.label = l;
                }
            }
            Act::MarkerCategory(mid, cat) => {
                p.set_marker_category(mid, &cat);
            }
            Act::AddZone(track) => {
                let (t, d) = p.zone_range(*c.playhead, c.selection, track);
                let z = p.add_zone(t, d, track, Vec::new());
                crate::ui::zones_ui::select(Some(z));
                c.selection.clear();
            }
            Act::Bus(b) => {
                for id in &ids {
                    if let Some(cl) = p.clip_mut(*id).filter(|cl| cl.kind == ClipKind::Audio) {
                        cl.bus = b;
                    }
                }
            }
            Act::ReplaceContainerMedia(cid) => {
                out.replace_container = Some((cid, false));
            }
            Act::ReplaceContainerPair(cid) => {
                out.replace_container = Some((cid, true));
            }
            // ---- ws:pro-timeline: header UI dispatches to trim-model's existing ops directly (no
            // App access inside show(), so App::run_tool_undoable isn't reachable here - the tests
            // below drive this same path headlessly, which a live-App wrapper couldn't be) ----
            Act::RenameTrack(ti, name) => {
                label = "Rename track";
                changed = p.rename_track(ti, name);
            }
            Act::SetTrackColor(ti, color) => {
                label = "Track colour";
                changed = p.set_track_color(ti, color);
            }
            Act::ReorderTrack(ti, up) => {
                label = "Reorder track";
                changed = p.move_track(ti, up);
            }
            Act::SetTrackWaveform(ti, d) => {
                label = "Track waveform";
                changed = p.set_track_waveform(ti, d);
            }
            // ---- ws:parity-audio ----
            Act::SetTrackAudioEdges(ti, fade, seam) => {
                label = "Track audio edges";
                changed = p.set_track_audio_edges(ti, fade, seam);
            }
        }
        if let Some(b) = before {
            if changed {
                (c.undo)(&b, label);
            }
        }
        out.edited |= changed;
    }
    state.rename = rename;
    if let Some(t) = seek_marker {
        *c.playhead = c.project.snap_frame(t.max(0.0));
        out.seeked = true;
    }

    gestures::handle(
        ui,
        state,
        &mut c,
        pointer,
        mods,
        lanes,
        start_spacer,
        start_move,
        start_trim,
        start_grab,
        start_key,
        start_block,
        start_trans,
        start_marker,
    );
    // ---- edge auto-scroll while dragging (playhead scrub, move/trim, keyframes, …) ----
    if state.drag.is_some() || scrub_x.is_some() {
        if let Some(pos) = pointer {
            let over = if pos.x < lanes.left() + SCROLL_MARGIN {
                pos.x - (lanes.left() + SCROLL_MARGIN)
            } else if pos.x > lanes.right() - SCROLL_MARGIN {
                pos.x - (lanes.right() - SCROLL_MARGIN)
            } else {
                0.0
            };
            if over != 0.0 {
                let ds = (over as f64 * 0.2) / state.zoom as f64; // ~proportional to the overshoot, per frame
                let ns = (state.scroll_x + ds).max(0.0);
                let applied = ns - state.scroll_x;
                if applied != 0.0 {
                    state.scroll_x = ns;
                    state.user_panned = true;
                    state.auto_fit = false;
                    // keep pixel-based gestures (move/trim use pointer - origin) tracking the scrolled content
                    if let Some(d) = state.drag.as_mut() {
                        d.origin.x -= (applied * state.zoom as f64) as f32;
                    }
                    ui.ctx().request_repaint();
                }
            }
        }
    }
    if !primary_down {
        if let Some(d) = state.drag.take() {
            let mut edited = match &d.g {
                Gesture::Move { dt, dtrack, .. } => *dt != 0.0 || *dtrack != 0,
                Gesture::Spacer { dt, .. } => *dt != 0.0,
                Gesture::Trim { changed, .. }
                | Gesture::Stretch { changed, .. }
                | Gesture::Volume { changed, .. }
                | Gesture::Fade { changed, .. }
                | Gesture::Keys { changed, .. }
                | Gesture::Block { changed, .. }
                | Gesture::TransDur { changed, .. }
                | Gesture::Marker { changed, .. }
                | Gesture::InOut { changed, .. }
                | Gesture::Roll { changed, .. }
                | Gesture::Slip { changed, .. }
                | Gesture::Slide { changed, .. } => *changed,
                Gesture::RippleTrim { dt, .. } | Gesture::Segment { dt, .. } => dt.abs() > 1e-9,
            };
            // released over the gutter: add a track at the far end and drop the clips of that kind on it
            if let Gesture::Move { ids, kind, new_track: true, .. } = &d.g {
                let p = &mut *c.project;
                let ti = p.add_track(*kind);
                let list = if *kind == TrackKind::Video { p.video_tracks() } else { p.audio_tracks() };
                let pos_of = |t: usize| list.iter().position(|&x| x == t).map(|i| i as i32);
                let from =
                    ids.iter().filter_map(|&cid| p.track_of(cid)).find(|&t| p.tracks[t].kind == *kind).and_then(pos_of);
                match from.zip(pos_of(ti)).filter(|(f, to)| f != to) {
                    Some((f, to)) if p.move_clips(ids, 0.0, to - f, Some(*kind)) => edited = true,
                    _ => p.remove_track(ti),
                }
            }
            // ws:timeline-trim-gestures - the release-applied gestures make their one model call here
            if edited || matches!(&d.g, Gesture::Move { magnetic: true, .. }) {
                edited = gestures::release(c.project, &d, edited);
            }
            if edited {
                (c.undo)(&d.before, d.g.label());
                out.edited = true;
            } else if let Gesture::Move { want, .. } = &d.g {
                out.no_room = want.0.abs() > 1e-6 || want.1 != 0;
            }
        }
    }
    out
}

/// Where the primary button went down on this widget, on the frame it did.
fn pressed_at(ui: &egui::Ui, r: &egui::Response) -> Option<Pos2> {
    let press = ui.input(|i| i.pointer.primary_pressed().then(|| i.pointer.press_origin()));
    press.flatten().filter(|_| r.is_pointer_button_down_on())
}

/// Removes the tracks with these ids (clips and all), renaming the rest V1.. / A1...
pub(crate) fn remove_tracks(p: &mut crate::model::Project, ids: &[Id]) {
    while let Some(i) = p.tracks.iter().position(|t| ids.contains(&t.id)) {
        p.remove_track(i);
    }
}

// ---- ws:preview-audio-only ----
/// Ctrl+Shift on a media drop: songs come with a linked audio visualizer.
fn vis_drop(mods: egui::Modifiers) -> bool {
    mods.command && mods.shift && !mods.alt
}

/// A library / Media Browser drag (assets or files), as opposed to a Gallery card or a sequence.
fn is_media(p: &DragPayload) -> bool {
    matches!(p, DragPayload::Asset(_) | DragPayload::Assets(_) | DragPayload::Path(_) | DragPayload::Paths(_))
}

/// The drag holds a song (an audio asset, or an audio file by its extension).
/// The slot (a picture container) at `t` on track `ti` that picture asset `aid` would fill when dropped there.
fn slot_under(p: &Project, ti: Option<usize>, t: f64, aid: Id) -> Option<Id> {
    if !p.asset(aid).is_some_and(|a| matches!(a.kind, ClipKind::Video | ClipKind::Image)) {
        return None;
    }
    p.tracks.get(ti?)?.clips.iter().find(|c| c.container && c.kind != ClipKind::Audio && c.contains(t)).map(|c| c.id)
}

fn has_song(p: &DragPayload, project: &Project) -> bool {
    let asset = |id: &Id| project.asset(*id).is_some_and(|a| a.kind == ClipKind::Audio);
    let file = |f: &String| {
        let ext = std::path::Path::new(f).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        crate::engine::export::AUDIO_EXTS.contains(&ext.as_str())
    };
    match p {
        DragPayload::Asset(id) => asset(id),
        DragPayload::Assets(ids) => ids.iter().any(asset),
        DragPayload::Path(f) => file(f),
        DragPayload::Paths(fs) => fs.iter().any(file),
        _ => false,
    }
}

/// An Audio Visualizer clip: a shape carrying a visualizer shader (`engine::visualizer::add`).
fn is_visualizer_clip(clip: &Clip) -> bool {
    clip.effects.iter().any(|e| e.kind == EffectKind::Shader && crate::engine::visualizer::is_visualizer(&e.shader))
}
