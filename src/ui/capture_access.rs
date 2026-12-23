//! What macOS doesn't let the recorder use yet, in the Screen Recording pane: a row each for the screen, the
//! microphone and the camera when the picked source needs it - its state and the button that gets on with it.
//! Nothing here asks by itself: the rows only show what `mac::access` reports.

use crate::engine::capture::{CaptureSource, ScreenCaptureOptions};
use crate::mac::access::{self, Access, Kind};
use crate::engine::screen_grab::Frame;
use crate::engine::wgc::AppWindow;
use eframe::egui;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// What the app last looked up (once a second while the pane is on screen).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct State {
    pub screen: Access,
    pub mic: Access,
    pub camera: Access,
}

impl State {
    pub fn look() -> State {
        State { screen: access::of(Kind::Screen), mic: access::of(Kind::Mic), camera: access::of(Kind::Camera) }
    }
    pub fn of(&self, k: Kind) -> Access {
        match k {
            Kind::Screen => self.screen,
            Kind::Mic => self.mic,
            Kind::Camera => self.camera,
        }
    }
}

/// What a recording with these options uses.
pub fn needs(o: &ScreenCaptureOptions) -> Vec<Kind> {
    let (system, mic, app) = o.sources();
    let webcam = matches!(o.source, CaptureSource::Webcam(_));
    let mut v = Vec::new();
    if !webcam || system || app.is_some() {
        v.push(Kind::Screen);
    }
    if mic {
        v.push(Kind::Mic);
    }
    if webcam || o.bubble.is_some() {
        v.push(Kind::Camera);
    }
    v
}

/// What the app should do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Allow(Kind),
    Settings(Kind),
    Restart,
}

/// The rows for what `needs` has and `state` hasn't. Draws nothing when everything is allowed.
pub fn rows(ui: &mut egui::Ui, state: &State, needs: &[Kind]) -> Option<Ask> {
    let missing: Vec<Kind> = needs.iter().copied().filter(|k| state.of(*k) != Access::Allowed).collect();
    if missing.is_empty() {
        return None;
    }
    let mut ask = None;
    egui::Grid::new("rec_access").num_columns(3).spacing([12.0, 6.0]).show(ui, |ui| {
        for k in missing {
            ui.label(match k {
                Kind::Screen => "Screen",
                Kind::Mic => "Microphone",
                Kind::Camera => "Camera",
            });
            let warn = ui.visuals().warn_fg_color;
            let a = state.of(k);
            ui.colored_label(warn, match a {
                Access::NotAsked => "Not allowed yet",
                Access::Restart => "On after a restart",
                _ => "Off",
            });
            ui.horizontal(|ui| {
                if a == Access::NotAsked && ui.button("Allow…").on_hover_text("macOS asks whether Simple Editor may use it").clicked() {
                    ask = Some(Ask::Allow(k));
                }
                if a == Access::Restart && ui.button("Restart").on_hover_text("Close Simple Editor and open it again: macOS applies the switch then").clicked() {
                    ask = Some(Ask::Restart);
                }
                if (a != Access::NotAsked || k == Kind::Screen)
                    && ui.button("System Settings").on_hover_text("Open the page with Simple Editor's switch").clicked()
                {
                    ask = Some(Ask::Settings(k));
                }
            });
            ui.end_row();
        }
    });
    ui.add_space(4.0);
    ask
}

/// The application list's small window pictures: taken in the background when the list opens.
#[derive(Default)]
pub struct Thumbs {
    of: Vec<isize>,
    landed: Arc<Mutex<Vec<(isize, Frame)>>>,
    pictures: HashMap<isize, egui::TextureHandle>,
}

impl Thumbs {
    const SIZE: (usize, usize) = (112, 70);

