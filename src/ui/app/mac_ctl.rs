//! The editor's side of what macOS asks (`mac::app`): documents from Finder, quitting at log-out, ⌘W, the
//! native menu, and the marks a Mac window shows (the dot of an unsaved document, Recent Items).

use super::*;
use crate::mac::app::{self as mac, MenuItem, Request};
use std::cell::{Cell, RefCell};

pub(crate) fn docs_url() -> &'static str {
    menus::DOCS_URL
}

/// The issue form with the version filled in, as Help ▸ Report a Bug….
pub(crate) fn bug_report_url() -> String {
    format!("{}?template=bug_report.yml&labels=bug+report&version={}", menus::ISSUES_URL, env!("CARGO_PKG_VERSION"))
}

/// FRAME_HOOK.
pub(super) fn tick(app: &mut App, ctx: &egui::Context) {
    // the green button, Mission Control, Esc in the system's own full screen: the picture-only view ends with it
    if crate::ui::titlebar::fullscreen_changed(ctx) == Some(false) {
        app.fullscreen = false;
    }
    closing(app, ctx);
    marks(app);
    mac::busy(busy(app));
    for r in leaving(ctx) {
        match r {
            Request::Open(files) => open(app, files),
            Request::CloseFront => close_front(app, ctx),
            Request::Menu(m) => app.pending_actions.push(match m {
                MenuItem::Settings => Action::Settings,
                MenuItem::Shortcuts => Action::CheatSheet,
                MenuItem::WhatsNew => Action::WhatsNew,
            }),
        }
    }
}

/// What was asked. A number still being typed is an edit of the project a ⌘W or a document may close: it lands in
/// this frame, and they are looked at in the next one (`poll_close` does the same for a closing window).
fn leaving(ctx: &egui::Context) -> Vec<Request> {
    thread_local!(static HELD: Cell<bool> = const { Cell::new(false) });
    let requests = mac::take();
    if HELD.replace(false) {
        crate::ui::commit_typed_done(ctx);
    } else if requests.iter().any(|r| !matches!(r, Request::Menu(_))) && crate::ui::commit_typed(ctx) {
        HELD.set(true);
        mac::put_back(requests);
        return Vec::new();
    }
    requests
}

fn busy(app: &App) -> bool {
    app.export.is_some() || app.screen_rec.is_some() || app.voice_rec.is_some()
}

/// Nothing of the close is under way: no question open, no recording or export being ended for it.
fn close_settled(app: &App) -> bool {
    app.confirm_active.is_empty() && !app.close_confirmed && !app.pending_close
        && !app.close_after_recording && !app.close_after_export
}

/// A close that has something to ask or finish is brought in front of the user; a log-out that waits for the
/// answer hears "no" when the question was cancelled ("yes" is said where the window really closes).
fn closing(app: &mut App, ctx: &egui::Context) {
    thread_local!(static ASKED: Cell<bool> = const { Cell::new(false) });
    if ctx.input(|i| i.viewport().close_requested()) {
        ASKED.with(|a| a.set(true));
        if (app.dirty && app.screenshot.is_none()) || busy(app) {
            if let Some(w) = mac::main_window() {
                mac::show(&w);
            }
        }
    } else if ASKED.with(|a| a.get()) && close_settled(app) {
        ASKED.with(|a| a.set(false));
        mac::answer_quit(false);
    }
}

fn marks(app: &App) {
    let Some(w) = mac::main_window() else { return };
    if w.isDocumentEdited() != app.dirty {
        w.setDocumentEdited(app.dirty);
    }
    thread_local!(static NOTED: RefCell<Option<PathBuf>> = const { RefCell::new(None) });
    NOTED.with(|n| {
        let mut n = n.borrow_mut();
        if *n != app.project_path {
            *n = app.project_path.clone();
            if let Some(p) = n.as_ref().filter(|_| !crate::winpos::quiet()) {
                mac::note_recent(p);
            }
        }
    });
}

/// Documents opened from Finder, the Dock or another copy of the app (`mac::app::plan` says what goes where).
fn open(app: &mut App, files: Vec<PathBuf>) {
    let plan = mac::plan(files);
    for f in plan.players.iter().chain(&plan.more_editors) {
        if let Err(e) = mac::spawn(&[f.into()]) {
            app.toast(format!("Can't open {}: {e}", f.display()));
        }
    }
    if plan.editor.is_empty() {
        return;
    }
    if let Some(w) = mac::main_window() {
        mac::show(&w);
    }
    if plan.editor.first() == app.project_path.as_ref() {
        return; // it is what is open
    }
    let template = |p: &PathBuf| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(crate::engine::templates::EXT));
    let (templates, files): (Vec<_>, Vec<_>) = plan.editor.into_iter().partition(template);
    if !templates.is_empty() {
        gallery_mine::import(app, &templates);
    }
    let (pages, files): (Vec<_>, Vec<_>) = files.into_iter().partition(|p| html_ctl::is_html_file(p));
    for p in &pages {
        html_ctl::import_with_undo(app, p, None);
    }
    if !files.is_empty() {
        app.open_or_import(&files);
    }
}

