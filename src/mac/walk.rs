//! `mac::probe`'s steps that work from the picture, as somebody does who only sees the window: a control is found
//! by the words painted on it, pressed where they are, and what must be on screen next is waited for. Events go into
//! egui's input of our own window; the user's mouse, keyboard and clipboard are never touched.
//!
//! A place is `<words>` or `<words> @ <landmark>`: of several texts with those words the one nearest the landmark,
//! rows first ("red-car.mp4 @ V1" is the clip on V1, not the Library's row). Words match as a full text, else as a
//! text's start, else inside one. Text under an opaque box (a menu over the pane) does not count.
//!
//! `see <place>` / `gone <place>` (waits up to `patience` seconds, 10 at first), `patience <s>`,
//! `tap|rtap|dtap <place>`, `beside <place>` (the text right of it: a form's value), `pull <place> => <dx> <dy>`,
//! `wheel <place> => <dy>` (dy < 0 scrolls down), `key <Cmd+Shift+Z>`,
//! `hold <Option> => <ms>` (a modifier alone), `type <text>` (key by key),
//! `answer <file>[|<file>]` (what the next open or save panel returns), `texts <file>` (every text and its place),
//! `copy <file> => <file>`.
//! A step that cannot be done writes FAIL and ends the run.

use eframe::egui::{self, epaint, Event, Key, Modifiers, PointerButton, Pos2, Rect, ViewportId};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Mutex;

pub struct Text {
    words: String,
    rect: Rect,
}

#[derive(Default)]
struct State {
    /// What each window drew last.
    seen: Vec<(ViewportId, Vec<Text>)>,
    /// The windows being drawn, inner last: a pass has no other sign of whose output it is.
    open: Vec<ViewportId>,
    /// One set of events per frame.
    todo: VecDeque<(ViewportId, Modifiers, Vec<Event>)>,
    /// A modifier held down alone, until then.
    held: Option<(Modifiers, std::time::Instant)>,
    answer: Option<Vec<PathBuf>>,
    on: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    f(STATE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default())
}

/// The files the next panel "chose" (`mac::dialogs`).
pub fn answer() -> Option<Vec<PathBuf>> {
    with(|s| s.answer.take())
}

/// Before egui reads this window's input.
pub fn input(raw: &mut egui::RawInput) {
    with(|s| {
        s.open.push(raw.viewport_id);
        if !s.on {
            return;
        }
        // the window is behind the user's own: it draws as the active one, and their pointer passing over it is not ours
        raw.focused = true;
        raw.events.retain(|e| !matches!(e, Event::PointerMoved(_) | Event::PointerGone | Event::PointerButton { .. } | Event::MouseWheel { .. } | Event::WindowFocused(_)));
        if s.todo.front().is_some_and(|t| t.0 == raw.viewport_id) {
            let (_, mods, events) = s.todo.pop_front().unwrap_or_default();
            raw.modifiers = mods;
            raw.events.extend(events);
        } else if let Some((mods, until)) = s.held {
            if std::time::Instant::now() < until {
                raw.modifiers = mods;
            } else {
                s.held = None;
            }
        }
    })
}

/// After a window is drawn, before it is painted.
pub fn output(out: &egui::FullOutput) {
    with(|s| {
        let Some(id) = s.open.pop().filter(|_| s.on) else { return };
        let mut texts = Vec::new();
        out.shapes.iter().for_each(|c| collect(&c.shape, c.clip_rect, &mut texts));
        s.seen.retain(|(v, _)| *v != id);
        s.seen.push((id, texts));
    })
}

fn collect(shape: &epaint::Shape, clip: Rect, out: &mut Vec<Text>) {
    match shape {
        epaint::Shape::Vec(v) => v.iter().for_each(|s| collect(s, clip, out)),
        epaint::Shape::Rect(r) if r.fill.a() == 255 => {
            let cover = r.rect.intersect(clip);
            out.retain(|t| !cover.contains(t.rect.center()));
        }
        epaint::Shape::Text(t) => {
            let rect = t.galley.rect.translate(t.pos.to_vec2()).intersect(clip);
            let words = t.galley.text().trim().to_string();
            if rect.is_positive() && !words.is_empty() {
                out.push(Text { words, rect });
            }
        }
        _ => {}
    }
}

/// The best text for `place` (see the top); of equals the one painted last, which is on top.
fn find<'a>(texts: &'a [Text], place: &str) -> Option<&'a Text> {
    let (words, by) = place.split_once(" @ ").map_or((place, None), |(w, b)| (w, Some(b)));
    let rank = |t: &Text| if t.words == words { 0 } else if t.words.starts_with(words) { 1 } else { 2 };
    let hits = || texts.iter().filter(|t| t.words.contains(words));
    let best = hits().map(rank).min()?;
    let hits = hits().filter(|t| rank(t) == best);
    let Some(by) = by else { return hits.last() };
    let to = find(texts, by)?.rect.center();
    let far = |t: &Text| (t.rect.center().y - to.y).abs() * 4.0 + (t.rect.center().x - to.x).abs();
    hits.min_by(|a, b| far(a).total_cmp(&far(b)))
}

