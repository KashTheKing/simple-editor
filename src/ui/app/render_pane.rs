//! ---- ws:panels-multiscreen ----
//! The Rendering pane: the running export (title, file, progress, status, elapsed / ETA, how many more
//! are queued, Cancel) and the Export Frame form (`frame_ui`). Both were floating windows. An export
//! that starts brings the pane up once (`reveal_on_start`), like the window used to appear.

use super::export_fix::{Ended, Outcome};
use super::*;
use crate::engine::export_doctor::Fix;

/// What one running export shows.
pub(super) struct Running {
    pub title: &'static str,
    pub file: String,
    pub fraction: f32,
    pub status: String,
    pub time: String,
}

#[derive(Default, PartialEq, Debug)]
pub(super) struct Asked {
    pub cancel: bool,
    pub export_video: bool,
    // ---- usability ----
    /// The last export's row (`outcome_row`): Play, Open Folder, or the button that fixes a failure.
    pub play: bool,
    pub open_folder: bool,
    pub fix: Option<Fix>,
}

/// How the last export ended: the word for it and the file, what went wrong, and what to do next. Also at
/// the top of the Jobs pane.
pub(super) fn outcome_row(ui: &mut egui::Ui, o: &Outcome, asked: &mut Asked) {
    let v = ui.visuals();
    let (word, color) = match o.state {
        Ended::Done => ("✓ Done", v.strong_text_color()),
        Ended::Failed => ("✗ Failed", v.error_fg_color),
        Ended::Cancelled => ("– Cancelled", v.weak_text_color()),
    };
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(word).strong().color(color));
        let name = o.file.file_name().unwrap_or_default().to_string_lossy();
        ui.add(egui::Label::new(name).truncate()).on_hover_text(o.file.display().to_string());
    });
    if !o.sentence.is_empty() {
        ui.weak(&o.sentence);
    }
    if o.state != Ended::Cancelled {
        ui.horizontal(|ui| match o.fix {
            Some(f) => asked.fix = ui.button(f.label()).clicked().then_some(f),
            None if o.state == Ended::Done => {
                asked.play = ui.button("Play").clicked();
                asked.open_folder = ui.button("Open Folder").clicked();
            }
            None => {}
        });
    }
}

/// The export part of the pane, App-free so it can be drawn headless.
pub(super) fn body(ui: &mut egui::Ui, running: Option<&Running>, queued: usize, last: Option<&Outcome>) -> Asked {
    let mut asked = Asked::default();
    let Some(r) = running else {
        if let Some(o) = last {
            outcome_row(ui, o, &mut asked);
            ui.separator();
        }
        ui.horizontal(|ui| {
            ui.weak("No export running");
            if ui.button("Export Video…").clicked() {
                asked.export_video = true;
            }
        });
        return asked;
    };
    ui.strong(r.title);
    if !r.file.is_empty() {
        ui.add(egui::Label::new(egui::RichText::new(&r.file).weak()).truncate());
    }
    ui.add(egui::ProgressBar::new(r.fraction).show_percentage());
    ui.label(&r.status);
    ui.weak(&r.time);
    if queued > 0 {
        ui.weak(format!("{queued} more queued"));
    }
    asked.cancel = ui.button(if queued > 0 { "Cancel all" } else { "Cancel" }).clicked();
    asked
}