/// The start of the menu row: room for the traffic lights, then Home (Windows: the app's icon, which no Mac
/// window has there).
pub(super) fn home_button(app: &App, ui: &mut egui::Ui, out: &mut Vec<Action>) {
    let ctx = ui.ctx().clone();
    ui.add_space((crate::ui::titlebar::inset(&ctx) - ui.cursor().left()).max(0.0));
    if app.settings.home_page {
        let id = egui::Id::new("se-home");
        if crate::ui::titlebar::named_button(ui, &app.palette, id, tools::Glyph::Home, "Home", 0.0, false).clicked() {
            out.push(Action::GoHome);
        }
    }
}

/// ⌘W in the editor's own window, from the inside out: a window over the panes, the sequence tab, the project
/// (back to Home), and from there the window - each through what its own close does. A question is answered first.
fn close_front(app: &mut App, ctx: &egui::Context) {
    if !app.confirm_active.is_empty() || crate::ui::close_front_window(ctx, app.cmd_palette.open) {
        return;
    }
    if app.project.editing.is_some() {
        timeline_tabs::close(app, app.project.editing);
    } else if app.settings.home_page && !home_ctl::showing(app) {
        home_ctl::go_home(app);
    } else {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::app::tests::test_app;

    /// The review's DL5 for ⌘W and a document from Finder: a number typed but not entered is an edit, so leaving asks.
    #[test]
    fn a_number_being_typed_lands_before_the_project_is_left() {
        for request in [Request::CloseFront, Request::Open(vec!["/x/other.sedit".into()])] {
            let (mut app, ctx) = (test_app("cmd-w-typed"), egui::Context::default());
            app.settings.home_page = true;
            app.project.add_text_clip(0.0, 5.0);
            app.saved = Some(app.project.to_json());
            let frame = |app: &mut App, events: Vec<egui::Event>| {
                let mut id = egui::Id::NULL;
                let _ = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
                    tick(app, ctx);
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
                id
            };
            let id = frame(&mut app, vec![]);
            ctx.memory_mut(|m| m.request_focus(id));
            frame(&mut app, vec![]);
            frame(&mut app, vec![egui::Event::Text("47".into())]);
            assert!(!app.dirty, "not entered yet");
            mac::put_back(vec![request.clone()]);
            for _ in 0..3 {
                frame(&mut app, vec![]);
            }
            assert!(app.project.fps.to_string().contains("47"), "{request:?}: {}", app.project.fps);
            assert_eq!(app.confirm_active.len(), 1, "{request:?}: asked");
            assert!(!app.home.open && mac::take().is_empty());
        }
    }

    /// The review's UI-4: ⌘W closes a window over the panes, also one whose text box is in use, before the project,
    /// and never goes Home under a question.
    #[test]
    fn cmd_w_closes_the_window_in_front_first() {
        let (mut app, ctx) = (test_app("cmd-w"), egui::Context::default());
        app.settings.home_page = true;
        app.project.add_text_clip(0.0, 5.0);
        app.saved = Some(app.project.to_json());
        let mut frame = |app: &mut App, close: bool| {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                if close {
                    close_front(app, ctx);
                }
                app.url_window(ctx);
                whatsnew::window(app, ctx);
                crate::ui::find_ui::window(ctx, &mut app.find, &app.project);
                confirm::draw(app, ctx);
            });
        };
        app.url_dialog = Some((String::new(), false));
        frame(&mut app, false);
        frame(&mut app, true);
        assert!(app.url_dialog.is_none() && !app.home.open);
        app.find.open = true; // its box takes the keyboard every frame
        frame(&mut app, false);
        assert!(crate::ui::typing(&ctx));
        frame(&mut app, true);
        assert!(!app.find.open && !app.home.open);
        app.whatsnew_open = true;
        frame(&mut app, false);
        frame(&mut app, true);
        assert!(!app.whatsnew_open && !app.home.open);
        for _ in 0..3 {
            frame(&mut app, false);
        }
        app.dirty = true;
        app.project.add_text_clip(5.0, 5.0);
        for _ in 0..2 {
            frame(&mut app, true);
        }
        assert_eq!(app.confirm_active.len(), 1, "one question");
        confirm::discard_last(&mut app);
        assert!(app.home.open);
    }
}
