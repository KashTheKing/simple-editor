//! egui UI. Dockable layout (ui/layout.rs) of panes: Library, Preview, Inspector, Effects, Transitions,
//! Subtitles, Timeline, Curves, Planner, Moodboard, Auto-cut, Tracking - DaVinci-like by default, bare
//! Windows-forms styling. Windows (Settings, Retime, Export) never block the editor.

pub mod animator; // ws:animator
pub mod app;
pub mod autocut_ui;
pub mod autohide; // overlay controls that hide when the pointer leaves (player, fullscreen Preview)
pub mod beat_aligner; // ws:beat-aligner
pub mod bgremove_ui; // ws:addon-bg-removal
pub mod music_ui; // ws:music-burn
pub mod capture_ui;
pub mod voiceover_ui; // ws:panels-multiscreen
pub mod speech_ui; // ws:addon-voice
pub mod screens; // ws:panels-multiscreen
pub mod cheatsheet;
// ---- ws:inspector-gallery ----
pub mod color_ui;
pub mod confirm;
pub mod curves;
pub mod effects_ui;
pub mod brand_icons;
pub mod export_ui;
// ---- ws:pro-timeline ----
pub mod find_ui;
pub mod frame_ui;
// ---- ws:inspector-gallery ----
pub mod gallery;
pub mod gallery_filter;
pub mod guides;
pub mod social;
pub mod emulator; // ws:device-emulator
pub mod history_ui;
pub mod spiky_ball;
pub mod visualizer_ui; // ws:audio-visualizer
pub mod audio_card; // ws:audio-visualizer
// ---- ws:layout-modes-onboarding ----
pub mod home;
pub mod home_page; // ws:home-page
pub mod hud; // ws:perf-baseline
pub mod health_chip; // ws:forum-preview
pub mod perf_ui; // ws:perf-window
pub mod import_ui;
pub mod io_ui; // ws:parity-io: Media Properties, Open Network Stream
pub mod inspector;
pub mod inspector_audio;
pub mod inspector_footage; // ws:mixed-footage
pub mod denoise_ui; // ws:addon-deepfilternet: Clean Audio row + A / B
pub mod inspector_text;
pub mod layout;
pub mod library;
pub mod markdown;
pub mod markers_ui;
// ---- ws:ui-kit ----
pub mod media_bar; // the media player's bottom bar for the Preview / Source monitors
pub mod menu;
pub mod mixer_ui;
pub mod audio_scopes_ui; // ws:parity-audio
pub mod moodboard_ui;
// ---- ws:pro-monitor ----
pub mod multicam_ui;
pub mod nodes;
// ---- ws:layout-modes-onboarding ----
pub mod onboarding;
pub mod palette;
pub mod tasks; // ws:forum-ui: the palette's plain-phrase task rows
pub mod paste_ui;
pub mod planner;
pub mod preview;
pub mod retime;
pub mod time_remap_ui; // ws:time-remap
// ---- ws:pro-monitor ----
pub mod scopes_ui;
pub mod settings_ui;
pub mod shader_ui;
// ---- ws:source-monitor ----
pub mod source_ui;
pub mod subtitles_ui;
pub mod timeline;
pub mod titlebar; // the undecorated windows' title bar (player, editor)
pub mod tools;
pub mod tracking_ui;
// ---- ws:transcript-captions ----
pub mod transcript_ui;
pub mod transitions_ui;
// ---- ws:jobs-panel ----
pub mod jobs_ui;
// ---- ws:pro-schema ----
pub mod assistant_ui;
pub mod styles_ui; // feat/styles-context: Editing Styles tab, Learn a style, Project Context pane
// ---- ws:assistant-pane ----
pub mod assistant_data;
// ---- ws:html-layer ----
pub mod html_code;
pub mod script_intel;
pub mod html_ui;
// ---- ws:thread-viewers ----
pub mod template_ui; // ws:animator-templates
pub mod status_bar; // ws:simplicity: the bottom status line
pub mod color_icons; // ws:simplicity: full-colour file icons
pub mod radial; // ws:simplicity: hold Alt for the radial menu
pub mod list_rows; // the shared table rows (thread viewers and the browser layer's tab rows)
pub mod thread_ui;
pub mod timecode_links; // ws:zones-markers: timecodes in text as playhead links
pub mod zones_ui; // ws:zones-markers: the effect-zone Inspector card
pub mod stock_ui; // ws:gallery-stock
pub mod reference_ui; // feat/reference-clips: Find a Reference
pub mod script_editor; // feat/scripts-editor
// ---- ws:browser-layer ----
mod browser_ui;

use crate::model::{AnimLink, Animated, Id, Mask, MaskShape, Project, LABEL_COLORS};
use crate::theme::Palette;
use eframe::egui::{self, DragValue, Response};

/// True on the first frame of an edit gesture (drag start, or a non-drag change such as typing/clicking).
pub(crate) fn edit_start(r: &Response) -> bool {
    r.drag_started() || (r.changed() && !r.dragged())
}

/// Accumulates widget responses over one frame: `start` → push undo once, `changed` → write back.
/// Shared by every panel so the gesture rule lives in one place.
#[derive(Default)]
pub(crate) struct Gesture {
    pub start: bool,
    pub changed: bool,
}

impl Gesture {
    pub fn note(&mut self, r: &Response) {
        self.start |= edit_start(r);
        self.changed |= r.changed();
    }
    /// Text fields: the gesture starts when the field is entered, so typing a paragraph is one undo
    /// entry instead of one per character (which used to evict the whole undo stack).
    pub fn note_text(&mut self, r: &Response) {
        self.start |= r.gained_focus();
        self.changed |= r.changed();
    }
    pub fn click(&mut self) {
        self.start = true;
        self.changed = true;
    }
}

/// Push undo at most once per frame.
pub(crate) fn once(flag: &mut bool, undo: &mut dyn FnMut(&Project), p: &Project) {
    if !*flag {
        undo(p);
        *flag = true;
    }
}

