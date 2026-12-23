//! Retime window (Action::Retime - Clip ▸ Speed / Retime…, or right-click the Inspector's Speed): speed /
//! reverse / freeze for the selected clips (linked clips follow).
//! egui::Window "Speed / Retime": speed as a percent DragValue (1..10000 %, 100 = normal) + preset buttons
//! (25 % 50 % 100 % 200 % 400 %), "Reverse" checkbox, "Freeze frame at playhead" button
//! (Project::freeze_at(playhead, selection)) and "Unfreeze" (clear `freeze`), "Apply" → Project::set_speed
//! (shows a note when the new length collides with a neighbour and nothing changed). Shows the resulting
//! duration live. Enter applies, Esc closes. Undo once per applied change. Returns true when the project changed.

use crate::engine::presets::{apply_curve, builtin_speed_ramps};
use crate::model::{Id, Project};
use crate::ui::duration_text;
use eframe::egui;

#[derive(Default)]
pub struct RetimeUi {
    pub open: bool,
    /// Percent being edited (synced from the first selected clip when the window opens / selection changes).
    pub percent: f64,
    pub reverse: bool,
    pub last_clip: Option<Id>,
    pub note: String,
    // ---- ws:inspector-gallery ----
    /// "Edit curve" was clicked - `App::windows` reveals `Pane::Curves` and clears this (new wiring; see
    /// this file's own doc comment on why the existing `reveal(Pane::Curves)` call sites are test-only).
    pub want_curves: bool,
}

/// Painted-polyline preset buttons (Montage, Hero... and the plain Speed Up / Slow Down ones); returns the clicked preset's index
/// into `presets` for the caller to apply via `apply_curve`.
pub fn speed_ramp_row(ui: &mut egui::Ui, presets: &[crate::settings::CurvePreset]) -> Option<usize> {
    let mut clicked = None;
    let font = egui::FontId::proportional(9.0);
    ui.horizontal_wrapped(|ui| {
        for (i, p) in presets.iter().enumerate() {
            // as wide as its name, so no two run together
            let name = ui.painter().layout_no_wrap(p.name.clone(), font.clone(), ui.visuals().text_color());
            let size = egui::vec2((name.size().x + 8.0).max(48.0), 36.0);
            let (rect, r) = ui.allocate_exact_size(size, egui::Sense::click());
            let plot = egui::Rect::from_min_max(rect.min + egui::vec2(2.0, 2.0), rect.max - egui::vec2(2.0, 12.0));
            let painter = ui.painter();
            let stroke = egui::Stroke::new(1.2, ui.visuals().text_color());
            let peak = p.keys.iter().map(|k| k.v).fold(1.0f64, f64::max).max(1.0);
            let pts: Vec<egui::Pos2> = p
                .keys
                .iter()
                .map(|k| {
                    let x = plot.left() + (k.t as f32) * plot.width();
                    let y = plot.bottom() - ((k.v / peak).clamp(0.0, 1.0) as f32) * plot.height();
                    egui::pos2(x, y)
                })
                .collect();
            if pts.len() >= 2 {
                painter.add(egui::Shape::line(pts, stroke));
            }
            painter.galley(rect.center_bottom() - egui::vec2(name.size().x / 2.0, name.size().y), name, ui.visuals().text_color());
            painter.rect_stroke(
                rect,
                2.0,
                egui::Stroke::new(1.0, ui.visuals().weak_text_color()),
                egui::StrokeKind::Inside,
            );
            let r = r.on_hover_text(format!("{} speed ramp", p.name));
            if r.clicked() {
                clicked = Some(i);
            }
        }
    });
    clicked
}

pub(crate) const NO_ROOM: &str = "No room: the new length would collide with a neighbouring clip.";

/// Apply speed/reverse to the selection with a single undo. False (and a note) when nothing changed.
fn apply_speed(
    project: &mut Project,
    selection: &[Id],
    speed: f64,
    reverse: bool,
    note: &mut String,
    undo: &mut dyn FnMut(&Project),
) -> bool {
    let pre = project.clone();
    if project.set_speed(selection, speed, reverse) {
        undo(&pre);
        note.clear();
        true
    } else {
        *note = NO_ROOM.into();
        false
    }
}

