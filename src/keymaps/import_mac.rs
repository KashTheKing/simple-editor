//! `import`'s Mac half: where Premiere, Resolve and CapCut keep their files here, what a Mac `.kys` looks like,
//! and Final Cut Pro (and the apps that share its format) `.commandset` files.
//!
//! A Mac `.kys` differs from what `import::premiere_kys` reads: `<platform>macintosh</platform>`, Command is
//! `<modifier.command>` and Option `<modifier.opt>` (`<modifier.ctrl>` is the real Control), and the keys that
//! print nothing have Adobe's own numbers, not Windows'. (Checked against exported files of both systems.)

use super::import::{leaves, premiere_key, push_key, symbol_key, App, Plan};
use eframe::egui::{Key, KeyboardShortcut, Modifiers};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSPropertyListMutabilityOptions, NSPropertyListSerialization, NSString};
use std::path::{Path, PathBuf};

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

fn dir(p: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path())
}

fn newest(paths: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    paths.max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
}

fn has_ext(p: &Path, ext: &str) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

// ---------------------------------------------------------------- where

fn premiere_dir(home: &Path) -> PathBuf {
    home.join("Documents/Adobe/Premiere Pro")
}

/// (newest .kys, newest prefs file) in `~/Documents/Adobe/Premiere Pro/<ver>/Profile-*/`, keys in its `Mac`.
pub(super) fn premiere_files() -> (Option<PathBuf>, Option<PathBuf>) {
    premiere_files_in(&home())
}
fn premiere_files_in(home: &Path) -> (Option<PathBuf>, Option<PathBuf>) {
    let profiles: Vec<PathBuf> = dir(&premiere_dir(home))
        .flat_map(|v| dir(&v))
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("Profile-")))
        .collect();
    let kys = newest(profiles.iter().flat_map(|p| dir(&p.join("Mac"))).filter(|p| has_ext(p, "kys")));
    let prefs = newest(profiles.iter().map(|p| p.join("Adobe Premiere Pro Prefs")).filter(|p| p.is_file()));
    (kys, prefs)
}

pub(super) fn resolve_dir() -> PathBuf {
    home().join("Library/Preferences/Blackmagic Design/DaVinci Resolve")
}

fn command_sets(home: &Path) -> PathBuf {
    home.join("Library/Application Support/Final Cut Pro/Command Sets")
}

/// Is the app here? Its settings folder, or the app itself (Resolve and Final Cut make theirs late).
pub fn installed(app: App) -> bool {
    let in_apps = |n: &str| Path::new("/Applications").join(n).exists() || home().join("Applications").join(n).exists();
    match app {
        App::Premiere => premiere_dir(&home()).is_dir(),
        App::Resolve => resolve_dir().is_dir() || in_apps("DaVinci Resolve"),
        App::CapCut => home().join("Movies/CapCut/User Data").is_dir() || in_apps("CapCut.app"),
        App::FinalCut => command_sets(&home()).is_dir() || in_apps("Final Cut Pro.app"),
    }
}

// ---------------------------------------------------------------- Premiere

