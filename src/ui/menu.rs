//! ---- ws:ui-kit ----
//! One menu row for every `Action`: the menu bar and every right-click menu draw through here, so the
//! label, icon (Settings ▸ Appearance ▸ Icons overrides honoured), shortcut text and enabled state match
//! everywhere. No context plumbing: `App::update` publishes a `MenuSnapshot` once per frame and drains
//! the clicked Actions next frame into its normal `act()` dispatch - the same thread-local shape as
//! `inspector::PENDING_ACTION` / `confirm::STAGED`. Signatures frozen after ui-kit (wave 1 calls them).

use crate::hotkeys::{Action, Hotkeys};
use crate::ui::tools::{self, Glyph};
use eframe::egui;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};

/// What a menu row needs from `App`, captured once per frame.
#[derive(Default)]
pub struct MenuSnapshot {
    /// Current (rebindable) shortcut of every bound action.
    pub shortcuts: HashMap<Action, egui::KeyboardShortcut>,
    /// `Settings.icon_overrides`.
    pub icons: BTreeMap<String, String>,
    /// Actions `App::enabled` refuses right now, with its reason (shown on hover).
    pub disabled: HashMap<Action, &'static str>,
}

impl MenuSnapshot {
    pub fn new(
        hotkeys: &Hotkeys,
        icons: &BTreeMap<String, String>,
        enabled: impl Fn(Action) -> Result<(), &'static str>,
    ) -> Self {
        let mut s = Self { icons: icons.clone(), ..Default::default() };
        for &a in Action::ALL {
            if let Some(ks) = hotkeys.get(a) {
                s.shortcuts.insert(a, ks);
            }
            if let Err(why) = enabled(a) {
                s.disabled.insert(a, why);
            }
        }
        s
    }
}

thread_local! {
    static SNAPSHOT: RefCell<MenuSnapshot> = RefCell::new(MenuSnapshot::default());
    static QUEUE: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
    /// Icon picks from a row's right-click: (`icon_overrides` key, `None` = default / `Some(name)`).
    static ICON_PICKS: RefCell<Vec<(String, Option<String>)>> = const { RefCell::new(Vec::new()) };
}

/// `App::update`, once per frame, before anything draws a menu.
pub fn publish(s: MenuSnapshot) {
    SNAPSHOT.with(|c| *c.borrow_mut() = s);
}

/// Actions clicked through `action_item` / `action_menu` since the last call.
/// Run `a` after this frame, as a menu row's click does.
pub fn queue(a: Action) {
    QUEUE.with(|q| q.borrow_mut().push(a));
}

pub fn take_queued() -> Vec<Action> {
    QUEUE.with(|q| std::mem::take(&mut *q.borrow_mut()))
}

/// Icon picks made from a row's right-click since the last call.
pub fn take_icon_picks() -> Vec<(String, Option<String>)> {
    ICON_PICKS.with(|q| std::mem::take(&mut *q.borrow_mut()))
}

/// Icon for an action: the user's override first ("none" = no icon), then `tools::action_glyph`.
pub fn glyph_for(icons: &BTreeMap<String, String>, a: Action) -> Option<Glyph> {
    match icons.get(&format!("action.{}", a.id())) {
        Some(name) if name == "none" => None,
        Some(name) => Glyph::from_name(name),
        None => tools::action_glyph(a),
    }
}

/// The row every menu entry is: icon gutter, label, shortcut. The gutter is there with or without an
/// icon, so every label in a menu starts at the same x.
fn row_ui(ui: &mut egui::Ui, glyph: Option<Glyph>, label: &str, shortcut: &str, enabled: bool) -> egui::Response {
    let icon_id = ui.id().with(("menu-icon", label));
    let gutter = egui::Atom::custom(icon_id, egui::vec2(18.0, 16.0));
    let button = egui::Button::new((gutter, label)).shortcut_text(shortcut);
    ui.add_enabled_ui(enabled, |ui| {
        let r = button.atom_ui(ui);
        for (id, rect) in r.custom_rects() {
            if id == icon_id {
                if let Some(g) = glyph {
                    // this ui's painter already fades for a disabled row
                    tools::draw_glyph(ui.painter(), rect, g, ui.style().interact(&r.response).text_color());
                }
            }
        }
        r.response
    })
    .inner
}

