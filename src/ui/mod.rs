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
#[cfg(target_os = "macos")]
pub mod capture_access; // what macOS lets the recorder use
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
mod inspector_timing; // Start, End, Duration, Source In and Track as typed values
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
pub mod styles_ui; // feat/styles-context: Editing Styles tab, Learn a style, Project Notes pane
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
/// Typing in a number box is one gesture per visit to the box, however many keys it takes. Call it every
/// frame, not only when `r` changed: that is how it sees the visit end.
pub(crate) fn edit_start(r: &Response) -> bool {
    let ctx = &r.ctx;
    // (the focused text box, what it changed) of the visit under way. The box, not `r`: a Slider's number box
    // is a widget of its own.
    let key = egui::Id::new(("edit-visit", ctx.viewport_id()));
    let visit = ctx.data(|d| d.get_temp::<(egui::Id, egui::Id)>(key));
    let visit = visit.filter(|v| {
        let on = ctx.memory(|m| m.had_focus_last_frame(v.0));
        if !on {
            ctx.data_mut(|d| d.remove::<(egui::Id, egui::Id)>(key));
        }
        on
    });
    if r.drag_started() || !r.changed() || r.dragged() {
        return r.drag_started();
    }
    // the box typed in, also in the frame Enter took its focus. With the pointer down the change is a drag's.
    let typed = !ctx.input(|i| i.pointer.any_down() || i.pointer.any_released());
    let focused = ctx.memory(|m| m.focused()).filter(|id| is_text_box(ctx, *id));
    let Some(field) = focused.or(visit.map(|v| v.0)).filter(|_| typed) else { return true };
    if visit == Some((field, r.id)) {
        return false;
    }
    ctx.data_mut(|d| d.insert_temp(key, (field, r.id)));
    true
}

fn is_text_box(ctx: &egui::Context, id: egui::Id) -> bool {
    egui::TextEdit::load_state(ctx, id).is_some()
}

/// Who has the keyboard: THE question every shortcut asks (`keeps`), not egui's `wants_keyboard_input` (any focus
/// at all).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Keyboard {
    /// Nothing is focused.
    Free,
    /// A plain button (a click, no drag, no text) that Tab got to.
    Button,
    /// A widget that reads keys itself: a slider or anything else that drags, or one that said so (`owns_keys`).
    Own,
    /// A text box, a number, the key capture of Settings ▸ Hotkeys, a widget not drawn yet.
    Text,
}

impl Keyboard {
    /// The focused widget keeps this chord, so it is no shortcut now. A button keeps Space and Enter (they press
    /// it) and the bare arrows (they walk on); a widget with keys of its own every chord without Ctrl; a text box all.
    pub fn keeps(self, ks: &egui::KeyboardShortcut) -> bool {
        use egui::Key::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Enter, Space};
        match self {
            Self::Free => false,
            Self::Button => {
                ks.modifiers.is_none() && matches!(ks.logical_key, Space | Enter | ArrowUp | ArrowDown | ArrowLeft | ArrowRight)
            }
            Self::Own => !(ks.modifiers.ctrl || ks.modifiers.command),
            Self::Text => true,
        }
    }
}

pub(crate) fn keyboard(ctx: &egui::Context) -> Keyboard {
    let Some(id) = ctx.memory(|m| m.focused()) else { return Keyboard::Free };
    if is_text_box(ctx, id) {
        return Keyboard::Text;
    }
    if ctx.data(|d| d.get_temp(egui::Id::new(OWNS_KEYS))) == Some(id) {
        return Keyboard::Own;
    }
    match ctx.read_response(id).map(|r| r.sense) {
        // (only a widget that asked for the focus itself gets here: a label waiting for a key to bind)
        Some(s) if !s.is_focusable() => Keyboard::Text,
        Some(s) if s.senses_drag() => Keyboard::Own,
        Some(s) if s.senses_click() => Keyboard::Button,
        _ => Keyboard::Text,
    }
}

const OWNS_KEYS: &str = "owns-keys";

/// For a widget egui sees as a button that reads keys while it has the focus: call it each frame, after it may have
/// asked for the focus. The shortcuts are polled before the panes draw and leave its keys alone (`Keyboard::Own`).
pub(crate) fn owns_keys(r: &Response) {
    if r.ctx.memory(|m| m.has_focus(r.id)) {
        r.ctx.data_mut(|d| d.insert_temp(egui::Id::new(OWNS_KEYS), r.id));
    }
}

/// `Keyboard::Button`: Space, Enter and the arrows are the focused widget's, other keys are free.
pub(crate) fn button_focused(ctx: &egui::Context) -> bool {
    keyboard(ctx) == Keyboard::Button
}

/// The focused widget takes bare keys: something is focused and it is not a plain button. For a chord ask
/// `keyboard(ctx).keeps(..)`: Ctrl+S works from a slider, not from a text box.
pub(crate) fn typing(ctx: &egui::Context) -> bool {
    matches!(keyboard(ctx), Keyboard::Own | Keyboard::Text)
}

