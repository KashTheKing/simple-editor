//! Curve (graph) editor for the FIRST selected clip: x = clip-local time over [0, duration], y = value.
//! Left: a list of the clip's keyframeable properties (`Clip::props_mut` names + "Volume"/"Pan"/"Speed" +
//! "<effect>: <param>" for effect params) with a colour swatch and a checkbox to show/hide each curve
//! (auto-scaled per property; the selected property's scale drives the y axis labels). Right: the graph -
//! curves drawn with the eased segments (sample `Animated::at` every ~2 px), keys as diamonds (accent when
//! selected), playhead line (click on the ruler strip seeks → `seeked`), constant (unkeyed) properties
//! shown as a flat dashed line. Interaction: drag a key horizontally/vertically (time clamped to the clip,
//! vertical changes the value; undo once at drag start) - the whole selection moves with it, click a key
//! to select it, Ctrl+click adds/removes one, dragging empty graph space rubber-bands a group (like the
//! timeline's clip band), Delete removes the selection and Ctrl+C / Ctrl+V copy it and paste it at the
//! playhead keeping the relative times, double-click on empty graph area adds a key for the active
//! property at that (t, v) and double-click directly on a key opens "Set Value…" for it; right-click a
//! key → easing menu (Ease::ALL, applied to the whole selection when 2+ keys are selected), "Set Value…"
//! (numeric entry for that key), "Blend Velocity" (2+ selected keys in one property: smooths the segments
//! between them) and Delete; Ctrl+Scroll zooms the time axis, Shift+Scroll pans, plain Scroll zooms the
//! value axis around the pointer and "Fit" frames every key. The header is one row - target ▾ (the
//! selected clip or a bus) · Motion ▾ (applies a motion preset on pick) · ⋯ (motion exact / merge /
//! save, curve presets apply / save, Flow →, Auto scale, Fit). "Auto scale" (off by default)
//! controls whether each property's value-axis range live-rescales from its current keys or stays frozen
//! (per `CurvesState::frozen`) until "Fit" refreshes it, so editing a key doesn't lurch the whole graph's
//! scale. Bezier velocity handles: a Bezier segment (or any segment whose left key is
//! selected) shows its two handles; dragging one converts the segment to `Ease::Bezier`.

use crate::model::{Animated, Clip, Ease, Id, Keyframe, Project};
use crate::settings::{CurvePreset, MotionPreset};
use crate::theme::Palette;
use crate::ui::{menu, num};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Pos2, Rect, Sense, Shape, Stroke};
use std::cell::RefCell;

pub(crate) const RULER_H: f32 = 16.0;
const LIST_W: f32 = 150.0;
const LIST_MIN: f32 = 90.0;
const LIST_MAX: f32 = 320.0;
/// Grab width of the splitter between the property list and the graph.
const SPLIT_W: f32 = 5.0;
const HIT_PX: f32 = 6.0;
/// Two keys closer than this in time are the same key (model::KEY_EPS, which is private).
const T_EPS: f64 = 1e-4;

thread_local! {
    // ponytail: thread_local hand-off because show() can't reach Settings. The app calls
    // set_available_presets() each frame (or when they change) and polls take_pending_curve_preset().
    static AVAILABLE: RefCell<Vec<CurvePreset>> = const { RefCell::new(Vec::new()) };
    static PENDING: RefCell<Option<CurvePreset>> = const { RefCell::new(None) };
    // motion presets (all properties of a clip at once): built-ins + Settings.motion_presets
    static MOTIONS: RefCell<Vec<MotionPreset>> = const { RefCell::new(Vec::new()) };
    static PENDING_MOTION: RefCell<Option<MotionPreset>> = const { RefCell::new(None) };
}

/// The app hands the applicable motion presets (built-ins + saved) to the panel.
pub fn set_available_motions(v: Vec<MotionPreset>) {
    MOTIONS.with(|m| *m.borrow_mut() = v);
}

/// ws:text-titles: the Text inspector's own Animation row reads the same builtin+saved motion list
/// `panes.rs::refresh_presets` already syncs here every time it changes - reusing this thread-local
/// hand-off (rather than re-deriving the list, or a second `Settings`-synced copy) since `inspector_text
/// ::section`'s signature has no `&Settings` param, the same reason its "Text style presets" sub-panel
/// stayed in inspector.rs.
pub fn available_motions() -> Vec<MotionPreset> {
    MOTIONS.with(|m| m.borrow().clone())
}

/// A motion preset captured via "Save motion" waiting for the app to store it in Settings.
pub fn take_pending_motion_preset() -> Option<MotionPreset> {
    PENDING_MOTION.with(|p| p.borrow_mut().take())
}

/// The app hands the current Settings.curve_presets to the panel with this (cheap: only on change or
/// every frame - the panel just reads names + the selected preset).
pub fn set_available_presets(v: Vec<CurvePreset>) {
    AVAILABLE.with(|a| *a.borrow_mut() = v);
}

/// A curve preset captured via "Save curve preset…" waiting for the app to store it in Settings.
pub fn take_pending_curve_preset() -> Option<CurvePreset> {
    PENDING.with(|p| p.borrow_mut().take())
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Key {
        prop: usize,
        key: usize,
    },
    /// Out-handle of the segment starting at `key` of `prop`.
    HandleOut {
        prop: usize,
        key: usize,
    },
    /// In-handle of that segment (drawn near key + 1).
    HandleIn {
        prop: usize,
        key: usize,
    },
    Seek,
}

pub struct CurvesState {
    /// Index of the active property in the panel's property list.
    pub active: usize,
    /// The bus whose automation the pane is editing; None = follow the clip selection.
    pub target_bus: Option<Id>,
    /// Last mixer selection this pane reacted to, so a bus picked there switches the target once and the
    /// user can still choose something else here afterwards.
    pub seen_mixer_bus: Option<Id>,
    /// Width of the property list in points (drag the splitter; remembered across frames).
    pub list_w: f32,
    /// Hidden curves (property indices).
    pub hidden: Vec<usize>,
    /// Time zoom/pan of the graph (seconds at the left edge, px per second; 0 = fit the clip).
    pub scroll_x: f64,
    pub zoom: f32,
    /// Value-axis view on top of each property's auto range: 1 = the whole range, pan in range units.
    pub y_zoom: f64,
    pub y_pan: f64,
    /// Live-rescale each property's value-axis range to its current keys every frame. Off (the default)
    /// freezes each property's range in `frozen` until "Fit" refreshes it, so dragging a key to an
    /// extreme value doesn't make the whole graph's scale lurch.
    pub auto_scale: bool,
    /// Selected keys as (property index, key index).
    pub selected: Vec<(usize, usize)>,
    /// Last frame's graph rect / effective px-per-second / active y scale (hit-testing + tests).
    pub graph: Rect,
    pub pps: f32,
    pub y_lo: f64,
    pub y_hi: f64,
    drag: Option<Drag>,
    /// y scales latched per property for the running key/handle drag: the per-frame auto scale is derived
    /// from the very values the drag writes, so a live scale would feed the dragged value back into itself.
    drag_y: Vec<(usize, (f64, f64))>,
    /// Per-property y ranges frozen while `auto_scale` is off: the range in use for a property is
    /// computed once (first time it's viewed) or refreshed on demand by "Fit", never on every edit.
    frozen: Vec<(usize, (f64, f64))>,
    /// The selected keys as they were when the drag started, per property: (prop, keys, selected indices).
    /// The whole gesture is re-derived from this snapshot, so nothing accumulates rounding.
    drag_keys: Vec<(usize, Vec<Keyframe>, Vec<usize>)>,
    /// Pointer position at drag start - the group moves by the delta from it.
    drag_from: Option<Pos2>,
    /// Rubber-band press origin while a band select is in progress.
    band: Option<Pos2>,
    /// Copied keys as (property, key) with times relative to the earliest of them.
    clipboard: Vec<(usize, Keyframe)>,
    /// The name typed for "Save motion…" / "Save curve preset…" (⋯ menu), and which of the two is
    /// being named (`Some(true)` = motion) while its inline row shows.
    preset_name: String,
    naming: Option<bool>,
    /// Key under the open context menu.
    menu_key: Option<(usize, usize)>,
    /// The key staged in the "Set Value…" popup: (property, key, staged value). Seeded from the key's
    /// current value; `None` means the popup is closed.
    value_edit: Option<(usize, usize, f64)>,
    /// What the editor pointed at last frame - a change resets per-target state (selection, frozen
    /// ranges, value view), since property indices mean different things on different targets.
    last_target: Option<Target>,
}

impl Default for CurvesState {
    fn default() -> Self {
        Self {
            target_bus: None,
            seen_mixer_bus: None,
            active: 0,
            list_w: LIST_W,
            hidden: Vec::new(),
            scroll_x: 0.0,
            zoom: 0.0,
            y_zoom: 1.0,
            y_pan: 0.0,
            auto_scale: false,
            selected: Vec::new(),
            graph: Rect::NOTHING,
            pps: 0.0,
            y_lo: 0.0,
            y_hi: 1.0,
            drag: None,
            drag_y: Vec::new(),
            frozen: Vec::new(),
            drag_keys: Vec::new(),
            drag_from: None,
            band: None,
            clipboard: Vec::new(),
            preset_name: String::new(),
            naming: None,
            menu_key: None,
            value_edit: None,
            last_target: None,
        }
    }
}

#[derive(Default)]
pub struct CurvesResponse {
    pub edited: bool,
    pub seeked: bool,
}

// ---------- property plumbing (same order as the panel list) ----------

fn base_count(c: &Clip) -> usize {
    if c.is_visual() {
        8
    } else {
        3
    }
}

pub(crate) fn prop_count(c: &Clip) -> usize {
    base_count(c) + c.effects.iter().map(|e| e.params.len()).sum::<usize>()
}

pub(crate) fn prop_label(c: &Clip, i: usize) -> String {
    let names: &[&str] = if c.is_visual() {
        &["Position X", "Position Y", "Scale", "Scale X", "Scale Y", "Rotation", "Opacity", "Speed"]
    } else {
        &["Volume", "Pan", "Speed"]
    };
    if i < names.len() {
        return names[i].to_string();
    }
    let mut i = i - names.len();
    for e in &c.effects {
        if i < e.params.len() {
            let p = e.specs().get(i).map(|s| s.name).unwrap_or("?");
            return format!("{}: {}", e.name(), p);
        }
        i -= e.params.len();
    }
    String::new()
}

pub(crate) fn prop_ref(c: &Clip, i: usize) -> Option<&Animated> {
    let nb = base_count(c);
    if i < nb {
        return Some(if c.is_visual() {
            match i {
                0 => &c.x,
                1 => &c.y,
                2 => &c.scale,
                3 => &c.scale_x,
                4 => &c.scale_y,
                5 => &c.rotation,
                6 => &c.opacity,
                _ => &c.speed_curve,
            }
        } else {
            match i {
                0 => &c.volume,
                1 => &c.pan,
                _ => &c.speed_curve,
            }
        });
    }
    let mut i = i - nb;
    for e in &c.effects {
        if i < e.params.len() {
            return Some(&e.params[i]);
        }
        i -= e.params.len();
    }
    None
}

pub(crate) fn prop_mut(c: &mut Clip, i: usize) -> Option<&mut Animated> {
    let nb = base_count(c);
    if i < nb {
        return Some(if c.is_visual() {
            match i {
                0 => &mut c.x,
                1 => &mut c.y,
                2 => &mut c.scale,
                3 => &mut c.scale_x,
                4 => &mut c.scale_y,
                5 => &mut c.rotation,
                6 => &mut c.opacity,
                _ => &mut c.speed_curve,
            }
        } else {
            match i {
                0 => &mut c.volume,
                1 => &mut c.pan,
                _ => &mut c.speed_curve,
            }
        });
    }
    let mut i = i - nb;
    for e in &mut c.effects {
        if i < e.params.len() {
            return Some(&mut e.params[i]);
        }
        i -= e.params.len();
    }
    None
}

