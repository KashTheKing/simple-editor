use super::*;
use crate::hotkeys::{Hotkeys, RESERVED};
use eframe::egui::{pos2, vec2, Context, Event, Key, KeyboardShortcut, Modifiers, PointerButton, RawInput};

const NONE: Modifiers = Modifiers::NONE;
/// As egui-winit reports the real Command key.
const CMD: Modifiers = Modifiers { alt: false, ctrl: false, shift: false, mac_cmd: true, command: true };
/// As it reports the real Control key.
const CONTROL: Modifiers = Modifiers { alt: false, ctrl: true, shift: false, mac_cmd: false, command: false };

fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers }
}
fn shift(m: Modifiers) -> Modifiers {
    Modifiers { shift: true, ..m }
}
fn alt(m: Modifiers) -> Modifiers {
    Modifiers { alt: true, ..m }
}
fn context() -> Context {
    let ctx = Context::default();
    install(&ctx);
    ctx
}
/// What the action table answers to this event, through the plugin, in the main window.
fn fires(ev: Event, m: Modifiers) -> Vec<Action> {
    let (ctx, h, mut got) = (context(), Hotkeys::defaults(), Vec::new());
    let raw = RawInput { modifiers: m, events: vec![ev], ..Default::default() };
    let _ = ctx.run(raw, |ctx| {
        got.extend(h.poll(ctx));
        got.extend(h.poll_late(ctx));
    });
    got
}

/// ⌘ does what Ctrl does on Windows, and so does the real Control key.
#[test]
fn command_and_control_both_run_the_ctrl_shortcuts() {
    for m in [CMD, CONTROL] {
        for (k, m, want) in [
            (Key::S, m, Action::Save),
            (Key::Z, m, Action::Undo),
            (Key::Z, shift(m), Action::Redo),
            (Key::E, alt(m), Action::ExportLossless),
            (Key::B, m, Action::Split),
            (Key::Comma, m, Action::Settings),
            (Key::Enter, m, Action::QuickExport),
            (Key::ArrowLeft, m, Action::GoStart),
        ] {
            assert_eq!(fires(key(k, m), m), vec![want], "{k:?} {m:?}");
        }
    }
    assert_eq!(fires(key(Key::S, NONE), NONE), vec![Action::ToggleSnap], "no modifier: as ever");
    // egui-winit turns ⌘C / ⌘X / ⌘V into events without a key
    assert_eq!(fires(Event::Copy, CMD), vec![Action::CopyClips]);
    assert_eq!(fires(Event::Paste("x".into()), CMD), vec![Action::PasteClips]);
    assert_eq!(fires(Event::Cut, CMD), vec![Action::CutClips]);
    assert_eq!(fires(Event::Cut, shift(CMD)), vec![], "⇧⌘X is not Windows' Shift+Delete");
}

/// ⌘Tab, ⌘Space, ⌘W, ⌘M, ⌘H, ⌘Q and ⌘` are the system's or the window's: no action of ours answers, but the
/// same chord on the real Control key does. ⌃⌘ + a letter is never ours.
#[test]
fn system_chords_are_left_alone() {
    assert_eq!(fires(key(Key::Tab, CONTROL), CONTROL), vec![Action::NextTimeline]);
    assert_eq!(fires(key(Key::Tab, shift(CONTROL)), shift(CONTROL)), vec![Action::PrevTimeline]);
    assert_eq!(fires(key(Key::Tab, CMD), CMD), vec![]);
    assert_eq!(fires(key(Key::Space, CMD), CMD), vec![]);
    assert_eq!(fires(key(Key::M, CMD), CMD), vec![], "minimise, not quick export");
    assert_eq!(fires(key(Key::M, shift(CMD)), shift(CMD)), vec![Action::AddMask]);
    let both = Modifiers { ctrl: true, ..CMD };
    assert_eq!(fires(key(Key::Space, both), both), vec![], "the emoji panel");
    assert_eq!(fires(key(Key::D, both), both), vec![], "the dictionary");
    // a binding someone made on one of them (a keymap from Windows) works from Control
    let (ctx, mut h) = (context(), Hotkeys::defaults());
    h.set(Action::Save, Hotkeys::parse("Ctrl+W"));
    for (m, want) in [(CMD, vec![]), (CONTROL, vec![Action::Save])] {
        let mut got = vec![];
        let raw = RawInput { modifiers: m, events: vec![key(Key::W, m)], ..Default::default() };
        let _ = ctx.run(raw, |ctx| got = h.poll(ctx));
        assert_eq!(got, want);
    }
    assert_eq!(h.text(Action::Save), "⌃W", "and is shown with Control");
}