/// The text right of `label` on its row: the value of a form's row.
fn beside<'a>(texts: &'a [Text], label: &Text) -> Option<&'a Text> {
    let on_row = |t: &&Text| (t.rect.center().y - label.rect.center().y).abs() < 6.0 && t.rect.left() >= label.rect.right();
    texts.iter().filter(on_row).min_by(|a, b| a.rect.left().total_cmp(&b.rect.left()))
}

/// Done, or what is missing (tried again until the patience is over). `None`: not one of these steps.
pub fn step(cmd: &str, rest: &str) -> Option<Result<(), String>> {
    let missing = |what: &str| format!("not on screen: {what}");
    let spot = |place: &str, value: bool| {
        with(|s| {
            // a dialog in its own window comes before the main one
            s.seen.iter().rev().find_map(|(id, t)| {
                let hit = find(t, place)?;
                Some((*id, if value { beside(t, hit)? } else { hit }.rect.center()))
            })
        })
        .ok_or_else(|| missing(place))
    };
    let run = |f: &dyn Fn() -> Result<(), String>| Some(f());
    with(|s| s.on = true);
    if with(|s| !s.todo.is_empty() || s.held.is_some()) {
        return Some(Err("still busy".into())); // the last step's events
    }
    let (place, to) = rest.split_once(" => ").unwrap_or((rest, ""));
    let to: Vec<f32> = to.split_whitespace().filter_map(|v| v.parse().ok()).collect();
    match cmd {
        "see" => run(&|| spot(rest, false).map(|_| ())),
        "gone" => run(&|| if spot(rest, false).is_err() { Ok(()) } else { Err(format!("still on screen: {rest}")) }),
        "tap" | "rtap" | "dtap" | "beside" => run(&|| {
            let (id, p) = spot(rest, cmd == "beside")?;
            press(id, p, if cmd == "rtap" { PointerButton::Secondary } else { PointerButton::Primary }, if cmd == "dtap" { 2 } else { 1 });
            Ok(())
        }),
        "pull" if to.len() == 2 => run(&|| {
            let (id, p) = spot(place, false)?;
            let q = p + egui::vec2(to[0], to[1]);
            frame(id, vec![Event::PointerMoved(p)]);
            frame(id, vec![button(p, PointerButton::Primary, true)]);
            (1..=6).for_each(|k| frame(id, vec![Event::PointerMoved(p + (q - p) * (k as f32 / 6.0))]));
            frame(id, vec![button(q, PointerButton::Primary, false)]);
            Ok(())
        }),
        "wheel" if to.len() == 1 => run(&|| {
            let (id, p) = spot(place, false)?;
            frame(id, vec![Event::PointerMoved(p)]);
            let delta = egui::vec2(0.0, to[0]);
            frame(id, vec![Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, modifiers: Modifiers::NONE }]);
            Ok(())
        }),
        "key" => run(&|| {
            let (mods, key) = chord(rest).ok_or_else(|| format!("no such key: {rest}"))?;
            [true, false].iter().for_each(|&on| with(|s| s.todo.push_back((ViewportId::ROOT, mods, vec![hit(key, mods, on)]))));
            Ok(())
        }),
        // a modifier on its own, down for so long and let go
        "hold" => run(&|| {
            let mods = place.split('+').try_fold(Modifiers::NONE, |m, p| Some(m | modifier(p)?)).ok_or_else(|| format!("no such key: {place}"))?;
            let ms = to.first().map_or(500, |ms| *ms as u64);
            with(|s| s.held = Some((mods, std::time::Instant::now() + std::time::Duration::from_millis(ms))));
            Ok(())
        }),
        "type" => run(&|| {
            for c in rest.chars() {
                // as a keyboard sends it: the key, which a shortcut would take, and the letter
                let shift = if c.is_uppercase() { Modifiers::SHIFT } else { Modifiers::NONE };
                let key = if c == ' ' { Some(Key::Space) } else { Key::from_name(&c.to_uppercase().to_string()) };
                let mut down: Vec<Event> = key.map(|k| hit(k, shift, true)).into_iter().collect();
                down.push(Event::Text(c.into()));
                with(|s| s.todo.extend([(ViewportId::ROOT, shift, down), (ViewportId::ROOT, Modifiers::NONE, key.map(|k| hit(k, shift, false)).into_iter().collect())]));
            }
            Ok(())
        }),
        "answer" => run(&|| {
            with(|s| s.answer = Some(rest.split('|').map(|f| std::path::absolute(f).unwrap_or_default()).collect()));
            Ok(())
        }),
        "copy" => run(&|| {
            let (from, to) = rest.split_once(" => ").unwrap_or_default();
            std::fs::copy(from, to).map(|_| ()).map_err(|e| e.to_string())
        }),
        "texts" => run(&|| {
            let list = with(|s| s.seen.iter().flat_map(|(_, t)| t).map(|t| format!("{:.0} {:.0}  {:?}\n", t.rect.center().x, t.rect.center().y, t.words)).collect::<String>());
            std::fs::write(rest, list).map_err(|e| e.to_string())
        }),
        _ => None,
    }
}