// ---- ws:pages ----
/// A row that isn't an `Action` (a recent file, a pane, a profile, Exit...), drawn exactly like `item`
/// so a menu mixing both lines up. The menu closes on a click; grey it out with `ui.add_enabled_ui`.
pub fn row(ui: &mut egui::Ui, glyph: Option<Glyph>, label: &str, shortcut: &str) -> egui::Response {
    let r = row_ui(ui, glyph, label, shortcut, true);
    if r.clicked() {
        ui.close();
    }
    r
}

/// `row` for a file: its name is whole (up to 300 pt) and the folder gets what is left, cut short when it must be.
/// (`row` does it the other way round: a shortcut is never cut.)
pub fn file_row(ui: &mut egui::Ui, name: &str, folder: &str) -> egui::Response {
    use egui::AtomExt;
    let gutter = egui::Atom::custom(ui.id().with(("menu-icon", name)), egui::vec2(18.0, 16.0));
    let label = name.atom_max_width(300.0);
    let r = ui.add(egui::Button::new((gutter, label)).shortcut_text(folder.atom_shrink(true)).wrap_mode(egui::TextWrapMode::Truncate));
    if r.clicked() {
        ui.close();
    }
    r
}

/// `row` with a tick in the gutter while `on` - a checkable entry (Snapping, Unlock panels, ...).
pub fn check(ui: &mut egui::Ui, on: bool, label: &str, shortcut: &str) -> egui::Response {
    row(ui, on.then_some(Glyph::Letter('✓')), label, shortcut)
}

/// `check` that leaves the menu open, for a list of toggles picked several at a time.
pub fn check_keep(ui: &mut egui::Ui, on: bool, label: &str) -> egui::Response {
    row_ui(ui, on.then_some(Glyph::Letter('✓')), label, "", true)
}

// egui's popups (`Popup::show`, `SubMenu::show`, `MenuButton::ui`) are generic over the body closure
// and never box it, so every `.context_menu(|ui| …)` / `ui.menu_button(…, |ui| …)` call site compiled
// its own ~30 KB copy of them (~150 menus = 3.7 MB of exe after the simplify wave). `context`,
// `button`, `sub` and `scroll` pass the body through `erased`'s one `&mut dyn FnMut` instead, so
// egui's side is compiled once. Call these, never `.context_menu` / `.menu_button` directly.

/// Run `add` (at most once) through the non-generic `run`; returns `run`'s result and `add`'s.
fn erased<R, T>(
    add: impl FnOnce(&mut egui::Ui) -> R,
    run: impl FnOnce(&mut dyn FnMut(&mut egui::Ui)) -> T,
) -> (T, Option<R>) {
    let (mut add, mut out) = (Some(add), None);
    let t = run(&mut |ui| out = add.take().map(|f| f(ui)));
    (t, out)
}