/// ⌃⌘F is the Mac's full-screen chord; the app knows it as F11, in every place that listens for it.
#[test]
fn control_command_f_is_full_screen() {
    let both = Modifiers { ctrl: true, ..CMD };
    assert_eq!(fires(key(Key::F, both), both), vec![Action::Fullscreen]);
    assert_eq!(fires(key(Key::F, CMD), CMD), vec![Action::Find]);
    assert_eq!(Hotkeys::defaults().text(Action::Fullscreen), "⌃⌘F");
    // the release follows, even when the modifiers were let go first
    let mut held = Held::default();
    let mut raw = RawInput { events: vec![key(Key::F, both)], ..Default::default() };
    translate(&mut raw, false, &mut held);
    let up = Event::Key { key: Key::F, physical_key: None, pressed: false, repeat: false, modifiers: NONE };
    raw.events = vec![up];
    translate(&mut raw, false, &mut held);
    assert!(matches!(raw.events[0], Event::Key { key: Key::F11, pressed: false, .. }));
    assert!(!held.full_screen);
}

/// The default keys that moved, and that the Windows ones still answer.
#[test]
fn mac_defaults_and_their_windows_aliases() {
    let h = Hotkeys::defaults();
    for (a, shown, windows, m) in [
        (Action::GoStart, "⌘←", Key::Home, NONE),
        (Action::GoEnd, "⌘→", Key::End, NONE),
        (Action::RippleDelete, "⇧⌫", Key::Delete, NONE),
        (Action::RippleDeleteInOut, "⇧⌘⌫", Key::Delete, shift(CMD)),
        (Action::PlayToOut, "⌥Space", Key::Space, CONTROL),
        (Action::QuickExport, "⌘⏎", Key::M, CONTROL),
        (Action::CheatSheet, "⌘/", Key::F1, NONE),
    ] {
        assert_eq!(h.text(a), shown);
        assert_eq!(fires(key(windows, m), m), vec![a], "{a:?} from {windows:?}");
        let d = a.default_shortcut().unwrap();
        assert_eq!(fires(key(d.logical_key, d.modifiers), d.modifiers), vec![a]);
    }
    // the delete key lifts, ⌦ closes the gap
    assert_eq!(fires(key(Key::Backspace, NONE), NONE), vec![Action::Delete]);
    assert_eq!(h.text(Action::Delete), "⌫");
    // an alias steps aside for a binding of the user's, and goes when the action is unbound or moved
    let ctx = context();
    let poll = |h: &Hotkeys| {
        let mut got = vec![];
        let _ = ctx.run(RawInput { events: vec![key(Key::Home, NONE)], ..Default::default() }, |ctx| got = h.poll(ctx));
        got
    };
    let mut h = Hotkeys::defaults();
    h.set(Action::Save, Hotkeys::parse("Home"));
    assert_eq!(poll(&h), vec![Action::Save]);
    let mut h = Hotkeys::defaults();
    h.set(Action::GoStart, None);
    assert_eq!(poll(&h), vec![]);
}

/// A keymap saved on Windows loads: its chords win over the Mac defaults, and a default left alone stays.
#[test]
fn a_windows_keymap_loads() {
    let mut s = crate::settings::Settings::default();
    s.hotkeys.insert("split".into(), "Ctrl+Left".into());
    s.hotkeys.insert("command_palette".into(), "Ctrl+Space".into());
    let h = Hotkeys::from_settings(&s);
    assert_eq!(h.chord(Action::Split), "Ctrl+Left");
    assert_eq!(h.get(Action::GoStart), None, "the Mac default yields to the user's own chord");
    assert_eq!(h.text(Action::CommandPalette), "⌃Space", "⌘Space is Spotlight's");
    let mut back = crate::settings::Settings::default();
    h.to_settings(&mut back);
    assert_eq!(back.hotkeys.get("split").map(String::as_str), Some("Ctrl+Left"), "stored as on Windows");
}

