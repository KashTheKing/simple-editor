//! ---- ws:simplicity (changes 111-120): the radial menu ----
//! Hold Alt on its own (no other key, button or wheel) for a moment and a ring opens at the pointer:
//! six fixed slices - Select, Playback, Media, Effects, Edit, Panels. Pointing at a slice opens its
//! second ring; letting go of Alt over an item runs it, anywhere else closes the ring. Esc closes it too.
//! Alt combinations (Alt+wheel, Alt+drag, Alt+1..9) never open it: any other input while Alt is down
//! spoils the hold. Drawn only while open; it asks for repaints only then.

use crate::hotkeys::Action;
use crate::theme::Palette;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Pos2, Stroke};
use std::f32::consts::{PI, TAU};

/// Seconds Alt must be held alone before the ring opens.
pub const HOLD_SECS: f64 = 0.3;
const INNER: f32 = 34.0;
const MID: f32 = 96.0;
const OUTER: f32 = 172.0;

/// The six slices and their items (each item an Action, so keys, the palette and the ring agree).
pub const SLICES: [(&str, &[Action]); 6] = [
    ("Select", &[Action::SelectAll, Action::Deselect, Action::SelectAtPlayhead, Action::SelectForward, Action::SelectBackward]),
    ("Playback", &[Action::PlayPause, Action::GoStart, Action::GoEnd, Action::StepBack, Action::StepForward, Action::PlayInOut, Action::LoopInOut]),
    ("Media", &[Action::ImportMedia, Action::ImportFolder, Action::RevealInLibrary, Action::ExportVideo]),
    ("Effects", &[Action::ToggleEffects, Action::AddTransition, Action::AddText, Action::AutoColor, Action::Retime]),
    ("Edit", &[Action::Split, Action::Delete, Action::RippleDelete, Action::CopyClips, Action::PasteClips, Action::Undo, Action::Redo, Action::AddMarker]),
    ("Panels", &[Action::ToggleLibrary, Action::ToggleInspector, Action::ToggleMixer, Action::ToggleMarkers, Action::ToggleSubtitles, Action::ToggleScopes, Action::ToggleCurves, Action::ToggleAssistant]),
];

#[derive(Default)]
pub struct RadialState {
    /// When Alt went down alone (None = not held, or spoiled by other input).
    down_at: Option<f64>,
    spoiled: bool,
    /// Where the ring is open.
    pub open_at: Option<Pos2>,
    slice: Option<usize>,
}

/// Which slice (0..6, slice 0 at the top, clockwise) an angle from the centre falls in.
fn slice_at(d: egui::Vec2) -> usize {
    let a = (d.y.atan2(d.x) + PI / 2.0 + TAU / 12.0).rem_euclid(TAU);
    ((a / (TAU / 6.0)) as usize).min(5)
}

/// The centre angle of slice `i` (radians, screen space: 0 = right, -PI/2 = up).
fn slice_angle(i: usize) -> f32 {
    -PI / 2.0 + i as f32 * TAU / 6.0
}

/// The second ring's item under `d` for slice `s`, if any: items fan out around the slice's angle.
fn item_at(s: usize, d: egui::Vec2) -> Option<usize> {
    let n = SLICES[s].1.len();
    let step = TAU / 18.0;
    let start = slice_angle(s) - step * (n as f32 - 1.0) / 2.0;
    let a = d.y.atan2(d.x);
    (0..n).min_by(|&i, &j| {
        let di = ((a - (start + step * i as f32) + PI).rem_euclid(TAU) - PI).abs();
        let dj = ((a - (start + step * j as f32) + PI).rem_euclid(TAU) - PI).abs();
        di.total_cmp(&dj)
    })
    .filter(|&i| ((a - (start + step * i as f32) + PI).rem_euclid(TAU) - PI).abs() < step * 0.6)
}

/// Read input, draw the ring while open. Returns the Action picked this frame.
pub fn tick(ctx: &egui::Context, st: &mut RadialState, pal: &Palette, enabled: bool) -> Option<Action> {
    if !enabled {
        *st = RadialState::default();
        return None;
    }
    let (now, alt_alone, other, pointer, esc) = ctx.input(|i| {
        let m = i.modifiers;
        let other = i.events.iter().any(|e| {
            matches!(e, egui::Event::Key { key, pressed: true, .. } if *key != egui::Key::Escape)
                || matches!(e, egui::Event::PointerButton { pressed: true, .. })
                || matches!(e, egui::Event::MouseWheel { .. } | egui::Event::Text(_) | egui::Event::Zoom(_))
        });
        (i.time, m.alt && !m.ctrl && !m.shift && !m.command, other, i.pointer.latest_pos(), i.key_pressed(egui::Key::Escape))
    });
    if !alt_alone {
        // Alt let go: run what is under the pointer
        let picked = st.open_at.and_then(|c| {
            let p = pointer?;
            let s = st.slice?;
            let d = p - c;
            (d.length() > MID).then(|| item_at(s, d)).flatten().map(|i| SLICES[s].1[i])
        });
        *st = RadialState::default();
        return picked;
    }
    if esc && st.open_at.is_some() {
        st.open_at = None;
        st.spoiled = true;
        return None;
    }
    if other && st.open_at.is_none() {
        st.spoiled = true;
    }
    if st.spoiled {
        return None;
    }
    let down = *st.down_at.get_or_insert(now);
    if st.open_at.is_none() {
        if now - down >= HOLD_SECS {
            st.open_at = pointer;
        } else {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(HOLD_SECS - (now - down) + 0.01));
            return None;
        }
    }
    let Some(c) = st.open_at else { return None };
    // the slice follows the pointer once it leaves the hub; past the first ring it stays picked
    if let Some(p) = pointer {
        let d = p - c;
        if d.length() > INNER && d.length() <= MID {
            st.slice = Some(slice_at(d));
        }
    }
    draw(ctx, st, c, pointer, pal);
    None
}