/// The names today's Premiere writes for the commands `import::PREMIERE` knows by other names, and a few more.
const PREMIERE: &[(&str, &str)] = &[
    ("cmd.file.new.project", "new_project"),
    ("cmd.file.openproject", "open_project"),
    ("cmd.file.save", "save"),
    ("cmd.file.saveas", "save_project_as"),
    ("cmd.file.import", "import"),
    ("cmd.file.export.movie", "export"),
    ("cmd.file.export.media", "export"),
    ("cmd.edit.undo", "undo"),
    ("cmd.edit.redo", "redo"),
    ("cmd.edit.cut", "cut_clips"),
    ("cmd.edit.copy", "copy_clips"),
    ("cmd.edit.paste", "paste_clips"),
    ("cmd.edit.pasteinsert", "paste_insert"),
    ("cmd.edit.pasteattributes", "paste_attrs"),
    ("cmd.edit.duplicate", "duplicate"),
    ("cmd.edit.selectall", "select_all"),
    ("cmd.edit.deselectall", "deselect"),
    ("cmd.edit.clear", "delete"),
    ("cmd.edit.rippledelete", "ripple_delete"),
    ("cmd.timeline.ripple.delete", "ripple_delete"),
    ("cmd.sequence.razorateditline", "split"),
    ("cmd.clip.addedit", "split"),
    ("cmd.clip.linkaudioandvideo", "link"),
    ("cmd.clip.enable", "toggle_enabled"),
    ("cmd.clip.speed", "retime"),
    ("cmd.clip.nestify", "nest"),
    ("cmd.transport.toggleplay", "play_pause"),
    ("cmd.transport.shuttle.stop", "stop"),
    ("cmd.transport.shuttle.left", "shuttle_back"),
    ("cmd.transport.shuttle.right", "shuttle_fwd"),
    ("cmd.transport.step.back", "step_back"),
    ("cmd.transport.step.forward", "step_fwd"),
    ("cmd.tlnav.prev.edit", "prev_cut"),
    ("cmd.tlnav.next.edit", "next_cut"),
    ("cmd.common.setin", "mark_in"),
    ("cmd.common.setout", "mark_out"),
    ("cmd.set.marker", "add_marker"),
    ("cmd.marker.gotomarker.next", "next_marker"),
    ("cmd.marker.gotomarker.previous", "prev_marker"),
    ("cmd.sequence.snap", "snap"),
    ("cmd.sequence.applydefaultvideotransition", "add_last_transition"),
    ("cmd.zoom.in", "zoom_in"),
    ("cmd.zoom.out", "zoom_out"),
    ("cmd.tlnav.zoomto.sequence", "zoom_fit"),
    ("cmd.tlnav.select.clip.at.playhead", "select_at_playhead"),
    ("cmd.edit.preferences.general", "settings"),
];

/// Adobe's numbers for the keys that print nothing (the ones seen in exported files).
fn adobe_key(vk: u64) -> Option<Key> {
    Some(match vk {
        1 => Key::Space,
        2 => Key::Backspace,
        3 => Key::Tab,
        4 => Key::Enter,
        35 => Key::Delete,
        36 => Key::Home,
        37 => Key::End,
        38 => Key::PageUp,
        39 => Key::PageDown,
        42 => Key::ArrowLeft,
        43 => Key::ArrowRight,
        44 => Key::ArrowUp,
        45 => Key::ArrowDown,
        vk if vk & 0x8000_0000 != 0 => {
            // a printed character; the ones `premiere_key` takes for Windows codes go first
            let c = char::from_u32((vk & 0xFFFF) as u32)?;
            return if c == '\'' { Some(Key::Quote) } else { symbol_key(c.to_ascii_uppercase()).or_else(|| premiere_key(vk)) };
        }
        _ => return None,
    })
}

/// Read a `.kys` that says which system wrote it (every real one does). False: not one, `import` reads it.
pub(super) fn premiere_kys(plan: &mut Plan, xml: &str) -> bool {
    let leaves = leaves(xml);
    let Some((_, platform)) = leaves.iter().find(|(t, _)| *t == "platform") else { return false };
    let mac = *platform == "macintosh";
    // the parts of an item come in any order: collect them until the next item starts
    let (mut name, mut vk, mut m, mut control) = ("", None, Modifiers::NONE, false);
    let mut flush = |name: &str, vk: Option<u64>, m: Modifiers, control: bool| {
        let Some(vk) = vk.filter(|_| !name.is_empty()) else { return };
        if control {
            return skip_control(plan, name, PREMIERE);
        }
        push_key(plan, name, adobe_key(vk).map(|k| KeyboardShortcut::new(m, k)), PREMIERE);
    };
    for (tag, v) in leaves {
        let on = v == "true";
        match tag {
            "commandname" => {
                flush(name, vk, m, control);
                (name, vk, m, control) = (v, None, Modifiers::NONE, false);
            }
            "virtualkey" => vk = v.parse().ok(),
            "modifier.command" if on => m = m.plus(Modifiers::CTRL),
            "modifier.ctrl" if on && mac => control = true,
            "modifier.ctrl" if on => m = m.plus(Modifiers::CTRL),
            "modifier.shift" if on => m = m.plus(Modifiers::SHIFT),
            "modifier.alt" | "modifier.opt" if on => m = m.plus(Modifiers::ALT),
            _ => {}
        }
    }
    flush(name, vk, m, control);
    true
}