/// A frame with a focused text field, then `ev`: what the field holds and where its cursor is.
fn typed(start: &str, ev: Vec<Event>, m: Modifiers) -> (String, usize) {
    let ctx = context();
    // (the operating system decides which editing keys egui uses)
    ctx.set_os(egui::os::OperatingSystem::Mac);
    let (id, mut text, mut at) = (egui::Id::new("field"), start.to_string(), 0);
    let mut frame = |events: Vec<Event>, m: Modifiers, first: bool| {
        let raw = RawInput { modifiers: m, events, ..Default::default() };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut out = egui::TextEdit::multiline(&mut text).id(id).show(ui);
                if first {
                    out.response.request_focus();
                    out.state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(start.len()))));
                    out.state.clone().store(ui.ctx(), id);
                }
                at = egui::TextEdit::load_state(ui.ctx(), id).and_then(|s| s.cursor.char_range()).map_or(0, |r| r.primary.index);
            });
        });
    };
    frame(vec![], NONE, true);
    frame(vec![], NONE, false);
    frame(ev, m, false);
    (text, at)
}

/// Text fields keep the Mac's own editing keys: ⌘← line start, ⌥← a word, ⌘⌫ to the line start, ⌘Z, ⌘A, and
/// the Emacs keys on real Control. Folded, ⌘← would move a word and ⌘B / ⌘K would edit.
#[test]
fn text_fields_keep_the_macs_keys() {
    let s = "one two three";
    assert_eq!(typed(s, vec![key(Key::ArrowLeft, CMD)], CMD).1, 0);
    assert_eq!(typed(s, vec![key(Key::ArrowLeft, alt(NONE))], alt(NONE)).1, 8);
    assert_eq!(typed(s, vec![key(Key::A, CONTROL)], CONTROL).1, 0, "⌃A: line start");
    assert_eq!(typed(s, vec![key(Key::B, CMD)], CMD).1, s.len(), "⌘B is not ⌃B");
    assert_eq!(typed(s, vec![key(Key::ArrowLeft, CMD), key(Key::K, CMD)], CMD).0, s, "⌘K is not ⌃K");
    assert_eq!(typed(s, vec![key(Key::Backspace, CMD)], CMD).0, "");
    assert_eq!(typed(s, vec![key(Key::Backspace, alt(NONE))], alt(NONE)).0, "one two ");
    assert_eq!(typed(s, vec![key(Key::A, CMD), Event::Paste("new".into())], CMD).0, "new");
    // a dead key or an input method arrives as text and IME events, which pass untouched
    assert_eq!(typed("caf", vec![Event::Text("é".into())], NONE).0, "café");
    let ime = |e| Event::Ime(e);
    let commit = vec![ime(egui::ImeEvent::Enabled), ime(egui::ImeEvent::Preedit("´".into())), ime(egui::ImeEvent::Commit("é".into()))];
    assert_eq!(typed("caf", commit, NONE).0, "café");
    // ⌘Z undoes the field's own typing: undo needs a pause to make its steps, so only that it is no letter
    assert_eq!(typed(s, vec![key(Key::Z, CMD)], CMD).0, s);
}