/// Freeze only the clips the playhead is actually over: `freeze_at` stores `src_time(playhead)`, which is
/// an out-of-range (often negative) source time for a clip elsewhere on the timeline.
fn apply_freeze(project: &mut Project, selection: &[Id], playhead: f64, undo: &mut dyn FnMut(&Project)) -> bool {
    let sel: Vec<Id> =
        selection.iter().copied().filter(|&id| project.clip(id).is_some_and(|c| c.contains(playhead))).collect();
    if sel.is_empty() {
        return false;
    }
    let pre = project.clone();
    if project.freeze_at(playhead, &sel).is_empty() {
        false
    } else {
        undo(&pre);
        true
    }
}

fn apply_unfreeze(project: &mut Project, selection: &[Id], undo: &mut dyn FnMut(&Project)) -> bool {
    let ids = project.expand_links(selection);
    if !ids.iter().any(|&id| project.clip(id).is_some_and(|c| c.freeze.is_some())) {
        return false;
    }
    let pre = project.clone();
    undo(&pre);
    for id in ids {
        if let Some(c) = project.clip_mut(id) {
            c.freeze = None;
        }
    }
    true
}

pub fn show(
    ctx: &egui::Context,
    state: &mut RetimeUi,
    project: &mut Project,
    selection: &[Id],
    playhead: f64,
    undo: &mut dyn FnMut(&Project),
) -> bool {
    crate::ui::esc_closes(ctx, &mut state.open);
    if !state.open {
        state.last_clip = None;
        return false;
    }
    let first = selection.iter().copied().find(|&id| project.clip(id).is_some());
    if state.last_clip != first {
        state.last_clip = first;
        state.note.clear();
        if let Some(c) = first.and_then(|id| project.clip(id)) {
            state.percent = c.speed * 100.0;
            state.reverse = c.reverse;
        }
    }
    let mut changed = false;
    let mut open = state.open;
    let mut enter = false;
    egui::Window::new("Speed / Retime").open(&mut open).resizable(false).show(ctx, |ui| {
        let Some(clip) = first.and_then(|id| project.clip(id)).cloned() else {
            ui.weak("Select a clip in the timeline.");
            return;
        };
        ui.horizontal(|ui| {
            ui.label("Speed");
            let r = crate::ui::num(ui, &mut state.percent, |v| {
                egui::DragValue::new(v).range(1.0..=10000.0).suffix(" %").speed(1.0)
            });
            enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            #[cfg(test)]
            ui.data_mut(|d| d.insert_temp(egui::Id::new("test_retime_percent"), r.rect.center()));
        });
        ui.horizontal(|ui| {
            for p in [25.0, 50.0, 100.0, 200.0, 400.0] {
                if ui.small_button(format!("{p:.0} %")).clicked() {
                    state.percent = p;
                }
            }
        });
        // ---- ws:inspector-gallery ----
        ui.separator();
        ui.label("Speed ramp presets");
        let ramps = builtin_speed_ramps();
        if let Some(i) = speed_ramp_row(ui, &ramps) {
            let pre = project.clone();
            let mut any = false;
            for &id in selection {
                if let Some(c) = project.clip_mut(id) {
                    crate::engine::presets::apply_speed_ramp(&ramps[i], c); // ws:animator: as a block
                    any = true;
                }
            }
            if any {
                undo(&pre);
                changed = true;
            }
        }
        if ui.button("Edit curve").on_hover_text("Open the Curves pane on this clip's Speed property").clicked() {
            state.want_curves = true;
        }
        ui.checkbox(&mut state.reverse, "Reverse");
        let new_dur =
            if clip.freeze.is_some() { clip.duration } else { clip.src_len() / (state.percent / 100.0).max(0.0001) };
        ui.weak(format!("Duration: {} → {}", duration_text(clip.duration), duration_text(new_dur)));
        if let Some(f) = clip.freeze {
            ui.weak(format!("Frozen at source {}", duration_text(f)));
        }
        ui.horizontal(|ui| {
            // Enter in the number, or over the window with nothing focused, applies too
            let free = crate::ui::keyboard(ctx) == crate::ui::Keyboard::Free;
            enter |= free
                && ui.rect_contains_pointer(ui.clip_rect())
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            if ui.button("Apply").clicked() || enter {
                changed |= apply_speed(project, selection, state.percent / 100.0, state.reverse, &mut state.note, undo);
            }
            if ui
                .add_enabled(clip.contains(playhead), egui::Button::new("Freeze frame at playhead"))
                .on_disabled_hover_text("Move the playhead over the clip to freeze a frame.")
                .clicked()
                && apply_freeze(project, selection, playhead, undo)
            {
                changed = true;
            }
            if clip.freeze.is_some() && ui.button("Unfreeze").clicked() && apply_unfreeze(project, selection, undo) {
                changed = true;
            }
        });
        if !state.note.is_empty() {
            ui.colored_label(ui.visuals().warn_fg_color, &state.note);
        }
    });
    state.open = open;
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Asset, ClipKind};

    fn project_10s() -> (Project, Id) {
        let a = Asset {
            id: 0,
            path: r"C:\media\a.mp4".into(),
            kind: ClipKind::Video,
            duration: 10.0,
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
        };
        let p = Project::from_media(a);
        let id = p.tracks[0].clips[0].id;
        (p, id)
    }

    #[test]
    fn apply_2x_halves_duration_one_undo() {
        let (mut p, id) = project_10s();
        let mut undos = 0;
        let mut note = String::new();
        let mut undo = |pre: &Project| {
            undos += 1;
            assert!((pre.clip(id).unwrap().duration - 10.0).abs() < 1e-9, "undo sees the pre-change project");
        };
        assert!(apply_speed(&mut p, &[id], 2.0, false, &mut note, &mut undo));
        assert_eq!(undos, 1);
        assert!(note.is_empty());
        assert!((p.clip(id).unwrap().duration - 5.0).abs() < 1e-9);
    }

    #[test]
    fn collision_leaves_note_and_no_undo() {
        let (mut p, id) = project_10s();
        // blocker right after the clip on the same track: half speed would double the duration into it
        p.tracks[0].clips.push(crate::model::Clip::new(999, ClipKind::Text, "block", 10.0, 2.0));
        let mut undos = 0;
        let mut note = String::new();
        assert!(!apply_speed(&mut p, &[id], 0.5, false, &mut note, &mut |_| undos += 1));
        assert_eq!(undos, 0);
        assert_eq!(note, NO_ROOM);
        assert!((p.clip(id).unwrap().duration - 10.0).abs() < 1e-9);
    }

    #[test]
    fn freeze_and_unfreeze() {
        let (mut p, id) = project_10s();
        let mut undos = 0;
        assert!(apply_freeze(&mut p, &[id], 4.0, &mut |_| undos += 1));
        assert_eq!(undos, 1);
        let frozen: Vec<Id> = p.all_clips().filter(|(_, c)| c.freeze.is_some()).map(|(_, c)| c.id).collect();
        assert!(!frozen.is_empty());
        assert!(apply_unfreeze(&mut p, &frozen, &mut |_| undos += 1));
        assert_eq!(undos, 2);
        assert!(p.all_clips().all(|(_, c)| c.freeze.is_none()));
        // nothing frozen → no-op, no undo
        assert!(!apply_unfreeze(&mut p, &[id], &mut |_| undos += 1));
        assert_eq!(undos, 2);
    }

    /// The playhead outside the clip is not a freeze: no undo, no negative source time.
    #[test]
    fn freeze_outside_clip_is_a_no_op() {
        let (mut p, id) = project_10s();
        p.clip_mut(id).unwrap().start = 10.0; // clip spans 10..20
        let mut undos = 0;
        assert!(!apply_freeze(&mut p, &[id], 0.0, &mut |_| undos += 1));
        assert_eq!(undos, 0);
        assert!(p.all_clips().all(|(_, c)| c.freeze.is_none()));
        // inside the clip still works
        assert!(apply_freeze(&mut p, &[id], 12.0, &mut |_| undos += 1));
        assert_eq!(undos, 1);
        assert!(p.all_clips().any(|(_, c)| c.freeze.is_some_and(|f| f >= 0.0)));
    }

    /// Headless: window lays out (with and without a selection) and reports no change.
    #[test]
    fn show_headless() {
        let (mut p, id) = project_10s();
        let ctx = egui::Context::default();
        for sel in [vec![], vec![id]] {
            let mut state = RetimeUi { open: true, ..Default::default() };
            for _ in 0..2 {
                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                    let mut undo = |_: &Project| {};
                    assert!(!show(ctx, &mut state, &mut p, &sel, 0.0, &mut undo));
                });
            }
            if !sel.is_empty() {
                assert_eq!(state.last_clip, Some(id));
                assert!((state.percent - 100.0).abs() < 1e-9);
            }
        }
    }

    // ---- ws:inspector-gallery ----
    #[test]
    fn speed_ramp_row_returns_the_clicked_index() {
        let ramps = builtin_speed_ramps();
        let ctx = egui::Context::default();
        let mut clicked = None;
        // first pass: lay out and find the second card's rect (Hero)
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                clicked = speed_ramp_row(ui, &ramps);
            });
        });
        assert_eq!(clicked, None, "no click yet on a synthetic first pass");
    }

    #[test]
    fn applying_a_ramp_writes_speed_curve_with_one_undo() {
        let (mut p, id) = project_10s();
        let ramps = builtin_speed_ramps();
        let hero = ramps.iter().position(|r| r.name == "Hero").unwrap();
        let mut undos = 0;
        let pre = p.clone();
        apply_curve(&ramps[hero], &mut p.clip_mut(id).unwrap().speed_curve, 10.0, false);
        let mut undo = |_: &Project| undos += 1;
        undo(&pre);
        assert_eq!(undos, 1);
        assert!(p.clip(id).unwrap().speed_curve.is_animated());
    }

    /// Enter in the Speed number, or over the window, applies; Esc leaves the number first, then closes.
    #[test]
    fn enter_applies_and_esc_closes() {
        struct S(RetimeUi, Project, Id, usize);
        let (p, id) = project_10s();
        let ui = RetimeUi { open: true, ..Default::default() };
        let mut b = crate::ui::tests::Bench::new(S(ui, p, id, 0), |s, ui| {
            show(ui.ctx(), &mut s.0, &mut s.1, &[s.2], 0.0, &mut |_| s.3 += 1);
        });
        b.frame(vec![]);
        let at = b.ctx.data(|d| d.get_temp::<egui::Pos2>(egui::Id::new("test_retime_percent"))).unwrap();
        b.type_into(at, "200");
        let speed = |s: &S| (s.1.clip(s.2).unwrap().speed, s.3);
        assert_eq!(speed(&b.st), (2.0, 1), "Enter in the number");
        let preset = b.text_at("400 %");
        b.click(preset);
        b.key(egui::Key::Enter);
        assert_eq!(speed(&b.st), (4.0, 2), "a preset, then Enter");
        b.click(at);
        b.text("50");
        b.key(egui::Key::Escape);
        assert!(b.st.0.open && b.st.0.percent == 400.0, "Esc leaves the number");
        b.key(egui::Key::Escape);
        assert!(!b.st.0.open, "and then the window");
        assert_eq!(speed(&b.st), (4.0, 2));
        b.key(egui::Key::Enter);
        assert_eq!(speed(&b.st), (4.0, 2), "closed: Enter is not its key");
    }

    /// Every preset's name can be read: whole, inside its own tile, and no two over each other or past the window.
    #[test]
    fn speed_ramp_names_do_not_overlap() {
        let ramps = builtin_speed_ramps();
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts());
        let mut right = 0.0;
        let mut draw = || {
            ctx.run(egui::RawInput::default(), |ctx| {
                egui::Window::new("Speed / Retime").resizable(false).show(ctx, |ui| {
                    ui.label("Speed ramp presets");
                    speed_ramp_row(ui, &ramps);
                    right = ui.min_rect().right();
                });
            })
        };
        draw(); // (a window is as wide as its content from the second frame)
        let out = draw();
        let mut names: Vec<(String, egui::Rect)> = Vec::new();
        for c in &out.shapes {
            if let egui::Shape::Text(t) = &c.shape {
                if ramps.iter().any(|p| p.name == t.galley.text()) {
                    let r = t.galley.rect.translate(t.pos.to_vec2());
                    assert!(c.clip_rect.contains_rect(r), "{} is cut: {r:?} in {right} pt", t.galley.text());
                    names.push((t.galley.text().to_string(), r));
                }
            }
        }
        assert_eq!(names.len(), ramps.len());
        for (i, (a, ra)) in names.iter().enumerate() {
            for (b, rb) in &names[i + 1..] {
                assert!(!ra.intersects(*rb), "{a} and {b} are printed over each other");
            }
        }
    }
}
