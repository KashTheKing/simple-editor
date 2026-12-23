//! The player's side of what macOS asks (`mac::app`): documents, the system's own full screen, the mini
//! player's corner. And which app a launch becomes, now that Finder names the file after the start.

use super::{engine::Engine, PlayerApp, Restore, Root};
use crate::mac::{app, window};
use crate::ui::titlebar;
use crate::winpos;
use eframe::egui::{self, ViewportCommand as V};
use std::path::PathBuf;

/// eframe's app creator for the editor's launch: the editor, or the player when the document that launched the
/// app is a media file (Windows knows that before the window exists, `main`).
pub fn root(cc: &eframe::CreationContext<'_>, open: Option<PathBuf>, screenshot: Option<PathBuf>) -> Box<dyn eframe::App> {
    let open = open.or_else(app::launch_document);
    if let Some(path) = open.as_ref().filter(|p| screenshot.is_none() && p.is_file() && super::folder::is_playable(p)) {
        crate::crashguard::graphics_ready(); // the editor's start is over; the player keeps no such note
        let engine = Engine::start(path, 0.0, false, true);
        let title = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        cc.egui_ctx.send_viewport_cmd(V::Title(title));
        cc.egui_ctx.send_viewport_cmd(V::MinInnerSize(egui::vec2(320.0, 180.0)));
        if !winpos::background() {
            winpos::place_on_cursor_monitor(cc);
            winpos::open_maximized();
        }
        return Box::new(Root::Player(Box::new(PlayerApp::new(&cc.egui_ctx, engine))));
    }
    app::be_the_editor();
    Box::new(Root::Editor(Box::new(crate::ui::app::App::new(cc, open, screenshot))))
}

impl Root {
    /// Once a frame, after the app's own.
    pub(super) fn mac_tick(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        app::attach(ctx);
        let win = winpos::hwnd_of(frame);
        if let Some(w) = &win {
            app::set_main_window(w);
        }
        #[cfg(debug_assertions)]
        crate::mac::probe::tick(ctx);
        match self {
            Root::Editor(_) => app::be_the_editor(), // (`mac_ctl` does the rest)
            Root::Player(p) => p.mac_tick(ctx, win.as_deref()),
        }
    }
}

impl PlayerApp {
    fn mac_tick(&mut self, ctx: &egui::Context, win: Option<&objc2_app_kit::NSWindow>) {
        if ctx.input(|i| i.viewport().close_requested()) {
            app::answer_quit(true); // a player never has anything to ask
        }
        // the green button, Mission Control: the player's own flag says what the window is
        if let Some(full) = titlebar::fullscreen_changed(ctx).filter(|_| self.mini.is_none()) {
            self.fullscreen = full;
        }
        if win.is_some_and(window::mini_waiting) {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        for r in app::take() {
            let app::Request::Open(files) = r else { continue };
            for e in open_elsewhere(files).into_iter().filter_map(Result::err) {
                self.say(e, None);
            }
        }
    }

    /// `toggle_mini` on macOS: the window in the corner of its screen, over everything, on every Space.
    pub(super) fn mac_mini(&mut self, ctx: &egui::Context) {
        let Some(w) = app::main_window() else { return };
        if let Some(r) = self.mini.take() {
            let rect = r.rect.map(|r| window::RECT { left: r.min.x as i32, top: r.min.y as i32, right: r.max.x as i32, bottom: r.max.y as i32 });
            window::unmini(&w, rect);
            if r.fullscreen {
                self.fullscreen = true;
                titlebar::set_fullscreen(ctx, true);
            }
            return;
        }
        let vp = ctx.input(|i| i.viewport().clone());
        // desktop points; a full screen window's frame is no place to come back to
        let rect = vp.outer_rect.filter(|_| !self.fullscreen).map(|r| r * ctx.zoom_factor());
        self.mini = Some(Restore { maximized: vp.maximized.unwrap_or(false), fullscreen: self.fullscreen, rect });
        if self.fullscreen {
            self.fullscreen = false;
            titlebar::set_fullscreen(ctx, false);
        }
        let aspect = self.info.as_ref().filter(|i| i.has_video && i.size.1 > 0).map_or(16.0 / 9.0, |i| i.size.0 as f64 / i.size.1 as f64);
        window::mini(&w, (400.0, (400.0 / aspect).clamp(180.0, 400.0)));
    }
}

/// Documents a player is given (macOS hands them to any running copy): each media file a player of its own, a
/// project to the editor.
fn open_elsewhere(files: Vec<PathBuf>) -> Vec<Result<(), String>> {
    let p = app::plan(files);
    let mut out: Vec<_> = p.players.iter().chain(&p.more_editors).map(|f| app::spawn(&[f.into()])).collect();
    out.extend(p.editor.iter().map(|f| app::hand_to_editor(f)));
    out
}
