//! The recorder and macOS's permissions, the App half (`ui::capture_access` draws the rows): Record asks for what
//! it needs and starts by itself once the user has answered; the pane's buttons ask, open System Settings or
//! restart the app. Nothing asks because a pane opened.

use super::*;
use crate::engine::capture::ScreenCaptureOptions;
use crate::mac::access::{self, Access, Kind};
use crate::ui::capture_access::{needs, Ask, State};

impl App {
    /// May this recording start now? Asks for what was never asked - it then starts from `tick` when the user has
    /// answered - and says what else is in the way.
    pub(super) fn capture_allowed(&mut self, o: &ScreenCaptureOptions) -> bool {
        let needs = needs(o);
        if needs.contains(&Kind::Screen) && access::of(Kind::Screen) != Access::Allowed {
            access::ask(Kind::Screen, |_| {}); // quiet when it was asked before
            self.look_at_access();
            self.push_toast(feedback::Toast::new(access::SCREEN_OFF).kind(feedback::ToastKind::Error));
            return false;
        }
        let Some(&first) = needs.iter().find(|k| access::of(**k) == Access::NotAsked) else {
            // (a camera that is off fails with its own words; a microphone that is off leaves its track silent)
            return true;
        };
        self.capture_ui.access_waiting = Some(o.clone());
        self.ask_for(first);
        false
    }

    /// The same for a snapshot: asks once, and says what to do.
    pub(super) fn snapshot_allowed(&mut self, webcam: bool) -> bool {
        let (k, off) = if webcam { (Kind::Camera, access::CAMERA_OFF) } else { (Kind::Screen, access::SCREEN_OFF) };
        match access::of(k) {
            Access::Allowed => return true,
            Access::NotAsked if webcam => {
                self.ask_for(k);
                self.toast("Take the snapshot again once the camera is allowed");
            }
            a => {
                if a == Access::NotAsked {
                    self.ask_for(k);
                }
                self.push_toast(feedback::Toast::new(off).kind(feedback::ToastKind::Error));
            }
        }
        false
    }

    /// Pause or resume the running recording. False when there is none.
    pub(super) fn pause_screen_capture(&mut self, on: bool) -> bool {
        let Some(p) = self.screen_rec.as_ref().and_then(|(c, _)| c.pauses()) else { return false };
        p.set(on);
        self.capture_ui.paused = on;
        true
    }

    fn ask_for(&mut self, k: Kind) {
        let ctx = self.capture_ui.ctx.clone();
        access::ask(k, move |_| {
            if let Some(c) = &ctx {
                c.request_repaint();
            }
        });
        self.look_at_access();
    }

    /// Look up what is allowed (now, and once a second while the pane shows).
    fn look_at_access(&mut self) {
        self.capture_ui.access = State::look();
        self.capture_ui.access_at = Some(Instant::now());
    }

    pub(super) fn refresh_access(&mut self) {
        if self.capture_ui.access_at.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            if self.capture_ui.access_at.is_none() {
                std::thread::spawn(crate::engine::encoders::start); // which hardware encoder works, before Record needs it
            }
            let before = self.capture_ui.access;
            self.look_at_access();
            if before != self.capture_ui.access {
                // what failed for want of it starts over: the preview, the meters
                self.capture_ui.preview = None;
                self.capture_ui.meter_key.clear();
            }
        }
    }

    pub(super) fn capture_ask(&mut self, a: Ask, ctx: &egui::Context) {
        match a {
            Ask::Allow(k) => self.ask_for(k),
            Ask::Settings(k) => {
                // the app is only in the screen's list once it has asked
                if k == Kind::Screen && access::of(k) == Access::NotAsked {
                    self.ask_for(k);
                }
                if !access::open_settings(k) {
                    self.toast("System Settings didn't open");
                }
            }
            Ask::Restart => {
                self.capture_ui.restart = Some(Instant::now());
                ctx.send_viewport_cmd(egui::ViewportCommand::Close); // asks about unsaved changes first
            }
        }
    }
}

/// FRAME_HOOKS: a recording that waited for the user's answer starts now that it is there.
pub(super) fn tick(app: &mut App, _ctx: &egui::Context) {
    let Some(o) = &app.capture_ui.access_waiting else { return };
    if app.screen_rec.is_some() {
        app.capture_ui.access_waiting = None;
        return;
    }
    let open = needs(o).into_iter().find(|k| access::of(*k) == Access::NotAsked);
    match open {
        // one question at a time: the next one, once this one is answered
        Some(k) if app.capture_ui.access.of(k) != Access::NotAsked => app.ask_for(k),
        Some(_) => {}
        None => {
            if let Some(o) = app.capture_ui.access_waiting.take() {
                app.start_screen_capture(o);
            }
        }
    }
}

/// WINDOW_DRAWERS: the window closes this frame, and Restart asked for it: open the app again once this one is gone.
pub(super) fn windows(app: &mut App, ctx: &egui::Context) {
    if !app.close_confirmed || !ctx.input(|i| i.viewport().close_requested()) {
        return;
    }
    // (a Restart whose close was called off in the unsaved-changes question isn't meant an hour later)
    if app.capture_ui.restart.take().is_some_and(|t| t.elapsed() < Duration::from_secs(120)) {
        access::reopen_after_exit(app.project_path.as_deref());
    }
}