/// Control+click is a right click, whole press, in every window; ⌘+click is the app's Ctrl+click.
#[test]
fn control_click_is_a_right_click() {
    let ctx = context();
    let at = pos2(20.0, 20.0);
    let button = |pressed, modifiers| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers };
    let run = |events: Vec<Event>, m: Modifiers| {
        let mut got = (false, false, NONE);
        let raw = RawInput { modifiers: m, events, screen_rect: Some(egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 200.0))), ..Default::default() };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let r = ui.interact(ui.max_rect(), egui::Id::new("area"), egui::Sense::click());
                got = (r.clicked(), r.secondary_clicked(), ui.input(|i| i.modifiers));
            });
        });
        got
    };
    run(vec![Event::PointerMoved(at)], NONE);
    let (_, _, m) = run(vec![button(true, CONTROL)], CONTROL);
    assert_eq!(m, NONE, "and it selects nothing: no modifier is left on it");
    // Control is let go before the button
    assert_eq!(run(vec![button(false, NONE)], NONE).1, true);
    run(vec![button(true, CMD)], CMD);
    let (left, right, m) = run(vec![button(false, CMD)], CMD);
    assert!(left && !right && m.ctrl && m.command);
}

/// ⌘+wheel zooms; a wheel that macOS sped up to 40 lines a notch does not leap.
#[test]
fn a_zooming_wheel_is_capped() {
    let zoom = |unit, delta, m| {
        let ctx = context();
        let mut z = 1.0;
        for k in 0..60 {
            let events = if k == 0 { vec![Event::MouseWheel { unit, delta, modifiers: m }] } else { vec![] };
            let raw = RawInput { modifiers: m, events, time: Some(k as f64 / 60.0), ..Default::default() };
            let _ = ctx.run(raw, |ctx| z *= ctx.input(|i| i.zoom_delta()));
        }
        z
    };
    let z = zoom(MouseWheelUnit::Line, vec2(0.0, 40.0), CMD);
    assert!(z > 1.2 && z < 2.0, "{z}");
    assert_eq!(zoom(MouseWheelUnit::Line, vec2(0.0, 40.0), NONE), 1.0);
    assert!(zoom(MouseWheelUnit::Point, vec2(0.0, 40.0), CMD) > 1.0);
}

/// Fingers and a wheel are told apart by the phases only fingers have, and a wheel that zooms on its own moves one
/// to three lines a notch whatever macOS made of it.
#[test]
fn fingers_are_not_a_wheel() {
    assert!(is_touch(true, true, false), "fingers");
    assert!(is_touch(true, false, true), "their momentum");
    assert!(!is_touch(false, false, false), "a wheel");
    assert!(!is_touch(true, false, false), "a wheel with a fine scale");
    let notch = |y: f32, modifiers| {
        let mut e = Event::MouseWheel { unit: MouseWheelUnit::Line, delta: vec2(0.0, y), modifiers };
        one_notch(&mut e);
        let Event::MouseWheel { delta, .. } = e else { unreachable!() };
        delta.y
    };
    assert_eq!((notch(0.1, NONE), notch(-40.0, NONE), notch(2.0, NONE), notch(0.0, NONE)), (1.0, -3.0, 2.0, 0.0));
    assert_eq!(notch(0.1, Modifiers::ALT), 0.1);
}

/// Momentum never zooms and never follows a zoom, but goes on after a plain scroll.
#[test]
fn momentum_is_for_plain_scrolling() {
    let mut spent = false;
    assert!(keep_scroll(false, false, false, &mut spent), "fingers");
    assert!(keep_scroll(true, false, false, &mut spent), "momentum");
    assert!(!keep_scroll(true, false, true, &mut spent), "⌘ pressed while it coasts");
    assert!(keep_scroll(false, false, true, &mut spent), "⌘ + fingers");
    assert!(keep_scroll(false, true, false, &mut spent), "lifted, with ⌘ let go at the same moment");
    assert!(!keep_scroll(true, false, false, &mut spent), "its momentum");
    assert!(keep_scroll(false, false, false, &mut spent));
    assert!(keep_scroll(true, false, false, &mut spent));
}

