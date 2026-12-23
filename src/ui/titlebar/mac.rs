//! The title bar on macOS: the same row, with the system's traffic lights in it (`mac::window::place_lights`)
//! instead of buttons of our own. Corners, outline, shadow, resizing and full screen are the system's.
//! Same names and shapes as the Windows ones beside it, so callers don't know the platform.

use super::{palette, BUTTON};
use crate::mac::window::{self, TitleClick};
use crate::theme::Palette;
use eframe::egui::{self, pos2, vec2, Align2, FontId, Rect, Ui};

/// The title row drawn last in a viewport, so the traffic lights can follow it.
#[derive(Clone, Copy)]
struct Row {
    height: f32,
    opacity: f32,
    frame: u64,
}

fn key(ctx: &egui::Context, what: &'static str) -> egui::Id {
    egui::Id::new((what, ctx.viewport_id()))
}

fn full(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
}

/// The bar's empty area. Call it before the bar's own widgets, so they sit on top of it.
pub fn drag_area(ui: &mut Ui, rect: Rect, maximized: bool) {
    let ctx = ui.ctx().clone();
    let row = Row { height: rect.height() * ctx.zoom_factor(), opacity: ui.opacity(), frame: ctx.cumulative_frame_nr() };
    let id = key(&ctx, "titlebar-row");
    ctx.data_mut(|d| d.insert_temp(id, row));
    let bar = ui.interact(rect, ui.id().with("titlebar"), super::BAR);
    if full(&ctx) {
        return; // nothing to move or zoom there
    }
    if bar.drag_started() && !window::start_drag() {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if bar.double_clicked() {
        match window::title_double_click() {
            TitleClick::Zoom => ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized)),
            TitleClick::Minimize => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
            TitleClick::Nothing => {}
        }
    }
}

/// None of ours: the empty rect at the bar's right edge, for the callers that keep clear of them.
pub fn caption_buttons(_: &mut Ui, _: &Palette, bar: Rect, _maximized: bool) -> Rect {
    Rect::from_min_max(bar.right_top(), bar.right_bottom())
}

/// The space the traffic lights take at the bar's left (none in full screen).
pub fn inset(ctx: &egui::Context) -> f32 {
    if full(ctx) {
        return 0.0;
    }
    let id = key(ctx, "titlebar-inset"); // (first: an id asked for inside `data` would wait for itself)
    ctx.data(|d| d.get_temp::<f32>(id)).filter(|w| *w > 0.0).unwrap_or(78.0) / ctx.zoom_factor()
}

/// The system resizes the window at its edges.
pub fn resize_edges(_: &egui::Context, _: Rect) {}

/// Full screen on / off for the viewport `ctx` is in: the system's own, in a Space. A window the user had
/// already made full screen (the green button) stays so when the app's own full screen view ends.
pub fn set_fullscreen(ctx: &egui::Context, on: bool) {
    let id = key(ctx, "fullscreen-was-on");
    if on {
        let was = full(ctx);
        ctx.data_mut(|d| d.insert_temp(id, was));
        if !was {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
        }
    } else if !ctx.data_mut(|d| d.remove_temp::<bool>(id)).unwrap_or(false) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
    }
}

/// Did the system change this viewport's full screen since the last call? Some(its state now) once per change;
/// the app's own flags follow it (the green button, Mission Control, a full screen that failed).
pub fn fullscreen_changed(ctx: &egui::Context) -> Option<bool> {
    let now = full(ctx);
    let (seen, kept) = (key(ctx, "fullscreen-seen"), key(ctx, "fullscreen-was-on"));
    let was = ctx.data_mut(|d| {
        if !now {
            d.remove::<bool>(kept); // nothing left to keep
        }
        std::mem::replace(d.get_temp_mut_or(seen, false), now)
    });
    (was != now).then_some(now)
}

/// Once a frame, in the window's viewport: the traffic lights where the row is, the window's own colour.
pub fn frame_style(ctx: &egui::Context, hwnd: impl FnOnce() -> Option<crate::winpos::Handle>) {
    let Some(w) = hwnd() else { return };
    let now = ctx.cumulative_frame_nr();
    let (row, room) = (key(ctx, "titlebar-row"), key(ctx, "titlebar-inset"));
    let row = ctx.data(|d| d.get_temp::<Row>(row)).filter(|r| r.frame + 1 >= now);
    let inset = window::place_lights(&w, row.map(|r| (r.height as f64, r.opacity as f64)));
    if inset > 0.0 {
        ctx.data_mut(|d| d.insert_temp(room, inset as f32));
    }
    let bg = palette(ctx).bg;
    // dark or light by the colour itself: a palette may be dark under the light theme
    let dark = (bg.r() as u32 * 3 + bg.g() as u32 * 6 + bg.b() as u32) / 10 < 128;
    let want = ([bg.r(), bg.g(), bg.b()], dark, ctx.input(|i| i.raw.system_theme));
    let id = key(ctx, "titlebar-tint");
    if ctx.data(|d| d.get_temp(id)) != Some(want) {
        ctx.data_mut(|d| d.insert_temp(id, want));
        window::tint(&w, want.0, want.1);
    }
}