thread_local! {
    /// Previous / Next key picked from a keyframe menu: the clip-local time to jump to. Only the caller
    /// knows the clip, so the inspector turns it into a timeline seek (`take_key_seek`).
    static KEY_SEEK: std::cell::Cell<Option<f64>> = const { std::cell::Cell::new(None) };
}

/// Clip-local time a keyframe menu's Previous / Next key asked to jump to, since the last call.
pub(crate) fn take_key_seek() -> Option<f64> {
    KEY_SEEK.with(|s| s.take())
}

thread_local! {
    /// ws:animator: the other clips a keyframe menu's "Link to layer" offers (id, name), set by the inspector.
    static LINK_LAYERS: std::cell::RefCell<Vec<(Id, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}
pub(crate) fn set_link_layers(v: Vec<(Id, String)>) {
    LINK_LAYERS.with(|l| *l.borrow_mut() = v);
}

thread_local! {
    /// ws:keyframe-blocks: a block picked from a keyframe menu's Animate ▸ - only the inspector knows the
    /// clips and the undo, so it applies it (`take_block_request`).
    static BLOCK_REQ: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Keyframe block a keyframe menu's Animate ▸ asked for, since the last call.
pub(crate) fn take_block_request() -> Option<String> {
    BLOCK_REQ.with(|s| s.borrow_mut().take())
}

thread_local! {
    /// Keys copied from a keyframe menu ("Copy keyframes"), times from the first one.
    static KEY_CLIP: std::cell::RefCell<Vec<crate::model::Keyframe>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The one keyframe control of every property row (Inspector, Effects stack, masks, shapes). Not keyed yet:
/// a record ring - click to capture the first key at the clip-local playhead `lt`. Keyed: a ◆ that toggles a
/// key here (filled when one sits here) with a reset arrow beside it that clears the keys; a ∿ while a live
/// link drives it. Right-click it (or the value - see `key_menu`) for everything else. `label` names the
/// property, and is its id.
pub(crate) fn key_buttons(
    ui: &mut egui::Ui,
    a: &mut Animated,
    lt: f64,
    palette: &Palette,
    g: &mut Gesture,
    label: &str,
    paths: &[(Id, String)],
) -> Response {
    // ◀ previous key · ◆ key · ▶ next key · reset: every slot is always there, so rows stay aligned
    let spacing = ui.spacing().item_spacing.x;
    ui.spacing_mut().item_spacing.x = 0.0;
    let step = |ui: &mut egui::Ui, a: &Animated, next: bool| {
        let (rect, r) = ui.allocate_exact_size(egui::vec2(16.0, 18.0), egui::Sense::click());
        let has = if next { a.keys.iter().any(|k| k.t > lt + 1e-4) } else { a.keys.iter().any(|k| k.t < lt - 1e-4) };
        let col = if has && r.hovered() {
            palette.text
        } else if has {
            palette.text_dim
        } else {
            palette.text_dim.gamma_multiply(0.35)
        };
        let glyph = if next { "▶" } else { "◀" };
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, glyph, egui::FontId::proportional(10.0), col);
        let r = r.on_hover_text(if next { "Next key" } else { "Previous key" });
        if r.clicked() {
            key_step(ui, a, lt, next);
        }
        r
    };
    let _prev = step(ui, a, false);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
    let r = key_button_at(ui, rect, a, lt, palette, g, label, paths);
    let _next = step(ui, a, true);
    // the reset arrow: only on a keyed property
    let (rr, _) = ui.allocate_exact_size(egui::vec2(14.0, 18.0), egui::Sense::hover());
    key_reset_at(ui, rr, a, lt, palette, g, label);
    ui.spacing_mut().item_spacing.x = spacing;
    r
}

/// The name column of an Inspector row: one fixed width everywhere, so every value box and ◀ ◆ ▶ after it
/// starts at the same x; a long name ends in "…" (the whole name on hover). Clickable (a double-click on a
/// keyframable property's name keys it).
pub(crate) const PROP_LABEL_W: f32 = 92.0;
/// The value column of an Inspector row: one width, so a longer number moves nothing.
pub(crate) const PROP_VAL_W: f32 = 72.0;

pub(crate) fn prop_label(ui: &mut egui::Ui, text: &str) -> Response {
    let h = ui.spacing().interact_size.y;
    let (rect, r) = ui.allocate_exact_size(egui::vec2(PROP_LABEL_W, h), egui::Sense::click());
    let color = if ui.is_enabled() { ui.visuals().text_color() } else { ui.visuals().weak_text_color() };
    let mut job =
        egui::text::LayoutJob::simple_singleline(text.to_string(), egui::TextStyle::Body.resolve(ui.style()), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(PROP_LABEL_W - 4.0);
    let galley = ui.painter().layout_job(job);
    let elided = galley.elided;
    ui.painter().galley(egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0), galley, color);
    if elided {
        r.on_hover_text(text)
    } else {
        r
    }
}

/// `ui.add` a widget into the whole of a fixed value box (`prop_value`, `prop_field`).
pub(crate) fn fill(ui: &mut egui::Ui, w: impl egui::Widget) -> Response {
    ui.add_sized(ui.available_size(), w)
}

/// A fixed `PROP_VAL_W` box at the cursor, `edit` drawing the value into it.
fn val_box<R>(ui: &mut egui::Ui, edit: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let h = ui.spacing().interact_size.y;
    ui.allocate_ui_with_layout(egui::vec2(PROP_VAL_W, h), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_size(egui::vec2(PROP_VAL_W, h));
        edit(ui)
    })
    .inner
}

/// The value and ◀ ◆ ▶ of a keyframable row, left-anchored right after `prop_label`: `edit` draws the value
/// into the fixed value box (`fill` a DragValue over `a.at(lt)`, write `a.set_at` when it changes) and
/// returns its response; a right-click on it is the keyframe menu. Returns (value, key).
#[allow(clippy::too_many_arguments)]
pub(crate) fn prop_value(
    ui: &mut egui::Ui,
    a: &mut Animated,
    lt: f64,
    palette: &Palette,
    g: &mut Gesture,
    label: &str,
    paths: &[(Id, String)],
    edit: impl FnOnce(&mut egui::Ui, &mut Animated) -> Response,
) -> (Response, Response) {
    let vr = val_box(ui, |ui| edit(ui, a));
    g.note(&vr);
    menu::context(&vr, |ui| key_menu(ui, a, lt, g, label, paths));
    let kr = key_buttons(ui, a, lt, palette, g, label, paths);
    (vr, kr)
}

/// One keyframable Inspector row: [name] [value] [◀ ◆ ▶ reset], the same everywhere (Transform, Effects,
/// Text, Shape, Mask, …). A plain DragValue over `a` in its own unit; double-click the name for a key.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prop_row(
    ui: &mut egui::Ui,
    label: &str,
    a: &mut Animated,
    lt: f64,
    palette: &Palette,
    g: &mut Gesture,
    paths: &[(Id, String)],
    dv: impl FnOnce(&mut f64) -> DragValue<'_>,
) -> (Response, Response) {
    ui.horizontal(|ui| {
        let name = prop_label(ui, label);
        if name.double_clicked() && a.link.is_none() && !a.has_key_at(lt) {
            let v = a.at(lt);
            a.key_at(lt, v);
            g.click();
        }
        prop_value(ui, a, lt, palette, g, label, paths, |ui, a| {
            let mut v = a.at(lt);
            let r = fill(ui, dv(&mut v).clamp_existing_to_range(false));
            if r.changed() {
                a.set_at(lt, v);
            }
            r
        })
    })
    .inner
}