/// Real NSEvents through the monitor's own function: a scroll with momentum, and ⌘V down and up.
#[test]
fn ns_events_are_read() {
    use objc2_core_graphics::{CGEvent, CGEventField, CGEventFlags, CGScrollEventUnit};
    let scroll = |momentum: i64, flags: CGEventFlags| {
        let e = CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 2, 10, 0, 0).unwrap();
        CGEvent::set_integer_value_field(Some(&e), CGEventField::ScrollWheelEventIsContinuous, 1);
        CGEvent::set_integer_value_field(Some(&e), CGEventField::ScrollWheelEventMomentumPhase, momentum);
        CGEvent::set_flags(Some(&e), flags);
        NSEvent::eventWithCGEvent(&e).unwrap()
    };
    let mut spent = false;
    let none = CGEventFlags::empty();
    assert!(on_event(&scroll(0, CGEventFlags::MaskCommand), &mut spent));
    assert!(spent);
    assert!(!on_event(&scroll(2, none), &mut spent), "momentum of a zoom is dropped");
    assert!(on_event(&scroll(0, none), &mut spent));
    assert!(on_event(&scroll(2, none), &mut spent));
    let v = |down: bool, flags| {
        let e = CGEvent::new_keyboard_event(None, 9, down).unwrap(); // kVK_ANSI_V
        CGEvent::set_flags(Some(&e), flags);
        NSEvent::eventWithCGEvent(&e).unwrap()
    };
    // (this machine's layout decides which letter key 9 is: only a "v" can be tested)
    if v(true, none).charactersIgnoringModifiers().is_some_and(|s| s.to_string() == "v") {
        on_event(&v(true, none), &mut spent);
        assert!(!paste_down(), "a bare V");
        on_event(&v(true, CGEventFlags::MaskCommand | CGEventFlags::MaskAlternate), &mut spent);
        assert!(!paste_down(), "⌥⌘V pastes attributes");
        on_event(&v(true, CGEventFlags::MaskCommand), &mut spent);
        assert!(paste_down());
        on_event(&v(false, CGEventFlags::MaskCommand), &mut spent);
        assert!(paste_down(), "a tap is seen for a moment longer");
        std::thread::sleep(std::time::Duration::from_millis(140));
        assert!(!paste_down());
    }
}

/// A swipe keeps the direction it began with, so a graph does not pan and zoom by turns.
#[test]
fn a_swipe_has_one_direction() {
    let ctx = Context::default();
    let at = |t: f64, d: Vec2| {
        let mut got = Vec2::ZERO;
        let _ = ctx.run(RawInput { time: Some(t), ..Default::default() }, |ctx| got = one_axis(ctx, d));
        got
    };
    assert_eq!(at(0.0, vec2(9.0, 2.0)), vec2(9.0, 0.0));
    assert_eq!(at(0.02, vec2(3.0, 8.0)), vec2(3.0, 0.0), "still the same swipe");
    assert_eq!(at(0.04, Vec2::ZERO), Vec2::ZERO);
    assert_eq!(at(1.0, vec2(3.0, 8.0)).x, 0.0, "a new one");
}

#[test]
fn chords_are_written_as_mac_menus_do() {
    let s = |t: &str| Hotkeys::show(&Hotkeys::parse(t).unwrap());
    for (t, want) in [
        ("Ctrl+Shift+Alt+Z", "⌥⇧⌘Z"),
        ("Alt+1", "⌥1"),
        ("Ctrl+Tab", "⌃⇥"),
        ("Ctrl+Shift+Tab", "⌃⇧⇥"),
        ("Ctrl+Space", "⌃Space"),
        ("Ctrl+Shift+Space", "⇧⌘Space"),
        ("Ctrl+M", "⌃M"),
        ("Ctrl+Shift+M", "⇧⌘M"),
        ("Backspace", "⌫"),
        ("Shift+Delete", "⇧⌦"),
        ("Enter", "⏎"),
        ("Escape", "⎋"),
        ("Shift+Up", "⇧↑"),
        ("OpenBracket", "["),
        ("Ctrl+Minus", "⌘-"),
        ("Quote", "'"),
        ("Backtick", "`"),
        ("F10", "F10"),
    ] {
        assert_eq!(s(t), want, "{t}");
    }
    let quit = RESERVED.iter().find(|r| r.2 == Key::Q).unwrap();
    assert_eq!(Hotkeys::show(&KeyboardShortcut::new(quit.1, quit.2)), "⌘Q", "the system's own row has the real ⌘");
}