/// A chord on the real Control key: here Control does what Command does, so it would fight with that one.
fn skip_control(plan: &mut Plan, their: &str, table: &[(&str, &str)]) {
    if table.iter().any(|(t, _)| *t == their) {
        plan.skipped.push(format!("{their}: uses the Control key, which works as ⌘ here"));
    } else {
        push_key(plan, their, None, table);
    }
}

// ---------------------------------------------------------------- Final Cut Pro

/// Final Cut command → our action id. Its Delete closes the gap and "Replace with Gap" leaves one.
const FINAL_CUT: &[(&str, &str)] = &[
    ("NewProject", "new_project"),
    ("OpenLibrary", "open_project"),
    ("Import", "import"),
    ("ShareDefaultDestination", "export"),
    ("ShowPreferences", "settings"),
    ("UndoChanges", "undo"),
    ("RedoChanges", "redo"),
    ("Cut", "cut_clips"),
    ("Copy", "copy_clips"),
    ("Paste", "paste_clips"),
    ("CopyAttributes", "copy_attrs"),
    ("PasteSomeAttributes", "paste_attrs"),
    ("Duplicate", "duplicate"),
    ("SelectAll", "select_all"),
    ("DeselectAll", "deselect"),
    ("Delete", "ripple_delete"),
    ("ReplaceWithGap", "delete"),
    ("Find", "find"),
    ("BladeAtPlayhead", "split"),
    ("EnableOrDisableEdit", "toggle_enabled"),
    ("RetimeCustomSpeed", "retime"),
    ("FreezeFrame", "freeze"),
    ("CreateCompoundClip", "nest"),
    ("AddTransition", "add_last_transition"),
    ("AddBasicTitle", "add_text"),
    ("AddMarker", "add_marker"),
    ("NextMarker", "next_marker"),
    ("PreviousMarker", "prev_marker"),
    ("SetSelectionStart", "mark_in"),
    ("SetSelectionEnd", "mark_out"),
    ("ClearSelection", "clear_in_out"),
    ("GotoIn", "go_to_in"),
    ("GotoOut", "go_to_out"),
    ("PlayPause", "play_pause"),
    ("Stop", "stop"),
    ("PlayAroundCurrentFrame", "play_around"),
    ("PlayToOut", "play_to_out"),
    ("PlaySelected", "play_in_out"),
    ("PlayFullscreen", "fullscreen"),
    ("JumpToNextFrame", "step_fwd"),
    ("JumpToPreviousFrame", "step_back"),
    ("JumpForward10Frames", "step_fwd_10"),
    ("JumpBackward10Frames", "step_back_10"),
    ("JumpToStart", "go_start"),
    ("JumpToEnd", "go_end"),
    ("NextEdit", "next_cut"),
    ("PreviousEdit", "prev_cut"),
    ("NextKeyframe", "next_keyframe"),
    ("PreviousKeyframe", "prev_keyframe"),
    ("NudgeLeft", "nudge_left"),
    ("NudgeRight", "nudge_right"),
    ("NudgeLeftMany", "nudge_left_10"),
    ("NudgeRightMany", "nudge_right_10"),
    ("TrimStart", "trim_top"),
    ("TrimEnd", "trim_tail"),
    ("ExtendEdit", "extend_edit"),
    ("InsertMedia", "splice"),
    ("OverwriteWithSelectedMedia", "overwrite"),
    ("ToggleSnapping", "snap"),
    ("SelectClipAtPlayhead", "select_at_playhead"),
    ("ZoomIn", "zoom_in"),
    ("ZoomOut", "zoom_out"),
    ("ZoomToFit", "zoom_fit"),
    ("ToggleInspector", "toggle_inspector"),
    ("ToggleVideoScopes", "toggle_scopes"),
    ("SelectToolArrowOrRangeSelection", "tool_select"),
    ("SelectToolBlade", "tool_cut"),
    ("SelectToolHand", "tool_hand"),
    ("SelectToolZoom", "tool_zoom"),
];