/// A plain (not keyframable) Inspector row: the same name column, then `body` (left-anchored, so its
/// inputs line up with the value boxes of the keyframable rows).
pub(crate) fn prop_field<R>(ui: &mut egui::Ui, label: &str, body: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        prop_label(ui, label);
        body(ui)
    })
    .inner
}

/// `prop_field` whose body is one widget in the fixed value box.
pub(crate) fn prop_field_val(ui: &mut egui::Ui, label: &str, w: impl egui::Widget) -> Response {
    prop_field(ui, label, |ui| val_box(ui, |ui| fill(ui, w)))
}

/// Previous / Next key from a property row's ◀ ▶ (as the keyframe menu's rows: see `take_key_seek`).
pub(crate) fn key_step(ui: &egui::Ui, a: &Animated, lt: f64, next: bool) {
    let t = if next {
        a.keys.iter().map(|k| k.t).find(|&t| t > lt + 1e-4)
    } else {
        a.keys.iter().rev().map(|k| k.t).find(|&t| t < lt - 1e-4)
    };
    if t.is_some() {
        KEY_SEEK.with(|s| s.set(t));
        ui.ctx().request_repaint();
    }
}

/// The keyframe state, the same everywhere: a record ring = not keyed, a hollow diamond = keyed but no key at
/// the playhead, a filled diamond = a key at the playhead.
pub(crate) fn paint_key_state(p: &egui::Painter, rect: egui::Rect, keyed: bool, here: bool, hovered: bool, palette: &Palette) {
    let color = if hovered {
        palette.text
    } else if keyed {
        palette.accent
    } else {
        palette.text_dim
    };
    if keyed {
        let fill = if here { color } else { egui::Color32::TRANSPARENT };
        p.add(crate::ui::tools::diamond(rect.center(), 5.0, fill, egui::Stroke::new(1.3, color)));
    } else {
        // nothing keyed yet: a record ring (red under the pointer)
        let c = if hovered { egui::Color32::from_rgb(0xEF, 0x55, 0x50) } else { color };
        p.circle_stroke(rect.center(), 5.0, egui::Stroke::new(1.3, c));
        p.circle_filled(rect.center(), 2.2, c);
    }
}

/// `key_buttons`' key control in `rect` (a list row's slot).
#[allow(clippy::too_many_arguments)]
pub(crate) fn key_button_at(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    a: &mut Animated,
    lt: f64,
    palette: &Palette,
    g: &mut Gesture,
    label: &str,
    paths: &[(Id, String)],
) -> Response {
    let r = ui.interact(rect, ui.id().with(("kf", label)), egui::Sense::click());
    let here = a.has_key_at(lt);
    let p = ui.painter();
    if a.link.is_none() {
        paint_key_state(p, rect, a.is_animated(), here, r.hovered(), palette);
    } else {
        let color = if r.hovered() { palette.text } else { palette.accent };
        p.text(rect.center(), egui::Align2::CENTER_CENTER, "∿", egui::FontId::proportional(15.0), color);
    }
    let tip = match &a.link {
        AnimLink::PathX(_) | AnimLink::PathY(_) => "Following a path - right-click to unlink",
        AnimLink::Expr(_) => "Driven by an expression - right-click to unlink",
        AnimLink::Layer { .. } => "Linked to another layer - right-click to scale, offset or unlink",
        AnimLink::PathAngle(_) => "Turning along a path - right-click to unlink",
        AnimLink::None if here => "Remove the keyframe at the playhead (right-click: more)",
        AnimLink::None if !a.is_animated() => "Start keyframing: capture a keyframe at the playhead (right-click: more)",
        AnimLink::None => "Add a keyframe at the playhead (right-click: more)",
    };
    let r = r.on_hover_text(tip);
    if r.clicked() {
        a.toggle_key(lt);
        g.click();
    }
    menu::context(&r, |ui| key_menu(ui, a, lt, g, label, paths));
    r
}