/// Only signs the fonts area guarantees, in every default and every text.
#[test]
fn only_known_signs_are_used() {
    let h = Hotkeys::defaults();
    for &a in Action::ALL {
        let t = h.text(a);
        assert!(t.chars().all(|c| c.is_ascii() || "⌃⌥⇧⌘⌫⌦⏎⇥⎋←→↑↓".contains(c)), "{a:?}: {t}");
        assert!(!t.contains("Ctrl") && !t.contains('+') || t == "⌘+", "{a:?}: {t}");
    }
}

#[test]
fn texts_name_the_macs_keys() {
    for (s, want) in [
        ("Save (Ctrl+S while editing)", "Save (⌘S while editing)"),
        ("Zoom in (Ctrl+wheel)", "Zoom in (⌘-scroll)"),
        ("Previous (Ctrl+Left)", "Previous (⌘←)"),
        ("Move up (Alt+Up)", "Move up (⌥↑)"),
        ("Alt+Enter", "⌥⏎"),
        ("Ctrl+Alt+drag clip", "⌥⌘-drag clip"),
        ("Shift+click clip", "⇧-click clip"),
        ("Ctrl+Shift: add with audio visualizer", "⇧⌘: add with audio visualizer"),
        ("Ctrl+Space: suggestions · Tab: accept", "⌃Space: suggestions · Tab: accept"),
        ("Drag points · double-click adds · Del removes", "Drag points · double-click adds · ⌫ removes"),
        ("(hold Alt to drag freely)", "(hold Option to drag freely)"),
        ("Copy (Ctrl+Alt+C) first", "Copy (⌥⌘C) first"),
        ("every panel is in Window and Ctrl+P, and stays", "every panel is in Window and ⌘P, and stays"),
        ("F11", "⌃⌘F"),
        ("F2", "F2"),
        ("Esc", "⎋"),
        ("Enter", "⏎"),
        ("drag clip edge", "drag clip edge"),
        ("Alternative Delight", "Alternative Delight"),
        ("C++ and 日本語 Ctrl+K", "C++ and 日本語 ⌘K"),
    ] {
        assert_eq!(words(s), want);
    }
    let a = words_static("Zoom in (Ctrl+wheel)");
    assert!(std::ptr::eq(a, words_static("Zoom in (Ctrl+wheel)")), "made once");
    for (w, t) in WHOLE {
        assert!(!t.contains("Ctrl") && !t.contains("Alt"), "{w}");
    }
}

/// No drawn text still says "Ctrl+" or "Alt+": every literal in the UI goes through `hotkeys::words` (or is for
/// agents, parsed, or stored). A new one that does not is found here.
#[test]
fn no_ui_text_names_the_windows_keys() {
    fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|e| e == "rs") {
                out.push(p);
            }
        }
    }
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    for d in ["ui", "player"] {
        walk(&src.join(d), &mut files);
    }
    let mut bad = Vec::new();
    for f in files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        // agents read the stored form; the sheet and the preset rows translate theirs on the way out
        if name.contains("test") || name.starts_with("tools_") && name != "tools_export.rs" || name == "cheatsheet.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap();
        let code = text.split("#[cfg(test)]\nmod tests").next().unwrap();
        for (n, l) in code.lines().enumerate() {
            let l = l.split("//").next().unwrap().trim();
            let ours = l.contains("hotkeys::words(") || l.contains("hint: \"") || l.starts_with("desc:") || l.starts_with("args:");
            if l.contains('"') && !ours && (l.contains("Ctrl+") || l.contains("Alt+")) {
                bad.push(format!("{name}:{}: {l}", n + 1));
            }
        }
    }
    // the stop key of a recording is typed in words (`rec_pill::parse_hotkey`), so its example is too; the
    // drawn browser's keys are the user's own text
    bad.retain(|b| !b.contains("Works in any app while recording") && !b.contains("\"browser_keys_text\""));
    assert!(bad.is_empty(), "wrap these in crate::hotkeys::words:\n{}", bad.join("\n"));
}

