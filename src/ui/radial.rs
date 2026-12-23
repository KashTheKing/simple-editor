//! ---- ws:simplicity (changes 111-120): the Navigator ----
//! Hold Alt on its own (no other key, button or wheel) for a moment and the editor sinks behind a
//! frosted veil while a big glass card floats up in the middle: a search box over every command, then
//! tiles for the pages, the everyday panels and the everyday jobs.
//!
//! - Let go of Alt while pointing at a tile: that tile runs (one quick flick, hold-point-release).
//! - Let go anywhere else: the card stays open, so you can read it, click a tile or type to search.
//! - Typing searches every command by name and by the plain words people use ("slow motion" finds Speed);
//!   Up/Down pick a result, Enter runs it.
//! - Esc, a click on the veil, or tapping Alt again closes it.
//!
//! Alt combinations (Alt+wheel, Alt+drag, Alt+1..9) never open it: any other input while Alt is down
//! spoils the hold, and so does moving the pointer (on its way to an Alt+click). On a Mac the key is Option,
//! which also types letters (Option+8 is a bullet): while a text box has the keyboard it stays with the text.
//! Drawn only while open; it asks for no repaint while closed.

use crate::hotkeys::{Action, Hotkeys};
use crate::theme::Palette;
use crate::ui::tools::{draw_glyph, Dir, Glyph};
use eframe::egui::{self, vec2, Align2, Color32, FontId, Pos2, Sense, Stroke};

/// Seconds Alt must be held alone before the Navigator opens.
pub const HOLD_SECS: f64 = 0.3;
/// How far the pointer may wander while Alt is held before the hold is an Alt+click or drag on its way.
const STILL: f32 = 12.0;
const TILE: egui::Vec2 = egui::vec2(148.0, 62.0);
const COLS: usize = 5;
const CARD_W: f32 = COLS as f32 * TILE.x + (COLS as f32 - 1.0) * 10.0 + 2.0 * 22.0;

/// The everyday panels: (tile name, the action that shows / hides it, its icon).
pub const PANELS: [(&str, Action, Glyph); 10] = [
    ("Library", Action::ToggleLibrary, Glyph::Folder),
    ("Inspector", Action::ToggleInspector, Glyph::Letter('i')),
    ("Effects", Action::ToggleEffects, Glyph::Bolt),
    ("Transitions", Action::ToggleTransitions, Glyph::Transition),
    ("Mixer", Action::ToggleMixer, Glyph::SpeakerOn),
    ("Markers", Action::ToggleMarkers, Glyph::Flag),
    ("Subtitles", Action::ToggleSubtitles, Glyph::Subtitles),
    ("Scopes", Action::ToggleScopes, Glyph::Target),
    ("Curves", Action::ToggleCurves, Glyph::Line),
    ("Assistant", Action::ToggleAssistant, Glyph::Letter('?')),
];

/// The everyday jobs.
pub const DO: [(&str, Action, Glyph); 10] = [
    ("Import", Action::ImportMedia, Glyph::ImportArrow),
    ("Export", Action::ExportVideo, Glyph::ExportArrow),
    ("Split", Action::Split, Glyph::Razor),
    ("Delete", Action::Delete, Glyph::Cross),
    ("Undo", Action::Undo, Glyph::Tri(Dir::Left)),
    ("Redo", Action::Redo, Glyph::Tri(Dir::Right)),
    ("Add text", Action::AddText, Glyph::Letter('T')),
    ("Add transition", Action::AddTransition, Glyph::Transition),
    ("Add marker", Action::AddMarker, Glyph::Flag),
    ("Play / Pause", Action::PlayPause, Glyph::Play),
];

const PAGE_ACTIONS: [Action; 9] = [
    Action::Workspace1,
    Action::Workspace2,
    Action::Workspace3,
    Action::Workspace4,
    Action::Workspace5,
    Action::Workspace6,
    Action::Workspace7,
    Action::Workspace8,
    Action::Workspace9,
];

fn page_glyph(name: &str) -> Glyph {
    match name.to_lowercase().as_str() {
        "media" => Glyph::Folder,
        "plan" => Glyph::Template,
        "edit" => Glyph::FilmStrip,
        "animate" => Glyph::Diamond,
        "color" | "colour" => Glyph::Eyedropper,
        "audio" => Glyph::Headphone,
        "export" => Glyph::ExportArrow,
        _ => Glyph::Layers,
    }
}

