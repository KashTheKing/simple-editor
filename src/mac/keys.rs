//! The Mac's keyboard and pointer, turned once into what the app (written for Ctrl) expects.
//!
//! * `Input` is an egui plugin: `Context::begin_pass` runs its `input_hook` for the main window and for every
//!   popped-out one (eframe's `raw_input_hook` misses those). It folds Command into the app's "ctrl", makes
//!   Control+click a right click and ⌃⌘F the full-screen key.
//! * `watch` looks at the raw NSEvents for the things winit does not pass on: a scroll that is only momentum, one
//!   that comes from fingers and not from a wheel, and a paste whose clipboard holds no text.
//! * `symbols` / `words` write a chord the way Mac menus do. Settings, presets and tools keep "Ctrl+Shift+X".

use crate::hotkeys::{Action, Hotkeys};
use eframe::egui::{self, Event, Key, KeyboardShortcut, Modifiers, MouseWheelUnit, PointerButton, RawInput, Vec2, ViewportId};
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags, NSEventPhase, NSEventType};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

/// Both halves, on the context of the window being made (again is harmless: a hand-over reuses the context).
pub fn install(ctx: &egui::Context) {
    #[cfg(debug_assertions)]
    super::probe::install(ctx); // (first: what it sends goes through `Input` too, as a real key does)
    ctx.add_plugin(Input::default());
    watch();
}

// ------------------------------------------------------------------------------------------------ input

/// See the module's comment. One per egui context, so shared by all its windows.
#[derive(Default)]
pub struct Input {
    /// Which windows had a text box holding the keyboard at the end of their last pass.
    typing: HashMap<ViewportId, bool>,
    /// The windows whose pointer was over a pane whose plain wheel zooms (`wheel_zooms_here`), last pass.
    wheel_zooms: HashMap<ViewportId, bool>,
    held: Held,
}

/// Presses that were turned into something else, so their releases are too.
#[derive(Default)]
struct Held {
    right_click: bool,
    full_screen: bool,
}

impl egui::Plugin for Input {
    fn debug_name(&self) -> &'static str {
        "mac_input"
    }
    fn on_end_pass(&mut self, ctx: &egui::Context) {
        self.typing.insert(ctx.viewport_id(), crate::ui::keyboard(ctx) == crate::ui::Keyboard::Text);
        // (a popped-out pane's pass runs inside the main window's: each takes only its own)
        let id = ctx.viewport_id();
        self.wheel_zooms.insert(id, WHEEL_ZOOMS.with_borrow_mut(|w| w.remove(&id)));
    }
    fn input_hook(&mut self, raw: &mut RawInput) {
        let typing = self.typing.get(&raw.viewport_id).copied().unwrap_or(false);
        translate(raw, typing, &mut self.held);
        if self.wheel_zooms.get(&raw.viewport_id) == Some(&true) {
            raw.events.iter_mut().for_each(one_notch);
        }
    }
}

/// Command and Control both read as Ctrl does on Windows (egui sets `ctrl` and `command` there). `mac_cmd`
/// still says whether it was the real Command key.
fn fold(m: Modifiers) -> Modifiers {
    let c = m.ctrl || m.command;
    Modifiers { ctrl: c, command: c, ..m }
}

/// Chords macOS (or its menus) answers itself when Command is held. A binding on one of them works from the
/// real Control key, and `symbols` shows it with ⌃.
fn system_chord(shift: bool, alt: bool, key: Key) -> bool {
    match key {
        Key::Q | Key::Tab => true,                  // quit / log out, switch apps
        Key::W | Key::H | Key::M | Key::Backtick => !shift || key == Key::W || key == Key::Backtick,
        Key::Space => !shift,                       // Spotlight, Finder search
        Key::Num3 | Key::Num4 | Key::Num5 => shift, // screenshots
        Key::Escape => alt,                         // Force Quit
        _ => false,
    }
}

/// A wheel that zooms on its own, no key held: macOS makes a slow notch a tenth of a line and a fast one dozens, so
/// each counts as one to three lines.
fn one_notch(e: &mut Event) {
    if let Event::MouseWheel { unit: MouseWheelUnit::Line, delta, modifiers: Modifiers { ctrl: false, alt: false, shift: false, .. } } = e {
        if delta.y != 0.0 {
            delta.y = delta.y.signum() * delta.y.abs().clamp(1.0, 3.0);
        }
    }
}