/// `key_buttons`' reset arrow in `rr`: drawn only on a keyed property.
pub(crate) fn key_reset_at(ui: &mut egui::Ui, rr: egui::Rect, a: &mut Animated, lt: f64, palette: &Palette, g: &mut Gesture, label: &str) {
    if a.is_animated() {
        let rs = ui
            .interact(rr, ui.id().with(("kf-reset", label)), egui::Sense::click())
            .on_hover_text("Reset: clear the keyframes of this property (it keeps the value shown now)");
        let col = if rs.hovered() { palette.text } else { palette.text_dim };
        crate::ui::tools::draw_glyph(ui.painter(), rr.shrink2(egui::vec2(0.0, 2.0)), crate::ui::tools::Glyph::UndoArrow(crate::ui::tools::Dir::Left), col);
        if rs.clicked() {
            a.clear_keys(lt);
            g.click();
        }
    }
}

/// The keyframe right-click menu, shared by the ◆ and the value next to it: Previous / Next key (a seek,
/// see `take_key_seek`), Clear keyframes, and the live links - a saved path (Position X/Y only) or a
/// Luau expression, AE-style. A manual edit elsewhere breaks a link (`Animated::set_at`).
pub(crate) fn key_menu(
    ui: &mut egui::Ui,
    a: &mut Animated,
    lt: f64,
    g: &mut Gesture,
    label: &str,
    paths: &[(Id, String)],
) {
    use crate::model::Ease;
    use crate::ui::menu;
    use crate::ui::tools::{Dir, Glyph};
    const EPS: f64 = 1e-4;
    let prev = a.keys.iter().rev().find(|k| k.t < lt - EPS).map(|k| k.t);
    let next = a.keys.iter().find(|k| k.t > lt + EPS).map(|k| k.t);
    for (t, glyph, text) in
        [(prev, Glyph::Jump(Dir::Left), "Previous key"), (next, Glyph::Jump(Dir::Right), "Next key")]
    {
        if ui.add_enabled_ui(t.is_some(), |ui| menu::row(ui, Some(glyph), text, "")).inner.clicked() {
            KEY_SEEK.with(|s| s.set(t));
            ui.ctx().request_repaint();
        }
    }
    let animated = a.is_animated();
    if ui.add_enabled_ui(animated, |ui| menu::row(ui, Some(Glyph::Cross), "Clear keyframes", "")).inner.clicked() {
        a.clear_keys(lt);
        g.click();
    }
    if ui.add_enabled_ui(animated, |ui| menu::row(ui, Some(Glyph::Copy), "Copy keyframes", "")).inner.clicked() {
        let t0 = a.keys.first().map_or(0.0, |k| k.t);
        let ks = a.keys.iter().map(|k| crate::model::Keyframe { t: k.t - t0, ..*k }).collect();
        KEY_CLIP.with(|c| *c.borrow_mut() = ks);
    }
    let clip = KEY_CLIP.with(|c| c.borrow().clone());
    let paste =
        ui.add_enabled_ui(!clip.is_empty(), |ui| menu::row(ui, Some(Glyph::Paste), "Paste keyframes at the playhead", ""));
    if paste.inner.clicked() {
        for k in clip {
            a.key_at(lt + k.t, k.v);
            a.set_ease_at(lt + k.t, k.ease);
        }
        g.click();
    }
    // ws:forum-ui: one tick for "stop smoothly": every key eases in and out (off = linear again)
    let smooth = is_smooth(a);
    if ui
        .add_enabled_ui(a.keys.len() >= 2, |ui| menu::check(ui, smooth, "Smooth", ""))
        .inner
        .on_hover_text("Ease in and out of every keyframe, so the motion starts and stops gently")
        .clicked()
    {
        set_smooth(a, !smooth);
        g.click();
    }
    // ws:keyframe-blocks: ease the key at the playhead (or the segment the playhead is in), or every key
    let seg = a.keys.iter().rposition(|k| k.t <= lt + EPS);
    for (text, one) in [("Ease this key", true), ("Ease all keys", false)] {
        ui.add_enabled_ui(if one { seg.is_some() } else { animated }, |ui| {
            menu::sub(ui, Some(Glyph::CurveIcon), text, |ui| {
                for (name, e) in Ease::ALL.iter().map(|e| (e.name(), *e)).chain(Ease::PRESETS) {
                    if menu::row(ui, None, name, "").clicked() {
                        match (one, seg) {
                            (true, Some(i)) => a.keys[i].ease = e,
                            _ => a.keys.iter_mut().for_each(|k| k.ease = e),
                        }
                        g.click();
                    }
                }
            });
        });
    }
    menu::sub(ui, Some(Glyph::Diamond), "Animate", |ui| {
        ui.weak("Adds a keyframe block at the playhead");
        for b in crate::model::builtin_blocks() {
            if menu::row(ui, None, &b.name, "").clicked() {
                BLOCK_REQ.with(|s| *s.borrow_mut() = Some(b.name));
                ui.ctx().request_repaint();
            }
        }
    });
    ui.separator();
    let axis_x = label == "Position X";
    if axis_x || label == "Position Y" {
        menu::sub(ui, Some(Glyph::Link), "Link to path", |ui| {
            if paths.is_empty() {
                ui.weak("No saved paths - save one from a shape's Path section");
            }
            for (pid, name) in paths {
                if menu::row(ui, None, name, "").clicked() {
                    a.unlink();
                    a.link = if axis_x { AnimLink::PathX(*pid) } else { AnimLink::PathY(*pid) };
                    g.click();
                }
            }
        });
    }
    // ws:animator: After Effects' pick whip - this value follows another layer's (x mul + add)
    let layers = LINK_LAYERS.with(|l| l.borrow().clone());
    if !layers.is_empty() {
        menu::sub(ui, Some(Glyph::Link), "Link to layer", |ui| {
            for (cid, name) in &layers {
                menu::sub(ui, None, name, |ui| {
                    for p in crate::model::BLOCK_PROPS {
                        if menu::row(ui, None, crate::ui::animator::prop_label(p), "").clicked() {
                            a.unlink();
                            a.link = AnimLink::Layer { clip: *cid, prop: p.into(), mul: 1.0, add: 0.0 };
                            g.click();
                        }
                    }
                });
            }
        });
    }
    if let AnimLink::Layer { mul, add, .. } = &mut a.link {
        ui.horizontal(|ui| {
            ui.label("×");
            let r1 = ui.add(egui::DragValue::new(mul).speed(0.01));
            ui.label("+");
            let r2 = ui.add(egui::DragValue::new(add).speed(0.5));
            if r1.changed() || r2.changed() {
                g.click();
            }
        });
    }
    if label == "Rotation" {
        menu::sub(ui, Some(Glyph::Link), "Turn along path", |ui| {
            if paths.is_empty() {
                ui.weak("No saved paths - draw one from the Animator's ⋯ menu");
            }
            for (pid, name) in paths {
                if menu::row(ui, None, name, "").clicked() {
                    a.unlink();
                    a.link = AnimLink::PathAngle(*pid);
                    g.click();
                }
            }
        });
    }
    if !matches!(a.link, AnimLink::Expr(_)) && menu::row(ui, None, "Link to expression…", "").clicked() {
        a.unlink();
        a.link = AnimLink::Expr("return value".into());
        g.click();
    }
    if !a.link.is_none() && menu::row(ui, None, "Unlink", "").clicked() {
        a.unlink();
        g.click();
    }
}