#[derive(Default)]
pub struct RadialState {
    /// When Alt went down alone (None = not held, or spoiled by other input).
    down_at: Option<f64>,
    /// Where the pointer was then.
    down_pos: Option<Pos2>,
    spoiled: bool,
    /// Open, and where the pointer was when it opened.
    pub open_at: Option<Pos2>,
    /// Alt is still down from the hold that opened it (its release may run the pointed-at tile).
    held: bool,
    /// The pointer has moved since it opened (a release without moving never runs anything).
    moved: bool,
    query: String,
    /// The highlighted search result.
    pick: usize,
    /// The tile / row under the pointer last frame.
    pub(crate) hovered: Option<Action>,
}

/// What the Navigator needs from the app this frame.
pub struct Info<'a> {
    pub pal: &'a Palette,
    /// The page names in order (Alt+1.. order) and the page showing now.
    pub pages: &'a [String],
    pub page: &'a str,
    /// The keys the tiles show: they work while the card is up.
    pub keys: &'a Hotkeys,
}

/// Read input, draw the Navigator while open. Returns the Action picked this frame.
pub fn tick(ctx: &egui::Context, st: &mut RadialState, info: &Info, enabled: bool) -> Option<Action> {
    if !enabled {
        if st.open_at.is_some() {
            close(ctx, st);
        }
        *st = RadialState::default();
        return None;
    }
    let (now, focused, alt_alone, alt, other, pointer, delta, held) = ctx.input(|i| {
        let m = i.modifiers;
        let other = i.events.iter().any(|e| {
            matches!(e, egui::Event::Key { key, pressed: true, .. } if *key != egui::Key::Escape)
                || matches!(e, egui::Event::PointerButton { pressed: true, .. })
                || matches!(e, egui::Event::MouseWheel { .. } | egui::Event::Text(_) | egui::Event::Ime(_) | egui::Event::Zoom(_) | egui::Event::Rotate(_))
        });
        let alt_alone = m.alt && !m.ctrl && !m.shift && !m.command && i.focused;
        (i.time, i.focused, alt_alone, m.alt, other, i.pointer.latest_pos(), i.pointer.delta(), i.pointer.any_down())
    });

    if st.open_at.is_some() {
        if delta.length_sq() > 4.0 {
            st.moved = true;
        }
        // (taken: the same press must not also leave full screen, drop the tool or a selected gap)
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            close(ctx, st);
            st.spoiled = alt;
            return None;
        }
        if !focused {
            // another window took the keyboard (Alt+Tab): the system lets go of Alt then, nobody pointed at a tile
            st.down_at = None;
            if st.held {
                close(ctx, st);
                return None;
            }
        }
        if let Some(a) = shown_key(ctx, st, info) {
            close(ctx, st);
            st.spoiled = alt;
            return Some(a);
        }
        if st.held && !alt {
            // the opening hold let go: a flick onto a tile runs it, otherwise the card stays up
            st.held = false;
            if st.moved {
                if let Some(a) = st.hovered {
                    close(ctx, st);
                    return Some(a);
                }
            }
        } else if !st.held && alt_alone && !other && st.down_at.is_none() {
            st.down_at = Some(now); // Alt tapped again: closes on its release
        } else if !st.held && !alt && st.down_at.take().is_some() {
            close(ctx, st);
            return None;
        }
        return draw(ctx, st, info);
    }

    if !alt_alone {
        *st = RadialState::default();
        return None;
    }
    // (a drag that began before Alt went down is no hold either)
    let typing = cfg!(target_os = "macos") && crate::ui::keyboard(ctx) == crate::ui::Keyboard::Text;
    let moved = |from: Pos2| pointer.is_some_and(|p| p.distance(from) > STILL);
    if other || held || typing || st.down_pos.is_some_and(moved) {
        st.spoiled = true;
    }
    if st.spoiled {
        return None;
    }
    if st.down_at.is_none() {
        st.down_pos = pointer;
    }
    let down = *st.down_at.get_or_insert(now);
    if now - down < HOLD_SECS {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(HOLD_SECS - (now - down) + 0.01));
        return None;
    }
    *st = RadialState { open_at: Some(pointer.unwrap_or_default()), held: true, ..Default::default() };
    draw(ctx, st, info)
}