#[test]
fn a_shown_chord_is_found_by_its_words() {
    for q in ["cmd shift z", "ctrl+shift+z", "command+z", "⇧⌘z", "shift"] {
        assert!(search("⇧⌘Z", q), "{q}");
    }
    for q in ["", "alt", "cmd x"] {
        assert!(!search("⇧⌘Z", q), "{q}");
    }
    assert!(search("⌘-drag clip", "cmd drag") && search("⇧⌫", "shift delete"));
}

/// Settings ▸ Hotkeys refuses the system's chords; ⌥Space is free here (Windows has its window menu there).
#[test]
fn reserved_rows_are_the_macs() {
    let h = Hotkeys::defaults();
    for t in ["Ctrl+Q", "Ctrl+W", "Ctrl+M", "Ctrl+H", "Ctrl+Backtick"] {
        assert!(matches!(h.conflict_all(Hotkeys::parse(t).unwrap()), Some(crate::hotkeys::Claim::Fixed(_))), "{t}");
    }
    assert!(!RESERVED.iter().any(|r| r.0.contains("Windows")));
}

/// The delete key removes what a pane has selected, as ⌦ does, and is used up by it: the timeline's own late
/// pass sees no second press. With a modifier it is something else.
#[test]
fn the_delete_key_deletes_in_panes() {
    for (k, m, want) in [(Key::Backspace, NONE, true), (Key::Delete, NONE, true), (Key::Backspace, CMD, false)] {
        let (ctx, h) = (context(), Hotkeys::defaults());
        let (mut took, mut late) = (false, vec![]);
        let _ = ctx.run(RawInput { modifiers: m, events: vec![key(k, m)], ..Default::default() }, |ctx| {
            took = ctx.input_mut(crate::hotkeys::take_delete);
            late = h.poll_late(ctx);
        });
        assert_eq!(took, want, "{k:?} {m:?}");
        assert!(late.is_empty(), "{late:?}");
    }
    // the Library goes through its own key table
    let ctx = context();
    let mut lib = crate::ui::library::LibraryState::default();
    let mut left = true;
    let _ = ctx.run(RawInput { events: vec![key(Key::Backspace, NONE)], ..Default::default() }, |ctx| {
        crate::ui::library::keyboard(&mut lib, ctx);
        left = ctx.input(|i| i.key_pressed(Key::Backspace) && i.events.iter().any(|e| matches!(e, Event::Key { .. })));
    });
    assert!(!left, "taken before it could lift the timeline's clips");
}

/// The review's UI-1: once Tab reached a button or a slider, the Command shortcuts still work; the keys the widget
/// takes stay with it, and a text box keeps all of them.
#[test]
fn command_shortcuts_work_after_tab() {
    let (mut v, mut text) = (0.5, String::new());
    let mut button = |ui: &mut egui::Ui| ui.button("a");
    let mut slider = |ui: &mut egui::Ui| ui.add(egui::Slider::new(&mut v, 0.0..=1.0).show_value(false));
    let mut field = |ui: &mut egui::Ui| ui.text_edit_singleline(&mut text);
    let widgets: [(&mut dyn FnMut(&mut egui::Ui) -> egui::Response, bool); 3] = [(&mut button, true), (&mut slider, true), (&mut field, false)];
    for (widget, works) in widgets {
        let (ctx, h) = (context(), Hotkeys::defaults());
        let mut frame = |ev: Event, m: Modifiers| {
            let (mut got, mut focus) = (vec![], false);
            let _ = ctx.run(RawInput { modifiers: m, events: vec![ev], ..Default::default() }, |ctx| {
                got = h.poll(ctx);
                focus = egui::CentralPanel::default().show(ctx, |ui| widget(ui).has_focus()).inner;
                got.extend(h.poll_late(ctx));
            });
            (got, focus)
        };
        assert!(frame(key(Key::Tab, NONE), NONE).1, "Tab focuses it");
        for (k, a) in [(Key::S, Action::Save), (Key::Z, Action::Undo), (Key::D, Action::DuplicateClips), (Key::ArrowRight, Action::GoEnd)] {
            assert_eq!(frame(key(k, CMD), CMD), (if works { vec![a] } else { vec![] }, true), "{k:?}");
        }
        assert_eq!(frame(key(Key::Space, NONE), NONE), (vec![], true));
    }
}