fn translate(raw: &mut RawInput, typing: bool, held: &mut Held) {
    let mut right = held.right_click;
    raw.events.retain_mut(|e| match e {
        Event::Key { key, physical_key, pressed, modifiers: m, .. } => {
            // ⌃⌘F is full screen, which the app knows as F11 (the Mac's own F11 shows the desktop)
            if *key == Key::F && (if *pressed { m.ctrl && m.mac_cmd && !m.shift && !m.alt } else { held.full_screen }) {
                held.full_screen = *pressed;
                (*key, *physical_key, *m) = (Key::F11, None, Modifiers::NONE);
                return true;
            }
            // a text field reads the Mac's own keys: ⌘← line start, ⌥← word, ⌃A / ⌃E
            if typing {
                return true;
            }
            if m.mac_cmd && m.ctrl {
                return !*pressed; // ⌃⌘ + anything is the system's (lock, dictionary, emoji), never ours
            }
            if !(m.mac_cmd && system_chord(m.shift, m.alt, *key)) {
                *m = fold(*m);
            }
            true
        }
        Event::PointerButton { button, pressed, modifiers: m, .. } => {
            if *button == PointerButton::Primary && (if *pressed { m.ctrl && !m.command } else { held.right_click }) {
                *button = PointerButton::Secondary;
                m.ctrl = false; // a plain right click
                held.right_click = *pressed;
                right = true;
            }
            *m = fold(*m);
            true
        }
        Event::MouseWheel { unit, delta, modifiers: m } => {
            *m = fold(*m);
            // macOS speeds a wheel up to dozens of lines a notch: fine for scrolling, a leap when it zooms
            if m.ctrl && *unit == MouseWheelUnit::Line {
                *delta = delta.clamp(Vec2::splat(-3.0), Vec2::splat(3.0));
            }
            true
        }
        _ => true,
    });
    if right && !raw.modifiers.command {
        raw.modifiers.ctrl = false; // the Control of a Control+click selects nothing
    }
    raw.modifiers = fold(raw.modifiers);
}

// ------------------------------------------------------------------------------------------------ NSEvents

/// The last scroll event was momentum: the fingers had already left the trackpad.
static MOMENTUM: AtomicBool = AtomicBool::new(false);
/// The last scroll event came from fingers on a trackpad (or a Magic Mouse), not from a wheel.
#[cfg(not(test))]
static TOUCH: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
thread_local!(static TOUCH_T: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
thread_local! {
    /// The windows where a pane under the pointer said this pass that its plain wheel zooms.
    static WHEEL_ZOOMS: std::cell::RefCell<std::collections::HashSet<ViewportId>> = Default::default();
}
/// ⌘V is down, and when it went down (ms since `START`, 0 = never).
static PASTE_DOWN: AtomicBool = AtomicBool::new(false);
static PASTE_AT: AtomicU64 = AtomicU64::new(0);
static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn now_ms() -> u64 {
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}

/// Is what scrolls now two fingers and not a wheel? egui reports both alike.
pub fn touch_scroll() -> bool {
    #[cfg(not(test))]
    return TOUCH.load(Ordering::Relaxed);
    #[cfg(test)]
    return TOUCH_T.get();
}

fn set_touch(on: bool) {
    #[cfg(not(test))]
    TOUCH.store(on, Ordering::Relaxed);
    #[cfg(test)]
    TOUCH_T.set(on);
}

/// The next scroll events are two fingers' (or a wheel's).
#[cfg(test)]
pub fn set_touch_scroll(on: bool) {
    set_touch(on);
}

/// Fingers give exact distances in phases (begin, move, lift, then momentum). A wheel has no phase, one with a fine
/// scale of its own neither.
fn is_touch(precise: bool, phase: bool, momentum: bool) -> bool {
    precise && (phase || momentum)
}

/// Called each pass by a pane under the pointer whose plain wheel zooms (`on`).
pub fn wheel_zooms_here(ctx: &egui::Context, on: bool) {
    let id = ctx.viewport_id();
    WHEEL_ZOOMS.with_borrow_mut(|w| if on { w.insert(id) } else { w.remove(&id) });
}

/// Is a paste (⌘V, or ⌃V) being pressed? egui only reports one when the clipboard holds text; this is by the
/// key's letter, so it follows the keyboard layout. True a moment longer than the key is down, so a tap
/// between two slow frames is not missed.
pub fn paste_down() -> bool {
    let at = PASTE_AT.load(Ordering::Relaxed);
    PASTE_DOWN.load(Ordering::Relaxed) || (at > 0 && now_ms().saturating_sub(at) < 120)
}

/// Follow this process's own scroll and key events (a local monitor: no permission, nothing from other apps).
/// Does nothing off the main thread, where there is no window either (unit tests).
fn watch() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    if objc2::MainThreadMarker::new().is_none() {
        return;
    }
    ONCE.call_once(|| {
        let spent = std::cell::Cell::new(false);
        let handler = block2::RcBlock::new(move |ev: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
            // SAFETY: AppKit hands the monitor a valid event for the length of the call.
            let e = unsafe { ev.as_ref() };
            if e.r#type() == NSEventType::ScrollWheel {
                let momentum = !e.momentumPhase().is_empty();
                MOMENTUM.store(momentum, Ordering::Relaxed);
                set_touch(is_touch(e.hasPreciseScrollingDeltas(), !e.phase().is_empty(), momentum));
            }
            let mut s = spent.get();
            let keep = on_event(e, &mut s);
            spent.set(s);
            if keep { ev.as_ptr() } else { std::ptr::null_mut() }
        });
        let mask = NSEventMask::ScrollWheel | NSEventMask::KeyDown | NSEventMask::KeyUp;
        // SAFETY: called on the main thread; the handler returns the event it was given, or null to drop it.
        let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &handler) };
        std::mem::forget(monitor); // for the life of the process
    });
}