/// Draws a text box so that its selected text can be read (`theme::selected_text`); `on` while it has the keyboard.
pub(crate) fn readable_selection<R>(ui: &mut egui::Ui, on: bool, draw: impl FnOnce(&mut egui::Ui) -> R) -> R {
    if !on {
        return draw(ui);
    }
    let was = ui.visuals().selection.stroke.color;
    ui.visuals_mut().selection.stroke.color = crate::theme::selected_text(ui.visuals());
    let r = draw(ui);
    ui.visuals_mut().selection.stroke.color = was;
    r
}

/// THE number box: a DragValue over `v` whose typed text lands once, on Enter, Tab or a press elsewhere. Esc
/// keeps the old value, a visit without typing changes nothing (not even by rounding), drags stay live, and
/// `changed()` is true only when the value is new. `dv` sets it up: `num(ui, &mut v, |v| DragValue::new(v))`.
pub(crate) fn num<N: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    v: &mut N,
    dv: impl FnOnce(&mut N) -> DragValue<'_>,
) -> Response {
    let before = *v;
    // A press elsewhere commits now, not on its release as egui does: that click may pick another clip, and
    // this box is then that clip's. The window closing commits too (`commit_typed`).
    let id = ui.next_auto_id();
    let elsewhere = ui.input(|i| i.pointer.any_pressed())
        && ui.ctx().read_response(id).is_some_and(|r| !r.contains_pointer());
    if ui.memory(|m| m.has_focus(id)) && (elsewhere || ui.data(|d| d.get_temp(COMMIT.into()).unwrap_or(false))) {
        ui.memory_mut(|m| m.surrender_focus(id));
    }
    let open = ui.memory(|m| m.has_focus(id));
    let mut r = readable_selection(ui, open, |ui| ui.add(dv(v).update_while_editing(false)));
    // (asked of the memory: `Response::has_focus` is false while the window itself is not the active one)
    let focused = ui.memory(|m| m.has_focus(r.id));
    if !focused && !r.lost_focus() {
        return r;
    }
    // egui reports each keystroke as a change, and writes the shown (rounded) text back on leaving
    let key = r.id.with("typed");
    let typed = (!r.gained_focus() && ui.data(|d| d.get_temp(key)).unwrap_or(false))
        || (r.changed() && *v == before)
        || ui.input(|i| i.events.iter().any(edits_text));
    ui.data_mut(|d| d.insert_temp(TYPED.into(), focused && typed));
    if focused {
        ui.data_mut(|d| d.insert_temp(key, typed));
    } else {
        ui.data_mut(|d| d.remove::<bool>(key));
        if !typed {
            *v = before;
        }
    }
    if *v == before {
        r.flags.remove(egui::response::Flags::CHANGED);
    }
    r
}

/// `num`: some window's box holds text not entered yet / every box commits when it is drawn next.
const TYPED: &str = "num-typed";
const COMMIT: &str = "num-commit";

/// The app is about to close: a number that is typed but not entered lands when its box is drawn in this frame, in
/// whichever window it is, and so does a text box in this one. False when there is none. `commit_typed_done` ends it.
pub(crate) fn commit_typed(ctx: &egui::Context) -> bool {
    let text = ctx.memory(|m| m.focused()).filter(|id| is_text_box(ctx, *id));
    if let Some(id) = text {
        ctx.memory_mut(|m| m.surrender_focus(id));
    }
    ctx.data_mut(|d| {
        let typed = d.remove_temp::<bool>(TYPED.into()).unwrap_or(false);
        d.insert_temp(COMMIT.into(), typed);
        typed || text.is_some()
    })
}

pub(crate) fn commit_typed_done(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<bool>(COMMIT.into()));
}

/// A comma typed or pasted into a number box is a decimal point: many regions write 1,5, and their keypad types it.
/// Slider boxes too, in every window. Once per context.
pub(crate) fn number_text(ctx: &egui::Context) {
    struct Comma;
    impl egui::Plugin for Comma {
        fn debug_name(&self) -> &'static str {
            "decimal_comma"
        }
        fn on_begin_pass(&mut self, ctx: &egui::Context) {
            let Some(id) = ctx.memory(|m| m.focused()) else { return };
            // (what a DragValue is being typed keeps its text under its own id)
            if ctx.data(|d| d.get_temp::<String>(id)).is_none() {
                return;
            }
            ctx.input_mut(|i| {
                for e in &mut i.events {
                    if let egui::Event::Text(s) | egui::Event::Paste(s) = e {
                        *s = decimal_point(s);
                    }
                }
            });
        }
    }
    ctx.add_plugin(Comma);
}

/// `s` with its decimal comma as a point. One that has a point already keeps its commas (and is then no number).
pub(crate) fn decimal_point(s: &str) -> String {
    if s.contains('.') { s.to_string() } else { s.replacen(',', ".", 1) }
}

/// An input event that changes a number box: its text, or its value by Up / Down.
fn edits_text(e: &egui::Event) -> bool {
    use egui::{Event, Key};
    match e {
        Event::Text(_) | Event::Paste(_) | Event::Cut | Event::Ime(_) => true,
        Event::Key { key, pressed: true, .. } => {
            matches!(key, Key::Backspace | Key::Delete | Key::ArrowUp | Key::ArrowDown)
        }
        _ => false,
    }
}