/// A popped-out window (eframe runs it with its own input, past `raw_input_hook`) folds too, and a text field
/// that has the keyboard in one window does not change what another's keys mean.
#[test]
fn every_window_is_covered() {
    let ctx = context();
    let (main, other) = (ViewportId::ROOT, ViewportId::from_hash_of("popped"));
    let mut text = String::new();
    let mut frame = |id: ViewportId, ev: Vec<Event>, field: bool| {
        let mut raw = RawInput { viewport_id: id, events: ev, modifiers: CMD, ..Default::default() };
        raw.viewports.insert(id, Default::default());
        let mut ctrl = None;
        let _ = ctx.run(raw, |ctx| {
            ctrl = ctx.input(|i| i.events.iter().find_map(|e| if let Event::Key { modifiers, .. } = e { Some(modifiers.ctrl) } else { None }));
            if field {
                egui::CentralPanel::default().show(ctx, |ui| ui.text_edit_singleline(&mut text).request_focus());
            }
        });
        ctrl
    };
    frame(main, vec![], true);
    assert_eq!(frame(main, vec![key(Key::B, CMD)], true), Some(false), "typing: the Mac's own key");
    assert_eq!(frame(other, vec![key(Key::B, CMD)], false), Some(true));
}

/// Pinch and ⌘-scroll zoom a viewer; two fingers move the picture once it is larger than the view.
#[test]
fn two_fingers_pan_a_zoomed_viewer() {
    let ctx = context();
    let at = pos2(50.0, 50.0);
    let mut view = (1.0, Vec2::ZERO);
    let mut frame = |t: f64, ev: Vec<Event>, view: &mut (f32, Vec2)| {
        let raw = RawInput { time: Some(t), events: ev, screen_rect: Some(egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 200.0))), ..Default::default() };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let r = ui.interact(ui.max_rect(), egui::Id::new("viewer"), egui::Sense::click_and_drag());
                crate::ui::preview::zoom_pan(ui, &r, view);
            });
        });
    };
    let swipe = || vec![Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(5.0, -3.0), modifiers: NONE }];
    frame(0.0, vec![Event::PointerMoved(at)], &mut view);
    frame(0.1, swipe(), &mut view);
    assert_eq!(view, (1.0, Vec2::ZERO), "a picture that fits stays put");
    frame(0.2, vec![Event::Zoom(2.0)], &mut view);
    assert_eq!(view.0, 2.0);
    frame(0.3, swipe(), &mut view);
    assert_eq!(view.1, vec2(5.0, -3.0));
}

/// A popped-out pane's pass runs inside the main window's: it must not take the note that the wheel zooms there.
#[test]
fn a_notch_counts_with_a_pane_popped_out() {
    use eframe::egui;
    for popped in [false, true] {
        let ctx = context();
        ctx.set_embed_viewports(false);
        Context::set_immediate_viewport_renderer(|ctx, v| {
            let mut cb = v.viewport_ui_cb;
            let mut raw = RawInput { viewport_id: v.ids.this, ..Default::default() };
            raw.viewports.insert(v.ids.this, Default::default());
            let _ = ctx.run(raw, |ctx| cb(ctx));
        });
        let mut seen = 0.0;
        for i in 0..4 {
            let notch = Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0.0, 0.1), modifiers: NONE };
            let mut raw = RawInput { events: if i == 3 { vec![notch] } else { vec![] }, ..Default::default() };
            raw.viewports.insert(egui::ViewportId::ROOT, Default::default());
            let _ = ctx.run(raw, |ctx| {
                ctx.input(|i| i.raw.events.iter().for_each(|e| if let Event::MouseWheel { delta, .. } = e { seen = delta.y }));
                wheel_zooms_here(ctx, true);
                if popped {
                    ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("p"), egui::ViewportBuilder::default(), |ctx, _| {
                        egui::CentralPanel::default().show(ctx, |_| {});
                    });
                }
            });
        }
        assert_eq!(seen, 1.0, "popped out: {popped}");
    }
}