/// `characterString`: the character, or AppKit's name of a key that prints none.
fn final_cut_key(s: &str) -> Option<Key> {
    Some(match s {
        "NSDeleteCharacter" => Key::Backspace,
        "NSDeleteFunctionKey" => Key::Delete,
        "NSTabCharacter" => Key::Tab,
        "NSCarriageReturnCharacter" | "NSEnterCharacter" => Key::Enter,
        "'" => Key::Quote,
        s => match s.strip_prefix("NS").and_then(|s| s.strip_suffix("FunctionKey")) {
            Some("LeftArrow") => Key::ArrowLeft,
            Some("RightArrow") => Key::ArrowRight,
            Some("UpArrow") => Key::ArrowUp,
            Some("DownArrow") => Key::ArrowDown,
            Some(k) => return Key::from_name(k), // Home, End, PageUp, PageDown, F1 ...
            None => return s.chars().next().filter(|_| s.chars().count() == 1).and_then(|c| symbol_key(c.to_ascii_uppercase())),
        },
    })
}

/// The `.commandset` at `path` as (command, its (key, modifiers) alternatives), by name. None: not one.
fn command_set(path: &Path) -> Option<Vec<(String, Vec<(String, String)>)>> {
    let bytes = std::fs::read(path).ok()?;
    let data = NSData::with_bytes(&bytes);
    // SAFETY: any bytes are fine (a bad list is an error), and no format is asked back.
    let list = unsafe {
        NSPropertyListSerialization::propertyListWithData_options_format_error(&data, NSPropertyListMutabilityOptions::empty(), std::ptr::null_mut())
    }
    .ok()?;
    let dict = list.downcast::<NSDictionary>().ok()?;
    let text = |d: &NSDictionary, k: &str| {
        d.objectForKey(&NSString::from_str(k)).and_then(|o| o.downcast::<NSString>().ok()).map(|s| s.to_string())
    };
    let one = |d: &NSDictionary| Some((text(d, "characterString")?, text(d, "modifiers").unwrap_or_default()));
    let mut out = Vec::new();
    let (keys, values) = dict.to_vecs();
    for (k, v) in keys.into_iter().zip(values) {
        let Ok(name) = k.downcast::<NSString>() else { continue };
        let alts: Vec<(String, String)> = match v.downcast::<NSDictionary>() {
            Ok(d) => one(&d).into_iter().collect(),
            Err(v) => match v.downcast::<NSArray>() {
                Ok(a) => a.to_vec().into_iter().filter_map(|o| o.downcast::<NSDictionary>().ok().and_then(|d| one(&d))).collect(),
                Err(_) => continue,
            },
        };
        if !alts.is_empty() {
            out.push((name.to_string(), alts));
        }
    }
    out.sort(); // a dictionary has no order of its own
    (!out.is_empty()).then_some(out)
}

fn final_cut(plan: &mut Plan, commands: Vec<(String, Vec<(String, String)>)>) {
    for (name, alts) in commands {
        let mut control = false;
        // the first way to press it that has a key and does without the real Control
        let chord = alts.iter().find_map(|(key, mods)| {
            let has = |w: &str| mods.split_whitespace().any(|m| m == w);
            if has("control") {
                control = true;
                return None;
            }
            let on = |w: &str, m: Modifiers| if has(w) { m } else { Modifiers::NONE };
            let m = on("command", Modifiers::CTRL).plus(on("shift", Modifiers::SHIFT)).plus(on("option", Modifiers::ALT));
            Some(KeyboardShortcut::new(m, final_cut_key(key)?))
        });
        match chord {
            None if control => skip_control(plan, &name, FINAL_CUT),
            None if alts.iter().all(|(k, _)| k.is_empty()) => {} // unbound there
            c => push_key(plan, &name, c, FINAL_CUT),
        }
    }
}

/// "Choose file…" on a `.commandset`.
pub(super) fn from_file(path: &Path) -> Option<Plan> {
    if !has_ext(path, "commandset") {
        return None;
    }
    let mut plan = Plan { app: Some(App::FinalCut), ..Default::default() };
    match command_set(path) {
        Some(c) => {
            plan.sources.push(path.to_path_buf());
            final_cut(&mut plan, c);
        }
        None => plan.notes.push(format!("{} isn't a command set.", path.display())),
    }
    Some(plan)
}