/// Every other Simple Editor window (a popped-out pane, a screen window, the HTML editor, the recorder).
pub fn viewport(title: impl Into<String>) -> egui::ViewportBuilder {
    window::builder(egui::ViewportBuilder::default().with_title(title))
}

/// Such a window's chrome, called first inside its viewport, before its panels: the title row, its name in the
/// middle. Close asks that viewport to close (`close_requested`), as everywhere.
pub fn window(ctx: &egui::Context, title: &str) {
    let pal = palette(ctx);
    let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    crate::theme::aero_wallpaper(ctx);
    if !full(ctx) {
        let frame = super::bar_frame(egui::Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin::ZERO));
        egui::TopBottomPanel::top("titlebar").frame(frame).exact_height(BUTTON.y).show(ctx, |ui| {
            let bar = ui.max_rect();
            drag_area(ui, bar, max);
            let left = inset(ctx);
            let space = Rect::from_min_max(pos2(bar.left() + left, bar.top()), bar.right_bottom() - vec2(8.0, 0.0));
            let text = ui.painter().layout_no_wrap(title.to_owned(), FontId::proportional(13.0), pal.text);
            // the middle of the window, or right of the lights when it is too narrow for that
            let x = (bar.center().x - text.size().x / 2.0).max(space.left());
            let at = Align2::LEFT_CENTER.anchor_size(pos2(x, bar.center().y), text.size()).min;
            ui.painter().with_clip_rect(space).galley(at, text, pal.text);
        });
    }
    frame_style(ctx, || crate::winpos::thread_window(title));
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, ViewportCommand as V, ViewportId};

    struct Win {
        ctx: egui::Context,
        fullscreen: bool,
        t: f64,
    }

    impl Win {
        fn new() -> Self {
            Self { ctx: egui::Context::default(), fullscreen: false, t: 0.0 }
        }
        fn frame(&mut self, events: Vec<Event>, ui: impl FnMut(&egui::Context)) -> Vec<V> {
            self.t += 0.02;
            let mut raw = egui::RawInput {
                time: Some(self.t),
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
                events,
                ..Default::default()
            };
            raw.viewports.entry(ViewportId::ROOT).or_default().fullscreen = Some(self.fullscreen);
            let out = self.ctx.run(raw, ui);
            out.viewport_output.get(&ViewportId::ROOT).map(|v| v.commands.clone()).unwrap_or_default()
        }
    }

    #[test]
    fn the_bar_draws_no_window_buttons_and_keeps_clear_of_the_lights() {
        let mut w = Win::new();
        let mut at = Rect::NOTHING;
        let bar = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 32.0));
        let (mut windowed, mut fullscreen) = (0.0, 1.0);
        w.frame(vec![], |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| at = caption_buttons(ui, &palette(ctx), bar, false));
            windowed = inset(ctx);
        });
        assert_eq!((at.left(), at.width()), (800.0, 0.0));
        assert!(windowed > 60.0);
        w.fullscreen = true;
        w.frame(vec![], |ctx| fullscreen = inset(ctx));
        assert_eq!(fullscreen, 0.0);
    }

    #[test]
    fn full_screen_the_user_made_outlives_the_apps_own() {
        let mut w = Win::new();
        // F11 from a window: the system's full screen, on and off
        assert_eq!(w.frame(vec![], |c| set_fullscreen(c, true)), [V::Fullscreen(true)]);
        w.fullscreen = true;
        assert_eq!(w.frame(vec![], |c| set_fullscreen(c, false)), [V::Fullscreen(false)]);
        // the green button first, then F11 twice: still full screen
        assert!(w.frame(vec![], |c| set_fullscreen(c, true)).is_empty());
        assert!(w.frame(vec![], |c| set_fullscreen(c, false)).is_empty());
        // F11 once more: on is on again, off now leaves nothing behind
        assert_eq!(w.frame(vec![], |c| set_fullscreen(c, false)), [V::Fullscreen(false)]);
    }

    #[test]
    fn a_change_by_the_system_is_seen_once() {
        let mut w = Win::new();
        let mut seen = Vec::new();
        for on in [false, true, true, false, false] {
            w.fullscreen = on;
            w.frame(vec![], |c| seen.push(fullscreen_changed(c)));
        }
        assert_eq!(seen, [None, Some(true), None, Some(false), None]);
    }

    #[test]
    fn the_empty_bar_does_nothing_in_full_screen() {
        let mut w = Win::new();
        w.fullscreen = true;
        let at = pos2(300.0, 16.0);
        let ui = |ctx: &egui::Context| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                drag_area(ui, Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 32.0)), false);
            });
        };
        let press = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut cmds = w.frame(vec![Event::PointerMoved(at)], ui);
        for _ in 0..2 {
            cmds.extend(w.frame(vec![press(true)], ui));
            cmds.extend(w.frame(vec![press(false)], ui));
        }
        cmds.extend(w.frame(vec![press(true)], ui));
        cmds.extend(w.frame(vec![Event::PointerMoved(at + vec2(60.0, 0.0))], ui));
        assert!(cmds.is_empty(), "{cmds:?}");
    }
}