/// A submenu lined up with `item` / `row` (the same gutter, optional icon); its body scrolls when long.
pub fn sub<R>(ui: &mut egui::Ui, glyph: Option<Glyph>, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> Option<R> {
    erased(add, |add| sub_dyn(ui, glyph, label, add)).1
}

fn sub_dyn(ui: &mut egui::Ui, glyph: Option<Glyph>, label: &str, add: &mut dyn FnMut(&mut egui::Ui)) {
    let gutter = egui::Atom::custom(ui.id().with(("menu-sub", label)), egui::vec2(18.0, 16.0));
    let r = ui.menu_button((gutter, label), |ui| scroll_dyn(ui, add));
    if let Some(g) = glyph {
        let rect = r.response.rect;
        let at = egui::pos2(rect.left() + ui.spacing().button_padding.x, rect.center().y - 8.0);
        let color = ui.style().interact(&r.response).text_color();
        tools::draw_glyph(ui.painter(), egui::Rect::from_min_size(at, egui::vec2(18.0, 16.0)), g, color);
    }
}

/// `response.context_menu(add)`; `Some` on the frames the menu is open.
pub fn context<R>(response: &egui::Response, add: impl FnOnce(&mut egui::Ui) -> R) -> Option<R> {
    erased(add, |add| {
        response.context_menu(|ui| {
            dense(ui);
            add(ui)
        });
    })
    .1
}

/// A context menu for an area drawn as several widgets (a chat message: many selectable labels, which
/// take the right-click themselves): a right-click anywhere in `rect` opens it at the pointer, unless a
/// widget inside opened its own menu that frame. `Some` on the frames it is open.
pub fn context_area<R>(ui: &egui::Ui, id: egui::Id, rect: egui::Rect, add: impl FnOnce(&mut egui::Ui) -> R) -> Option<R> {
    erased(add, |add| context_area_dyn(ui, id, rect, add)).1
}

fn context_area_dyn(ui: &egui::Ui, id: egui::Id, rect: egui::Rect, add: &mut dyn FnMut(&mut egui::Ui)) {
    let ctx = ui.ctx();
    let at = id.with("at");
    if ui.input(|i| i.pointer.secondary_clicked()) && ui.rect_contains_pointer(rect) && !egui::Popup::is_any_open(ctx) {
        let p = ctx.pointer_interact_pos().unwrap_or(rect.min);
        ctx.data_mut(|d| d.insert_temp(at, p));
        egui::Popup::open_id(ctx, id);
    }
    if !egui::Popup::is_id_open(ctx, id) {
        return;
    }
    let p = ctx.data(|d| d.get_temp::<egui::Pos2>(at)).unwrap_or(rect.min);
    egui::Popup::new(id, ctx.clone(), egui::PopupAnchor::Position(p), ui.layer_id())
        .kind(egui::PopupKind::Menu)
        // its rows close it (`row`); a `check_keep` toggle leaves it open for the next pick
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .layout(egui::Layout::top_down_justified(egui::Align::Min))
        .open_memory(None)
        .show(|ui| {
            dense(ui);
            add(ui)
        });
}

/// `ui.menu_button(atoms, add)`: a top-level menu button (a submenu when already inside a menu).
pub fn button<'a, R>(
    ui: &mut egui::Ui,
    atoms: impl egui::IntoAtoms<'a>,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    let atoms = atoms.into_atoms();
    let (response, inner) = erased(add, |add| {
        let body = |ui: &mut egui::Ui| {
            dense(ui);
            add(ui)
        };
        ui.menu_button(atoms, body).response
    });
    egui::InnerResponse::new(inner, response)
}

/// The current shortcut text of `a` ("" when unbound), for a row that runs it some other way.
pub fn shortcut(a: Action) -> String {
    SNAPSHOT.with(|s| s.borrow().shortcuts.get(&a).map(Hotkeys::show)).unwrap_or_default()
}

/// One row: icon gutter, label, shortcut; greyed (with the reason on hover) while `App::enabled` says
/// no or `enabled` is false; right-click picks its icon. True when clicked (the menu closes). Does NOT
/// queue the action - the caller runs it (`action_item` is the queueing wrapper).
pub fn item(ui: &mut egui::Ui, a: Action, enabled: bool) -> bool {
    item_as(ui, a, a.label(), enabled)
}

/// `item` under another `label` (a toggle Action that reads "Hide …" while its thing is shown).
pub fn item_as(ui: &mut egui::Ui, a: Action, label: &str, enabled: bool) -> bool {
    item_why(ui, a, label, enabled, None)
}