/// The newest command set made in Final Cut.
pub(super) fn detect_final_cut() -> Plan {
    let mine = newest(dir(&command_sets(&home())).filter(|p| has_ext(p, "commandset")));
    mine.and_then(|p| from_file(&p)).unwrap_or_else(|| Plan {
        app: Some(App::FinalCut),
        notes: vec!["No command set of your own found. In Final Cut Pro use Command Sets ▸ Export…, then Choose file…".into()],
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkeys::{Action, Hotkeys};

    fn chord(p: &Plan, a: Action) -> Option<String> {
        p.keys.iter().find(|(b, ..)| *b == a).map(|(_, k, _)| Hotkeys::format(k))
    }

    /// The layout of a real export: context, then items whose name comes first.
    fn kys(platform: &str, items: &[(&str, &str, u64)]) -> String {
        let mut s = format!("<?xml version=\"1.0\"?>\n<PremiereData Version=\"3\">\n<shortcuts Version=\"5\">\n<platform>{platform}</platform>\n<context.global Version=\"1\">\n<itemcount>{}</itemcount>\n", items.len());
        for (i, (name, mods, vk)) in items.iter().enumerate() {
            s += &format!("<item.{i} Version=\"1\">\n<commandname>{name}</commandname>\n");
            for m in ["shift", "alt", "opt", "ctrl", "command"] {
                s += &format!("<modifier.{m}>{}</modifier.{m}>\n", mods.split(' ').any(|x| x == m));
            }
            s += &format!("<virtualkey>{vk}</virtualkey>\n</item.{i}>\n");
        }
        s + "</context.global>\n</shortcuts>\n</PremiereData>"
    }

    const CH: u64 = 0x8000_0000;

    #[test]
    fn a_mac_kys_reads_command_option_and_adobes_key_numbers() {
        let xml = kys(
            "macintosh",
            &[
                ("cmd.sequence.razorateditline", "command", CH + 'K' as u64),
                ("cmd.edit.clear", "", 2),
                ("cmd.edit.rippledelete", "opt", 2),
                ("cmd.tlnav.prev.edit", "", 44),
                ("cmd.transport.step.back", "", 42),
                ("cmd.common.setin", "shift opt", CH + 'I' as u64),
                ("cmd.set.marker", "ctrl", CH + 'M' as u64),
                ("cmd.file.close", "command", CH + 'W' as u64),
                ("cmd.sequence.snap", "", CH + ';' as u64),
            ],
        );
        let mut p = Plan::default();
        assert!(premiere_kys(&mut p, &xml));
        assert_eq!(chord(&p, Action::Split).as_deref(), Some("Ctrl+K"));
        assert_eq!(chord(&p, Action::Delete).as_deref(), Some("Backspace"));
        assert_eq!(chord(&p, Action::RippleDelete).as_deref(), Some("Alt+Backspace"));
        assert_eq!(chord(&p, Action::PrevCut).as_deref(), Some("Up"));
        assert_eq!(chord(&p, Action::StepBack).as_deref(), Some("Left"));
        assert_eq!(chord(&p, Action::MarkIn).as_deref(), Some("Shift+Alt+I"));
        assert_eq!(chord(&p, Action::ToggleSnap).as_deref(), Some("Semicolon"));
        assert_eq!(chord(&p, Action::AddMarker), None, "real Control is ⌘ here");
        assert!(p.skipped.iter().any(|s| s.starts_with("cmd.set.marker: uses the Control key")), "{:?}", p.skipped);
        assert!(p.skipped.iter().any(|s| s.starts_with("cmd.file.close")));
    }

    #[test]
    fn a_windows_kys_reads_on_a_mac_too() {
        let mut p = Plan::default();
        assert!(premiere_kys(&mut p, &kys("windows", &[("cmd.edit.undo", "ctrl", CH + 'Z' as u64), ("cmd.edit.clear", "", 35)])));
        assert_eq!(chord(&p, Action::Undo).as_deref(), Some("Ctrl+Z"));
        assert_eq!(chord(&p, Action::Delete).as_deref(), Some("Delete"));
        assert!(!premiere_kys(&mut p, "<PremiereData><item.1><virtualkey>37</virtualkey></item.1></PremiereData>"));
    }

    #[test]
    fn premiere_files_are_in_the_mac_folder_of_a_profile() {
        let home = std::env::temp_dir().join(format!("se-premiere-{}", std::process::id()));
        let profile = home.join("Documents/Adobe/Premiere Pro/25.0/Profile-kash");
        std::fs::create_dir_all(profile.join("Mac")).unwrap();
        std::fs::create_dir_all(profile.join("Win")).unwrap();
        std::fs::write(profile.join("Mac/Mine.kys"), "x").unwrap();
        std::fs::write(profile.join("Win/Other.kys"), "x").unwrap();
        std::fs::write(profile.join("Adobe Premiere Pro Prefs"), "x").unwrap();
        let (k, prefs) = premiere_files_in(&home);
        assert_eq!(k, Some(profile.join("Mac/Mine.kys")));
        assert_eq!(prefs, Some(profile.join("Adobe Premiere Pro Prefs")));
        let _ = std::fs::remove_dir_all(home);
    }

    const SET: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>BladeAtPlayhead</key><dict><key>characterString</key><string>b</string><key>modifiers</key><string>command</string></dict>
<key>Delete</key><dict><key>characterString</key><string>NSDeleteCharacter</string><key>modifiers</key><string></string></dict>
<key>ReplaceWithGap</key><dict><key>characterString</key><string>NSDeleteFunctionKey</string><key>modifiers</key><string>function</string></dict>
<key>JumpBackward10Frames</key><dict><key>characterString</key><string>NSLeftArrowFunctionKey</string><key>modifiers</key><string>shift keypad function</string></dict>
<key>Stop</key><array>
<dict><key>characterString</key><string>k</string><key>modifiers</key><string>control</string></dict>
<dict><key>characterString</key><string>k</string><key>modifiers</key><string></string></dict></array>
<key>PasteSomeAttributes</key><dict><key>characterString</key><string>V</string><key>modifiers</key><string>command shift</string></dict>
<key>Minimize</key><dict><key>characterString</key><string>m</string><key>modifiers</key><string>command</string></dict>
<key>RetimeCustomSpeed</key><dict><key>characterString</key><string>r</string><key>modifiers</key><string>control option</string></dict>
<key>NextMarker</key><dict><key>characterString</key><string>'</string><key>modifiers</key><string></string></dict>
</dict></plist>"#;

    #[test]
    fn a_final_cut_command_set_maps() {
        let f = std::env::temp_dir().join(format!("se-{}.commandset", std::process::id()));
        std::fs::write(&f, SET).unwrap();
        let p = super::super::import::from_file(&f);
        let _ = std::fs::remove_file(&f);
        assert_eq!(p.app, Some(App::FinalCut));
        assert_eq!(chord(&p, Action::Split).as_deref(), Some("Ctrl+B"));
        assert_eq!(chord(&p, Action::RippleDelete).as_deref(), Some("Backspace"), "its delete closes the gap");
        assert_eq!(chord(&p, Action::Delete).as_deref(), Some("Delete"));
        assert_eq!(chord(&p, Action::StepBack10).as_deref(), Some("Shift+Left"));
        assert_eq!(chord(&p, Action::Stop).as_deref(), Some("K"), "the first way without Control");
        assert_eq!(chord(&p, Action::PasteAttributes).as_deref(), Some("Ctrl+Shift+V"));
        assert_eq!(chord(&p, Action::NextMarker).as_deref(), Some("Quote"));
        assert!(p.skipped.iter().any(|s| s.starts_with("RetimeCustomSpeed: uses the Control key")));
        assert!(p.skipped.iter().any(|s| s.starts_with("Minimize")));
        // and applying it leaves both deletes bound, swapped
        let (mut s, mut hk) = (crate::settings::Settings::default(), Hotkeys::defaults());
        super::super::import::apply(&p, &mut s, &mut hk);
        assert_eq!((hk.chord(Action::Delete), hk.chord(Action::RippleDelete)), ("Delete".into(), "Backspace".into()));
    }

    /// Every id in the two tables is one of ours.
    #[test]
    fn tables_name_real_actions() {
        for (their, id) in PREMIERE.iter().chain(FINAL_CUT) {
            assert!(Action::from_id(id).is_some(), "{their} -> {id}");
        }
    }

    /// Apple's own apps ship command sets in this format; when one is installed the reader must take it.
    #[test]
    fn a_shipped_command_set_reads() {
        for app in ["Compressor Creator Studio", "Compressor", "MainStage Creator Studio", "MainStage", "Final Cut Pro"] {
            let f = PathBuf::from(format!("/Applications/{app}.app/Contents/Resources/en.lproj/Default.commandset"));
            if f.is_file() {
                let p = from_file(&f).unwrap();
                assert!(p.notes.is_empty(), "{app}: {:?}", p.notes);
                assert!(p.keys.len() + p.skipped.len() > 20, "{app}: {p:?}");
            }
        }
    }
}