/// One event of `watch`. False drops it.
fn on_event(e: &NSEvent, spent: &mut bool) -> bool {
    let flags = e.modifierFlags();
    let has = |f: NSEventModifierFlags| flags.contains(f);
    let (cmd, ctrl, opt) =
        (has(NSEventModifierFlags::Command), has(NSEventModifierFlags::Control), has(NSEventModifierFlags::Option));
    match e.r#type() {
        NSEventType::ScrollWheel => {
            let momentum = !e.momentumPhase().is_empty();
            let lifting = e.phase().intersects(NSEventPhase::Ended | NSEventPhase::Cancelled);
            keep_scroll(momentum, lifting, cmd || ctrl || opt, spent)
        }
        t => {
            let is_v = |s: Option<objc2::rc::Retained<objc2_foundation::NSString>>| s.is_some_and(|s| s.to_string().eq_ignore_ascii_case("v"));
            let v = is_v(e.charactersIgnoringModifiers()) || is_v(e.characters());
            if t == NSEventType::KeyDown && v && (cmd || ctrl) && !opt && !e.isARepeat() {
                PASTE_DOWN.store(true, Ordering::Relaxed);
                PASTE_AT.store(now_ms(), Ordering::Relaxed);
            } else if t == NSEventType::KeyUp && v {
                PASTE_DOWN.store(false, Ordering::Relaxed);
            }
            true
        }
    }
}

/// Momentum belongs to plain scrolling. After a ⌘ / ⌃ zoom or an ⌥ resize it would go on changing the zoom for
/// a second, or start to scroll once the key is let go. `spent` remembers what the fingers' last move was for.
fn keep_scroll(momentum: bool, lifting: bool, modifier: bool, spent: &mut bool) -> bool {
    if momentum {
        return !(*spent || modifier);
    }
    if !lifting {
        *spent = modifier;
    }
    true
}

/// The scroll of a pane whose two axes do different things (sideways moves, up and down zooms): a swipe is
/// never purely one of them, so the first direction holds for the whole gesture, and the zoom stops when the
/// fingers lift.
pub fn one_axis(ctx: &egui::Context, delta: Vec2) -> Vec2 {
    if delta == Vec2::ZERO {
        return delta;
    }
    let id = egui::Id::new("mac_scroll_axis");
    let now = ctx.input(|i| i.time);
    let last: Option<(bool, f64)> = ctx.data(|d| d.get_temp(id));
    let sideways = last.filter(|l| now - l.1 < 0.2).map_or(delta.x.abs() > delta.y.abs(), |l| l.0);
    ctx.data_mut(|d| d.insert_temp(id, (sideways, now)));
    if sideways {
        egui::vec2(delta.x, 0.0)
    } else if MOMENTUM.load(Ordering::Relaxed) {
        Vec2::ZERO
    } else {
        egui::vec2(0.0, delta.y)
    }
}