/// A tile's own key pressed while the card is up (hold Alt, read "Alt+5" on Color, press 5): that tile. The search
/// box has the keyboard, so nothing else would see it. Plain letters stay with the search, and so does any
/// chord once something is typed.
fn shown_key(ctx: &egui::Context, st: &RadialState, info: &Info) -> Option<Action> {
    if !st.query.is_empty() {
        return None;
    }
    let tiles = PAGE_ACTIONS.into_iter().take(info.pages.len()).chain(PANELS.iter().chain(&DO).map(|t| t.1));
    let ctrl = |m: egui::Modifiers| m.ctrl || m.command; // (a Mac's Command stays Command while a text box has the keyboard)
    ctx.input_mut(|i| {
        let (at, m, key) = i.events.iter().enumerate().find_map(|(n, e)| match e {
            egui::Event::Key { key, modifiers: m, pressed: true, .. } if m.alt || ctrl(*m) => Some((n, *m, *key)),
            _ => None,
        })?;
        let hit = tiles.into_iter().find(|&a| {
            let same = |ks: egui::KeyboardShortcut| ks.logical_key == key && ks.modifiers.alt == m.alt && ks.modifiers.shift == m.shift && ctrl(ks.modifiers) == ctrl(m);
            info.keys.get(a).is_some_and(same)
        })?;
        i.events.remove(at);
        i.events.retain(|e| !matches!(e, egui::Event::Text(_)));
        Some(hit)
    })
}

/// Every command matching `query`, best first (at most `n`).
fn search(query: &str, n: usize) -> Vec<Action> {
    let mut hits: Vec<(u32, Action)> = (Action::ALL.iter())
        .filter_map(|&a| crate::ui::palette::action_score(query, a).map(|s| (s, a)))
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0)); // (stable: of equals the everyday one, which the table lists first)
    hits.into_iter().take(n).map(|(_, a)| a).collect()
}

fn draw(ctx: &egui::Context, st: &mut RadialState, info: &Info) -> Option<Action> {
    let pal = info.pal;
    let screen = ctx.content_rect();
    let light = pal.bg.r() as u32 + pal.bg.g() as u32 + pal.bg.b() as u32 > 380;
    let mut picked = None;
    let mut shut = false;
    // the veil: frosts the editor and takes every click outside the card
    egui::Area::new(egui::Id::new("navigator_veil"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (r, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            let p = ui.painter();
            let (a, b) = if light {
                (Color32::from_rgba_unmultiplied(214, 232, 252, 205), Color32::from_rgba_unmultiplied(240, 248, 255, 225))
            } else {
                (Color32::from_rgba_unmultiplied(8, 14, 24, 200), Color32::from_rgba_unmultiplied(20, 30, 46, 215))
            };
            crate::theme::vgradient(p, r, 0.0, a, b);
            // a soft glow behind the card
            for i in 0..5 {
                let rad = 420.0 - i as f32 * 70.0;
                p.circle_filled(r.center(), rad, Color32::from_white_alpha(if light { 14 } else { 5 }));
            }
            if resp.clicked() {
                shut = true;
            }
        });
    egui::Area::new(egui::Id::new("navigator_card"))
        .order(egui::Order::Tooltip)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            let frame = egui::Frame::NONE
                .inner_margin(egui::Margin::same(22))
                .corner_radius(18);
            let slot = ui.painter().add(egui::Shape::Noop);
            let inner = frame.show(ui, |ui| {
                ui.set_width(CARD_W - 44.0);
                st.hovered = None;
                card_body(ui, st, info, &mut picked);
            });
            let r = inner.response.rect;
            let (top, bottom, edge) = if light {
                (Color32::from_rgba_unmultiplied(255, 255, 255, 250), Color32::from_rgba_unmultiplied(222, 236, 252, 246), Color32::from_rgb(120, 160, 210))
            } else {
                (Color32::from_rgba_unmultiplied(44, 62, 90, 248), Color32::from_rgba_unmultiplied(18, 26, 40, 248), Color32::from_rgb(80, 120, 175))
            };
            let shadow = egui::epaint::Shadow { offset: [0, 10], blur: 40, spread: 2, color: Color32::from_black_alpha(90) };
            let mut shapes = vec![egui::Shape::from(shadow.as_shape(r, 18))];
            shapes.extend(crate::theme::vgradient_shape(r, 18.0, top, bottom));
            // the glass sheen across the top of the card
            let sheen = egui::Rect::from_min_max(r.min + vec2(2.0, 2.0), egui::pos2(r.right() - 2.0, r.top() + 64.0));
            shapes.extend(crate::theme::vgradient_shape(sheen, 16.0, Color32::from_white_alpha(if light { 140 } else { 30 }), Color32::TRANSPARENT));
            shapes.push(egui::Shape::rect_stroke(r, 18.0, Stroke::new(1.5, edge), egui::StrokeKind::Inside));
            ui.painter().set(slot, egui::Shape::Vec(shapes));
        });
    if shut || picked.is_some() {
        close(ctx, st);
    }
    picked
}