/// ws:forum-ui: every segment of `a` eases in and out (the keyframe menu's Smooth tick).
pub(crate) fn is_smooth(a: &Animated) -> bool {
    a.keys.len() >= 2 && a.keys[..a.keys.len() - 1].iter().all(|k| k.ease == crate::model::Ease::EaseInOut)
}

/// Smooth on: every key eases in and out; off: back to linear.
pub(crate) fn set_smooth(a: &mut Animated, on: bool) {
    let e = if on { crate::model::Ease::EaseInOut } else { crate::model::Ease::Linear };
    a.keys.iter_mut().for_each(|k| k.ease = e);
}

/// A Polygon/Path mask is drawn from `points`; with fewer than 3 vertices the rasteriser reports
/// "outside everywhere" and the masked clip disappears with no way back. Seed the vertices from the
/// mask's own rect so every shape switch leaves something visible and editable.
pub(crate) fn seed_mask_points(m: &mut Mask) {
    if !matches!(m.shape, MaskShape::Polygon | MaskShape::Path) || m.points.len() >= 3 {
        return;
    }
    let (cx, cy) = (m.cx.value as f32, m.cy.value as f32);
    let (rx, ry) = ((m.rx.value as f32).abs().max(1.0), (m.ry.value as f32).abs().max(1.0));
    m.points = vec![(cx - rx, cy - ry), (cx + rx, cy - ry), (cx + rx, cy + ry), (cx - rx, cy + ry)];
}

/// Mask parameter grid, shared by the Inspector (the clip mask) and the Effects panel (a per-effect
/// mask): shape, enabled, invert, position/size/rotation, feather, expand, opacity - each keyframable.
pub(crate) fn mask_grid(ui: &mut egui::Ui, m: &mut Mask, lt: f64, palette: &Palette, g: &mut Gesture, salt: egui::Id) {
    ui.push_id(salt, |ui| {
        prop_field(ui, "Shape", |ui| {
            egui::ComboBox::from_id_salt(salt.with("shape")).selected_text(m.shape.name()).width(PROP_VAL_W).show_ui(
                ui,
                |ui| {
                    for sh in MaskShape::ALL {
                        g.note(&ui.selectable_value(&mut m.shape, sh, sh.name()));
                    }
                },
            );
        });
        seed_mask_points(m);
        prop_field(ui, "Enabled", |ui| g.note(&ui.checkbox(&mut m.enabled, "")));
        prop_field(ui, "Invert", |ui| g.note(&ui.checkbox(&mut m.invert, "")));
        if m.shape == MaskShape::Object {
            // sam2: the outline comes from the tracked mask frames; only strength applies on top
            prop_row(ui, "Opacity", &mut m.opacity, lt, palette, g, &[], |v| DragValue::new(v).range(0.0..=1.0).speed(0.01));
            return;
        }
        // X/Y/radius are here too: a mask added from a panel has no viewport drag behind it and would
        // otherwise be stuck at its default rect in the middle of the layer.
        let rows: [(&str, f64, f64, f64); 8] = [
            ("X", -10000.0, 10000.0, 0.5),
            ("Y", -10000.0, 10000.0, 0.5),
            ("Radius X", 0.0, 10000.0, 0.5),
            ("Radius Y", 0.0, 10000.0, 0.5),
            ("Rotation", -360.0, 360.0, 0.5),
            ("Feather", 0.0, 500.0, 0.5),
            ("Expand", -500.0, 500.0, 0.5),
            ("Opacity", 0.0, 1.0, 0.01),
        ];
        for (label, lo, hi, speed) in rows {
            let a: &mut Animated = match label {
                "X" => &mut m.cx,
                "Y" => &mut m.cy,
                "Radius X" => &mut m.rx,
                "Radius Y" => &mut m.ry,
                "Rotation" => &mut m.rotation,
                "Feather" => &mut m.feather,
                "Expand" => &mut m.expand,
                _ => &mut m.opacity,
            };
            prop_row(ui, label, a, lt, palette, g, &[], |v| DragValue::new(v).range(lo..=hi).speed(speed));
        }
    });
}