// ------------------------------------------------------------------------------------------------ defaults

/// Default keys that differ on a Mac: the Windows one is taken by the system or is not on a MacBook's
/// keyboard. The Windows key goes on working too (`alias`).
pub fn default_shortcut(a: Action) -> Option<KeyboardShortcut> {
    const CTRL: Modifiers = Modifiers::CTRL;
    let k = |m: Modifiers, key: Key| Some(KeyboardShortcut::new(m, key));
    match a {
        Action::GoStart => k(CTRL, Key::ArrowLeft),
        Action::GoEnd => k(CTRL, Key::ArrowRight),
        // the delete key itself is `Action::Delete` (lift, leave the gap), as in Resolve; ⌦ needs fn
        Action::RippleDelete => k(Modifiers::SHIFT, Key::Backspace),
        Action::RippleDeleteInOut => k(Modifiers { shift: true, ..CTRL }, Key::Backspace),
        Action::PlayToOut => k(Modifiers::ALT, Key::Space), // ⌘Space is Spotlight
        Action::QuickExport => k(CTRL, Key::Enter),         // ⌘M minimises
        Action::CheatSheet => k(CTRL, Key::Slash),          // F1 dims the screen
        _ => None,
    }
}

/// The Windows default of an action whose Mac default differs: still answered while nothing else has it.
pub fn alias(a: Action) -> Option<KeyboardShortcut> {
    default_shortcut(a).and(a.windows_shortcut())
}

// ------------------------------------------------------------------------------------------------ text

/// `ks` as Mac menus write it: ⌃⌥⇧⌘ in that order, then the key. Only signs the UI font has.
pub fn symbols(ks: &KeyboardShortcut) -> String {
    let m = ks.modifiers;
    if ks.logical_key == Key::F11 && m == Modifiers::NONE {
        return "⌃⌘F".into(); // `translate`
    }
    signs(m, Some(ks.logical_key)) + &key_name(ks.logical_key)
}

fn signs(m: Modifiers, key: Option<Key>) -> String {
    let c = m.ctrl || m.command;
    let control = c && !m.mac_cmd && key.is_some_and(|k| system_chord(m.shift, m.alt, k));
    [(control, '⌃'), (m.alt, '⌥'), (m.shift, '⇧'), (c && !control, '⌘')].iter().filter(|(on, _)| *on).map(|(_, s)| *s).collect()
}

fn key_name(k: Key) -> String {
    match k {
        Key::Backspace => "⌫",
        Key::Delete => "⌦",
        Key::Enter => "⏎",
        Key::Tab => "⇥",
        Key::Escape => "⎋",
        Key::ArrowLeft => "←",
        Key::ArrowRight => "→",
        Key::ArrowUp => "↑",
        Key::ArrowDown => "↓",
        Key::PageUp => "Page Up",
        Key::PageDown => "Page Down",
        Key::Minus => "-",
        Key::Quote => "'",
        k => k.symbol_or_name(),
    }
    .into()
}

/// Texts that name a mouse a Mac may not have, or say more than one chord at once.
const WHOLE: &[(&str, &str)] = &[
    ("Viewer zoom (Ctrl+scroll zooms, middle-drag pans)", "Viewer zoom (pinch or ⌘-scroll zooms, two fingers pan)"),
    (
        "Drag to reorder. Select a row, then Alt+Shift+Up / Down (or Alt+Up / Down) moves it, Alt+Left / Right nests it.",
        "Drag to reorder. Select a row, then ⌥↑ / ⌥↓ moves it, ⌥← / ⌥→ nests it.",
    ),
    ("(Esc cancels, Backspace/Delete unbinds)", "(Esc cancels, ⌫ unbinds)"),
    ("Frame every keyframe (Ctrl+Scroll zooms time, Scroll zooms values)", "Frame every keyframe (pinch or ⌘-scroll zooms time, scroll zooms values)"),
    ("Ctrl+wheel zooms out and in, double-click resets the zoom", "Pinch or ⌘-scroll zooms out and in, double-click resets the zoom"),
    (
        "Drag a clip's edge: the clips after it move to close or open the gap. To delete and close the gap, press Delete",
        "Drag a clip's edge: the clips after it move to close or open the gap. To delete and close the gap, press ⇧⌫",
    ),
    (
        "Off: the wheel scrolls tracks, Ctrl+wheel zooms. Shift+wheel always scrolls sideways, Alt+wheel sizes tracks.",
        "Off: the wheel scrolls tracks, ⌘-scroll zooms. ⇧-scroll always goes sideways, ⌥-scroll sizes tracks. Two fingers on a trackpad always pan, a pinch zooms.",
    ),
    ("middle-drag", "two-finger scroll, or middle-drag"),
    ("Ctrl+scroll", "pinch, or ⌘-scroll"),
];