/// Put it away, and the keyboard back: with the search box still holding it no shortcut would work.
fn close(ctx: &egui::Context, st: &mut RadialState) {
    *st = RadialState::default();
    ctx.memory_mut(|m| m.stop_text_input());
}

fn card_body(ui: &mut egui::Ui, st: &mut RadialState, info: &Info, picked: &mut Option<Action>) {
    let pal = info.pal;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Go anywhere").size(20.0).strong().color(pal.text));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(egui::RichText::new("Esc closes").size(12.0).color(pal.text_dim));
        });
    });
    ui.add_space(8.0);
    let edit = egui::TextEdit::singleline(&mut st.query)
        .hint_text("Search every command - try \"cut\", \"slow motion\" or \"louder\"")
        .font(FontId::proportional(17.0))
        .margin(egui::Margin::symmetric(12, 8))
        .desired_width(f32::INFINITY);
    let resp = ui.add(edit);
    // the keys are the card's while it is up: none may reach the editor behind it
    if !resp.has_focus() {
        resp.request_focus();
    }
    if resp.changed() {
        st.pick = 0;
    }
    ui.add_space(12.0);
    let q = st.query.trim().to_string();
    if !q.is_empty() {
        let hits = search(&q, 9);
        let (up, down, enter) = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::Enter)));
        if down {
            st.pick = (st.pick + 1).min(hits.len().saturating_sub(1));
        }
        if up {
            st.pick = st.pick.saturating_sub(1);
        }
        if enter {
            if let Some(&a) = hits.get(st.pick) {
                *picked = Some(a);
            }
        }
        if hits.is_empty() {
            ui.label(egui::RichText::new("Nothing matches - try another word").size(14.0).color(pal.text_dim));
        }
        for (i, &a) in hits.iter().enumerate() {
            let resp = result_row(ui, pal, a, i == st.pick);
            if resp.hovered() {
                st.hovered = Some(a);
            }
            if resp.clicked() {
                *picked = Some(a);
            }
        }
        return;
    }
    section(ui, pal, "Go to");
    let pages: Vec<(String, Action, Glyph)> = (info.pages.iter().zip(PAGE_ACTIONS))
        .map(|(n, a)| (n.clone(), a, page_glyph(n)))
        .collect();
    grid(ui, st, pal, pages.iter().map(|(n, a, g)| (n.as_str(), *a, *g, n == info.page)), picked);
    ui.add_space(10.0);
    section(ui, pal, "Panels");
    grid(ui, st, pal, PANELS.iter().map(|&(n, a, g)| (n, a, g, false)), picked);
    ui.add_space(10.0);
    section(ui, pal, "Do");
    grid(ui, st, pal, DO.iter().map(|&(n, a, g)| (n, a, g, false)), picked);
}

fn section(ui: &mut egui::Ui, pal: &Palette, name: &str) {
    ui.label(egui::RichText::new(name).size(13.0).strong().color(pal.text_dim));
    ui.add_space(4.0);
}

fn grid<'a>(
    ui: &mut egui::Ui,
    st: &mut RadialState,
    pal: &Palette,
    items: impl Iterator<Item = (&'a str, Action, Glyph, bool)>,
    picked: &mut Option<Action>,
) {
    let items: Vec<_> = items.collect();
    for row in items.chunks(COLS) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            for &(name, a, g, current) in row {
                let resp = tile(ui, pal, name, a, g, current);
                if resp.hovered() {
                    st.hovered = Some(a);
                }
                if resp.clicked() {
                    *picked = Some(a);
                }
            }
        });
        ui.add_space(6.0);
    }
}