    /// Take pictures of `apps` unless they are taken already (a new list, after Refresh, is taken again).
    pub fn of(&mut self, apps: &[AppWindow], ctx: &egui::Context) {
        let ids: Vec<isize> = apps.iter().map(|a| a.hwnd).collect();
        if self.of != ids {
            *self = Thumbs { of: ids.clone(), ..Default::default() };
            let (landed, ctx) = (self.landed.clone(), ctx.clone());
            std::thread::spawn(move || {
                crate::mac::capturekit::thumbnails(&ids, Self::SIZE, |id, f| {
                    landed.lock().unwrap_or_else(|e| e.into_inner()).push((id, f));
                    ctx.request_repaint();
                })
            });
        }
        for (id, f) in std::mem::take(&mut *self.landed.lock().unwrap_or_else(|e| e.into_inner())) {
            let img = egui::ColorImage::from_rgba_unmultiplied(f.size, &f.rgba);
            self.pictures.insert(id, ctx.load_texture(format!("app-thumb-{id}"), img, egui::TextureOptions::LINEAR));
        }
    }

    /// The window's picture, or its empty place while there is none (rows keep their height).
    pub fn show(&self, ui: &mut egui::Ui, id: isize) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(56.0, 35.0), egui::Sense::hover());
        match self.pictures.get(&id) {
            Some(t) => drop(egui::Image::new((t.id(), rect.size())).paint_at(ui, rect)),
            None => drop(ui.painter().rect_filled(rect, 2, ui.visuals().extreme_bg_color)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::capture::{default_tracks, AudioMode};
    use crate::engine::webcam::{Bubble, CamSpec};

    #[test]
    fn a_recording_needs_what_it_uses() {
        let cam = CamSpec { device: "C".into(), ..Default::default() };
        let o = ScreenCaptureOptions { audio: AudioMode::None, ..Default::default() };
        assert_eq!(needs(&o), [Kind::Screen]);
        let o = ScreenCaptureOptions { audio: AudioMode::Both, tracks: default_tracks(), ..o };
        assert_eq!(needs(&o), [Kind::Screen, Kind::Mic]);
        let b = Bubble { cam: cam.clone(), size: 100, corner: Default::default() };
        assert_eq!(needs(&ScreenCaptureOptions { bubble: Some(b), ..o.clone() }), [Kind::Screen, Kind::Mic, Kind::Camera]);
        // a camera and a microphone need no screen; the system's sound is behind the screen's switch
        let o = ScreenCaptureOptions { source: CaptureSource::Webcam(cam), audio: AudioMode::Mic, tracks: Vec::new(), ..o };
        assert_eq!(needs(&o), [Kind::Mic, Kind::Camera]);
        assert_eq!(needs(&ScreenCaptureOptions { audio: AudioMode::System, ..o }), [Kind::Screen, Kind::Camera]);
    }

    /// Each state has its buttons, and a click on one asks for just that.
    #[test]
    fn rows_offer_the_next_step() {
        let run = |state: State, click: &str| {
            let ctx = egui::Context::default();
            let mut ask = None;
            let mut at = None;
            for i in 0..4 {
                let mut input = egui::RawInput::default();
                if let (Some(p), 2 | 3) = (at, i) {
                    input.events.push(egui::Event::PointerMoved(p));
                    input.events.push(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: i == 2, modifiers: Default::default() });
                }
                let out = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| ask = rows(ui, &state, &[Kind::Screen, Kind::Mic, Kind::Camera]).or(ask));
                });
                for s in &out.shapes {
                    if let egui::Shape::Text(t) = &s.shape {
                        if t.galley.text() == click {
                            at = Some(t.pos + t.galley.size() / 2.0);
                        }
                    }
                }
            }
            (at.is_some(), ask)
        };
        let ok = State::default();
        assert_eq!(run(ok, "Screen"), (false, None), "all allowed: no rows");
        assert_eq!(run(State { screen: Access::NotAsked, ..ok }, "Allow…"), (true, Some(Ask::Allow(Kind::Screen))));
        assert_eq!(run(State { screen: Access::Restart, ..ok }, "Restart"), (true, Some(Ask::Restart)));
        assert_eq!(run(State { camera: Access::Denied, ..ok }, "System Settings"), (true, Some(Ask::Settings(Kind::Camera))));
        assert_eq!(run(State { mic: Access::NotAsked, ..ok }, "System Settings"), (false, None), "it isn't in the list before it was asked");
    }
}