/// The forms a typed time takes (`parse_timecode`), for tooltips.
pub(crate) const TIME_FORMS: &str = "hh:mm:ss:ff, mm:ss, +N / -N frames, +1.5s / -2s";

/// THE time field: seconds shown as a timecode in a 92 pt `num`, typed in any of `TIME_FORMS` (relative ones
/// from the value it holds); text that is no time changes nothing. Drags step by frames.
pub(crate) fn time_field(ui: &mut egui::Ui, t: &mut f64, fps: f64, range: std::ops::RangeInclusive<f64>) -> Response {
    let (cur, fps) = (*t, fps.max(1.0));
    let r = ui
        .scope(|ui| {
            let w = shown_width(ui);
            ui.spacing_mut().interact_size.x = w.min(92.0);
            if w < 92.0 {
                ui.spacing_mut().button_padding.x = 2.0; // a narrow pane: the digits before the space around them
            }
            num(ui, t, |t| {
                DragValue::new(t)
                    .range(range.clone())
                    .clamp_existing_to_range(false)
                    .speed(1.0 / fps)
                    .custom_formatter(move |t, _| timecode(t, fps))
                    .custom_parser(move |s| parse_timecode(s, fps, cur))
            })
        })
        .inner;
    if r.changed() && r.dragged() {
        *t = ((*t * fps).round() / fps).clamp(*range.start(), *range.end());
    }
    r.on_hover_text(format!("Type a time: {TIME_FORMS}"))
}

thread_local! {
    /// `Settings.keep_controls`. Per thread like `KEY_SEEK`: the UI has one, and tests get one each.
    static ALWAYS_SHOW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// THE "always show" rule (`Settings.keep_controls`): what else appears on hover stays up, and icon buttons show
/// their names. UI thread only.
pub(crate) fn always_show() -> bool {
    ALWAYS_SHOW.with(|a| a.get())
}

/// Sets `always_show`, at start and whenever `Settings.keep_controls` changes.
pub(crate) fn set_always_show(on: bool) {
    ALWAYS_SHOW.with(|a| a.set(on));
}

thread_local! {
    /// Frames the request of `focus_new_text` still stands for.
    static NEW_TEXT: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// A title was just added: the Inspector's Text box takes the keyboard when it draws it (`take_focus_new_text`).
pub(crate) fn focus_new_text() {
    NEW_TEXT.with(|n| n.set(3));
}

/// True once after `focus_new_text`: focus the Text box and select its text.
pub(crate) fn take_focus_new_text() -> bool {
    NEW_TEXT.with(|n| n.take()) > 0
}

/// Once per frame, before the panes: a request nobody took in two frames is dropped, so it never takes the
/// keyboard later.
pub(crate) fn age_focus_new_text() {
    NEW_TEXT.with(|n| n.set(n.get().saturating_sub(1)));
}

const CLOSE_FRONT: &str = "close-front-window";

/// ⌘W with a window of ours over the panes: it closes as on Esc, even while its text box is in use. Called before the
/// panes and windows draw. False when there is no window (`other`: one that is not an ordinary window is open).
#[cfg(target_os = "macos")]
pub(crate) fn close_front_window(ctx: &egui::Context, other: bool) -> bool {
    let window = |l: &egui::LayerId| l.order == egui::Order::Middle && l.id != egui::Id::new("home_screen");
    let up = other || ctx.memory(|m| m.top_modal_layer().is_some() || m.areas().visible_layer_ids().iter().any(window));
    if up {
        let (key, modifiers) = (egui::Key::Escape, egui::Modifiers::NONE);
        ctx.input_mut(|i| i.events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }));
        let pass = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| d.insert_temp(CLOSE_FRONT.into(), pass));
    }
    up
}

/// Esc closes a window: call it every frame `open` is true. It leaves the key to a text box or a popup that is
/// open, and eats it when it closes.
pub(crate) fn esc_closes(ctx: &egui::Context, open: &mut bool) {
    if !*open {
        return;
    }
    // egui drops the focus before anything is drawn, and a popup may have closed itself already: so the
    // last frame's state counts too. (pass, last frame's, this frame's), shared by every window.
    let key = egui::Id::new(("esc-closes", ctx.viewport_id()));
    let pass = ctx.cumulative_pass_nr();
    let forced = ctx.data(|d| d.get_temp(CLOSE_FRONT.into())) == Some(pass);
    let now = typing(ctx) || egui::Popup::is_any_open(ctx);
    let (p, last, cur) = ctx.data(|d| d.get_temp::<(u64, bool, bool)>(key)).unwrap_or_default();
    let last = if p == pass { last } else { cur && p + 1 == pass };
    ctx.data_mut(|d| d.insert_temp(key, (pass, last, now)));
    if (forced || !last && !now) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        *open = false;
    }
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
        let (rect, r) = ui.allocate_exact_size(egui::vec2(16.0, 18.0), egui::Sense::CLICK);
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
    // (a pane with no room for the four: the key alone, whole; its right-click menu and J / K go from key to key)
    let all = shown_width(ui) >= KEYS_W;
    if all {
        step(ui, a, false);
    }
    let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
    let r = key_button_at(ui, rect, a, lt, palette, g, label, paths);
    if !all {
        ui.spacing_mut().item_spacing.x = spacing;
        return r;
    }
    let _next = step(ui, a, true);
    // the reset arrow: only on a keyed property
    let (rr, _) = ui.allocate_exact_size(egui::vec2(14.0, 18.0), egui::Sense::hover());
    key_reset_at(ui, rr, a, lt, palette, g, label);
    ui.spacing_mut().item_spacing.x = spacing;
    r
}