/// Auto y scale for one property: key values (or the constant) padded by 10 %.
pub(crate) fn y_range(a: &Animated) -> (f64, f64) {
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    if a.keys.is_empty() {
        lo = a.value;
        hi = a.value;
    }
    for k in &a.keys {
        lo = lo.min(k.v);
        hi = hi.max(k.v);
    }
    let pad = ((hi - lo) * 0.1).max(0.5);
    (lo - pad, hi + pad)
}

/// The value-axis view applied to a property's auto range (`pan` in units of that range, so one pair of
/// numbers drives every property's lane whatever its units are).
fn zoomed((lo, hi): (f64, f64), zoom: f64, pan: f64) -> (f64, f64) {
    let span = hi - lo;
    let c = (lo + hi) * 0.5 + pan * span;
    let h = span * 0.5 / zoom.max(0.01);
    (c - h, c + h)
}

/// Re-lay `orig` with the keys at `sel` shifted by (dt, dv) and write it back; returns their new indices.
/// A moved key landing on an unmoved one replaces it, exactly like `Animated::move_key`.
fn move_group(a: &mut Animated, orig: &[Keyframe], sel: &[usize], dt: f64, dv: f64) -> Vec<usize> {
    let mut v: Vec<(Keyframe, bool)> = orig
        .iter()
        .enumerate()
        .map(|(i, k)| {
            let m = sel.contains(&i);
            (Keyframe { t: k.t + if m { dt } else { 0.0 }, v: k.v + if m { dv } else { 0.0 }, ease: k.ease }, m)
        })
        .collect();
    v.sort_by(|a, b| a.0.t.total_cmp(&b.0.t));
    // ponytail: O(n²) collision scan - a property with thousands of keys would notice, nothing else will
    let moved: Vec<f64> = v.iter().filter(|(_, m)| *m).map(|(k, _)| k.t).collect();
    v.retain(|(k, m)| *m || !moved.iter().any(|t| (t - k.t).abs() < T_EPS));
    a.keys = v.iter().map(|(k, _)| *k).collect();
    v.iter().enumerate().filter(|(_, (_, m))| *m).map(|(i, _)| i).collect()
}

/// Frame every key of the visible properties on the time axis and reset the value view.
fn fit_view(state: &mut CurvesState, snap: &[Animated], n_props: usize) {
    state.y_zoom = 1.0;
    state.y_pan = 0.0;
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    for p in 0..n_props {
        if state.hidden.contains(&p) {
            continue;
        }
        for k in snap.get(p).map(|a| a.keys.as_slice()).unwrap_or(&[]) {
            lo = lo.min(k.t);
            hi = hi.max(k.t);
        }
    }
    let w = state.graph.width() as f64;
    if hi > lo && w > 20.0 {
        let pad = (hi - lo) * 0.05;
        state.zoom = (w / (hi - lo + 2.0 * pad)).clamp(2.0, 10_000.0) as f32;
        state.scroll_x = lo - pad;
    } else {
        state.zoom = 0.0; // one key or none to frame: back to fitting the whole clip
        state.scroll_x = 0.0;
    }
}

fn prop_color(pal: &Palette, i: usize) -> Color32 {
    let cycle =
        [pal.clip_video, pal.clip_audio, pal.clip_image, pal.clip_text, pal.clip_sequence, pal.waveform, pal.keyframe];
    cycle[i % cycle.len()]
}

/// Remove key `i` keeping `Animated::toggle_key`'s "last key becomes the constant" behaviour.
fn remove_key(a: &mut Animated, i: usize) {
    if i < a.keys.len() {
        let v = a.keys.remove(i).v;
        if a.keys.is_empty() {
            a.value = v;
        }
    }
}

/// Two selected clips that abut on the timeline, as (left, right).
fn flow_pair(project: &Project, selection: &[Id]) -> Option<(Id, Id)> {
    if selection.len() != 2 {
        return None;
    }
    let a = project.clip(selection[0])?;
    let b = project.clip(selection[1])?;
    if (a.end() - b.start).abs() < crate::model::ABUT_EPS {
        Some((a.id, b.id))
    } else if (b.end() - a.start).abs() < crate::model::ABUT_EPS {
        Some((b.id, a.id))
    } else {
        None
    }
}

/// "Nice" tick step so labels sit >= 70 px apart.
fn tick_step(pps: f32) -> f64 {
    for s in [0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0, 300.0] {
        if s * pps as f64 >= 70.0 {
            return s;
        }
    }
    600.0
}

/// What the curve editor is pointed at. A bus is just another list of `Animated` properties over a time
/// span, which is all this editor ever needed from a clip - so buses edit exactly like clips here.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Target {
    Clip(Id),
    Bus(Id),
}

/// A bus's properties: its own gain and pan, then every filter parameter in chain order.
const BUS_BASE: usize = 2;

fn t_count(p: &Project, t: Target) -> usize {
    match t {
        Target::Clip(id) => p.clip(id).map(prop_count).unwrap_or(0),
        Target::Bus(id) => {
            p.bus(id).map(|b| BUS_BASE + b.filters.iter().map(|f| f.params.len()).sum::<usize>()).unwrap_or(0)
        }
    }
}

fn t_ref(p: &Project, t: Target, i: usize) -> Option<&Animated> {
    match t {
        Target::Clip(id) => p.clip(id).and_then(|c| prop_ref(c, i)),
        Target::Bus(id) => {
            let b = p.bus(id)?;
            match i {
                0 => Some(&b.gain),
                1 => Some(&b.pan),
                _ => {
                    let mut i = i - BUS_BASE;
                    for f in &b.filters {
                        if i < f.params.len() {
                            return f.params.get(i);
                        }
                        i -= f.params.len();
                    }
                    None
                }
            }
        }
    }
}

fn t_mut(p: &mut Project, t: Target, i: usize) -> Option<&mut Animated> {
    match t {
        Target::Clip(id) => p.clip_mut(id).and_then(|c| prop_mut(c, i)),
        Target::Bus(id) => {
            let b = p.bus_mut(id)?;
            match i {
                0 => Some(&mut b.gain),
                1 => Some(&mut b.pan),
                _ => {
                    let mut i = i - BUS_BASE;
                    for f in &mut b.filters {
                        if i < f.params.len() {
                            return f.params.get_mut(i);
                        }
                        i -= f.params.len();
                    }
                    None
                }
            }
        }
    }
}

fn t_label(p: &Project, t: Target, i: usize) -> String {
    match t {
        Target::Clip(id) => p.clip(id).map(|c| prop_label(c, i)).unwrap_or_default(),
        Target::Bus(id) => {
            let Some(b) = p.bus(id) else { return String::new() };
            match i {
                0 => "Gain".to_string(),
                1 => "Pan".to_string(),
                _ => {
                    let mut i = i - BUS_BASE;
                    for f in &b.filters {
                        if i < f.params.len() {
                            let n = f.kind.params().get(i).map(|s| s.name).unwrap_or("?");
                            return format!("{}: {}", f.kind.name(), n);
                        }
                        i -= f.params.len();
                    }
                    String::new()
                }
            }
        }
    }
}

/// (start, duration) of the target on the timeline. A bus spans the whole project: its automation is
/// absolute time, not clip-local.
fn t_span(p: &Project, t: Target) -> (f64, f64) {
    match t {
        Target::Clip(id) => p.clip(id).map(|c| (c.start, c.duration)).unwrap_or((0.0, 1.0)),
        Target::Bus(_) => (0.0, p.duration().max(crate::model::MIN_CLIP)),
    }
}

enum MenuAct {
    SetEase(Ease),
    SetValue,
    BlendVelocity,
    Delete,
}

/// Add (or move) a key of the active property at clip-local time `t` and value `v`, selecting it.
/// Used by both the double-click and the right-click-on-empty-graph gestures.
fn add_key_at(
    project: &mut Project,
    target: Target,
    state: &mut CurvesState,
    out: &mut CurvesResponse,
    undo: &mut dyn FnMut(&Project),
    t: f64,
    v: f64,
) {
    undo(project);
    let active = state.active;
    if let Some(a) = t_mut(project, target, active) {
        if !a.is_animated() {
            a.toggle_key(t);
        }
        a.key_at(t, v);
        if let Some(k) = a.key_index_at(t) {
            state.selected.clear();
            state.selected.push((active, k));
        }
        out.edited = true;
    }
}

/// Write a staged "Set Value…" edit onto its key. Pure (no undo) - the caller pushes undo once, before
/// calling this, per ARCHITECTURE.md's "call it once per gesture, before mutating".
fn apply_value_edit(project: &mut Project, target: Target, p: usize, k: usize, v: f64) -> bool {
    if let Some(a) = t_mut(project, target, p) {
        if k < a.keys.len() {
            a.keys[k].v = v;
            return true;
        }
    }
    false
}

/// Keys to apply a bulk easing edit to: the current selection plus the right-clicked key, deduplicated -
/// a lone right-click (selection empty, or just that one key) reduces to the single-key case.
fn ease_targets(selected: &[(usize, usize)], menu_key: (usize, usize)) -> Vec<(usize, usize)> {
    let mut v = selected.to_vec();
    if !v.contains(&menu_key) {
        v.push(menu_key);
    }
    v
}

/// Apply one easing to every key in `targets`. Pure (no undo) - same reason as `apply_value_edit`.
fn apply_ease_to(project: &mut Project, target: Target, targets: &[(usize, usize)], e: Ease) -> bool {
    let mut edited = false;
    for &(p, k) in targets {
        if let Some(a) = t_mut(project, target, p) {
            if k < a.keys.len() {
                a.keys[k].ease = e;
                edited = true;
            }
        }
    }
    edited
}

/// The selected keys grouped per property, pruned to properties owning 2+ of them - the set "Blend
/// Velocity" acts on. Empty = the menu item should be disabled (it would be a silent no-op).
fn blend_groups(project: &Project, target: Target, selected: &[(usize, usize)]) -> Vec<(usize, Vec<usize>)> {
    let mut by_prop: Vec<(usize, Vec<usize>)> = Vec::new();
    for &(p, k) in selected {
        if !t_ref(project, target, p).is_some_and(|a| k < a.keys.len()) {
            continue;
        }
        match by_prop.iter_mut().find(|(pp, _)| *pp == p) {
            Some((_, idx)) => idx.push(k),
            None => by_prop.push((p, vec![k])),
        }
    }
    by_prop.retain(|(_, idx)| idx.len() >= 2);
    by_prop
}

/// "Blend Velocity": per property with 2+ selected keys - spaces the selected keys out evenly between
/// the first and last of them (only when they're consecutive in the key list, so re-timing can't jump
/// them over an unselected key), then sets every segment between consecutive selected keys to
/// `Ease::EaseInOut`, so the run reads as one smooth stretch. No qualifying property = no-op, no undo.
// ponytail: a flat EaseInOut per segment, not continuous-tangent bezier handles across the whole run -
// true velocity-matched handle spacing is a fancier upgrade if this simple version isn't enough.
fn blend_velocity(
    project: &mut Project,
    target: Target,
    state: &mut CurvesState,
    out: &mut CurvesResponse,
    undo: &mut dyn FnMut(&Project),
) {
    let by_prop = blend_groups(project, target, &state.selected);
    if by_prop.is_empty() {
        return;
    }
    undo(project);
    for (p, mut idx) in by_prop {
        let Some(a) = t_mut(project, target, p) else { continue };
        idx.sort_by(|&i, &j| a.keys[i].t.total_cmp(&a.keys[j].t));
        // "automatically space them out": even timing across the run, when it's a contiguous slice of
        // the key list (an unselected key in the middle pins the timing - only the easing changes then)
        let contiguous = idx.last().unwrap() - idx[0] + 1 == idx.len();
        if contiguous && idx.len() > 2 {
            let (t0, t1) = (a.keys[idx[0]].t, a.keys[*idx.last().unwrap()].t);
            for (j, &k) in idx.iter().enumerate().skip(1).take(idx.len() - 2) {
                a.keys[k].t = t0 + (t1 - t0) * j as f64 / (idx.len() - 1) as f64;
            }
        }
        for w in idx.windows(2) {
            a.keys[w[0]].ease = Ease::EaseInOut;
        }
        out.edited = true;
    }
}