/// Drag-and-drop payload from the library / recent / planner panels to the timeline (egui dnd API).
#[derive(Clone, Debug)]
pub enum DragPayload {
    /// A library asset id.
    Asset(Id),
    /// A multi-selection of library assets, in selection order - dropped back to back.
    Assets(Vec<Id>),
    /// A multi-selection of files on disk, in selection order - imported, then dropped back to back.
    Paths(Vec<String>),
    /// A file path (recent panel, linked folders) - the timeline reports it back as a dropped file.
    Path(String),
    /// A nested timeline (Project.sequences) id.
    Sequence(Id),
    /// A saved template (Settings.templates) by name.
    Template(String),
    /// An effect from the Gallery's Effects tab (dropped on a clip or the node canvas).
    Effect(crate::model::EffectKind),
    /// A transition from the Gallery's Transitions tab (dropped on a cut or the node canvas).
    Transition(crate::model::TransitionKind),
    /// A keyframe block (Gallery ▸ Animate) by name - applied to the clip it is dropped on.
    KeyBlock(String),
    /// A Gallery card without a payload of its own (Looks, LUTs, Captions, Speed ramps, Titles): its tab
    /// and name. The timeline's drop target decides what it means (a clip: apply; a track: place).
    GalleryCard(gallery::GalleryTab, String),
    /// A content-library item (full id, `effects/glow`) - installed first when it is not yet.
    LibItem(String),
}

/// How far the pointer must travel while held before a click turns into a drag.
const DRAG_SLOP: f32 = 6.0;

/// "The user really means to drag this": the primary button is down and the pointer has moved past
/// `DRAG_SLOP`. egui also promotes a *stationary* long press to a drag (`is_decidedly_dragging`), and
/// its `Sense::drag` widgets start dragging on the press of ANY button - which is how a right-click
/// used to pluck a card out of a panel instead of opening its menu.
pub(crate) fn drag_intent(ui: &egui::Ui) -> bool {
    ui.input(|i| {
        i.pointer.button_down(egui::PointerButton::Primary)
            && match (i.pointer.press_origin(), i.pointer.interact_pos()) {
                (Some(a), Some(b)) => a.distance(b) > DRAG_SLOP,
                _ => false,
            }
    })
}

// ---- ws:inspector-gallery ----
/// True once the pointer has sat over `response` for at least `ms` milliseconds (false, and the timer
/// reset, the instant it leaves). Shared by the effects/transitions catalogues and the Gallery cards so
/// a quick mouse pass-over doesn't spam `App.alt_render` with a decode it'll immediately discard.
/// Requests a repaint for the remaining time so the threshold fires even if the pointer stays still.
pub(crate) fn hover_after(ui: &egui::Ui, id: egui::Id, response: &Response, ms: f64) -> bool {
    let now = ui.input(|i| i.time);
    // `contains_pointer`, not `hovered`: same reasoning egui's own `dnd_hover_payload` gives (`hovered`
    // is false while ANY widget is being dragged, and can also miss a plain container `Response`).
    if !response.contains_pointer() {
        ui.ctx().data_mut(|d| d.remove::<f64>(id));
        return false;
    }
    let started = ui.ctx().data_mut(|d| *d.get_temp_mut_or_insert_with(id, || now));
    let elapsed_ms = (now - started) * 1000.0;
    if elapsed_ms >= ms {
        true
    } else {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(((ms - elapsed_ms) / 1000.0).max(0.0)));
        false
    }
}

/// An item that is clickable and right-clickable first and a drag-and-drop source second: the payload
/// is only handed to egui once `drag_intent` holds, and the body is lifted under the cursor from that
/// moment (the one thing `Ui::dnd_drag_source` is good for). Use this instead of `dnd_drag_source`,
/// which senses drag only - grab cursor on hover, and a drag on any press.
pub(crate) fn drag_source<P: std::any::Any + Send + Sync>(
    ui: &mut egui::Ui,
    id: egui::Id,
    payload: P,
    contents: impl FnOnce(&mut egui::Ui),
) -> Response {
    let dragging = ui.ctx().is_being_dragged(id) && drag_intent(ui);
    let rect = if dragging {
        // paint the body into its own tooltip-order layer, then move that layer under the cursor
        let layer = egui::LayerId::new(egui::Order::Tooltip, id);
        let r = ui.scope_builder(egui::UiBuilder::new().layer_id(layer), contents).response;
        // translate by how far the pointer has travelled, NOT by (pointer - centre): snapping the body's
        // centre under the cursor makes anything grabbed off-centre jump the moment the drag starts.
        let (now, origin) = ui.ctx().input(|i| (i.pointer.interact_pos(), i.pointer.press_origin()));
        if let (Some(p), Some(o)) = (now, origin) {
            ui.ctx().transform_layer_shapes(layer, egui::emath::TSTransform::from_translation(p - o));
        }
        r.rect
    } else {
        ui.scope(contents).response.rect
    };
    let r = ui.interact(rect, id, egui::Sense::click_and_drag());
    if dragging {
        // re-set every frame of the drag: egui drops the payload on release, never mid-gesture
        egui::DragAndDrop::set_payload(ui.ctx(), payload);
    }
    r
}

/// Where a just-opened popup should appear: the click location if a click happened this frame
/// (button/menu item that opened it), otherwise the screen center (opened automatically - hotkey,
/// recovery, etc). Pair with `.pivot(egui::Align2::CENTER_CENTER)` so the popup centers on the point.
pub fn popup_open_pos(ctx: &egui::Context) -> egui::Pos2 {
    let clicked_at = ctx.input(|i| i.pointer.any_click().then(|| i.pointer.interact_pos()).flatten());
    clicked_at.unwrap_or_else(|| ctx.content_rect().center())
}

/// A time as the user chose to see it (Settings ▸ General ▸ Time display): HH:MM:SS:FF by default.
pub fn timecode(t: f64, fps: f64) -> String {
    format_time(t, fps, time_format())
}

// ---- ws:parity-editing ----
/// How times are displayed app-wide (Shotcut's Time Format): SMPTE timecode, a clock with
/// milliseconds, or a frame count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TimeFormat {
    #[default]
    Smpte,
    Clock,
    Frames,
}