/// The name column of an Inspector row: one fixed width everywhere, so every value box and ◀ ◆ ▶ after it
/// starts at the same x; a long name ends in "…" (the whole name on hover). Clickable (a double-click on a
/// keyframable property's name keys it), but no stop of the Tab key: like the key buttons, so Tab goes from value
/// to value (`Sense::CLICK`; the value's right-click menu has the keys).
pub(crate) const PROP_LABEL_W: f32 = 92.0;
/// The value column of an Inspector row: one width, so a longer number moves nothing.
pub(crate) const PROP_VAL_W: f32 = 72.0;

/// What `key_buttons` takes: ◀ ◆ ▶ reset.
const KEYS_W: f32 = 16.0 + 18.0 + 16.0 + 14.0;

/// The room to the pane's edge: the same for each row, where `available_width` grows after one that ran past it.
fn shown_width(ui: &egui::Ui) -> f32 {
    ui.clip_rect().right() - ui.cursor().left()
}

/// The name column's width here: a pane too narrow for name, value and keys gives up some of it first, down to
/// where "Crop Bottom" is still whole - or only "Position X", where a timecode would not fit beside it.
pub(crate) fn prop_label_w(ui: &egui::Ui) -> f32 {
    const LINK_W: f32 = 24.0; // the chain between Position X / Y, Scale X / Y
    let rest = PROP_VAL_W + KEYS_W + LINK_W + 2.0 * ui.spacing().item_spacing.x;
    (ui.available_width() - rest).clamp(if shown_width(ui) < 190.0 { 72.0 } else { 80.0 }, PROP_LABEL_W)
}