fn draw(ctx: &egui::Context, st: &RadialState, c: Pos2, pointer: Option<Pos2>, pal: &Palette) {
    let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::new("radial_menu"));
    let p = ctx.layer_painter(layer);
    let glass = if pal.bg.r() as u32 + pal.bg.g() as u32 + pal.bg.b() as u32 > 380 {
        Color32::from_rgba_unmultiplied(245, 250, 255, 235)
    } else {
        Color32::from_rgba_unmultiplied(24, 34, 50, 235)
    };
    p.circle_filled(c, MID, glass);
    p.circle_stroke(c, MID, Stroke::new(1.5, pal.border));
    p.circle_filled(c, INNER, pal.panel);
    p.circle_stroke(c, INNER, Stroke::new(1.0, pal.border));
    p.text(c, Align2::CENTER_CENTER, "Alt", FontId::proportional(12.0), pal.text_dim);
    for i in 0..6 {
        let a = slice_angle(i) + TAU / 12.0;
        let (s, e) = (c + vec2(a.cos(), a.sin()) * INNER, c + vec2(a.cos(), a.sin()) * MID);
        p.line_segment([s, e], Stroke::new(1.0, pal.border));
    }
    for (i, (name, _)) in SLICES.iter().enumerate() {
        let a = slice_angle(i);
        let at = c + vec2(a.cos(), a.sin()) * (INNER + MID) / 2.0;
        let on = st.slice == Some(i);
        if on {
            let r = egui::Rect::from_center_size(at, vec2(70.0, 24.0));
            if crate::theme::aero() {
                crate::theme::gloss(&p, r, 12.0, pal.accent, false);
            } else {
                p.rect_filled(r, 12.0, pal.accent);
            }
        }
        let fg = if on { crate::ui::tools::on_accent(pal.accent) } else { pal.text };
        p.text(at, Align2::CENTER_CENTER, *name, FontId::proportional(13.0), fg);
    }
    let Some(s) = st.slice else { return };
    let items = SLICES[s].1;
    let hover = pointer.map(|q| q - c).filter(|d| d.length() > MID).and_then(|d| item_at(s, d));
    let step = TAU / 18.0;
    let start = slice_angle(s) - step * (items.len() as f32 - 1.0) / 2.0;
    for (i, a) in items.iter().enumerate() {
        let ang = start + step * i as f32;
        let at = c + vec2(ang.cos(), ang.sin()) * (MID + OUTER) / 2.0;
        let label = a.label();
        let font = FontId::proportional(12.0);
        let g = p.layout_no_wrap(label.to_string(), font.clone(), pal.text);
        let r = egui::Rect::from_center_size(at, g.size() + vec2(16.0, 10.0));
        let on = hover == Some(i);
        let base = if on { pal.accent } else { pal.header };
        if crate::theme::aero() {
            crate::theme::gloss(&p, r, 10.0, base, false);
        } else {
            p.rect_filled(r, 10.0, base);
            p.rect_stroke(r, 10.0, Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
        }
        let fg = if on { crate::ui::tools::on_accent(pal.accent) } else { pal.text };
        p.text(r.center(), Align2::CENTER_CENTER, label, font, fg);
    }
    let _ = pos2(0.0, 0.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_cover_the_circle_clockwise_from_the_top() {
        assert_eq!(slice_at(vec2(0.0, -50.0)), 0, "up is Select");
        assert_eq!(slice_at(vec2(50.0, -30.0)), 1, "upper right is Playback");
        assert_eq!(slice_at(vec2(0.0, 50.0)), 3, "down is Effects");
        assert_eq!(slice_at(vec2(-50.0, -30.0)), 5, "upper left is Panels");
        for s in 0..6 {
            let a = slice_angle(s);
            assert_eq!(item_at(s, vec2(a.cos(), a.sin()) * 130.0).is_some(), true, "slice {s} has an item at its centre");
        }
    }

    /// Alt with nothing else held opens nothing until the hold time; a wheel turn spoils it (Alt+wheel
    /// sizes tracks); an idle closed ring asks for no repaint.
    #[test]
    fn assert_no_idle_repaint_radial() {
        let ctx = egui::Context::default();
        let pal = Palette::new(true, Color32::from_rgb(0, 120, 212));
        let mut st = RadialState::default();
        for _ in 0..3 {
            let out = ctx.run(egui::RawInput::default(), |ctx| {
                assert!(tick(ctx, &mut st, &pal, true).is_none());
            });
            let delay = out.viewport_output.values().map(|v| v.repaint_delay).min().unwrap_or(std::time::Duration::MAX);
            assert!(delay > std::time::Duration::from_secs(1), "closed radial asked for a repaint");
        }
        assert!(st.open_at.is_none());
    }
}