impl TimeFormat {
    pub const ALL: [TimeFormat; 3] = [TimeFormat::Smpte, TimeFormat::Clock, TimeFormat::Frames];
    pub fn id(self) -> &'static str {
        match self {
            TimeFormat::Smpte => "smpte",
            TimeFormat::Clock => "clock",
            TimeFormat::Frames => "frames",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            TimeFormat::Smpte => "Timecode",
            TimeFormat::Clock => "Clock",
            TimeFormat::Frames => "Frames",
        }
    }
    pub fn tip(self) -> &'static str {
        match self {
            TimeFormat::Smpte => "Hours, minutes, seconds and frames (00:01:02:15)",
            TimeFormat::Clock => "Hours, minutes, seconds and milliseconds (00:01:02.500)",
            TimeFormat::Frames => "A frame count from the start (1875)",
        }
    }
    pub fn from_id(s: &str) -> TimeFormat {
        TimeFormat::ALL.into_iter().find(|f| f.id().eq_ignore_ascii_case(s)).unwrap_or_default()
    }
}

static TIME_FORMAT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// The app-wide display format (set from `Settings::time_format` at start and on change).
pub fn time_format() -> TimeFormat {
    TimeFormat::ALL[TIME_FORMAT.load(std::sync::atomic::Ordering::Relaxed) as usize % 3]
}

pub fn set_time_format(f: TimeFormat) {
    let i = TimeFormat::ALL.iter().position(|x| *x == f).unwrap_or(0) as u8;
    TIME_FORMAT.store(i, std::sync::atomic::Ordering::Relaxed);
}