/// A big glossy tile: icon, name, and the key that does the same thing.
fn tile(ui: &mut egui::Ui, pal: &Palette, name: &str, a: Action, g: Glyph, current: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(TILE, Sense::click());
    let resp = resp.on_hover_text(a.label());
    let hot = resp.hovered();
    let p = ui.painter();
    if hot || current {
        surface(p, r, 12.0, pal.accent, resp.is_pointer_button_down_on());
    } else if crate::theme::aero() {
        surface(p, r, 12.0, crate::theme::lighten_pub(pal.header, 0.25), false);
    } else {
        p.rect(r, 12.0, pal.header, Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
    }
    let fg = if hot || current { crate::ui::tools::on_accent(pal.accent) } else { pal.text };
    let icon = egui::Rect::from_center_size(egui::pos2(r.left() + 24.0, r.center().y), vec2(22.0, 22.0));
    draw_glyph(p, icon, g, fg);
    let tx = r.left() + 44.0;
    p.text(egui::pos2(tx, r.center().y - 7.0), Align2::LEFT_CENTER, name, FontId::proportional(15.0), fg);
    let key = crate::ui::menu::shortcut(a);
    let sub = if current { "You are here".to_string() } else { key };
    if !sub.is_empty() {
        let dim = if hot || current { fg.gamma_multiply(0.8) } else { pal.text_dim };
        p.text(egui::pos2(tx, r.center().y + 11.0), Align2::LEFT_CENTER, sub, FontId::proportional(11.5), dim);
    }
    resp
}

/// A lit tile or row: gel in Aero, flat in the flat looks.
fn surface(p: &egui::Painter, r: egui::Rect, round: f32, base: Color32, pressed: bool) {
    if crate::theme::aero() {
        crate::theme::gloss(p, r, round, base, pressed);
    } else {
        p.rect_filled(r, round, base);
    }
}

/// A search result row: name, group and key.
fn result_row(ui: &mut egui::Ui, pal: &Palette, a: Action, on: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    let hot = resp.hovered() || on;
    let p = ui.painter();
    if hot {
        surface(p, r, 9.0, pal.accent, false);
    }
    let fg = if hot { crate::ui::tools::on_accent(pal.accent) } else { pal.text };
    p.text(egui::pos2(r.left() + 14.0, r.center().y), Align2::LEFT_CENTER, a.label(), FontId::proportional(15.0), fg);
    let right = format!("{}   {}", crate::hotkeys::group(a), crate::ui::menu::shortcut(a));
    let dim = if hot { fg.gamma_multiply(0.8) } else { pal.text_dim };
    p.text(egui::pos2(r.right() - 14.0, r.center().y), Align2::RIGHT_CENTER, right.trim(), FontId::proportional(12.0), dim);
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_finds_plain_words() {
        assert_eq!(search("split", 3).first(), Some(&Action::Split));
        assert!(search("slow motion", 9).contains(&Action::Retime), "plain words find Speed");
        assert!(search("zzzzqqq", 9).is_empty());
    }

    /// Alt with nothing else held opens nothing until the hold time; an idle closed Navigator asks for
    /// no repaint.
    #[test]
    fn assert_no_idle_repaint_radial() {
        let ctx = egui::Context::default();
        let pal = Palette::new(true, Color32::from_rgb(0, 120, 212));
        let pages = vec!["Edit".to_string()];
        let keys = Hotkeys::defaults();
        let info = Info { pal: &pal, pages: &pages, page: "Edit", keys: &keys };
        let mut st = RadialState::default();
        let mut delay = std::time::Duration::ZERO;
        for _ in 0..3 {
            let out = ctx.run(egui::RawInput::default(), |ctx| {
                assert!(tick(ctx, &mut st, &info, true).is_none());
            });
            delay = out.viewport_output.values().map(|v| v.repaint_delay).min().unwrap_or(std::time::Duration::MAX);
        }
        // (the first frame of a new context always asks for a second)
        assert!(delay > std::time::Duration::from_secs(1), "closed Navigator asked for a repaint");
        assert!(st.open_at.is_none());
    }

    struct Nav {
        ctx: egui::Context,
        st: RadialState,
        t: f64,
        text: String,
        box_on: bool,
    }

    impl Nav {
        fn new() -> Self {
            let ctx = egui::Context::default();
            ctx.set_fonts(crate::theme::test_fonts());
            let mut n = Nav { ctx, st: RadialState::default(), t: 0.0, text: String::new(), box_on: false };
            n.frame(false, vec![egui::Event::PointerMoved(egui::pos2(400.0, 300.0))]);
            n
        }
        fn frame(&mut self, alt: bool, events: Vec<egui::Event>) -> Option<Action> {
            self.t += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
                time: Some(self.t),
                modifiers: egui::Modifiers { alt, ..Default::default() },
                events,
                ..Default::default()
            };
            let pal = Palette::new(true, Color32::from_rgb(0, 120, 212));
            let pages: Vec<String> = ["Edit", "Color"].map(String::from).into();
            let keys = Hotkeys::defaults();
            let (mut out, st, text, box_on) = (None, &mut self.st, &mut self.text, self.box_on);
            let _ = self.ctx.run(input, |ctx| {
                out = tick(ctx, st, &Info { pal: &pal, pages: &pages, page: "Edit", keys: &keys }, true);
                if box_on {
                    egui::CentralPanel::default().show(ctx, |ui| ui.text_edit_singleline(text).request_focus());
                }
            });
            out
        }
        /// Alt down for half a second with `events` in its second frame; is the card up?
        fn hold(&mut self, events: Vec<egui::Event>) -> bool {
            self.frame(true, vec![]);
            self.frame(true, events);
            (0..9).for_each(|_| drop(self.frame(true, vec![])));
            self.st.open_at.is_some()
        }
        fn button(pressed: bool) -> egui::Event {
            egui::Event::PointerButton { pos: egui::pos2(400.0, 300.0), button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::ALT }
        }
    }

    /// Held alone it opens and stays when let go; Esc puts it away, and the keyboard goes back to the editor.
    #[test]
    fn a_hold_opens_it_and_esc_gives_the_keys_back() {
        let mut n = Nav::new();
        assert!(n.hold(vec![]));
        n.frame(false, vec![]);
        n.frame(false, vec![]);
        assert!(n.st.open_at.is_some(), "let go of where nothing is pointed at");
        assert_eq!(crate::ui::keyboard(&n.ctx), crate::ui::Keyboard::Text, "it can be typed into");
        let esc = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        n.frame(false, vec![esc]);
        n.frame(false, vec![]);
        assert!(n.st.open_at.is_none());
        assert_eq!(crate::ui::keyboard(&n.ctx), crate::ui::Keyboard::Free);
    }

    /// Everything else Alt is for (on a Mac: Option) leaves it closed: a chord, a wheel, a click, a drag begun
    /// before or after, the pointer on its way to one, and a letter typed with it.
    #[test]
    fn alt_in_use_never_opens_it() {
        let key = egui::Event::Key { key: egui::Key::Num2, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::ALT };
        let wheel = egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, 5.0), modifiers: egui::Modifiers::ALT };
        let away = egui::Event::PointerMoved(egui::pos2(460.0, 300.0));
        for e in [key, wheel, away, Nav::button(true), egui::Event::Zoom(1.1), egui::Event::Text("•".into())] {
            assert!(!Nav::new().hold(vec![e.clone()]), "{e:?}");
        }
        let mut n = Nav::new();
        n.frame(false, vec![Nav::button(true)]);
        assert!(!n.hold(vec![]), "a drag that was already on");
        n.frame(true, vec![Nav::button(false)]);
        assert!(!n.hold(vec![]), "the same Alt, after it");
        n.frame(false, vec![]);
        assert!(n.hold(vec![]), "the next one is its own");
        #[cfg(target_os = "macos")]
        {
            let mut n = Nav::new();
            n.box_on = true;
            n.frame(false, vec![]);
            n.frame(false, vec![]);
            assert!(!n.hold(vec![]), "somebody typing looks for the letter");
        }
    }

    /// Let go over a tile: it runs.
    #[test]
    fn a_flick_runs_the_tile() {
        let mut n = Nav::new();
        assert!(n.hold(vec![]));
        // the first tile of "Do" is on screen somewhere: find one by walking over the card
        for y in (100..700).step_by(20) {
            n.frame(true, vec![egui::Event::PointerMoved(egui::pos2(330.0, y as f32))]);
            n.frame(true, vec![]);
            if n.st.hovered == Some(Action::ImportMedia) {
                assert_eq!(n.frame(false, vec![]), Some(Action::ImportMedia));
                assert!(n.st.open_at.is_none());
                return;
            }
        }
        panic!("no Import tile");
    }
}