/// `item_as` with why `enabled` is false: the greyed row's tooltip, unless `App::enabled` has its own reason.
fn item_why(ui: &mut egui::Ui, a: Action, label: &str, enabled: bool, why: Option<&'static str>) -> bool {
    let (glyph, shortcut, reason) = SNAPSHOT.with(|s| {
        let s = s.borrow();
        (glyph_for(&s.icons, a), s.shortcuts.get(&a).map(Hotkeys::show), s.disabled.get(&a).copied())
    });
    let r = row_ui(ui, glyph, label, &shortcut.unwrap_or_default(), enabled && reason.is_none());
    let r = match reason.or(why) {
        Some(why) => r.on_disabled_hover_text(why),
        None => r,
    };
    context(&r, |ui| {
        if let Some(pick) = crate::ui::layout::icon_menu(ui) {
            ICON_PICKS.with(|q| q.borrow_mut().push((format!("action.{}", a.id()), pick)));
            ui.ctx().request_repaint();
        }
    });
    let clicked = r.clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// `item` for any right-click menu: a click queues `a` for `App::update` to run (next frame).
pub fn action_item(ui: &mut egui::Ui, a: Action) -> bool {
    action_item_as(ui, a, a.label())
}

/// `action_item`, greyed unless `on` with `why` as its tooltip (a guard only that menu knows).
pub fn action_item_if(ui: &mut egui::Ui, a: Action, on: bool, why: &'static str) -> bool {
    let clicked = item_why(ui, a, a.label(), on, Some(why));
    queue_if(ui, a, clicked)
}

/// `action_item` under another `label`.
pub fn action_item_as(ui: &mut egui::Ui, a: Action, label: &str) -> bool {
    let clicked = item_as(ui, a, label, true);
    queue_if(ui, a, clicked)
}

fn queue_if(ui: &egui::Ui, a: Action, clicked: bool) -> bool {
    if clicked {
        QUEUE.with(|q| q.borrow_mut().push(a));
        ui.ctx().request_repaint(); // the queue drains at the top of the next frame
    }
    clicked
}

/// `check` for a toggle Action: its label and shortcut, a tick while `on`; a click queues `a`.
pub fn check_action(ui: &mut egui::Ui, on: bool, a: Action) -> bool {
    let clicked = check(ui, on, a.label(), &shortcut(a)).clicked();
    if clicked {
        QUEUE.with(|q| q.borrow_mut().push(a));
        ui.ctx().request_repaint();
    }
    clicked
}

/// A whole menu body from Actions, `None` = separator. Long menus scroll instead of running off-screen.
#[allow(dead_code)] // wave-1 right-click menus are the callers
pub fn action_menu(ui: &mut egui::Ui, items: &[Option<Action>]) {
    scroll(ui, |ui| {
        for it in items {
            match *it {
                Some(a) => {
                    action_item(ui, a);
                }
                None => {
                    ui.separator();
                }
            }
        }
    });
}

/// Cap a menu at 80 % of the window height; the scroll bar only shows when it doesn't fit.
/// `min_scrolled_height` too: a popup's first (sizing) pass only offers egui's 400 pt default area,
/// which would otherwise pin every long menu at 400 pt; a short menu still shrinks to its rows.
pub fn scroll<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    erased(add, |add| scroll_dyn(ui, add)).1.expect("a scroll area always shows its body")
}

/// Aero's roomy buttons would make a long menu taller than the window.
fn dense(ui: &mut egui::Ui) {
    if crate::theme::aero() {
        ui.spacing_mut().interact_size.y = 24.0;
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.spacing_mut().button_padding.y = 2.0;
    }
}

fn scroll_dyn(ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)) {
    let max = ui.ctx().content_rect().height() * 0.8;
    dense(ui);
    egui::ScrollArea::vertical().max_height(max).min_scrolled_height(max).show(ui, add);
}

/// Key presses for the headless tests of windows and menus: `draw` runs in each frame.
#[cfg(test)]
pub(crate) mod typed {
    use eframe::egui::{self, Event, Key, Modifiers};

