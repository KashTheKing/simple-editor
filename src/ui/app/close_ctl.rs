//! Leaving: closing the window (Quit, the red button, Alt+F4, a log-out all arrive as one close request) and
//! replacing the project. Unsaved changes, a running export and a recording are asked about first, in one question.
//! An automation run (`winpos::quiet`) has nobody to ask: it is only asked about unsaved changes, as ever.

use super::*;

impl App {
    /// What still runs: (the question's title, what quitting does to it, what another project does to it).
    fn running(&self) -> Option<(&'static str, &'static str, &'static str)> {
        if self.screen_rec.is_some() || self.voice_rec.is_some() {
            return Some((
                "A recording is running",
                "Quitting ends it here. What was recorded is saved.",
                "It goes on, and is added to the project that is open when it stops.",
            ));
        }
        let (_, kind) = self.export.as_ref()?;
        Some((
            "An export is running",
            "Quitting stops it and deletes the unfinished video.",
            match kind {
                ExportKind::File { .. } => "It goes on, and the video is written as planned.",
                ExportKind::Overwrite { .. } => "It goes on. When it is done, the new video opens in place of the project that is open then.",
            },
        ))
    }

    /// Yes saves a .sedit (the video itself only changes via Save / Overwrite Original Video): say so.
    fn save_question(&self) -> &'static str {
        if self.project_path.is_some() {
            "Save changes to the project?"
        } else {
            "Save changes as a project file (.sedit)?"
        }
    }

    /// Every way to another project (or none, Home) goes through here. Nothing to ask: `on_yes` runs now, in this
    /// frame. Else a question is up, and `on_yes` runs on a LATER frame if it is answered with Save (and the save
    /// succeeded), Discard or Continue - never on Cancel.
    pub(crate) fn confirm_discard_then(&mut self, on_yes: impl FnOnce(&mut App) + 'static) {
        self.leave_project(crate::winpos::quiet(), on_yes);
    }

    fn leave_project(&mut self, quiet: bool, on_yes: impl FnOnce(&mut App) + 'static) {
        let unsaved = self.dirty && !self.still_clean();
        // (with nothing open the project it belongs to was left before, and that was asked)
        let running = if quiet || home_ctl::nothing_loaded(self) { None } else { self.running() };
        match (unsaved, running) {
            (false, None) => on_yes(self),
            (true, None) => confirm::ask_discard(self.save_question(), on_yes),
            (true, Some((what, _, goes_on))) => {
                confirm::ask_discard(format!("{what}. {goes_on}\n{}", self.save_question()), on_yes)
            }
            (false, Some((what, _, goes_on))) => confirm::ask_leave(what, goes_on, ("Stay Here", "Continue"), on_yes),
        }
    }

    /// Once per frame, before the panes: this frame's close request goes through, or is held back while something is
    /// asked, committed or finished, and then sent again.
    pub(super) fn poll_close(&mut self, ctx: &egui::Context, quiet: bool) {
        if !ctx.input(|i| i.viewport().close_requested()) || self.close_confirmed {
            return;
        }
        self.pending_close = false; // here it is
        let hold = || ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        // a number still being typed is an edit: it lands in this frame, and the next one sees the project changed
        let committed = std::mem::take(&mut self.close_committed);
        if !committed && crate::ui::commit_typed(ctx) {
            hold();
            (self.close_committed, self.pending_close) = (true, true);
            return;
        }
        crate::ui::commit_typed_done(ctx);
        if self.close_after_recording || self.close_after_export {
            return hold(); // being ended for an earlier request, which is sent again when it is done
        }
        // a log-out does not wait for this one: a recording is kept either way
        #[cfg(windows)]
        let log_out = false;
        #[cfg(target_os = "macos")]
        let log_out = crate::mac::app::quit_held();
        let recording = self.screen_rec.is_some() || (self.voice_rec.is_some() && !quiet);
        if recording && !quiet && !log_out && !std::mem::take(&mut self.close_agreed) {
            hold();
            let Some((what, ends, _)) = self.running() else { return };
            return confirm::ask_leave(what, ends, ("Keep Recording", "Stop and Quit"), |app| {
                (app.close_agreed, app.pending_close) = (true, true);
            });
        }
        if recording || self.capture_ui.finishing {
            // finish the recording first (stop, mux, check, import); the close is re-sent after
            hold();
            if recording {
                self.capture_ui.finishing |= self.screen_rec.is_some();
                self.stop_screen_capture();
                self.stop_voiceover();
                self.toast("Finishing the recording, then closing");
            }
            self.close_after_recording = true;
            return;
        }
        let discarded = std::mem::take(&mut self.close_discard);
        let unsaved = self.dirty && !self.still_clean() && self.screenshot.is_none() && !discarded;
        if self.export.is_some() {
            // the export thread stops and cleans up first; the close is sent again once it has finished
            let stop = |app: &mut App| match &app.export {
                Some((prog, _)) => {
                    prog.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                    app.close_after_export = true;
                }
                None => app.pending_close = true, // it was done before the answer came
            };
            hold();
            let Some((what, ends, _)) = self.running().filter(|_| !quiet) else { return stop(self) };
            if unsaved {
                confirm::ask_discard(format!("{what}. {ends}\n{}", self.save_question()), move |app| {
                    app.close_discard = app.dirty; // Discard, not Save
                    stop(app);
                });
            } else {
                confirm::ask_leave(what, ends, ("Keep Exporting", "Stop and Quit"), stop);
            }
        } else if unsaved {
            hold();
            confirm::ask_discard(self.save_question(), |app| (app.close_confirmed, app.pending_close) = (true, true));
        } else {
            self.close_confirmed = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::app::tests::test_app;
    use std::cell::Cell;
    use std::rc::Rc;
    use egui::{ViewportCommand, ViewportEvent, ViewportId};

    fn exporting(app: &mut App) -> Arc<Progress> {
        let p = Progress::new();
        app.export = Some((p.clone(), ExportKind::File { path: "/x/long.mp4".into() }));
        p
    }

    fn edited(name: &str) -> App {
        let mut app = test_app(name);
        app.project.add_text_clip(0.0, 5.0);
        app.dirty = true;
        app
    }

    /// One frame with (or without) a close request: was it held back?
    fn close(app: &mut App, ctx: &egui::Context, asked: bool, quiet: bool) -> bool {
        let mut raw = egui::RawInput::default();
        if asked {
            raw.viewports.entry(ViewportId::ROOT).or_default().events.push(ViewportEvent::Close);
        }
        let out = ctx.run(raw, |ctx| {
            app.poll_close(ctx, quiet);
            confirm::draw(app, ctx);
        });
        out.viewport_output[&ViewportId::ROOT].commands.contains(&ViewportCommand::CancelClose)
    }

    fn questions(app: &App) -> Vec<String> {
        app.confirm_active.iter().map(|p| format!("{} | {}", p.title, p.body)).collect()
    }

    /// The review's UI-2: quitting asks before it throws a running export away.
    #[test]
    fn quitting_asks_about_a_running_export() {
        let (mut app, ctx) = (test_app("close-export"), egui::Context::default());
        let prog = exporting(&mut app);
        assert!(close(&mut app, &ctx, true, false), "the close is held back");
        assert_eq!(questions(&app), ["An export is running | Quitting stops it and deletes the unfinished video."]);
        assert!(!prog.cancel.load(std::sync::atomic::Ordering::SeqCst), "nothing is stopped before the answer");
        confirm::answer_last(&mut app, false);
        assert!(!prog.cancel.load(std::sync::atomic::Ordering::SeqCst) && !app.close_after_export && !app.pending_close);
        close(&mut app, &ctx, true, false);
        confirm::answer_last(&mut app, true);
        assert!(prog.cancel.load(std::sync::atomic::Ordering::SeqCst) && app.close_after_export);
        assert!(close(&mut app, &ctx, true, false) && app.confirm_active.is_empty(), "asked once");
        // stopped: the close that is sent again goes through
        (app.export, app.close_after_export) = (None, false);
        assert!(!close(&mut app, &ctx, true, false) && app.close_confirmed);
    }

    /// With unsaved changes too it is still one question, and Discard is not asked again after the export stopped.
    #[test]
    fn unsaved_changes_and_an_export_are_one_question() {
        let (mut app, ctx) = (edited("close-both"), egui::Context::default());
        let prog = exporting(&mut app);
        assert!(close(&mut app, &ctx, true, false));
        assert_eq!(questions(&app).len(), 1);
        assert!(app.confirm_active[0].body.contains("An export is running") && app.confirm_active[0].body.contains("Save changes"));
        confirm::discard_last(&mut app);
        assert!(prog.cancel.load(std::sync::atomic::Ordering::SeqCst));
        (app.export, app.close_after_export) = (None, false);
        assert!(!close(&mut app, &ctx, true, false) && app.close_confirmed && app.confirm_active.is_empty());
    }

    /// An automation run is not asked: the export stops and the window closes, as before.
    #[test]
    fn a_quiet_run_closes_without_the_question() {
        let (mut app, ctx) = (test_app("close-quiet"), egui::Context::default());
        let prog = exporting(&mut app);
        assert!(close(&mut app, &ctx, true, true));
        assert!(app.confirm_active.is_empty() && app.close_after_export);
        assert!(prog.cancel.load(std::sync::atomic::Ordering::SeqCst));
        app.close_after_export = false;
        app.project.add_text_clip(0.0, 5.0);
        let went = Rc::new(Cell::new(false));
        let w = went.clone();
        app.leave_project(true, move |_| w.set(true));
        assert!(went.get());
    }

    /// Another project while an export runs: asked, unless there is nothing open to leave.
    #[test]
    fn another_project_asks_while_an_export_runs() {
        let (mut app, ctx) = (edited("leave-export"), egui::Context::default());
        app.saved = Some(app.project.to_json()); // saved
        exporting(&mut app);
        let went = Rc::new(Cell::new(0));
        let go = |app: &mut App| {
            let w = went.clone();
            app.leave_project(false, move |_| w.set(w.get() + 1));
        };
        go(&mut app);
        close(&mut app, &ctx, false, false);
        assert_eq!((went.get(), questions(&app).len()), (0, 1));
        confirm::answer_last(&mut app, true);
        assert_eq!(went.get(), 1);
        assert!(app.export.is_some(), "the export goes on");
        app.project = Project::new();
        go(&mut app);
        assert_eq!(went.get(), 2, "nothing is open: go straight on");
    }

    /// The review's UI-3: a second request replaces the question that is up, and nothing is left over after it.
    #[test]
    fn a_second_request_does_not_stack_a_second_question() {
        let (mut app, ctx) = (edited("close-twice"), egui::Context::default());
        let went = Rc::new(Cell::new(0));
        for n in [1, 2] {
            let w = went.clone();
            app.leave_project(false, move |_| w.set(n));
            close(&mut app, &ctx, false, false);
        }
        assert_eq!(questions(&app).len(), 1);
        for _ in 0..2 {
            assert!(close(&mut app, &ctx, true, false));
        }
        assert_eq!(questions(&app).len(), 1);
        confirm::answer_last(&mut app, false);
        assert!(app.confirm_active.is_empty(), "Esc: gone");
        let w = went.clone();
        app.leave_project(false, move |_| w.set(3));
        close(&mut app, &ctx, false, false);
        confirm::discard_last(&mut app);
        close(&mut app, &ctx, false, false);
        assert_eq!((went.get(), questions(&app).len()), (3, 0));
    }

    /// The review's DL5: a number typed but not entered is an edit too when the window is told to close.
    #[test]
    fn a_number_being_typed_lands_before_the_close() {
        let (mut app, ctx) = (test_app("close-typed"), egui::Context::default());
        app.saved = Some(app.project.to_json());
        let mut frame = |app: &mut App, close: bool, events: Vec<egui::Event>| {
            let mut raw = egui::RawInput { events, ..Default::default() };
            if close {
                raw.viewports.entry(ViewportId::ROOT).or_default().events.push(ViewportEvent::Close);
            }
            let mut id = egui::Id::NULL;
            let out = ctx.run(raw, |ctx| {
                app.poll_close(ctx, false);
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut v = app.project.fps;
                    let r = crate::ui::num(ui, &mut v, |v| egui::DragValue::new(v));
                    id = r.id;
                    if r.changed() {
                        (app.project.fps, app.dirty) = (v, true);
                    }
                });
                confirm::draw(app, ctx);
            });
            (id, out.viewport_output[&ViewportId::ROOT].commands.contains(&ViewportCommand::CancelClose))
        };
        let (id, _) = frame(&mut app, false, vec![]);
        ctx.memory_mut(|m| m.request_focus(id));
        frame(&mut app, false, vec![]);
        frame(&mut app, false, vec![egui::Event::Text("47".into())]);
        assert!(!app.dirty, "not entered yet");
        assert!(frame(&mut app, true, vec![]).1, "held back for a frame");
        assert!(app.dirty && app.project.fps.to_string().contains("47"), "{}", app.project.fps);
        assert!(app.pending_close && app.confirm_active.is_empty(), "and sent again");
        assert!(frame(&mut app, true, vec![]).1);
        assert_eq!(questions(&app), ["Unsaved changes | Save changes as a project file (.sedit)?"]);
    }
}