/// A text that names keys the Windows way ("Save (Ctrl+S while editing)", "Alt+drag clip"), for a Mac.
pub fn words(s: &str) -> String {
    if let Some((_, t)) = WHOLE.iter().find(|(w, _)| *w == s) {
        return (*t).into();
    }
    if let Some(k) = Hotkeys::parse(s).filter(|_| !s.contains(' ')) {
        return symbols(&k); // all of it is one chord
    }
    let mut out = String::with_capacity(s.len());
    let (mut i, mut in_word) = (0, false);
    while let Some(c) = s[i..].chars().next() {
        if let Some((n, t)) = Some(&s[i..]).filter(|_| !in_word).and_then(chord_at) {
            out += &t;
            i += n;
        } else {
            out.push(c);
            i += c.len_utf8();
        }
        in_word = s[..i].ends_with(|c: char| c.is_alphanumeric());
    }
    out
}

/// The chord or key word `s` starts with: its length and how a Mac says it.
fn chord_at(s: &str) -> Option<(usize, String)> {
    let word = |s: &str| s.find(|c: char| !c.is_alphanumeric()).unwrap_or(s.len());
    let (mut m, mut n) = (Modifiers::NONE, 0);
    loop {
        let len = word(&s[n..]);
        let on = match &s[n..n + len] {
            "Ctrl" => &mut m.ctrl,
            "Shift" => &mut m.shift,
            "Alt" => &mut m.alt,
            _ => break,
        };
        if s[n + len..].starts_with('+') {
            *on = true;
            n += len + 1;
        } else if n > 0 {
            *on = true; // "Ctrl+Shift: add …"
            return Some((n + len, signs(m, None)));
        } else {
            break;
        }
    }
    if n == 0 {
        let len = word(s);
        let t = match &s[..len] {
            "Alt" => "Option",
            "Ctrl" => "Command",
            "Del" => "⌫",
            _ => return None,
        };
        return Some((len, t.into()));
    }
    let len = word(&s[n..]).max(s[n..].chars().next()?.len_utf8());
    let what = &s[n..n + len];
    Some((
        n + len,
        match Key::from_name(what) {
            Some(k) => symbols(&KeyboardShortcut::new(m, k)),
            None => format!("{}-{}", signs(m, None), if matches!(what, "wheel" | "Scroll") { "scroll" } else { what }),
        },
    ))
}

/// `words` for text that is drawn every frame: made once per literal.
pub fn words_static(s: &'static str) -> &'static str {
    static MADE: Mutex<Option<HashMap<&'static str, &'static str>>> = Mutex::new(None);
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    made.get_or_insert_with(HashMap::new).entry(s).or_insert_with(|| words(s).leak())
}

/// Does a shown chord match a typed search? "cmd shift z", "ctrl+shift+z", "⇧⌘Z" and "delete" all find theirs.
pub fn search(shown: &str, query: &str) -> bool {
    let mut spelled = shown.to_lowercase();
    for (sign, name) in [
        ("⌃", " control ctrl "),
        ("⌥", " option alt "),
        ("⇧", " shift "),
        ("⌘", " command cmd ctrl "),
        ("⌫", " delete backspace "),
        ("⌦", " delete "),
        ("⏎", " return enter "),
        ("⇥", " tab "),
        ("⎋", " escape "),
        ("←", " left "),
        ("→", " right "),
        ("↑", " up "),
        ("↓", " down "),
    ] {
        spelled = spelled.replace(sign, name);
    }
    let q = query.to_lowercase();
    if !q.is_empty() && shown.to_lowercase().contains(&q) {
        return true;
    }
    let mut parts = q.split([' ', '+']).filter(|p| !p.is_empty()).peekable();
    let single = |p: &str| p.chars().count() == 1;
    parts.peek().is_some()
        && parts.all(|p| spelled.split([' ', '-']).any(|w| if single(p) { w == p } else { w.starts_with(p) }))
}

#[cfg(test)]
#[path = "keys_tests.rs"]
mod tests;