fn frame(id: ViewportId, events: Vec<Event>) {
    with(|s| s.todo.push_back((id, Modifiers::NONE, events)));
}

fn button(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
    Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE }
}

fn press(id: ViewportId, p: Pos2, b: PointerButton, times: usize) {
    frame(id, vec![Event::PointerMoved(p)]);
    frame(id, Vec::new()); // the hover is on screen before the press
    for _ in 0..times {
        frame(id, vec![button(p, b, true)]);
        frame(id, vec![button(p, b, false)]);
    }
}

fn hit(key: Key, modifiers: Modifiers, pressed: bool) -> Event {
    Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers }
}

/// "Cmd+Shift+Z".
fn chord(s: &str) -> Option<(Modifiers, Key)> {
    let mut mods = Modifiers::NONE;
    let mut parts: Vec<&str> = s.split('+').collect();
    let key = Key::from_name(parts.pop()?)?;
    for p in parts {
        mods = mods | modifier(p)?;
    }
    Some((mods, key))
}

fn modifier(p: &str) -> Option<Modifiers> {
    Some(match p {
        "Cmd" => Modifiers::COMMAND | Modifiers::MAC_CMD,
        "Shift" => Modifiers::SHIFT,
        "Option" => Modifiers::ALT,
        "Control" => Modifiers::CTRL,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(words: &str, x: f32, y: f32) -> Text {
        Text { words: words.into(), rect: Rect::from_center_size(egui::pos2(x, y), egui::vec2(40.0, 12.0)) }
    }

    /// `scripts/skydive-walk.sh --out <a folder in use>`: a run empties its folder, so it has to be its own.
    #[test]
    fn the_walk_deletes_nothing_it_did_not_make() {
        let dir = std::env::temp_dir().join(format!("se-walk-{}", std::process::id()));
        let files = ["holiday.png", "out/keep.txt", "profile/keep.txt"].map(|f| dir.join(f));
        for f in &files {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "mine").unwrap();
        }
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/skydive-walk.sh");
        let o = std::process::Command::new(script).arg("--out").arg(&dir).args(["--exe", "/usr/bin/true"]).output().unwrap();
        let left = files.each_ref().map(|f| f.exists());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((left, o.status.success()), ([true; 3], false), "{}", String::from_utf8_lossy(&o.stderr));
    }

    #[test]
    fn a_label_is_found_by_its_words_and_its_neighbours() {
        let t = [at("car.mp4", 50.0, 100.0), at("V1", 20.0, 500.0), at("A1", 20.0, 560.0), at("car.mp4", 200.0, 495.0), at("car.mp4", 200.0, 555.0), at("Exports", 300.0, 10.0), at("Export", 400.0, 10.0), at("Start", 50.0, 700.0), at("00:00:01:00", 160.0, 701.0), at("x", 260.0, 700.0)];
        assert_eq!(find(&t, "car.mp4 @ V1").unwrap().rect.center().y, 495.0);
        assert_eq!(find(&t, "car.mp4 @ A1").unwrap().rect.center().y, 555.0);
        assert_eq!(find(&t, "Export").unwrap().words, "Export", "the full text before one that starts with it");
        assert_eq!(beside(&t, find(&t, "Start").unwrap()).unwrap().words, "00:00:01:00");
        assert!(find(&t, "Import").is_none());
    }

    /// What a menu covers is not there to press.
    #[test]
    fn covered_text_is_not_on_screen() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts());
        let out = ctx.run(egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 300.0))), ..Default::default() }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.label("under");
                let r = ui.label("free").rect;
                ui.painter().rect_filled(Rect::from_min_max(Pos2::ZERO, r.left_top()), 0.0, egui::Color32::BLACK);
                ui.label("on top");
                ui.painter().rect_filled(Rect::from_min_max(Pos2::ZERO, egui::pos2(400.0, r.top())), 0.0, egui::Color32::BLACK);
            });
        });
        let mut t = Vec::new();
        out.shapes.iter().for_each(|c| collect(&c.shape, c.clip_rect, &mut t));
        assert_eq!(t.iter().map(|t| t.words.as_str()).collect::<Vec<_>>(), ["free", "on top"]);
    }

    #[test]
    fn chords_read_as_written_on_a_mac() {
        assert_eq!(chord("Cmd+Shift+Z"), Some((Modifiers::COMMAND | Modifiers::MAC_CMD | Modifiers::SHIFT, Key::Z)));
        assert_eq!(chord("Hyper+Z"), None);
    }
}