pub(super) fn draw(app: &mut App, ui: &mut egui::Ui, pane: Pane) -> bool {
    if pane != Pane::Rendering {
        return false;
    }
    let running = app.export.as_ref().map(|(prog, kind)| {
        let (title, file) = match kind {
            ExportKind::File { path } => ("Exporting", path.display().to_string()),
            ExportKind::Overwrite { original, .. } => ("Saving over the original", original.display().to_string()),
        };
        let elapsed = crate::ui::duration_text(prog.elapsed().as_secs_f64());
        let time = match prog.eta() {
            Some(eta) => format!("{elapsed} elapsed · ETA {}", crate::ui::duration_text(eta.as_secs_f64())),
            None => format!("{elapsed} elapsed"),
        };
        Running { title, file, fraction: prog.fraction(), status: prog.status(), time }
    });
    let last = export_fix::outcome(app);
    let asked = body(ui, running.as_ref(), app.export_queue.len(), last.as_ref());
    export_fix::answer(app, &asked);
    if asked.cancel {
        if let Some((prog, _)) = &app.export {
            prog.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        app.export_queue.clear();
    }
    if asked.export_video {
        app.pending_actions.push(Action::ExportVideo);
    }
    if app.frame_ui.open {
        ui.separator();
        let choice = {
            let App { frame_ui: st, project, settings, .. } = app;
            frame_ui::show(ui, st, project, settings)
        };
        if let Some(c) = choice {
            app.settings.save();
            app.export_frame(c);
        }
    }
    true
}

/// Per frame (from `windows()`): the first frame of an export (or Export Frame) brings the pane up.
pub(super) fn reveal_on_start(app: &mut App) {
    let busy = (app.export.is_some(), app.frame_ui.open);
    if reveals(app.render_revealed, busy, app.pane_drawn(Pane::Jobs)) {
        app.layout.reveal(Pane::Rendering);
        app.layout_dirty = true;
    }
    app.render_revealed = busy;
}

/// (an export, Export Frame) last frame and now: does the pane come forward? Not for an export the Jobs
/// pane already shows: it would cover the pane it opens over.
fn reveals(was: (bool, bool), now: (bool, bool), jobs_shown: bool) -> bool {
    now.0 && !was.0 && !was.1 && !jobs_shown || now.1 && !was.1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Idle and mid-export, the pane lays out, asks for nothing and requests no repaint (the app's
    /// export tick drives the progress, not the pane).
    #[test]
    fn assert_no_idle_repaint_rendering_pane() {
        let r = Running {
            title: "Exporting",
            file: "C:/out/video.mp4".into(),
            fraction: 0.4,
            status: "Encoding 40%".into(),
            time: "0:10 elapsed".into(),
        };
        let done = ended(Ended::Done);
        for (running, last) in [(None, None), (None, Some(&done)), (Some(&r), None)] {
            for queued in [0, 2] {
                let ctx = egui::Context::default();
                for _ in 0..3 {
                    let _ = ctx.run(egui::RawInput::default(), |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            assert_eq!(body(ui, running, queued, last), Asked::default());
                        });
                    });
                }
                assert!(!ctx.has_requested_repaint(), "Rendering pane repainted while idle");
            }
        }
    }

    // ---- usability ----
    fn ended(state: Ended) -> Outcome {
        let (sentence, fix) = match state {
            Ended::Done => ("Finished in 0:05.4", None),
            Ended::Failed => ("The video encoder stopped working.", Some(Fix::RetrySoftware)),
            Ended::Cancelled => ("", None),
        };
        Outcome { file: "/out/Trip_edit.mp4".into(), state, sentence: sentence.into(), fix }
    }

    /// The idle pane with `last`; a click on the text `click`, if any. Returns the texts painted and the answer.
    fn idle(last: &Outcome, click: Option<&str>) -> (Vec<String>, Asked) {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts());
        let mut asked = Asked::default();
        let mut frame = |events: Vec<egui::Event>| {
            let out = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| asked = body(ui, None, 0, Some(last)));
            });
            let texts = out.shapes.iter().filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect().center())),
                _ => None,
            });
            texts.collect::<Vec<_>>()
        };
        let texts = frame(vec![]);
        if let Some(what) = click {
            let pos = texts.iter().find(|(t, _)| t == what).unwrap_or_else(|| panic!("no '{what}' in {texts:?}")).1;
            let press = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(vec![egui::Event::PointerMoved(pos)]);
            frame(vec![press(true)]);
            frame(vec![press(false)]);
        }
        (texts.into_iter().map(|(t, _)| t).collect(), asked)
    }

    /// Done, failed and cancelled each read from a still picture, with the file and what to do next.
    #[test]
    fn the_idle_pane_says_how_the_last_export_ended() {
        let has = |t: &[String], s: &str| t.iter().any(|x| x == s);
        let (t, _) = idle(&ended(Ended::Done), None);
        assert!(["✓ Done", "Trip_edit.mp4", "Finished in 0:05.4", "Play", "Open Folder"].iter().all(|s| has(&t, s)), "{t:?}");
        let (t, _) = idle(&ended(Ended::Failed), None);
        assert!(["✗ Failed", "Trip_edit.mp4", "The video encoder stopped working.", "Retry in Software"].iter().all(|s| has(&t, s)), "{t:?}");
        assert!(!has(&t, "Play"), "nothing to play");
        let (t, _) = idle(&ended(Ended::Cancelled), None);
        assert!(has(&t, "– Cancelled") && has(&t, "Trip_edit.mp4") && !has(&t, "Play"), "{t:?}");

        let click = |state, what| idle(&ended(state), Some(what)).1;
        assert_eq!(click(Ended::Done, "Play"), Asked { play: true, ..Default::default() });
        assert_eq!(click(Ended::Done, "Open Folder"), Asked { open_folder: true, ..Default::default() });
        assert_eq!(click(Ended::Failed, "Retry in Software"), Asked { fix: Some(Fix::RetrySoftware), ..Default::default() });
    }

    #[test]
    fn an_export_the_jobs_pane_shows_does_not_cover_it() {
        let (no, export, frame) = ((false, false), (true, false), (false, true));
        assert!(reveals(no, export, false) && !reveals(no, export, true));
        assert!(!reveals(export, export, false), "once per export");
        assert!(reveals(no, frame, true) && reveals(export, (true, true), true), "Export Frame has no other place");
        assert!(!reveals(frame, (true, true), false) && !reveals(export, no, false));
    }

    /// Every way `finish_export` can end writes the outcome, and only once each.
    #[test]
    fn every_end_of_an_export_is_noted() {
        let src = include_str!("files.rs");
        let body = &src[src.find("pub(super) fn finish_export(").unwrap()..];
        let body = &body[..body.find("\n    }\n").unwrap()];
        assert_eq!(body.matches("export_fix::note(self").count(), 4, "cancelled, and an overwrite's three ends");
        assert_eq!(body.matches("export_fix::failed(self").count() + body.matches("export_fix::succeeded(self").count(), 2);
        assert_eq!(include_str!("export_fix.rs").matches("    note(app, Ended::").count(), 2, "failed and succeeded");
    }
}