/// `t` seconds in format `f` at `fps`.
pub fn format_time(t: f64, fps: f64, f: TimeFormat) -> String {
    let t = t.max(0.0);
    let fps = fps.max(1.0);
    match f {
        TimeFormat::Smpte => {
            let total_frames = (t * fps).round() as u64;
            let fpsr = fps.round() as u64;
            let f = total_frames % fpsr;
            let s = total_frames / fpsr;
            format!("{:02}:{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60, f)
        }
        TimeFormat::Clock => {
            let ms = (t * 1000.0).round() as u64;
            let s = ms / 1000;
            format!("{:02}:{:02}:{:02}.{:03}", s / 3600, (s / 60) % 60, s % 60, ms % 1000)
        }
        TimeFormat::Frames => format!("{}", (t * fps).round() as u64),
    }
}

// ---- ws:canvas-handles-monitor ----
/// The transport label's click-to-edit parser (and `playhead.set_timecode`): `hh:mm:ss:ff` /
/// `hh:mm:ss` / `mm:ss` / a bare number of seconds are absolute; `+N` / `-N` are frames from `cur`,
/// `+1.5s` / `-2s` seconds from `cur`. `None` for anything else - the edit is dropped, the playhead
/// stays put. Never negative (a relative step past the start clamps to 0).
pub(crate) fn parse_timecode(s: &str, fps: f64, cur: f64) -> Option<f64> {
    let s = s.trim();
    let fps = fps.max(1.0);
    if let Some(rest) = s.strip_prefix('+').or_else(|| s.strip_prefix('-')) {
        let sign = if s.starts_with('-') { -1.0 } else { 1.0 };
        let secs = match rest.trim().strip_suffix('s') {
            Some(secs) => secs.trim().parse::<f64>().ok()?,
            None => rest.trim().parse::<f64>().ok()? / fps,
        };
        return Some((cur + sign * secs).max(0.0)).filter(|t| t.is_finite());
    }
    let n: Vec<f64> = s.split(':').map(|p| p.trim().parse::<f64>().ok()).collect::<Option<_>>()?;
    let t = match n[..] {
        // ws:parity-editing: with Time display = Frames a bare whole number is a frame count
        [frames] if time_format() == TimeFormat::Frames && !s.contains('.') => frames / fps,
        [secs] => secs,
        [m, s] => m * 60.0 + s,
        [h, m, s] => h * 3600.0 + m * 60.0 + s,
        [h, m, s, f] => h * 3600.0 + m * 60.0 + s + f / fps,
        _ => return None,
    };
    (t.is_finite() && t >= 0.0).then_some(t)
}

/// Short duration text "1:23.4".
pub fn duration_text(t: f64) -> String {
    let m = (t / 60.0).floor() as u64;
    let s = t - m as f64 * 60.0;
    format!("{m}:{s:04.1}")
}

/// "m:ss", seconds rounded up (0.2 s over reads 0:01, never 0:00). ws:max-duration
pub fn mmss(t: f64) -> String {
    let s = (t - 1e-6).ceil().max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// A length that can run to hours and days: "0:45", "1:30:00", "416d 15:00:00".
pub fn length_text(t: f64) -> String {
    let s = (t - 1e-6).ceil().max(0.0) as u64;
    let (d, h, m, sec) = (s / 86_400, s / 3600 % 24, s / 60 % 60, s % 60);
    match (d, s / 3600) {
        (0, 0) => format!("{m}:{sec:02}"),
        (0, h) => format!("{h}:{m:02}:{sec:02}"),
        _ => format!("{d}d {h}:{m:02}:{sec:02}"),
    }
}

/// Colour of a clip/asset/recent label index (0 or out of range = "no label" dim).
pub fn label_color(idx: u8, palette: &Palette) -> egui::Color32 {
    if idx == 0 || idx as usize > LABEL_COLORS.len() {
        palette.text_dim
    } else {
        let [r, g, b] = LABEL_COLORS[idx as usize - 1].1;
        egui::Color32::from_rgb(r, g, b)
    }
}

/// Name of a label index ("None" for 0 / out of range).
pub fn label_name(idx: u8) -> &'static str {
    if idx == 0 || idx as usize > LABEL_COLORS.len() {
        "None"
    } else {
        LABEL_COLORS[idx as usize - 1].0
    }
}

/// ComboBox over (value, label) pairs writing into a String setting. Returns true if the value changed.
pub fn combo(ui: &mut egui::Ui, id: &str, value: &mut String, options: &[(&str, &str)], width: Option<f32>) -> bool {
    let mut changed = false;
    let current = options.iter().find(|(v, _)| *v == value.as_str()).map(|(_, l)| *l).unwrap_or(value.as_str());
    let mut cb = egui::ComboBox::from_id_salt(id).selected_text(current);
    if let Some(w) = width {
        cb = cb.width(w);
    }
    cb.show_ui(ui, |ui| {
        for (v, label) in options {
            if ui.selectable_label(value.as_str() == *v, *label).clicked() && value.as_str() != *v {
                *value = (*v).to_string();
                changed = true;
            }
        }
    });
    changed
}

/// x264-style speed presets offered by the settings and export windows.
pub const ENCODER_PRESETS: [&str; 7] = ["ultrafast", "superfast", "veryfast", "faster", "fast", "medium", "slow"];

/// Encoder names worth offering: the h264 / hevc / vp9 / av1 families (software + nvenc/qsv/amf).
pub fn encoder_options(encoders: &[String]) -> Vec<&str> {
    const KEYS: [&str; 9] = ["264", "265", "hevc", "vp9", "av1", "x264", "x265", "nvenc", "qsv"];
    // ws:export-encoders: hide hardware encoders the probe found unable to run, and Media Foundation
    // (`*_mf`) - `codec_args` has no confirmed rate-control arguments for it.
    encoders
        .iter()
        .map(String::as_str)
        .filter(|e| KEYS.iter().any(|k| e.contains(k)) || e.contains("amf"))
        .filter(|e| !e.ends_with("_mf") && !crate::engine::encoders::is_broken(e))
        .collect()
}

#[cfg(test)]
mod tests {
    // ---- ws:forum-ui ----
    #[test]
    fn smooth_toggles_ease_in_out_on_every_key() {
        let mut a = crate::model::Animated::new(0.0);
        a.key_at(0.0, 0.0);
        a.key_at(1.0, 10.0);
        a.key_at(2.0, 0.0);
        assert!(!super::is_smooth(&a));
        super::set_smooth(&mut a, true);
        assert!(super::is_smooth(&a));
        assert!(a.at(0.1) < 1.0, "eases out of the first key: {}", a.at(0.1));
        super::set_smooth(&mut a, false);
        assert!(!super::is_smooth(&a));
        assert!((a.at(0.5) - 5.0).abs() < 1e-9, "linear again");
    }

    use super::*;

    #[test]
    fn time_formats_smpte_clock_and_frames() {
        let t = 62.5;
        assert_eq!(format_time(t, 30.0, TimeFormat::Smpte), "00:01:02:15");
        assert_eq!(format_time(t, 30.0, TimeFormat::Clock), "00:01:02.500");
        assert_eq!(format_time(t, 30.0, TimeFormat::Frames), "1875");
        assert_eq!(format_time(3723.25, 25.0, TimeFormat::Clock), "01:02:03.250");
        for f in TimeFormat::ALL {
            assert_eq!(TimeFormat::from_id(f.id()), f);
        }
        assert_eq!(TimeFormat::from_id("junk"), TimeFormat::Smpte, "unknown ids fall back to timecode");
        // what each format prints, the transport's click-to-edit parser reads back
        assert!((parse_timecode("00:01:02.500", 30.0, 0.0).unwrap() - 62.5).abs() < 1e-9);
    }

    #[test]
    fn polygon_masks_never_stay_empty() {
        let mut m = Mask::default();
        seed_mask_points(&mut m);
        assert!(m.points.is_empty(), "a rect mask is drawn from cx/cy/rx/ry, not points");
        m.shape = MaskShape::Polygon;
        seed_mask_points(&mut m);
        // < 3 points rasterises as "outside everywhere": the masked clip would vanish
        assert_eq!(m.points.len(), 4, "{:?}", m.points);
        assert!(m.points.iter().any(|p| p.0 < 0.0) && m.points.iter().any(|p| p.0 > 0.0));
        m.points.push((5.0, 5.0));
        let kept = m.points.clone();
        seed_mask_points(&mut m);
        assert_eq!(m.points, kept, "an existing outline is never overwritten");
    }

    // ---- ws:canvas-handles-monitor ----
    #[test]
    fn parse_timecode_parses_every_form() {
        let near = |a: Option<f64>, b: f64| a.is_some_and(|a| (a - b).abs() < 1e-6);
        let fps = 30.0;
        assert!(near(parse_timecode("00:01:02:15", fps, 0.0), 62.5), "hh:mm:ss:ff");
        assert!(near(parse_timecode("01:02:03", fps, 0.0), 3723.0), "hh:mm:ss");
        assert!(near(parse_timecode("01:02", fps, 0.0), 62.0), "mm:ss");
        assert!(near(parse_timecode("7.5", fps, 0.0), 7.5), "bare seconds");
        assert!(near(parse_timecode("+48", fps, 10.0), 11.6), "+N frames");
        assert!(near(parse_timecode("-15", fps, 10.0), 9.5), "-N frames");
        assert!(near(parse_timecode("+1.5s", fps, 10.0), 11.5), "+N.Ns seconds");
        assert!(near(parse_timecode("-2s", fps, 10.0), 8.0), "-Ns seconds");
        assert!(near(parse_timecode("-2s", fps, 1.0), 0.0), "never negative");
        assert!(near(parse_timecode(" 01:02 ", fps, 0.0), 62.0), "whitespace tolerated");
        for junk in ["", "abc", "1:2:3:4:5", "+", "1:x", "-1", "+inf"] {
            let got = parse_timecode(junk, fps, 10.0);
            // "-1" is a legal "one frame back"; everything else is garbage
            if junk == "-1" {
                assert!(near(got, 10.0 - 1.0 / 30.0));
            } else {
                assert_eq!(got, None, "{junk:?} must not parse");
            }
        }
    }
}