    pub fn frame(ctx: &egui::Context, events: Vec<Event>, draw: &mut dyn FnMut(&egui::Context)) {
        let _ = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| draw(ctx));
    }

    /// `key` down, up, and a frame to settle.
    pub fn press(ctx: &egui::Context, key: Key, draw: &mut dyn FnMut(&egui::Context)) {
        let ev = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
        for events in [vec![ev(true)], vec![ev(false)], vec![]] {
            frame(ctx, events, draw);
        }
    }

    pub fn text(ctx: &egui::Context, s: &str, draw: &mut dyn FnMut(&egui::Context)) {
        frame(ctx, vec![Event::Text(s.into())], draw);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2, Rect, Vec2};

    /// Draw `rows` in a bare panel for three frames with a click on the first row's centre; returns
    /// what was queued.
    fn click_first(rows: &[Action]) -> Vec<Action> {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts());
        let at = std::cell::Cell::new(Pos2::ZERO);
        let frame = |events: Vec<Event>, t: f64| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0))),
                time: Some(t),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    for (i, &a) in rows.iter().enumerate() {
                        let top = ui.cursor().top();
                        action_item(ui, a);
                        if i == 0 {
                            at.set(Pos2::new(20.0, top + 8.0));
                        }
                    }
                });
            });
        };
        frame(vec![], 0.0);
        let press = |pressed| Event::PointerButton {
            pos: at.get(),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![Event::PointerMoved(at.get())], 0.1);
        frame(vec![press(true)], 0.2);
        frame(vec![press(false)], 0.3);
        take_queued()
    }

    /// Size guard: egui compiles its popup machinery once per body closure (~30 KB of release exe per
    /// call site), so every menu goes through `context` / `button` / `sub` above.
    #[test]
    fn menus_go_through_the_erased_wrappers() {
        fn scan(dir: &std::path::Path, bad: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    scan(&p, bad);
                } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("ui/menu.rs") {
                    for (i, line) in std::fs::read_to_string(&p).unwrap_or_default().lines().enumerate() {
                        if line.contains(".context_menu(") || line.contains(".menu_button(") {
                            bad.push(format!("{}:{}", p.display(), i + 1));
                        }
                    }
                }
            }
        }
        let mut bad = Vec::new();
        scan(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut bad);
        assert!(bad.is_empty(), "use ui::menu::context / button / sub instead: {bad:#?}");
    }

    #[test]
    fn snapshot_and_queue_round_trip() {
        let hk = Hotkeys::defaults();
        let mut icons = BTreeMap::new();
        icons.insert("action.save".to_string(), "none".to_string());
        let snap = MenuSnapshot::new(&hk, &icons, |a| if a == Action::Undo { Err("Nothing to undo") } else { Ok(()) });
        assert_eq!(snap.disabled.get(&Action::Undo), Some(&"Nothing to undo"));
        assert!(snap.shortcuts.contains_key(&Action::Save), "Ctrl+S is bound by default");
        assert_eq!(glyph_for(&snap.icons, Action::Save), None, "'none' override hides the icon");
        assert_eq!(glyph_for(&snap.icons, Action::Undo), tools::action_glyph(Action::Undo));
        publish(snap);
        assert_eq!(click_first(&[Action::Save, Action::Undo]), vec![Action::Save], "a click queues its action");
        assert!(click_first(&[Action::Undo, Action::Save]).is_empty(), "a disabled row queues nothing");
        assert!(take_queued().is_empty(), "take drains");
    }
}

/// Right-click ▸ Transform (timeline clip menu and the Preview's): fit, stretch, flip, rotate by a preset
/// or any angle. `Some` on a pick.
pub fn transform_rows(ui: &mut egui::Ui) -> Option<crate::model::ops::Xf> {
    use crate::model::ops::Xf;
    let mut out = None;
    if row(ui, None, "Fit to Screen", "").on_hover_text("Centred and upright, as large as fits the frame").clicked() {
        out = Some(Xf::Fit);
    }
    if row(ui, None, "Stretch to Screen", "").on_hover_text("Fill the frame edge to edge, ignoring the aspect").clicked() {
        out = Some(Xf::Stretch);
    }
    ui.separator();
    if row(ui, None, "Flip Horizontal", "").clicked() {
        out = Some(Xf::FlipH);
    }
    if row(ui, None, "Flip Vertical", "").clicked() {
        out = Some(Xf::FlipV);
    }
    ui.separator();
    let presets = [
        ("Rotate 45° Right", 45.0),
        ("Rotate 45° Left", -45.0),
        ("Rotate 90° Right", 90.0),
        ("Rotate 90° Left", -90.0),
        ("Rotate 180°", 180.0),
    ];
    for (label, d) in presets {
        if row(ui, None, label, "").clicked() {
            out = Some(Xf::Rotate(d));
        }
    }
    // any angle: type it, then Rotate (remembered for the next time)
    let id = egui::Id::new("menu_rotate_by");
    let mut deg: f64 = ui.data(|d| d.get_temp(id)).unwrap_or(15.0);
    ui.horizontal(|ui| {
        ui.label("Rotate by");
        if ui.add(egui::DragValue::new(&mut deg).suffix("°").speed(1.0).range(-360.0..=360.0)).changed() {
            ui.data_mut(|d| d.insert_temp(id, deg));
        }
        if ui.button("Rotate").clicked() {
            out = Some(Xf::Rotate(deg));
            ui.close();
        }
    });
    out
}