pub(crate) fn prop_label(ui: &mut egui::Ui, text: &str) -> Response {
    let (w, h) = (prop_label_w(ui), ui.spacing().interact_size.y);
    let (rect, r) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::CLICK);
    let color = if ui.is_enabled() { ui.visuals().text_color() } else { ui.visuals().weak_text_color() };
    let mut job =
        egui::text::LayoutJob::simple_singleline(text.to_string(), egui::TextStyle::Body.resolve(ui.style()), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(w - 4.0);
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
/// into the fixed value box (`fill` a `num` over `a.at(lt)`, write `a.set_at` when it changes) and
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
/// Text, Shape, Mask, …). A `num` over `a` in its own unit; double-click the name for a key.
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
            let r = fill(ui, |ui: &mut egui::Ui| num(ui, &mut v, |v| dv(v).clamp_existing_to_range(false)));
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
    let r = ui.interact(rect, ui.id().with(("kf", label)), egui::Sense::CLICK);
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
            .interact(rr, ui.id().with(("kf-reset", label)), egui::Sense::CLICK)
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
            g.note(&num(ui, mul, |v| DragValue::new(v).speed(0.01)));
            ui.label("+");
            g.note(&num(ui, add, |v| DragValue::new(v).speed(0.5)));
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
/// `+1.5s` / `-2s` seconds from `cur`. While times show as timecode, whole seconds are the timecode with zero
/// frames, so `1:00` is what then reads 00:01:00:00, also at 29.97 fps; `1.5` is real time. `None` for anything else - the edit is dropped, the playhead
/// stays put. Never negative (a relative step past the start clamps to 0).
pub(crate) fn parse_timecode(s: &str, fps: f64, cur: f64) -> Option<f64> {
    parse_time(s, fps, cur, time_format())
}

fn parse_time(s: &str, fps: f64, cur: f64, shown: TimeFormat) -> Option<f64> {
    let s = &decimal_point(s.trim());
    let fps = fps.max(1.0);
    if let Some(rest) = s.strip_prefix('+').or_else(|| s.strip_prefix('-')) {
        let sign = if s.starts_with('-') { -1.0 } else { 1.0 };
        let secs = match rest.trim().strip_suffix('s') {
            Some(secs) => secs.trim().parse::<f64>().ok()?,
            None => rest.trim().parse::<f64>().ok()? / fps,
        };
        return Some((cur + sign * secs).max(0.0)).filter(|t| t.is_finite());
    }
    // (what `format_time` counts: 30 frames to the second at 29.97, which is not quite real time)
    let sec = if shown == TimeFormat::Smpte && !s.contains('.') { fps.round() / fps } else { 1.0 };
    let n: Vec<f64> = s.split(':').map(|p| p.trim().parse::<f64>().ok()).collect::<Option<_>>()?;
    let t = match n[..] {
        // ws:parity-editing: with Time display = Frames a bare whole number is a frame count
        [frames] if shown == TimeFormat::Frames && !s.contains('.') => frames / fps,
        [secs] => secs * sec,
        [m, s] => (m * 60.0 + s) * sec,
        [h, m, s] => (h * 3600.0 + m * 60.0 + s) * sec,
        [h, m, s, f] => ((h * 3600.0 + m * 60.0 + s) * fps.round() + f) / fps,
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
    combo_hint(ui, id, value, options, width, "")
}

/// `combo`, with `hint` in the box while nothing is picked.
pub fn combo_hint(ui: &mut egui::Ui, id: &str, value: &mut String, options: &[(&str, &str)], width: Option<f32>, hint: &str) -> bool {
    let mut changed = false;
    let current = options.iter().find(|(v, _)| *v == value.as_str()).map(|(_, l)| *l).unwrap_or(value.as_str());
    let current = if current.is_empty() { hint } else { current };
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

/// What the encoder lists call an encoder: ffmpeg's name, and the codec's for a Mac's own.
pub fn encoder_label(e: &str) -> &str {
    match e {
        "h264_videotoolbox" => "H.264 (VideoToolbox)",
        "hevc_videotoolbox" => "HEVC (VideoToolbox)",
        "prores_videotoolbox" => "ProRes 422 HQ (VideoToolbox)",
        e => e,
    }
}

/// Encoder names worth offering: the h264 / hevc / vp9 / av1 families (software + nvenc/qsv/amf).
pub fn encoder_options(encoders: &[String]) -> Vec<&str> {
    offered_encoders(encoders, crate::engine::encoders::is_broken)
}

fn offered_encoders(encoders: &[String], broken: impl Fn(&str) -> bool) -> Vec<&str> {
    const KEYS: [&str; 9] = ["264", "265", "hevc", "vp9", "av1", "x264", "x265", "nvenc", "qsv"];
    // (ProRes: only the one a Mac's own encoder writes)
    // ws:export-encoders: hide hardware encoders the probe found unable to run, and Media Foundation
    // (`*_mf`) - `codec_args` has no confirmed rate-control arguments for it.
    let mut v: Vec<&str> = encoders
        .iter()
        .map(String::as_str)
        .filter(|e| KEYS.iter().any(|k| e.contains(k)) || e.contains("amf") || *e == "prores_videotoolbox")
        .filter(|e| !e.ends_with("_mf") && !broken(e))
        .collect();
    v.sort_by_key(|e| !e.ends_with("_videotoolbox")); // a Mac's own first (ffmpeg lists them among thirty others)
    v
}

#[cfg(test)]
pub(crate) mod tests {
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

    /// A keypad types a comma where the region writes 1,5: number boxes, sliders and times take it.
    #[test]
    fn a_decimal_comma_is_a_decimal_point() {
        assert_eq!(parse_timecode("1,5", 30.0, 0.0), Some(1.5));
        assert_eq!(parse_timecode("+1,5s", 30.0, 2.0), Some(3.5));
        assert_eq!(parse_timecode("0:01,5", 30.0, 0.0), Some(1.5));
        assert_eq!(parse_timecode("1,000.5", 30.0, 0.0), None, "no thousands");
        assert_eq!(crate::ui::inspector::parse_length("1:30,5"), Some(90.5));
        for which in 0..3 {
            for paste in [false, true] {
                let ctx = egui::Context::default();
                number_text(&ctx);
                let mut v = 7.0f64;
                let mut frame = |events: Vec<egui::Event>| {
                    let mut id = egui::Id::NULL;
                    let _ = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            id = match which {
                                0 => num(ui, &mut v, |v| DragValue::new(v)).id,
                                1 => ui.add(DragValue::new(&mut v)).id,
                                _ => time_field(ui, &mut v, 30.0, 0.0..=100.0).id,
                            };
                        });
                    });
                    (id, v)
                };
                let (id, _) = frame(vec![]);
                ctx.memory_mut(|m| m.request_focus(id));
                let key = |key, modifiers| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
                frame(vec![]);
                frame(vec![key(egui::Key::A, egui::Modifiers::COMMAND)]);
                if paste {
                    frame(vec![egui::Event::Paste("1,5".into())]);
                } else {
                    for c in ["1", ",", "5"] {
                        frame(vec![egui::Event::Text(c.into())]);
                    }
                }
                frame(vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
                assert_eq!(frame(vec![]).1, 1.5, "box {which}, pasted {paste}");
            }
        }
    }

    /// Ordinary text keeps its commas.
    #[test]
    fn a_comma_in_a_text_box_stays_one() {
        let ctx = egui::Context::default();
        number_text(&ctx);
        let mut text = String::new();
        let mut frame = |events: Vec<egui::Event>| {
            let _ = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| ui.text_edit_singleline(&mut text).request_focus());
            });
        };
        frame(vec![]);
        frame(vec![]);
        frame(vec![egui::Event::Text("a,b".into())]);
        assert_eq!(text, "a,b");
    }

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

    // ---- usability ----
    /// `body` over `st` on a bare context, driven with real events, one frame each.
    pub(crate) struct Bench<T> {
        pub ctx: egui::Context,
        time: f64,
        pub st: T,
        body: fn(&mut T, &mut egui::Ui),
        /// What the last frame painted.
        pub shapes: Vec<egui::epaint::ClippedShape>,
        height: f32,
        /// The window is not the active one.
        pub away: bool,
    }

    impl<T> Bench<T> {
        pub fn new(st: T, body: fn(&mut T, &mut egui::Ui)) -> Self {
            let mut b = Self { ctx: egui::Context::default(), time: 0.0, st, body, shapes: Vec::new(), height: 600.0, away: false };
            b.ctx.set_fonts(crate::theme::test_fonts());
            b.frame(vec![]);
            b
        }
        pub fn frame(&mut self, events: Vec<egui::Event>) {
            self.time += 0.2;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, self.height))),
                time: Some(self.time),
                events,
                focused: !self.away,
                ..Default::default()
            };
            let full = self.ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| (self.body)(&mut self.st, ui));
            });
            self.shapes = full.shapes;
        }
        pub fn press(&mut self, pos: egui::Pos2, pressed: bool) {
            let button = egui::PointerButton::Primary;
            self.frame(vec![egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() }]);
        }
        pub fn click(&mut self, at: egui::Pos2) {
            self.frame(vec![egui::Event::PointerMoved(at)]);
            self.press(at, true);
            self.press(at, false);
            self.frame(vec![]);
        }
        pub fn text(&mut self, s: &str) {
            for c in s.chars() {
                self.frame(vec![egui::Event::Text(c.to_string())]);
            }
        }
        pub fn key(&mut self, key: egui::Key) {
            let modifiers = egui::Modifiers::NONE;
            self.frame(vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
            self.frame(vec![]);
        }
        /// A taller screen (for a form that would scroll).
        pub fn set_height(&mut self, h: f32) {
            self.height = h;
            self.frame(vec![]);
            self.frame(vec![]);
        }
        /// Click the box at `at`, type `s` over what it holds, Enter.
        pub fn type_into(&mut self, at: egui::Pos2, s: &str) {
            self.click(at);
            self.text(s);
            self.key(egui::Key::Enter);
        }
        /// Centre of the last painted text that reads exactly `label`.
        pub fn text_at(&self, label: &str) -> egui::Pos2 {
            let at = self.shapes.iter().rev().find_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect().center()),
                _ => None,
            });
            at.unwrap_or_else(|| panic!("nothing painted reads '{label}'"))
        }
    }

    /// One of each kind of value widget, and what `Gesture` made of them.
    #[derive(Default)]
    struct Form {
        number: f64,
        slider: f64,
        tick: bool,
        at: Vec<egui::Pos2>,
        ids: Vec<egui::Id>,
        undos: usize,
        changes: usize,
    }

    impl Form {
        fn note(&mut self, r: &Response, at: egui::Pos2) {
            let mut g = Gesture::default();
            g.note(r);
            self.undos += g.start as usize;
            self.changes += g.changed as usize;
            self.at.push(at);
            self.ids.push(r.id);
        }
    }

    /// Typing a number is one undo step per visit, however many keys it takes: in a DragValue and in a
    /// Slider's own number box. A checkbox and a slider's arrow keys still start one per press.
    #[test]
    fn typed_number_is_one_undo() {
        use egui::Key;
        let mut b = Bench::new(Form::default(), |f, ui| {
            (f.at.clear(), f.ids.clear());
            let r = ui.add(DragValue::new(&mut f.number));
            f.note(&r, r.rect.center());
            let r = ui.add(egui::Slider::new(&mut f.slider, 0.0..=500.0));
            f.note(&r, r.rect.right_center() - egui::vec2(12.0, 0.0));
            let r = ui.checkbox(&mut f.tick, "on");
            f.note(&r, r.rect.center());
        });
        b.click(b.st.at[0]);
        b.text("150");
        b.key(Key::Enter);
        assert_eq!((b.st.number, b.st.undos), (150.0, 1), "one visit, one step");
        b.click(b.st.at[0]);
        b.text("42");
        b.key(Key::Tab);
        assert_eq!((b.st.number, b.st.undos), (42.0, 2), "the next visit is the next step");
        b.key(Key::Escape);

        b.click(b.st.at[1]);
        b.text("120");
        b.key(Key::Enter);
        assert_eq!((b.st.slider, b.st.undos), (120.0, 3), "a slider's number box");

        let id = b.st.ids[1];
        b.ctx.memory_mut(|m| m.request_focus(id));
        b.frame(vec![]);
        b.key(Key::ArrowRight);
        b.key(Key::ArrowRight);
        assert_eq!(b.st.undos, 5, "a slider's arrows: one each, as before");

        let id = b.st.ids[2];
        b.ctx.memory_mut(|m| m.request_focus(id));
        b.frame(vec![]);
        b.key(Key::Space);
        b.key(Key::Space);
        assert_eq!((b.st.tick, b.st.undos), (false, 7), "Space on a checkbox: one each, as before");
    }

    fn num_form(rows: usize) -> Bench<Form> {
        let mut b = Bench::new(Form { number: 12.3456, ..Default::default() }, |f, ui| {
            (f.at.clear(), f.ids.clear());
            let r = num(ui, &mut f.number, |v| DragValue::new(v).max_decimals(1));
            f.note(&r, r.rect.center());
            let r = num(ui, &mut f.slider, |v| DragValue::new(v));
            f.note(&r, r.rect.center());
        });
        assert_eq!((b.st.at.len(), b.st.changes), (rows, 0));
        b.click(b.st.at[0]);
        b
    }

    /// `num`: nothing happens until the number is entered, and Esc leaves the old one.
    #[test]
    fn esc_cancels_a_typed_number() {
        let mut b = num_form(2);
        b.text("999");
        assert_eq!((b.st.number, b.st.changes), (12.3456, 0), "not applied digit by digit");
        b.key(egui::Key::Escape);
        assert_eq!((b.st.number, b.st.changes, b.st.undos), (12.3456, 0, 0), "Esc keeps the old value");
        // looking is not an edit: the box shows 12.3, the value stays 12.3456
        for leave in [egui::Key::Enter, egui::Key::Tab] {
            b.click(b.st.at[0]);
            b.key(leave);
            b.key(egui::Key::Escape);
            assert_eq!((b.st.number, b.st.changes), (12.3456, 0), "{leave:?} without typing");
        }
    }

    /// `num` commits once, on Enter, on Tab and on the press of a click elsewhere (its release may already
    /// have picked another clip), and a drag still applies as it goes.
    #[test]
    fn typed_number_commits_once() {
        let mut b = num_form(2);
        b.text("999");
        b.key(egui::Key::Enter);
        assert_eq!((b.st.number, b.st.changes, b.st.undos), (999.0, 1, 1), "Enter");
        b.click(b.st.at[0]);
        b.text("7");
        b.key(egui::Key::Tab);
        assert_eq!((b.st.number, b.st.changes, b.st.undos), (7.0, 2, 2), "Tab");
        b.text("8"); // Tab went on to the next box, which has its text selected
        b.key(egui::Key::Enter);
        assert_eq!((b.st.number, b.st.slider, b.st.undos), (7.0, 8.0, 3), "the next box");
        b.click(b.st.at[0]);
        b.text("5");
        let away = egui::pos2(600.0, 500.0);
        b.frame(vec![egui::Event::PointerMoved(away)]);
        b.press(away, true);
        assert_eq!((b.st.number, b.st.changes, b.st.undos), (5.0, 4, 4), "a press elsewhere, before its release");
        b.press(away, false);
        assert_eq!((b.st.changes, b.st.undos), (4, 4), "and only once");
        // also while another app is the active one: the keys reach this window all the same
        b.away = true;
        b.click(b.st.at[0]);
        b.text("12");
        assert_eq!((b.st.number, b.st.changes), (5.0, 4), "still nothing while typing");
        b.key(egui::Key::Enter);
        assert_eq!((b.st.number, b.st.changes, b.st.undos), (12.0, 5, 5), "in a window behind");
        b.away = false;
        let at = b.st.at[0];
        b.frame(vec![egui::Event::PointerMoved(at)]);
        b.press(at, true);
        for dx in [10.0, 20.0, 30.0] {
            b.frame(vec![egui::Event::PointerMoved(at + egui::vec2(dx, 0.0))]);
        }
        assert!(b.st.number > 25.0 && b.st.changes >= 7, "a drag applies live: {}", b.st.number);
        b.press(at + egui::vec2(30.0, 0.0), false);
        assert_eq!(b.st.undos, 6, "one step for the drag");
    }

    /// Every form of `TIME_FORMS`, typed; junk and Esc leave the time alone.
    #[test]
    fn time_field_takes_every_form() {
        let mut b = Bench::new(Form { number: 2.0, ..Default::default() }, |f, ui| {
            (f.at.clear(), f.ids.clear());
            let r = time_field(ui, &mut f.number, 30.0, 0.0..=3600.0);
            assert!((r.rect.width() - 92.0).abs() < 4.0, "{}", r.rect.width());
            f.note(&r, r.rect.center());
        });
        for (i, (typed, want)) in
            [("00:00:05:00", 5.0), ("+10", 5.0 + 10.0 / 30.0), ("1:30", 90.0), ("-15", 89.5), ("+1.5s", 91.0), ("9:00:00", 3600.0)]
                .into_iter()
                .enumerate()
        {
            b.click(b.st.at[0]);
            b.text(typed);
            b.key(egui::Key::Enter);
            assert!((b.st.number - want).abs() < 1e-9, "{typed}: {} is not {want}", b.st.number);
            assert_eq!((b.st.changes, b.st.undos), (i + 1, i + 1), "{typed}: one change, one step");
        }
        for leave in [egui::Key::Enter, egui::Key::Escape] {
            b.click(b.st.at[0]);
            b.text("junk");
            b.key(leave);
            assert_eq!((b.st.number, b.st.changes), (3600.0, 6), "junk, then {leave:?}");
        }
        let at = b.st.at[0];
        b.frame(vec![egui::Event::PointerMoved(at)]);
        b.press(at, true);
        for dx in [10.0, 21.0, 33.0] {
            b.frame(vec![egui::Event::PointerMoved(at - egui::vec2(dx, 0.0))]);
            let frames = b.st.number * 30.0;
            assert!((frames - frames.round()).abs() < 1e-6, "a drag lands on frames: {frames}");
        }
        assert!(b.st.number < 3600.0);
    }

    /// What the timecode shows, typed back, is the same frame: also where a second is not a whole number of
    /// frames.
    #[test]
    fn timecode_round_trips_at_ntsc_rates() {
        for fps in [24000.0 / 1001.0, 23.976, 30000.0 / 1001.0, 29.97, 60000.0 / 1001.0, 59.94, 25.0, 30.0] {
            for n in (0..(3600.0 * fps) as u64).step_by(997) {
                let t = n as f64 / fps;
                let s = format_time(t, fps, TimeFormat::Smpte);
                let back = parse_timecode(&s, fps, 0.0).unwrap();
                assert!((back - t).abs() < 1e-6, "{s} at {fps}: {back} is not {t}");
            }
        }
        // the review's DL6: the short forms are the same timecode with the rest left out
        for (typed, shown) in [("1:00", "00:01:00:00"), ("10:00", "00:10:00:00"), ("00:00:18", "00:00:18:00"), ("90", "00:01:30:00"), ("1:00:00", "01:00:00:00")] {
            for fps in [23.976, 30000.0 / 1001.0, 29.97, 59.94, 25.0] {
                let t = parse_timecode(typed, fps, 0.0).unwrap();
                assert_eq!(format_time(t, fps, TimeFormat::Smpte), shown, "{typed} at {fps}");
            }
        }
        assert_eq!(parse_timecode("18.5", 29.97, 0.0), Some(18.5), "a decimal is real time");
        assert_eq!(parse_timecode("+2s", 29.97, 1.0), Some(3.0));
        assert_eq!(parse_time("1:00", 29.97, 0.0, TimeFormat::Clock), Some(60.0), "and so is a clock");
    }

    /// The request to focus a new title's text is taken once, and two frames later it is gone.
    #[test]
    fn focus_new_text_is_one_shot_and_short_lived() {
        assert!(!take_focus_new_text());
        focus_new_text();
        age_focus_new_text();
        assert!(take_focus_new_text() && !take_focus_new_text(), "once");
        focus_new_text();
        age_focus_new_text();
        age_focus_new_text();
        assert!(NEW_TEXT.with(|n| n.get()) > 0, "still there in the second frame");
        age_focus_new_text();
        assert!(!take_focus_new_text(), "dropped after it");
    }

    /// Esc leaves a text box or closes a popup first; the next one closes the window, and only one window.
    #[test]
    fn esc_closes_a_window_after_its_text_box() {
        #[derive(Default)]
        struct Two {
            open: [bool; 2],
            text: String,
            at: [egui::Pos2; 2],
            left: usize,
        }
        let start = Two { open: [true; 2], ..Default::default() };
        let mut b = Bench::new(start, |s, ui| {
            let [a, b] = &mut s.open;
            esc_closes(ui.ctx(), a);
            esc_closes(ui.ctx(), b);
            s.at[0] = ui.text_edit_singleline(&mut s.text).rect.center();
            let r = egui::ComboBox::from_id_salt("c").selected_text("x").show_ui(ui, |ui| ui.label("row")).response;
            s.at[1] = r.rect.center();
            s.left += ui.input(|i| i.key_pressed(egui::Key::Escape)) as usize;
        });
        b.click(b.st.at[0]);
        b.key(egui::Key::Escape);
        assert_eq!((b.st.open, b.st.left), ([true, true], 1), "the text box had it");
        b.click(b.st.at[1]);
        assert!(egui::Popup::is_any_open(&b.ctx));
        b.key(egui::Key::Escape);
        assert_eq!((b.st.open, b.st.left), ([true, true], 2), "the popup had it");
        b.key(egui::Key::Escape);
        assert_eq!((b.st.open, b.st.left), ([false, true], 2), "one window, and the key is eaten");
        b.key(egui::Key::Escape);
        assert_eq!(b.st.open, [false, false]);
        b.key(egui::Key::Escape);
        assert_eq!(b.st.left, 3, "closed windows leave the key alone");
    }

    /// The review's UI-12: every window with a close button closes on Esc too, through `esc_closes` or its own check.
    #[test]
    fn every_window_with_a_close_button_takes_esc() {
        fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                if e.path().is_dir() {
                    sources(&e.path(), out);
                } else if e.path().extension().is_some_and(|x| x == "rs") {
                    out.push(e.path());
                }
            }
        }
        let (mut files, mut seen) = (vec![], 0);
        sources(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui"), &mut files);
        for f in files {
            let src = std::fs::read_to_string(&f).unwrap().replace('\r', "");
            let src = src.split("#[cfg(test)]\nmod ").next().unwrap();
            for (at, _) in src.match_indices("egui::Window::new(") {
                let call = &src[at..];
                let shown = call.find(".show(").unwrap_or(call.len());
                if !call[..shown].contains(".open(&mut") {
                    continue;
                }
                seen += 1;
                // the function around it: from a few lines before the window to the end of the item
                let from = src[..at].rfind("fn ").unwrap_or(0);
                let to = at + ["\n}\n", "\n    }\n"].iter().filter_map(|e| call.find(e)).min().unwrap_or(call.len()).max(shown);
                let to = src[to..].find("\n}\n").map_or(to, |n| to + n);
                let body = &src[from..to];
                let line = src[..at].matches('\n').count() + 1;
                assert!(body.contains("esc_closes(") || body.contains("Key::Escape"), "{}:{line}", f.display());
            }
        }
        assert!(seen > 25, "found {seen}");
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