/// How a motion preset lands on the clip: stretched to it, at its own timing, or merged in from the
/// playhead (keeping the keys already there).
#[derive(Clone, Copy)]
enum MotionOp {
    Scaled,
    Exact,
    Merge,
}

/// A pick from the header's Motion ▾ / ⋯ menus (or the naming row), run once the target is known.
enum HeaderAct {
    Motion(usize, MotionOp),
    /// (curve preset index, scaled) onto the selected property
    Curve(usize, bool),
    SaveMotion(String),
    SaveCurve(String),
    Flow,
    AutoScale,
    Fit,
}

#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    state: &mut CurvesState,
    project: &mut Project,
    selection: &[Id],
    mixer_bus: Option<Id>,
    playhead: &mut f64,
    palette: &Palette,
    undo: &mut dyn FnMut(&Project),
) -> CurvesResponse {
    let mut out = CurvesResponse::default();
    let pal = *palette;
    // a bus the user picked wins over the clip selection; a bus that has since gone falls back
    state.target_bus = state.target_bus.filter(|id| project.bus(*id).is_some());
    // the mixer's selection drives this pane: picking a bus over there points the curves at it, which is
    // what "buses and their filters should be selectable" means from the user's side
    if let Some(b) = mixer_bus.filter(|b| project.bus(*b).is_some()) {
        if state.target_bus != Some(b) && state.seen_mixer_bus != Some(b) {
            state.target_bus = Some(b);
            state.active = 0;
            state.selected.clear();
        }
    }
    state.seen_mixer_bus = mixer_bus;
    // ---- header: ONE row - target ▾ · Motion ▾ (applies on pick) · ⋯ (everything else) ----
    let target = match state.target_bus {
        Some(b) => Some(Target::Bus(b)),
        None => selection.iter().find(|&&id| project.clip(id).is_some()).map(|&id| Target::Clip(id)),
    };
    // motion presets and Flow act on a CLIP's own transform, so a bus target has nothing for them to do
    let is_clip = matches!(target, Some(Target::Clip(_)));
    let motions: Vec<String> = MOTIONS.with(|m| m.borrow().iter().map(|p| p.name.clone()).collect());
    let curves: Vec<String> = AVAILABLE.with(|a| a.borrow().iter().map(|p| p.name.clone()).collect());
    let flow = if is_clip { flow_pair(project, selection) } else { None };
    let mut act: Option<HeaderAct> = None;
    ui.horizontal(|ui| {
        let buses: Vec<(Id, String)> = project.buses.iter().map(|b| (b.id, b.name.clone())).collect();
        let text = match state.target_bus.and_then(|id| buses.iter().find(|(b, _)| *b == id)) {
            Some((_, n)) => format!("Bus: {n}"),
            None => "Selected clip".to_string(),
        };
        egui::ComboBox::from_id_salt("curve_target").selected_text(text).show_ui(ui, |ui| {
            ui.selectable_value(&mut state.target_bus, None, "Selected clip");
            for (id, name) in buses {
                ui.selectable_value(&mut state.target_bus, Some(id), format!("Bus: {name}"));
            }
        });
        ui.add_enabled_ui(is_clip && !motions.is_empty(), |ui| {
            menu::button(ui, "Motion ▾", |ui| {
                for (i, n) in motions.iter().enumerate() {
                    let r = menu::row(ui, None, n, "").on_hover_text("Stretch the preset to this clip's length");
                    if r.clicked() {
                        act = Some(HeaderAct::Motion(i, MotionOp::Scaled));
                    }
                }
            })
            .response
            .on_hover_text("Apply a motion preset to the clip")
            .on_disabled_hover_text("Select a clip");
        });
        // everything else
        let r = menu::button(ui, "⋯", |ui| {
            ui.add_enabled_ui(is_clip, |ui| {
                for (label, op) in
                    [("Apply motion exact", MotionOp::Exact), ("Merge motion at playhead", MotionOp::Merge)]
                {
                    menu::sub(ui, None, label, |ui| {
                        for (i, n) in motions.iter().enumerate() {
                            if menu::row(ui, None, n, "").clicked() {
                                act = Some(HeaderAct::Motion(i, op));
                            }
                        }
                    });
                }
                if menu::row(ui, None, "Save motion…", "").clicked() {
                    state.naming = Some(true);
                }
            });
            ui.separator();
            ui.add_enabled_ui(is_clip && !curves.is_empty(), |ui| {
                for (label, scaled) in [("Apply curve scaled", true), ("Apply curve exact", false)] {
                    menu::sub(ui, None, label, |ui| {
                        for (i, n) in curves.iter().enumerate() {
                            if menu::row(ui, None, n, "").on_hover_text("To the selected property").clicked() {
                                act = Some(HeaderAct::Curve(i, scaled));
                            }
                        }
                    });
                }
            });
            if menu::row(ui, None, "Save curve preset…", "").clicked() {
                state.naming = Some(false);
            }
            ui.separator();
            let r = ui.add_enabled_ui(flow.is_some(), |ui| menu::row(ui, None, "Flow →", "")).inner;
            if r.on_hover_text("Continue the first clip's motion into the second")
                .on_disabled_hover_text("Select exactly two abutting clips")
                .clicked()
            {
                act = Some(HeaderAct::Flow);
            }
            ui.separator();
            let tip = "Live-rescale each property's value axis to its current keyframes. Off (default) freezes \
                       each property's range until you pick Fit, so dragging a key to an extreme value doesn't \
                       make the whole graph's scale jump.";
            if menu::check(ui, state.auto_scale, "Auto scale", "").on_hover_text(tip).clicked() {
                act = Some(HeaderAct::AutoScale);
            }
            let tip = crate::hotkeys::words("Frame every keyframe (Ctrl+Scroll zooms time, Scroll zooms values)");
            if menu::row(ui, None, "Fit", "").on_hover_text(tip).clicked() {
                act = Some(HeaderAct::Fit);
            }
        });
        r.response.on_hover_text("Presets, Flow, Auto scale, Fit");
    });
    // "Save motion…" / "Save curve preset…": one inline name row until saved or cancelled
    if let Some(motion) = state.naming {
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut state.preset_name).hint_text("Name").desired_width(140.0));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let name = state.preset_name.trim().to_string();
            let label = if motion { "Save motion" } else { "Save curve preset" };
            if ui.add_enabled(!name.is_empty(), egui::Button::new(label)).clicked() || (enter && !name.is_empty()) {
                act = Some(if motion { HeaderAct::SaveMotion(name) } else { HeaderAct::SaveCurve(name) });
                state.naming = None;
                state.preset_name.clear();
            }
            if ui.button("Cancel").clicked() {
                state.naming = None;
            }
        });
    }
    let Some(target) = target else {
        ui.label("Select a clip, or pick a bus above");
        return out;
    };
    // per-target view/selection state must not leak across targets: property INDEX i on clip A is a
    // different property on clip B, so stale frozen ranges showed B's keys off-screen and stale key
    // selections let a bulk easing land on keys the user never picked on B.
    if state.last_target != Some(target) {
        state.last_target = Some(target);
        state.active = 0;
        state.selected.clear();
        state.frozen.clear();
        state.drag_y.clear();
        state.value_edit = None;
        state.menu_key = None;
        (state.y_zoom, state.y_pan) = (1.0, 0.0);
    }
    let id = match target {
        Target::Clip(id) => id,
        // clip-only controls are disabled for a bus; this id is never dereferenced in that case
        Target::Bus(_) => 0,
    };
    let n_props = t_count(project, target);
    if n_props == 0 {
        ui.label("Nothing to animate");
        return out;
    }
    state.active = state.active.min(n_props - 1);
    // drop stale key selections (undo/effect removal may have invalidated them)
    {
        let valid_key = |p: usize, k: usize| t_ref(project, target, p).is_some_and(|a| k < a.keys.len());
        state.selected.retain(|&(p, k)| valid_key(p, k));
        if let Some(d) = state.drag {
            let valid = match d {
                Drag::Key { prop, key } | Drag::HandleOut { prop, key } | Drag::HandleIn { prop, key } => {
                    valid_key(prop, key)
                }
                Drag::Seek => true,
            };
            if !valid {
                state.drag = None;
            }
        }
    }

    // ---- run the header's pick ----
    let mut want_fit = false;
    match act {
        Some(HeaderAct::Motion(i, op)) => {
            let preset = MOTIONS.with(|m| m.borrow().get(i).cloned());
            if let Some(preset) = preset {
                undo(project);
                let ph = *playhead;
                if let Some(c) = project.clip_mut(id) {
                    match op {
                        MotionOp::Scaled => crate::engine::presets::apply_motion(&preset, c, true),
                        MotionOp::Exact => crate::engine::presets::apply_motion(&preset, c, false),
                        MotionOp::Merge => {
                            let off = c.local(ph).clamp(0.0, c.duration);
                            crate::engine::presets::merge_motion(&preset, c, off);
                        }
                    }
                    out.edited = true;
                }
            }
        }
        Some(HeaderAct::Curve(i, scaled)) => {
            let preset = AVAILABLE.with(|a| a.borrow().get(i).cloned());
            if let Some(preset) = preset {
                undo(project);
                if let Some(c) = project.clip_mut(id) {
                    let dur = c.duration;
                    if let Some(a) = prop_mut(c, state.active) {
                        crate::engine::presets::apply_curve(&preset, a, dur, scaled);
                        out.edited = true;
                    }
                }
            }
        }
        Some(HeaderAct::SaveMotion(name)) => {
            if let Some(c) = project.clip(id) {
                PENDING_MOTION.with(|s| *s.borrow_mut() = Some(crate::engine::presets::capture_motion(&name, c)));
            }
        }
        Some(HeaderAct::SaveCurve(name)) => {
            if let Some(a) = t_ref(project, target, state.active) {
                let dur = t_span(project, target).1;
                if let Some(p) = crate::engine::presets::capture_curve(&name, a, dur, false) {
                    PENDING.with(|s| *s.borrow_mut() = Some(p));
                }
            }
        }
        Some(HeaderAct::Flow) => {
            if let Some((a, b)) = flow {
                undo(project);
                out.edited |= project.flow_clips(a, b);
            }
        }
        Some(HeaderAct::AutoScale) => {
            state.auto_scale = !state.auto_scale;
            if state.auto_scale {
                state.frozen.clear(); // nothing left to freeze once scaling is live again
            }
        }
        Some(HeaderAct::Fit) => {
            want_fit = true;
            if !state.auto_scale {
                state.frozen.clear(); // the explicit, on-demand re-snapshot while scaling isn't live
            }
        }
        None => {}
    }

    // ---- layout: property list | graph ----
    let avail = ui.available_rect_before_wrap();
    state.list_w = state.list_w.clamp(LIST_MIN, LIST_MAX.min((avail.width() - 40.0).max(LIST_MIN)));
    let list_rect = Rect::from_min_max(avail.min, pos2(avail.left() + state.list_w, avail.bottom()));
    let split =
        Rect::from_min_max(pos2(list_rect.right(), avail.top()), pos2(list_rect.right() + SPLIT_W, avail.bottom()));
    let graph = Rect::from_min_max(pos2(split.right(), avail.top()), avail.max);
    ui.allocate_rect(avail, Sense::hover());

    // splitter: drag to resize the property list so long "<Effect>: <Param>" names stay readable
    let sr = ui.interact(split, ui.id().with("curve_split"), Sense::drag());
    if sr.hovered() || sr.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    if sr.dragged() {
        state.list_w = (state.list_w + sr.drag_delta().x).clamp(LIST_MIN, LIST_MAX);
    }
    ui.painter().rect_filled(
        split.shrink2(vec2(1.0, 0.0)),
        0,
        if sr.hovered() || sr.dragged() { pal.accent } else { pal.border },
    );
    // one read-only snapshot of every property, so the draw pass never re-borrows the project - and so a
    // bus and a clip look identical from here down
    let snap: Vec<Animated> = (0..n_props).filter_map(|i| t_ref(project, target, i).cloned()).collect();
    if snap.len() != n_props {
        ui.label("Nothing to animate");
        return out;
    }
    let labels: Vec<String> = (0..n_props).map(|i| t_label(project, target, i)).collect();
    let (span_start, span_dur) = t_span(project, target);
    let dur = span_dur.max(crate::model::MIN_CLIP);
    if want_fit {
        fit_view(state, &snap, n_props);
    }

    // property list (child ui so labels wrap/scroll naturally)
    let mut list_ui = ui.new_child(egui::UiBuilder::new().max_rect(list_rect));
    // scrolled: a clip with a few multi-param effects overflows the short bottom-tile pane
    egui::ScrollArea::vertical().id_salt("curve_props").show(&mut list_ui, |ui| {
        for i in 0..n_props {
            let a = snap.get(i);
            ui.horizontal(|ui| {
                let mut visible = !state.hidden.contains(&i);
                if ui.checkbox(&mut visible, "").changed() {
                    if visible {
                        state.hidden.retain(|&h| h != i);
                    } else {
                        state.hidden.push(i);
                    }
                }
                let (_, sw) = ui.allocate_space(vec2(10.0, 10.0));
                ui.painter().rect_filled(sw, 2, prop_color(&pal, i));
                if ui.selectable_label(state.active == i, labels[i].clone()).clicked() {
                    state.active = i;
                }
                // a keyframe diamond marks the properties that actually carry keys
                if a.is_some_and(|a| a.is_animated()) {
                    crate::ui::tools::glyph_label(ui, crate::ui::tools::Glyph::Diamond, pal.text_dim);
                }
            });
        }
    });

    // ---- graph mapping ----
    if graph.width() < 20.0 || graph.height() < RULER_H + 10.0 {
        return out;
    }
    let plot = Rect::from_min_max(pos2(graph.left(), graph.top() + RULER_H), graph.max);
    let pps = if state.zoom > 0.0 { state.zoom } else { (plot.width() as f64 / dur) as f32 };
    if state.zoom <= 0.0 {
        state.scroll_x = 0.0;
    }
    let x_at = |t: f64, sx: f64| plot.left() + ((t - sx) * pps as f64) as f32;
    let t_at = |x: f32, sx: f64| sx + ((x - plot.left()) / pps) as f64;
    let sx = state.scroll_x;
    // per-property y scales: live off `snap` when auto_scale is on; otherwise a range frozen the first
    // time a property is viewed (or last refreshed by "Fit") - see CurvesState::auto_scale/frozen.
    let mut scales: Vec<(f64, f64)> = Vec::with_capacity(n_props);
    for i in 0..n_props {
        let base = if state.auto_scale {
            snap.get(i).map(y_range).unwrap_or((0.0, 1.0))
        } else if let Some(&(_, r)) = state.frozen.iter().find(|&&(p, _)| p == i) {
            r
        } else {
            let r = snap.get(i).map(y_range).unwrap_or((0.0, 1.0));
            state.frozen.push((i, r));
            r
        };
        scales.push(zoomed(base, state.y_zoom, state.y_pan));
    }
    // freeze the dragged properties' scales for the whole gesture (see CurvesState::drag_y)
    for &(p, ys) in &state.drag_y {
        if let Some(s) = scales.get_mut(p) {
            *s = ys;
        }
    }
    let y_at = |v: f64, (lo, hi): (f64, f64)| plot.bottom() - (((v - lo) / (hi - lo)) * plot.height() as f64) as f32;
    let v_at = |y: f32, (lo, hi): (f64, f64)| lo + (((plot.bottom() - y) / plot.height()) as f64) * (hi - lo);
    state.graph = graph;
    state.pps = pps;
    (state.y_lo, state.y_hi) = scales[state.active];

    let resp = ui.interact(graph, ui.id().with("curve_graph"), Sense::click_and_drag());
    let pointer = resp.interact_pointer_pos().or_else(|| ui.input(|i| i.pointer.latest_pos()));
    let press_origin = ui.input(|i| i.pointer.press_origin());
    let hidden_snap = state.hidden.clone();
    let selected_snap = state.selected.clone();

    // ---- scroll / zoom ----
    if ui.rect_contains_pointer(graph) {
        let (delta, zoom, mpos) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.pointer.latest_pos()));
        #[cfg(target_os = "macos")] // a swipe: one direction at a time, and no zoom from momentum
        let delta = crate::mac::keys::one_axis(ui.ctx(), delta);
        if zoom != 1.0 {
            if let Some(m) = mpos {
                let t_c = t_at(m.x, state.scroll_x);
                state.zoom = (pps * zoom.clamp(0.5, 2.0)).clamp(2.0, 10_000.0);
                state.scroll_x = t_c - ((m.x - plot.left()) / state.zoom) as f64;
            }
        } else if delta.x != 0.0 {
            state.zoom = pps; // panning fixes the zoom so the fit doesn't snap back
            state.scroll_x = (state.scroll_x - (delta.x / pps) as f64).clamp(-dur, dur);
        } else if delta.y != 0.0 {
            // plain wheel zooms the value axis, keeping the value under the pointer put:
            // u = centre + half * (2f - 1) must not move, so the centre takes up the slack
            let f = mpos.map(|m| ((plot.bottom() - m.y) / plot.height()).clamp(0.0, 1.0) as f64).unwrap_or(0.5);
            let h0 = 0.5 / state.y_zoom;
            state.y_zoom = (state.y_zoom * (1.0 + delta.y as f64 * 0.01)).clamp(0.05, 100.0);
            state.y_pan += (h0 - 0.5 / state.y_zoom) * (2.0 * f - 1.0);
        }
    }

    // middle-drag pans both axes, like the node editor's canvas; drag_delta() is per-frame, so this is
    // additive across the gesture the same way the wheel-pan branch above is
    if resp.dragged_by(egui::PointerButton::Middle) {
        let d = resp.drag_delta();
        state.zoom = pps; // panning fixes the zoom so a still-fitting view doesn't snap back
        state.scroll_x = (state.scroll_x - (d.x / pps) as f64).clamp(-dur, dur);
        // y_pan is in units of the active property's BASE span - the same one `zoomed()` scales, which
        // with auto-scale off is the FROZEN range, not the live y_range (using the live one made the
        // pan crawl by frozen/live once a key was dragged far outside the frozen band)
        let auto = snap.get(state.active).map(y_range).unwrap_or((0.0, 1.0));
        let base = if state.auto_scale {
            auto
        } else {
            state.frozen.iter().find(|&&(p, _)| p == state.active).map(|&(_, r)| r).unwrap_or(auto)
        };
        let span = (base.1 - base.0).max(1e-9);
        state.y_pan += (d.y as f64 / plot.height() as f64) * (state.y_hi - state.y_lo) / span;
    }

    // hit-test helpers over visible props (snapshots keep the closures borrow-free)
    let visible = move |i: usize| !hidden_snap.contains(&i);
    let key_hit = |pos: Pos2| -> Option<(usize, usize)> {
        let mut best: Option<((usize, usize), f32)> = None;
        for p in 0..n_props {
            if !visible(p) {
                continue;
            }
            let Some(a) = snap.get(p) else { continue };
            for (k, key) in a.keys.iter().enumerate() {
                let kp = pos2(x_at(key.t, sx), y_at(key.v, scales[p]));
                let d = kp.distance(pos);
                if d <= HIT_PX && best.is_none_or(|(_, bd)| d < bd) {
                    best = Some(((p, k), d));
                }
            }
        }
        best.map(|(pk, _)| pk)
    };
    // handles are shown for bezier segments and segments whose left key is selected
    let handle_positions = |p: usize, k: usize| -> Option<(Pos2, Pos2, Pos2, Pos2)> {
        let a = snap.get(p)?;
        let (k0, k1) = (a.keys.get(k)?, a.keys.get(k + 1)?);
        let (x1, y1, x2, y2) = k0.ease.handles();
        let seg_dx = k1.t - k0.t;
        let seg_dv = k1.v - k0.v;
        let p0 = pos2(x_at(k0.t, sx), y_at(k0.v, scales[p]));
        let p3 = pos2(x_at(k1.t, sx), y_at(k1.v, scales[p]));
        let h1 = pos2(x_at(k0.t + x1 as f64 * seg_dx, sx), y_at(k0.v + y1 as f64 * seg_dv, scales[p]));
        let h2 = pos2(x_at(k0.t + x2 as f64 * seg_dx, sx), y_at(k0.v + y2 as f64 * seg_dv, scales[p]));
        Some((p0, h1, h2, p3))
    };
    let shows_handles = |p: usize, k: usize| -> bool {
        if !visible(p) {
            return false;
        }
        let bez = snap.get(p).and_then(|a| a.keys.get(k)).is_some_and(|key| matches!(key.ease, Ease::Bezier { .. }));
        bez || selected_snap.contains(&(p, k)) || selected_snap.contains(&(p, k + 1))
    };
    let handle_hit = |pos: Pos2| -> Option<Drag> {
        for p in 0..n_props {
            let Some(a) = snap.get(p) else { continue };
            for k in 0..a.keys.len().saturating_sub(1) {
                if !shows_handles(p, k) {
                    continue;
                }
                if let Some((_, h1, h2, _)) = handle_positions(p, k) {
                    if h1.distance(pos) <= HIT_PX {
                        return Some(Drag::HandleOut { prop: p, key: k });
                    }
                    if h2.distance(pos) <= HIT_PX {
                        return Some(Drag::HandleIn { prop: p, key: k });
                    }
                }
            }
        }
        None
    };

    // ---- interaction ----
    if resp.drag_started_by(egui::PointerButton::Primary) {
        if let Some(pos) = press_origin.or(pointer) {
            if pos.y < plot.top() {
                state.drag = Some(Drag::Seek);
            } else if let Some(h) = handle_hit(pos) {
                undo(project);
                state.drag = Some(h);
                state.drag_y = match h {
                    Drag::HandleOut { prop, .. } | Drag::HandleIn { prop, .. } => {
                        scales.get(prop).map(|&s| (prop, s)).into_iter().collect()
                    }
                    _ => Vec::new(),
                };
            } else if let Some((p, k)) = key_hit(pos) {
                if !state.selected.contains(&(p, k)) {
                    state.selected.clear();
                    state.selected.push((p, k));
                }
                undo(project);
                state.drag = Some(Drag::Key { prop: p, key: k });
                state.drag_from = Some(pos);
                // snapshot every property holding a selected key: the whole selection moves as one
                let mut props: Vec<usize> = state.selected.iter().map(|s| s.0).collect();
                props.sort_unstable();
                props.dedup();
                state.drag_y = props.iter().filter_map(|&p| scales.get(p).map(|&s| (p, s))).collect();
                state.drag_keys = props
                    .iter()
                    .filter_map(|&p| {
                        let a = snap.get(p)?;
                        let idx: Vec<usize> = state.selected.iter().filter(|s| s.0 == p).map(|s| s.1).collect();
                        (!idx.is_empty()).then(|| (p, a.keys.clone(), idx))
                    })
                    .collect();
            } else {
                state.band = Some(pos); // empty graph space: rubber-band a group, like the timeline's clips
            }
        }
    }
    if resp.clicked() {
        if let Some(pos) = pointer {
            if pos.y < plot.top() {
                *playhead = span_start + t_at(pos.x, sx).clamp(0.0, dur);
                out.seeked = true;
            } else {
                let ctrl = ui.input(|i| i.modifiers.ctrl);
                match key_hit(pos) {
                    Some(pk) if ctrl => {
                        if let Some(i) = state.selected.iter().position(|&s| s == pk) {
                            state.selected.remove(i);
                        } else {
                            state.selected.push(pk);
                        }
                    }
                    Some(pk) => {
                        state.selected.clear();
                        state.selected.push(pk);
                    }
                    None if !ctrl => state.selected.clear(),
                    None => {}
                }
            }
        }
    }
    if resp.dragged() {
        if let (Some(drag), Some(pos)) = (state.drag, pointer) {
            match drag {
                Drag::Seek => {
                    *playhead = span_start + t_at(pos.x, sx).clamp(0.0, dur);
                    out.seeked = true;
                }
                Drag::Key { prop, key } => {
                    let o = state.drag_from.unwrap_or(pos);
                    let dx = ((pos.x - o.x) / pps) as f64;
                    let dy = (o.y - pos.y.clamp(plot.top(), plot.bottom())) / plot.height();
                    let (mut sel, mut anchor) = (Vec::new(), key);
                    for (p, orig, idx) in state.drag_keys.clone() {
                        // clamp the shift so the group keeps its shape when it hits the clip's edges
                        let (lo, hi) = idx
                            .iter()
                            .filter_map(|&i| orig.get(i))
                            .fold((f64::MAX, f64::MIN), |(a, b), k| (a.min(k.t), b.max(k.t)));
                        let dt = dx.clamp(-lo, (dur - hi).max(-lo));
                        let dv = dy as f64 * (scales[p].1 - scales[p].0);
                        let Some(a) = t_mut(project, target, p) else { continue };
                        let new = move_group(a, &orig, &idx, dt, dv);
                        if p == prop {
                            if let Some(j) = idx.iter().position(|&i| i == key) {
                                anchor = new.get(j).copied().unwrap_or(key);
                            }
                        }
                        sel.extend(new.into_iter().map(|k| (p, k)));
                        out.edited = true;
                    }
                    state.drag = Some(Drag::Key { prop, key: anchor });
                    state.selected = sel;
                }
                Drag::HandleOut { prop, key } | Drag::HandleIn { prop, key } => {
                    let is_out = matches!(drag, Drag::HandleOut { .. });
                    if let Some(a) = t_mut(project, target, prop) {
                        if key + 1 < a.keys.len() {
                            let (k0t, k0v) = (a.keys[key].t, a.keys[key].v);
                            let (k1t, k1v) = (a.keys[key + 1].t, a.keys[key + 1].v);
                            let seg_dt = (k1t - k0t).max(1e-9);
                            // ponytail: flat segments use half the visible scale as the value span so the
                            // handle still drags - exact bezier y is meaningless when v0 == v1.
                            let seg_dv = if (k1v - k0v).abs() > 1e-9 {
                                k1v - k0v
                            } else {
                                (scales[prop].1 - scales[prop].0) * 0.5
                            };
                            let hx = ((t_at(pos.x, sx) - k0t) / seg_dt).clamp(0.0, 1.0) as f32;
                            let hy = ((v_at(pos.y, scales[prop]) - k0v) / seg_dv) as f32;
                            let (mut x1, mut y1, mut x2, mut y2) = a.keys[key].ease.handles();
                            if is_out {
                                (x1, y1) = (hx, hy);
                            } else {
                                (x2, y2) = (hx, hy);
                            }
                            a.keys[key].ease = Ease::Bezier { x1, y1, x2, y2 };
                            out.edited = true;
                        }
                    }
                }
            }
        }
    }
    if resp.drag_stopped() {
        // rubber band: everything inside it joins the selection (Ctrl keeps what was already selected)
        if let Some(o) = state.band.take() {
            let br = Rect::from_two_pos(o, pointer.unwrap_or(o));
            if !ui.input(|i| i.modifiers.ctrl) {
                state.selected.clear();
            }
            for p in (0..n_props).filter(|&p| visible(p)) {
                let Some(a) = snap.get(p) else { continue };
                for (k, key) in a.keys.iter().enumerate() {
                    if br.contains(pos2(x_at(key.t, sx), y_at(key.v, scales[p]))) && !state.selected.contains(&(p, k)) {
                        state.selected.push((p, k));
                    }
                }
            }
        }
        state.drag = None;
        state.drag_y.clear();
        state.drag_keys.clear();
        state.drag_from = None;
    }
    if resp.double_clicked() {
        if let Some(pos) = pointer {
            if pos.y >= plot.top() {
                if let Some((p, k)) = key_hit(pos) {
                    // double-click directly on an existing key: open "Set Value…" for it
                    let v = snap.get(p).and_then(|a| a.keys.get(k)).map(|kf| kf.v).unwrap_or(0.0);
                    state.value_edit = Some((p, k, v));
                } else {
                    let t = t_at(pos.x, sx).clamp(0.0, dur);
                    let v = v_at(pos.y, scales[state.active]);
                    add_key_at(project, target, state, &mut out, undo, t, v);
                }
            }
        }
    }
    // Delete removes the selected keys (only while the pointer is over the graph, so the timeline's
    // Delete keeps working elsewhere)
    // consuming (not just peeking) so the app's global Delete cannot also fire and remove the clip
    if !state.selected.is_empty()
        && ui.rect_contains_pointer(graph)
        && !crate::ui::typing(ui.ctx())
        && ui.input_mut(|i| crate::hotkeys::take_delete(i))
    {
        undo(project);
        let mut sel = state.selected.clone();
        sel.sort_by(|a, b| b.cmp(a)); // per-prop descending key index → removals don't shift later ones
        for (p, k) in sel {
            if let Some(a) = t_mut(project, target, p) {
                remove_key(a, k);
            }
        }
        state.selected.clear();
        out.edited = true;
    }

    // ---- copy / paste the selected keys (consumed, and only over the graph: Ctrl+V elsewhere is not ours) ----
    if ui.rect_contains_pointer(graph) && crate::ui::keyboard(ui.ctx()) != crate::ui::Keyboard::Text {
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::C)) && !state.selected.is_empty() {
            let key_of = |&(p, k): &(usize, usize)| snap.get(p).and_then(|a| a.keys.get(k)).map(|x| (p, *x));
            let picked: Vec<(usize, Keyframe)> = state.selected.iter().filter_map(key_of).collect();
            let t0 = picked.iter().map(|(_, k)| k.t).fold(f64::MAX, f64::min);
            state.clipboard = picked.into_iter().map(|(p, k)| (p, Keyframe { t: k.t - t0, ..k })).collect();
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::V)) && !state.clipboard.is_empty() {
            undo(project);
            let t0 = (*playhead - span_start).clamp(0.0, dur);
            let mut at: Vec<(usize, f64)> = Vec::new();
            for (p, key) in state.clipboard.clone() {
                let t = (t0 + key.t).clamp(0.0, dur);
                if let Some(a) = t_mut(project, target, p) {
                    if a.key_index_at(t).is_none() {
                        a.toggle_key(t); // makes an unkeyed property animated too
                    }
                    a.set_at(t, key.v);
                    a.set_ease_at(t, key.ease);
                    at.push((p, t));
                }
            }
            // indices only settle once every paste is in
            state.selected =
                at.iter().filter_map(|&(p, t)| t_ref(project, target, p)?.key_index_at(t).map(|k| (p, k))).collect();
            out.edited = true;
        }
    }

    // ---- context menu on a key / right-click adds a key ----
    if resp.secondary_clicked() {
        state.menu_key = pointer.and_then(key_hit);
        // right-click outside the selection retargets it, like every explorer (timeline.rs convention) -
        // so the bulk Easing/Blend entries act on the key under the cursor, never on a stale selection
        if let Some(mk) = state.menu_key {
            if !state.selected.contains(&mk) {
                state.selected = vec![mk];
            }
        }
        // empty graph area: right-click adds a key for the active property right there (same as
        // double-click, which stays as the second way in)
        if state.menu_key.is_none() {
            if let Some(pos) = pointer {
                if pos.y >= plot.top() {
                    add_key_at(
                        project,
                        target,
                        state,
                        &mut out,
                        undo,
                        t_at(pos.x, sx).clamp(0.0, dur),
                        v_at(pos.y, scales[state.active]),
                    );
                }
            }
        }
    }
    let mut act: Option<MenuAct> = None;
    if state.menu_key.is_some() {
        // 2+ selected keys turns "Easing" into a bulk edit and offers "Blend Velocity"; a single (or no)
        // selection keeps today's single-key menu.
        let sel_multi = state.selected.len() >= 2;
        menu::context(&resp, |ui| {
            menu::button(ui, "Easing", |ui| {
                for e in Ease::ALL {
                    if ui.button(e.name()).clicked() {
                        act = Some(MenuAct::SetEase(e));
                    }
                }
                ui.separator();
                for (name, e) in Ease::PRESETS {
                    if ui.button(name).clicked() {
                        act = Some(MenuAct::SetEase(e));
                    }
                }
            });
            if ui.button("Set Value…").clicked() {
                act = Some(MenuAct::SetValue);
            }
            // enabled only when it would actually do something: some property owns 2+ selected keys
            // (a selection scattered one-key-per-property used to offer a silent no-op here)
            if sel_multi {
                let can = !blend_groups(project, target, &state.selected).is_empty();
                if ui
                    .add_enabled(can, egui::Button::new("Blend Velocity"))
                    .on_hover_text("Evenly space the selected keyframes and smooth the easing between them")
                    .on_disabled_hover_text("Needs 2+ selected keyframes on the same property")
                    .clicked()
                {
                    act = Some(MenuAct::BlendVelocity);
                }
            }
            if ui.button("Delete").clicked() {
                act = Some(MenuAct::Delete);
            }
        });
    }
    if let (Some(act), Some(mk)) = (act, state.menu_key) {
        match act {
            MenuAct::SetValue => {
                let (p, k) = mk;
                let v = snap.get(p).and_then(|a| a.keys.get(k)).map(|kf| kf.v).unwrap_or(0.0);
                state.value_edit = Some((p, k, v));
            }
            MenuAct::SetEase(e) => {
                // bulk: the current selection plus the right-clicked key, deduplicated
                let targets = ease_targets(&state.selected, mk);
                undo(project);
                if apply_ease_to(project, target, &targets, e) {
                    out.edited = true;
                }
            }
            MenuAct::BlendVelocity => blend_velocity(project, target, state, &mut out, undo),
            MenuAct::Delete => {
                let (p, k) = mk;
                undo(project);
                if let Some(a) = t_mut(project, target, p) {
                    remove_key(a, k);
                    state.selected.retain(|&s| s != (p, k));
                    out.edited = true;
                    state.menu_key = None;
                }
            }
        }
    }

    // ---- "Set Value…" popup: numeric entry for one key, opened via the context menu or a double-click
    // directly on an existing key. Non-blocking (plain egui::Window, per ARCHITECTURE.md) - Escape /
    // click-away / Cancel just close it, Enter / Apply commit the staged number.
    if let Some((p, k, mut v)) = state.value_edit {
        let mut open = true;
        let mut apply = false;
        let mut cancel = false;
        let win = egui::Window::new("Set Value")
            .id(ui.id().with("curve_set_value"))
            .collapsible(false)
            .resizable(false)
            .open(&mut open);
        win.show(ui.ctx(), |ui| {
            ui.horizontal(|ui| {
                ui.label(labels.get(p).cloned().unwrap_or_default());
                let r = num(ui, &mut v, |v| egui::DragValue::new(v).speed(0.1));
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    apply = true;
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Apply").clicked() {
                    apply = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        crate::ui::esc_closes(ui.ctx(), &mut open);
        if apply {
            undo(project);
            if apply_value_edit(project, target, p, k, v) {
                out.edited = true;
            }
            state.value_edit = None;
        } else if cancel || !open {
            state.value_edit = None;
        } else {
            state.value_edit = Some((p, k, v));
        }
    }

    // ---- painting ----
    let painter = ui.painter().with_clip_rect(graph);
    painter.rect_filled(graph, 0, pal.panel);
    painter.rect_filled(Rect::from_min_max(graph.min, pos2(graph.right(), plot.top())), 0, pal.header);
    // time ticks in the ruler
    let font = egui::TextStyle::Small.resolve(ui.style());
    let step = tick_step(pps);
    let mut t = (t_at(plot.left(), sx) / step).floor() * step;
    while t <= t_at(plot.right(), sx) {
        if t >= -1e-9 {
            let x = x_at(t, sx);
            painter.vline(x, egui::Rangef::new(graph.top(), plot.top()), Stroke::new(1.0, pal.border));
            painter.text(pos2(x + 2.0, graph.top()), Align2::LEFT_TOP, format!("{t:.2}"), font.clone(), pal.text_dim);
        }
        t += step;
    }
    // y grid for the active scale, with the lane's range spelled out in the ruler
    let (lo, hi) = scales[state.active];
    painter.text(
        pos2(graph.right() - 3.0, graph.top()),
        Align2::RIGHT_TOP,
        format!("{} {lo:.2} … {hi:.2}", labels[state.active].clone()),
        font.clone(),
        pal.text_dim,
    );
    for i in 0..=4 {
        let v = lo + (hi - lo) * i as f64 / 4.0;
        let y = y_at(v, (lo, hi));
        painter.hline(
            egui::Rangef::new(plot.left(), plot.right()),
            y,
            Stroke::new(1.0, pal.border.linear_multiply(0.4)),
        );
        painter.text(
            pos2(plot.left() + 2.0, y - 1.0),
            Align2::LEFT_BOTTOM,
            format!("{v:.2}"),
            font.clone(),
            pal.text_dim,
        );
    }
    // clip bounds
    for tb in [0.0, dur] {
        painter.vline(x_at(tb, sx), egui::Rangef::new(plot.top(), plot.bottom()), Stroke::new(1.0, pal.border));
    }
    // curves
    let plot_painter = ui.painter().with_clip_rect(plot);
    let mut pts: Vec<Pos2> = Vec::with_capacity((plot.width() / 2.0) as usize + 2);
    for p in 0..n_props {
        if !visible(p) {
            continue;
        }
        let Some(a) = snap.get(p) else { continue };
        let color = prop_color(&pal, p);
        let x0 = x_at(0.0, sx).max(plot.left());
        let x1 = x_at(dur, sx).min(plot.right());
        if x1 <= x0 {
            continue;
        }
        if !a.is_animated() {
            let y = y_at(a.value, scales[p]);
            plot_painter.extend(Shape::dashed_line(&[pos2(x0, y), pos2(x1, y)], Stroke::new(1.0, color), 4.0, 4.0));
            continue;
        }
        pts.clear();
        let mut x = x0;
        while x <= x1 {
            pts.push(pos2(x, y_at(a.at(t_at(x, sx)), scales[p])));
            x += 2.0;
        }
        plot_painter.add(Shape::line(pts.clone(), Stroke::new(1.5, color)));
        // bezier handles
        for k in 0..a.keys.len().saturating_sub(1) {
            if !shows_handles(p, k) {
                continue;
            }
            if let Some((p0, h1, h2, p3)) = handle_positions(p, k) {
                let hs = Stroke::new(1.0, pal.text_dim);
                plot_painter.line_segment([p0, h1], hs);
                plot_painter.line_segment([p3, h2], hs);
                plot_painter.circle_filled(h1, 3.0, pal.accent);
                plot_painter.circle_filled(h2, 3.0, pal.accent);
            }
        }
        // keys
        for (k, key) in a.keys.iter().enumerate() {
            let c = pos2(x_at(key.t, sx), y_at(key.v, scales[p]));
            let fill = if state.selected.contains(&(p, k)) { pal.accent } else { color };
            plot_painter.add(crate::ui::tools::diamond(c, 4.0, fill, Stroke::new(1.0, pal.text)));
        }
    }
    // rubber band in progress
    if let Some(o) = state.band {
        let br = Rect::from_two_pos(o, pointer.unwrap_or(o)).intersect(plot);
        plot_painter.rect_filled(br, 0, pal.accent.gamma_multiply(0.15));
        plot_painter.rect_stroke(br, 0, Stroke::new(1.0, pal.accent), egui::StrokeKind::Inside);
    }
    // playhead
    let ph = *playhead - span_start;
    if ph >= 0.0 && ph <= dur {
        painter.vline(x_at(ph, sx), egui::Rangef::new(graph.top(), plot.bottom()), Stroke::new(1.0, pal.playhead));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Clip, ClipKind, Keyframe};
    use eframe::egui::{Event, Modifiers, PointerButton, RawInput};

    /// A bus is a curve target like any clip: its gain, its pan and every filter parameter show up as
    /// properties, and editing one writes straight back onto the bus.
    #[test]
    fn a_bus_is_a_curve_target() {
        use crate::model::{AudioFilter, FilterKind};
        let mut h = Harness::new();
        let bus = h.project.main_bus();
        h.project.bus_mut(bus).unwrap().filters.push(AudioFilter::new(FilterKind::Gain));
        h.project.bus_mut(bus).unwrap().filters[0].fill_params();
        let nparams = h.project.bus(bus).unwrap().filters[0].params.len();

        let t = Target::Bus(bus);
        assert_eq!(t_count(&h.project, t), BUS_BASE + nparams, "gain, pan, then the filter's parameters");
        assert_eq!(t_label(&h.project, t, 0), "Gain");
        assert_eq!(t_label(&h.project, t, 1), "Pan");
        assert!(t_label(&h.project, t, BUS_BASE).starts_with("Gain: "), "filter params name their filter");
        // a bus spans the whole project, not a clip
        assert_eq!(t_span(&h.project, t).0, 0.0);

        // writing through the target lands on the bus itself
        t_mut(&mut h.project, t, 0).unwrap().set_at(1.0, 0.25);
        assert_eq!(h.project.bus(bus).unwrap().gain.at(1.0), 0.25);
        t_mut(&mut h.project, t, BUS_BASE).unwrap().set_at(2.0, 6.0);
        assert_eq!(h.project.bus(bus).unwrap().filters[0].params[0].at(2.0), 6.0);
        // and reading sees the same values
        assert_eq!(t_ref(&h.project, t, 0).unwrap().at(1.0), 0.25);

        // the pane draws the bus with no clip selected at all
        h.selection.clear();
        h.state.target_bus = Some(bus);
        h.frame(vec![]);
        h.frame(vec![]);
        assert!(h.state.graph.width() > 0.0, "the graph laid out for a bus");
        assert!(h.undos == 0, "drawing alone changes nothing");
    }

    /// Middle-drag pans the graph on both axes, the same gesture the node editor's canvas already has.
    /// It must not also trigger a seek, a key drag or a rubber band - those are primary-button gestures.
    #[test]
    fn middle_drag_pans_without_starting_a_primary_gesture() {
        let mut h = Harness::new();
        let ph_before = h.playhead;
        let (sx0, y_pan0) = (h.state.scroll_x, h.state.y_pan);
        let from = pos2(300.0, 200.0);
        let to = from + vec2(60.0, -40.0);
        h.frame(vec![Event::PointerMoved(from)]);
        h.frame(vec![Event::PointerButton {
            pos: from,
            button: PointerButton::Middle,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        for i in 1..=4 {
            let p = from + (to - from) * (i as f32 / 4.0);
            h.frame(vec![Event::PointerMoved(p)]);
        }
        h.frame(vec![Event::PointerButton {
            pos: to,
            button: PointerButton::Middle,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]);
        assert_ne!(h.state.scroll_x, sx0, "the time axis panned");
        assert_ne!(h.state.y_pan, y_pan0, "the value axis panned");
        assert_eq!(h.playhead, ph_before, "a middle-drag must not seek the playhead");
        assert!(h.state.selected.is_empty(), "a middle-drag must not select or rubber-band keys");
        assert_eq!(h.undos, 0, "panning is not a project edit");
    }

    struct Harness {
        ctx: egui::Context,
        state: CurvesState,
        project: Project,
        selection: Vec<Id>,
        playhead: f64,
        undos: usize,
        time: f64,
    }

    impl Harness {
        fn new() -> Self {
            let mut project = Project::new();
            let mut clip = Clip::new(7, ClipKind::Video, "v", 0.0, 4.0);
            clip.scale.keys =
                vec![Keyframe { t: 1.0, v: 1.0, ease: Ease::Linear }, Keyframe { t: 3.0, v: 3.0, ease: Ease::Linear }];
            project.tracks[0].clips.push(clip);
            let mut h = Self {
                ctx: egui::Context::default(),
                state: CurvesState::default(),
                project,
                selection: vec![7],
                playhead: 0.0,
                undos: 0,
                time: 0.0,
            };
            h.frame(vec![]); // layout pass: fills state.graph / pps
            h
        }
        fn frame(&mut self, events: Vec<Event>) -> CurvesResponse {
            self.time += 0.05;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 400.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let pal = Palette::new(true, Color32::from_rgb(0, 120, 212));
            let Harness { ctx, state, project, selection, playhead, undos, .. } = self;
            let mut resp = CurvesResponse::default();
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut undo = |_: &Project| *undos += 1;
                    resp = show(ui, state, project, selection, None, playhead, &pal, &mut undo);
                });
            });
            resp
        }
        fn press(&mut self, pos: Pos2) {
            self.frame(vec![Event::PointerMoved(pos)]);
            self.frame(vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }]);
        }
        fn release(&mut self, pos: Pos2) -> CurvesResponse {
            let r = self.frame(vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }]);
            self.frame(vec![]);
            r
        }
        fn clip(&self) -> &Clip {
            &self.project.tracks[0].clips[0]
        }
        /// Screen position of scale key `k` (prop index 2) using the state's stored mapping.
        fn scale_key_pos(&self, k: usize) -> Pos2 {
            let plot = Rect::from_min_max(
                pos2(self.state.graph.left(), self.state.graph.top() + RULER_H),
                self.state.graph.max,
            );
            let key = &self.clip().scale.keys[k];
            let (lo, hi) = y_range(&self.clip().scale);
            let x = plot.left() + ((key.t - self.state.scroll_x) * self.state.pps as f64) as f32;
            let y = plot.bottom() - (((key.v - lo) / (hi - lo)) * plot.height() as f64) as f32;
            pos2(x, y)
        }
    }

    #[test]
    fn splitter_drag_resizes_the_property_list() {
        let mut h = Harness::new();
        let w0 = h.state.list_w;
        assert_eq!(w0, LIST_W);
        // grab the splitter strip just right of the list and drag it right
        let y = h.state.graph.center().y;
        let x = h.state.graph.left() - SPLIT_W / 2.0;
        h.press(pos2(x, y));
        for i in 1..=4 {
            h.frame(vec![Event::PointerMoved(pos2(x + 15.0 * i as f32, y))]);
        }
        h.release(pos2(x + 60.0, y));
        assert!(h.state.list_w > w0 + 40.0, "list grew: {} -> {}", w0, h.state.list_w);
        assert!(h.state.graph.left() > w0, "the graph moved right with it");
        // and it clamps
        h.state.list_w = 1000.0;
        h.frame(vec![]);
        assert!(h.state.list_w <= LIST_MAX);
        h.state.list_w = 1.0;
        h.frame(vec![]);
        assert!(h.state.list_w >= LIST_MIN);
    }

    #[test]
    fn right_click_on_empty_graph_adds_a_key() {
        let mut h = Harness::new();
        h.state.active = 0; // Position X - not animated yet
        h.frame(vec![]);
        assert!(!h.clip().x.is_animated());
        let plot = Rect::from_min_max(pos2(h.state.graph.left(), h.state.graph.top() + RULER_H), h.state.graph.max);
        let pos = pos2(plot.left() + plot.width() * 0.5, plot.center().y);
        h.frame(vec![Event::PointerMoved(pos)]);
        h.frame(vec![Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        let r = h.frame(vec![Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]);
        assert!(r.edited, "right-click on empty graph edits");
        let keys = &h.clip().x.keys;
        assert_eq!(keys.len(), 1, "one key added");
        assert!(keys[0].t > 1.5 && keys[0].t < 2.5, "at the clicked time: {}", keys[0].t);
        assert_eq!(h.undos, 1, "one undo for the gesture");
    }

    #[test]
    fn prop_plumbing_matches_labels() {
        let mut c = Clip::new(1, ClipKind::Video, "v", 0.0, 2.0);
        c.effects.push(crate::model::Effect::new(crate::model::EffectKind::Blur));
        assert_eq!(prop_count(&c), 9);
        assert_eq!(prop_label(&c, 0), "Position X");
        assert_eq!(prop_label(&c, 2), "Scale");
        assert_eq!(prop_label(&c, 3), "Scale X");
        assert_eq!(prop_label(&c, 4), "Scale Y");
        assert_eq!(prop_label(&c, 7), "Speed");
        assert_eq!(prop_label(&c, 8), "Blur: Radius");
        c.scale.value = 2.5;
        assert_eq!(prop_ref(&c, 2).map(|a| a.value), Some(2.5));
        c.scale_x.value = 1.5;
        assert_eq!(prop_ref(&c, 3).map(|a| a.value), Some(1.5));
        prop_mut(&mut c, 4).map(|a| a.value = 0.5);
        assert_eq!(c.scale_y.value, 0.5);
        prop_mut(&mut c, 7).map(|a| a.value = 0.5);
        assert_eq!(c.speed_curve.value, 0.5);
        prop_mut(&mut c, 8).map(|a| a.value = 9.0);
        assert_eq!(c.effects[0].params[0].value, 9.0);
        let a = Clip::new(2, ClipKind::Audio, "a", 0.0, 2.0);
        assert_eq!(prop_count(&a), 3);
        assert_eq!(prop_label(&a, 0), "Volume");
        assert_eq!(prop_label(&a, 1), "Pan");
        assert_eq!(prop_label(&a, 2), "Speed");
    }

    #[test]
    fn drag_key_moves_time_and_value_with_one_undo() {
        let mut h = Harness::new();
        assert!(h.state.graph.width() > 100.0, "graph not laid out: {:?}", h.state.graph);
        let from = h.scale_key_pos(0); // key at t = 1, v = 1
        let to = from + vec2(60.0, -20.0);
        h.press(from);
        let mut edited = false;
        for i in 1..=4 {
            let p = from + (to - from) * (i as f32 / 4.0);
            edited |= h.frame(vec![Event::PointerMoved(p)]).edited;
        }
        edited |= h.release(to).edited;
        assert!(edited, "dragging a key should edit");
        assert_eq!(h.undos, 1, "one drag = one undo");
        let k = &h.clip().scale.keys[0];
        let dt = 60.0 / h.state.pps as f64;
        assert!((k.t - (1.0 + dt)).abs() < 0.05, "time should follow the drag: {} vs {}", k.t, 1.0 + dt);
        assert!(k.v > 1.0, "value should rise when dragging up: {}", k.v);
    }

    #[test]
    fn held_key_drag_does_not_run_away() {
        let mut h = Harness::new();
        let from = h.scale_key_pos(1); // key at t = 3, v = 3
        h.press(from);
        h.frame(vec![Event::PointerMoved(from + vec2(0.0, -12.0))]);
        h.frame(vec![]);
        let v = h.clip().scale.keys[1].v;
        for _ in 0..30 {
            h.frame(vec![]); // no pointer events at all - the drag is still held
        }
        let after = h.clip().scale.keys[1].v;
        assert!((after - v).abs() < 1e-6, "value drifted while the pointer was still: {v} -> {after}");
    }

    #[test]
    fn click_selects_and_delete_removes() {
        let mut h = Harness::new();
        let p = h.scale_key_pos(1);
        h.press(p);
        h.release(p);
        assert_eq!(h.state.selected, vec![(2, 1)]);
        let r = h.frame(vec![Event::Key {
            key: egui::Key::Delete,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        assert!(r.edited);
        assert_eq!(h.clip().scale.keys.len(), 1);
        assert_eq!(h.undos, 1);
        assert!(h.state.selected.is_empty());
    }

    /// Backspace in a number box edits the number, wherever the pointer rests: the picked key stays.
    #[test]
    fn typing_over_the_graph_leaves_the_keys() {
        let mut h = Harness::new();
        let p = h.scale_key_pos(1);
        h.press(p);
        h.release(p);
        assert_eq!(h.state.selected, vec![(2, 1)]);
        let field = egui::Id::new("a number box");
        egui::TextEdit::store_state(&h.ctx, field, Default::default());
        h.ctx.memory_mut(|m| m.request_focus(field));
        for key in [egui::Key::Delete, egui::Key::Backspace] {
            let r = h.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
            assert!(!r.edited, "{key:?}");
            h.ctx.memory_mut(|m| m.request_focus(field));
        }
        assert_eq!(h.clip().scale.keys.len(), 2);
    }

    #[test]
    fn ruler_click_seeks() {
        let mut h = Harness::new();
        let x = h.state.graph.left() + (2.0 * h.state.pps as f64) as f32; // t = 2 (fit → scroll 0)
        let pos = pos2(x, h.state.graph.top() + RULER_H * 0.5);
        h.press(pos);
        let r = h.release(pos);
        assert!(r.seeked, "clicking the ruler should seek");
        assert!((h.playhead - 2.0).abs() < 0.05, "playhead {}", h.playhead);
        assert_eq!(h.undos, 0, "seeking is not an edit");
    }

    #[test]
    fn double_click_adds_key_for_active_property() {
        let mut h = Harness::new();
        h.state.active = 2; // Scale
        h.frame(vec![]);
        // empty spot at t = 2 near the middle of the plot
        let plot_top = h.state.graph.top() + RULER_H;
        let x = h.state.graph.left() + (2.0 * h.state.pps as f64) as f32;
        let pos = pos2(x, (plot_top + h.state.graph.bottom()) * 0.5 + 30.0);
        h.press(pos);
        h.release(pos);
        h.press(pos);
        let r = h.release(pos);
        let _ = r;
        assert_eq!(h.clip().scale.keys.len(), 3, "double-click should add a key");
        assert!(h.clip().scale.keys.iter().any(|k| (k.t - 2.0).abs() < 0.05));
        assert_eq!(h.undos, 1);
    }

    #[test]
    fn secondary_click_targets_key_and_ease_applies_bezier() {
        let mut h = Harness::new();
        let p = h.scale_key_pos(0);
        h.frame(vec![Event::PointerMoved(p)]);
        h.frame(vec![Event::PointerButton {
            pos: p,
            button: PointerButton::Secondary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        h.frame(vec![Event::PointerButton {
            pos: p,
            button: PointerButton::Secondary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]);
        h.frame(vec![]);
        assert_eq!(h.state.menu_key, Some((2, 0)), "right-click should target the key under the pointer");
        // the menu's easing entries route through MenuAct::SetEase - apply one the same way
        let mut undos = 0;
        let mut undo = |_: &Project| undos += 1;
        undo(&h.project);
        if let Some(a) = h.project.clip_mut(7).and_then(|c| prop_mut(c, 2)) {
            a.keys[0].ease = Ease::PRESETS[0].1;
        }
        assert!(matches!(h.clip().scale.keys[0].ease, Ease::Bezier { .. }));
    }

    #[test]
    fn handle_drag_converts_to_bezier() {
        let mut h = Harness::new();
        // select key 0 so its segment shows handles
        let kp = h.scale_key_pos(0);
        h.press(kp);
        h.release(kp);
        assert_eq!(h.state.selected, vec![(2, 0)]);
        // linear ease → out handle sits at 1/3 of the segment
        let k1 = h.scale_key_pos(1);
        let h1 = kp + (k1 - kp) * 0.33;
        let to = h1 + vec2(20.0, 25.0);
        h.press(h1);
        let mut edited = false;
        for i in 1..=3 {
            edited |= h.frame(vec![Event::PointerMoved(h1 + (to - h1) * (i as f32 / 3.0))]).edited;
        }
        h.release(to);
        assert!(edited, "dragging a handle should edit");
        assert!(
            matches!(h.clip().scale.keys[0].ease, Ease::Bezier { .. }),
            "handle drag must convert the segment to Bezier: {:?}",
            h.clip().scale.keys[0].ease
        );
    }

    #[test]
    fn rubber_band_selects_a_group_that_then_drags_together() {
        let mut h = Harness::new();
        let plot = Rect::from_min_max(pos2(h.state.graph.left(), h.state.graph.top() + RULER_H), h.state.graph.max);
        // band across the whole plot from an empty bottom-left corner
        let from = pos2(plot.left() + 4.0, plot.bottom() - 4.0);
        let to = pos2(plot.right() - 4.0, plot.top() + 4.0);
        h.press(from);
        for i in 1..=4 {
            h.frame(vec![Event::PointerMoved(from + (to - from) * (i as f32 / 4.0))]);
        }
        h.release(to);
        assert_eq!(h.state.selected, vec![(2, 0), (2, 1)], "the band caught both keys");
        assert_eq!(h.undos, 0, "selecting is not an edit");
        // now drag one of them: the other comes along, keeping the gap between them
        let k0 = h.scale_key_pos(0);
        h.press(k0);
        for i in 1..=4 {
            h.frame(vec![Event::PointerMoved(k0 + vec2(10.0 * i as f32, 0.0))]);
        }
        h.release(k0 + vec2(40.0, 0.0));
        let dt = 40.0 / h.state.pps as f64;
        let keys = &h.clip().scale.keys;
        assert_eq!(keys.len(), 2);
        assert!((keys[0].t - (1.0 + dt)).abs() < 0.05, "first key followed the drag: {}", keys[0].t);
        assert!((keys[1].t - (3.0 + dt)).abs() < 0.05, "second key came with it: {}", keys[1].t);
        assert!((keys[0].v - 1.0).abs() < 1e-6 && (keys[1].v - 3.0).abs() < 1e-6, "a flat drag keeps the values");
        assert_eq!(h.undos, 1, "one gesture = one undo");
    }

    #[test]
    fn copy_paste_lands_at_the_playhead_keeping_relative_times() {
        let mut h = Harness::new();
        let ctrl =
            |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::CTRL };
        h.frame(vec![Event::PointerMoved(h.scale_key_pos(0))]); // the shortcuts only fire over the graph
        h.state.selected = vec![(2, 0), (2, 1)];
        h.frame(vec![ctrl(egui::Key::C)]);
        assert_eq!(h.state.clipboard.len(), 2);
        assert!((h.state.clipboard[0].1.t).abs() < 1e-9, "times are relative to the earliest key");
        h.playhead = 0.5;
        let r = h.frame(vec![ctrl(egui::Key::V)]);
        assert!(r.edited);
        let ts: Vec<f64> = h.clip().scale.keys.iter().map(|k| k.t).collect();
        assert_eq!(ts.len(), 4, "pasted alongside the originals: {ts:?}");
        assert!((ts[0] - 0.5).abs() < 1e-6 && (ts[2] - 2.5).abs() < 1e-6, "{ts:?}");
        assert_eq!(h.state.selected, vec![(2, 0), (2, 2)], "the pasted keys are the selection");
        assert_eq!(h.undos, 1);
    }

    #[test]
    fn scroll_zooms_the_value_axis_and_fit_frames_the_keys() {
        let mut h = Harness::new();
        let span0 = h.state.y_hi - h.state.y_lo;
        let mid = pos2(h.state.graph.center().x, h.state.graph.center().y);
        h.frame(vec![Event::PointerMoved(mid)]);
        h.frame(vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, 4.0),
            modifiers: Modifiers::NONE,
        }]);
        h.frame(vec![]); // y_lo/y_hi are published before the scroll is read, so look one frame later
        assert!(h.state.y_zoom > 1.0, "a plain wheel zooms the value axis: {}", h.state.y_zoom);
        assert!(h.state.y_hi - h.state.y_lo < span0, "the visible value range shrank");
        assert!(h.state.zoom == 0.0, "the time axis is untouched");
        // Fit: the keys span 1..3 s of a 4 s clip, so time zooms in and the value view resets
        let c = h.project.clip(7).unwrap().clone();
        let n = prop_count(&c);
        let snap: Vec<Animated> = (0..n).filter_map(|i| prop_ref(&c, i).cloned()).collect();
        fit_view(&mut h.state, &snap, n);
        assert_eq!((h.state.y_zoom, h.state.y_pan), (1.0, 0.0));
        assert!((h.state.scroll_x - 0.9).abs() < 1e-6, "framed just before the first key: {}", h.state.scroll_x);
        h.frame(vec![]);
        let w = h.state.graph.width() as f64;
        assert!((h.state.pps as f64 * 2.2 - w).abs() < 1.0, "2.2 s fill the graph: {} px/s of {w}", h.state.pps);
    }

    #[test]
    fn flow_pair_and_button_path() {
        let mut p = Project::new();
        let mut a = Clip::new(1, ClipKind::Video, "a", 0.0, 2.0);
        a.scale.keys =
            vec![Keyframe { t: 0.0, v: 1.0, ease: Ease::Linear }, Keyframe { t: 2.0, v: 2.0, ease: Ease::Linear }];
        let b = Clip::new(2, ClipKind::Video, "b", 2.0, 2.0);
        p.tracks[0].clips.push(a);
        p.tracks[0].clips.push(b);
        assert_eq!(flow_pair(&p, &[2, 1]), Some((1, 2)), "order independent");
        assert_eq!(flow_pair(&p, &[1]), None);
        assert!(p.flow_clips(1, 2));
        let b = p.clip(2).unwrap();
        assert!(b.scale.is_animated(), "flow should animate the second clip");
    }

    #[test]
    fn preset_handoff() {
        assert!(take_pending_curve_preset().is_none());
        set_available_presets(vec![CurvePreset { name: "p".into(), keys: Vec::new(), absolute: false }]);
        AVAILABLE.with(|a| assert_eq!(a.borrow().len(), 1));
        PENDING.with(|p| *p.borrow_mut() = Some(CurvePreset { name: "q".into(), keys: Vec::new(), absolute: false }));
        assert_eq!(take_pending_curve_preset().map(|p| p.name), Some("q".into()));
        set_available_presets(Vec::new());
    }

    #[test]
    fn no_selection_is_harmless() {
        let mut h = Harness::new();
        h.selection.clear();
        let r = h.frame(vec![]);
        assert!(!r.edited && !r.seeked);
        assert_eq!(h.undos, 0);
    }

    /// With `auto_scale` off (the default), a property's y range is frozen the first time it's viewed and
    /// survives edits - including a drag that sends its own key to an extreme value - until "Fit"
    /// explicitly re-snapshots it.
    #[test]
    fn auto_scale_off_freezes_ranges_until_fit_refreshes_them() {
        let mut h = Harness::new();
        assert!(!h.state.auto_scale, "off by default");
        h.state.active = 0; // Position X: unrelated to the drag below
        h.frame(vec![]);
        let unrelated_before = (h.state.y_lo, h.state.y_hi);

        // drag the Scale key (prop 2) way up, to an extreme value
        let from = h.scale_key_pos(1); // t = 3, v = 3
        let to = from + vec2(0.0, -400.0);
        h.press(from);
        for i in 1..=4 {
            h.frame(vec![Event::PointerMoved(from + (to - from) * (i as f32 / 4.0))]);
        }
        h.release(to);
        let dragged_v = h.clip().scale.keys[1].v;
        assert!((dragged_v - 3.0).abs() > 1e-6, "the drag actually changed the key's value: {dragged_v}");

        // an unrelated property's displayed range is untouched by another property's edit
        h.state.active = 0;
        h.frame(vec![]);
        assert_eq!((h.state.y_lo, h.state.y_hi), unrelated_before, "unrelated property's frozen range survived");

        // the dragged property's OWN range also stays frozen at its pre-drag spread until Fit - not
        // rescaled to the now-different key value, however slightly it moved
        h.state.active = 2;
        h.frame(vec![]);
        let scale_before = (h.state.y_lo, h.state.y_hi);
        assert!(
            (scale_before.0 - 0.5).abs() < 1e-6 && (scale_before.1 - 3.5).abs() < 1e-6,
            "still the pre-drag key spread: {scale_before:?}"
        );

        // "Fit" clears frozen ranges when auto_scale is off; the next frame re-snapshots from live keys
        h.state.frozen.clear();
        h.frame(vec![]);
        assert_ne!((h.state.y_lo, h.state.y_hi), scale_before, "Fit re-snapshotted the changed property's range");
    }

    /// Double-clicking directly on an existing key stages it in "Set Value…" instead of adding a key, and
    /// confirming applies it with one undo; double-clicking empty graph space is unaffected (regression).
    #[test]
    fn double_click_on_a_key_opens_set_value_and_empty_space_still_adds_a_key() {
        let mut h = Harness::new();
        let kp = h.scale_key_pos(0); // t = 1, v = 1
        h.press(kp);
        h.release(kp);
        h.press(kp);
        h.release(kp);
        assert_eq!(h.state.value_edit, Some((2, 0, 1.0)), "double-click on a key stages its current value");
        assert_eq!(h.clip().scale.keys.len(), 2, "no key was added by the double-click");
        assert_eq!(h.undos, 0, "opening the popup is not an edit");

        // confirming applies the staged value through the same path the popup's Apply/Enter uses
        let (p, k, _) = h.state.value_edit.unwrap();
        assert!(apply_value_edit(&mut h.project, Target::Clip(7), p, k, 9.5));
        assert_eq!(h.clip().scale.keys[0].v, 9.5);

        // regression: double-click on EMPTY graph space still adds a key, unrelated property
        h.state.value_edit = None;
        h.state.active = 0; // Position X, unanimated
                            // clear egui's double-click window from the first double-click above: two double-clicks in
                            // quick succession (in wall-clock time, which the harness's `time` field drives) at different
                            // positions must not be read as one continuing multi-click sequence.
        h.time += 1.0;
        h.frame(vec![]);
        let plot = Rect::from_min_max(pos2(h.state.graph.left(), h.state.graph.top() + RULER_H), h.state.graph.max);
        let empty = pos2(plot.left() + plot.width() * 0.5, plot.center().y);
        h.press(empty);
        h.release(empty);
        h.press(empty);
        let r = h.release(empty);
        assert!(r.edited, "double-click on empty space still edits");
        assert_eq!(h.clip().x.keys.len(), 1, "a key was added on empty space");
    }

    /// Bulk easing covers the whole selection plus the right-clicked key (deduplicated), across different
    /// properties, in one undo; a lone right-click reduces to the single-key case; "Blend Velocity" smooths
    /// the segments between 2+ selected keys of one property in one undo, and is a no-op below that.
    #[test]
    fn bulk_easing_and_blend_velocity_cover_the_whole_selection() {
        let mut h = Harness::new();
        // give property 0 (Position X) a key too, so the selection can span two different properties
        h.project.tracks[0].clips[0].x.keys.push(Keyframe { t: 0.5, v: 5.0, ease: Ease::Linear });

        // Easing: selection ∪ the right-clicked key, deduplicated
        let sel = vec![(0, 0), (2, 0)];
        let targets = ease_targets(&sel, (2, 1));
        assert_eq!(targets.len(), 3, "selection plus the right-clicked key, deduped: {targets:?}");
        let mut undos = 0;
        {
            let mut undo = |_: &Project| undos += 1;
            undo(&h.project);
            assert!(apply_ease_to(&mut h.project, Target::Clip(7), &targets, Ease::EaseInOut));
        }
        assert_eq!(undos, 1, "one undo for the whole bulk apply");
        assert_eq!(h.clip().x.keys[0].ease, Ease::EaseInOut);
        assert_eq!(h.clip().scale.keys[0].ease, Ease::EaseInOut);
        assert_eq!(h.clip().scale.keys[1].ease, Ease::EaseInOut);

        // a lone right-click (nothing meaningfully selected) reduces to the single-key case
        assert_eq!(ease_targets(&[], (2, 0)), vec![(2, 0)]);
        assert_eq!(ease_targets(&[(2, 0)], (2, 0)), vec![(2, 0)]);

        // Blend Velocity: 2+ selected keys in one property smooths the segments between them, one undo
        h.project.tracks[0].clips[0].scale.keys[0].ease = Ease::Linear;
        h.state.selected = vec![(2, 0), (2, 1)];
        let mut undos2 = 0;
        let mut out2 = CurvesResponse::default();
        {
            let mut undo2 = |_: &Project| undos2 += 1;
            blend_velocity(&mut h.project, Target::Clip(7), &mut h.state, &mut out2, &mut undo2);
        }
        assert_eq!(undos2, 1, "one undo for the whole blend");
        assert!(out2.edited);
        assert_eq!(h.clip().scale.keys[0].ease, Ease::EaseInOut, "blend velocity smooths the segment");

        // fewer than 2 selected in any one property: a no-op, even split across two properties
        h.project.tracks[0].clips[0].scale.keys[0].ease = Ease::Linear;
        h.state.selected = vec![(0, 0), (2, 0)];
        let mut undos3 = 0;
        let mut out3 = CurvesResponse::default();
        {
            let mut undo3 = |_: &Project| undos3 += 1;
            blend_velocity(&mut h.project, Target::Clip(7), &mut h.state, &mut out3, &mut undo3);
        }
        assert_eq!(undos3, 0, "no property has 2+ selected keys: nothing to blend");
        assert!(!out3.edited);
        assert_eq!(h.clip().scale.keys[0].ease, Ease::Linear, "unchanged");
    }
}
