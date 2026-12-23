//! ---- ws:layout-modes-onboarding ----
//! Layout control: the ACT_HANDLERS entry for the page actions (Workspace1..6) / MaximizePane /
//! TogglePin / ToggleSource plus the two variants command-palette declared for us to consume
//! (ToggleLayoutMode, ShowWelcome); the pin/follow-aware `surface`; `poll_popout` (the body wave-0b's
//! `on_viewport` hook in `layout::show` was pre-placed for, so Space/J/K/L work in a torn-off Preview);
//! and the WINDOW_DRAWERS glue for the welcome wizard (`ui::onboarding`) and the home screen
//! (`ui::home`), which are App-free on purpose.
//!
//! ---- ws:pages ----
//! The pages: `switch_page` (stash this page's tree, bring the other one back), `reset_page` and
//! `save_page_default`, the menu-bar `page_switcher`, and the one-time `migrate_to_pages` of a
//! pre-pages settings file.
//! Everything here mutates Settings / Layout / UI state only - never the project, so no
//! `push_undo_labeled` anywhere except the one place the wizard applies a starting format to an EMPTY
//! project (that is a project edit and gets its own labelled undo entry).

use super::*;
use crate::ui::layout::{page_layout, page_name, Surfaced, PAGES};
use crate::ui::onboarding::{self, Onboarding, Outcome};
use crate::ui::{home, menu};

/// The name the pre-pages arrangement is kept under (Window ▸ Layout ▸ Load profile).
pub(super) const BEFORE_UPDATE: &str = "Before update";

/// Why "Reset to Built-in Layout" is greyed: without a saved default, Reset Page Layout already is that.
pub(super) const NO_SAVED_DEFAULT: &str = "Same as Reset Page Layout until you save a default for this page";

/// Panel tabs follow the selection unless Settings say "granular" - one reading for every caller.
pub(super) fn is_dynamic(settings: &Settings) -> bool {
    settings.layout_mode != "granular"
}

/// The page actions: Alt+N is the Nth page of `Settings.pages` (the user's order).
pub(super) const PAGE_ACTIONS: [Action; 9] = [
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

pub(super) fn act(app: &mut App, a: Action) -> bool {
    if let Some(i) = PAGE_ACTIONS.iter().position(|&p| p == a) {
        if app.settings.one_window {
            return true; // no pages in One window: the page keys do nothing (Window ▸ Layout ▸ Pages)
        }
        match app.settings.pages.get(i).cloned() {
            Some(page) => {
                switch_page(app, &page);
            }
            None => app.toast(format!("There is no page {} (right-click the page switcher ▸ New Page…)", i + 1)),
        }
        return true;
    }
    match a {
        Action::MaximizePane => {
            if app.layout.maximized.is_some() {
                app.layout.unmaximize();
                app.layout_dirty = true;
            } else if let Some(p) = app.layout.hovered {
                app.layout.maximize(p);
                app.layout_dirty = true;
            } else {
                let key = app.hotkeys.text(Action::MaximizePane);
                app.toast(format!("Hover a panel, then press {key} to maximise it ({key} again restores)"));
            }
            true
        }
        Action::TogglePin => {
            match app.layout.hovered {
                Some(p) => {
                    let on = app.layout.toggle_pin(p);
                    app.layout_dirty = true;
                    let state = if on { "stays in front" } else { "follows the selection again" };
                    app.toast(format!("{} {state}", p.title()));
                }
                None => app.toast("Hover a panel first (or right-click its tab ▸ Stay on this tab)"),
            }
            true
        }
        Action::ToggleSource => {
            app.toggle_pane(Pane::Source);
            true
        }
        // declared by ws:command-palette in hotkeys.rs, consumed here (audit fix 2)
        Action::ToggleLayoutMode => {
            let now_dynamic = !is_dynamic(&app.settings);
            set_mode(app, now_dynamic);
            app.toast(if now_dynamic {
                "Panel tabs follow the selection (right-click a tab ▸ Stay on this tab to keep it in front)"
            } else {
                "Panel tabs stay put; the tab that could help just glows"
            });
            true
        }
        Action::ShowWelcome => {
            app.settings.onboarded = false;
            app.settings.save();
            app.onboarding = Some(Onboarding::new(&app.settings));
            true
        }
        _ => false,
    }
}

/// Persist a follow-the-selection change and re-evaluate the current selection under the new rules
/// right away, so Settings ▸ General / the palette / `layout.mode` all feel immediate.
pub(super) fn set_mode(app: &mut App, dynamic: bool) {
    app.settings.layout_mode = if dynamic { "dynamic" } else { "granular" }.into();
    app.settings.save();
    let kind = frame::selection_kind_of(app);
    surface_for_kind(app, kind);
}

/// Panes a selection kind would like in front, best first: the first one the layout can actually
/// switch to (or glow) wins. Audio prefers the Mixer but settles for the Inspector's audio section
/// when the Mixer is stacked away (the Edit page); `None`/`Mixed`/`EditPoint` ask for nothing - the
/// Timeline is always there and a mixed bag has no single home.
pub(super) fn panes_for(kind: SelectionKind) -> &'static [Pane] {
    match kind {
        SelectionKind::Text
        | SelectionKind::Video
        | SelectionKind::Shape
        | SelectionKind::Sequence
        | SelectionKind::Adjustment => &[Pane::Inspector],
        SelectionKind::Audio => &[Pane::Mixer, Pane::Inspector],
        // (the Inspector edits it; the Gallery's Transitions tab is a catalogue, not worth stealing the tab for)
        SelectionKind::Transition => &[Pane::Inspector],
        SelectionKind::Cue => &[Pane::Subtitles],
        SelectionKind::None | SelectionKind::Mixed | SelectionKind::EditPoint => &[],
    }
}

/// Selection-driven surfacing, pure over a `Layout`: following the selection switches the tab when
/// `reveal_auto` says it may and glows it when a pin refuses; not following NEVER switches, it only
/// glows the tab that would have helped. `Pinned` is returned for "handled by a glow" either way so a
/// caller trying several candidate panes stops at the first one that is actually on screen.
pub(super) fn react(layout: &mut Layout, dynamic: bool, pane: Pane, now: Instant) -> Surfaced {
    if dynamic {
        let r = layout.reveal_auto(pane);
        if r == Surfaced::Pinned {
            layout.push_glow(pane, now);
        }
        r
    } else {
        match layout.can_surface(pane) {
            Surfaced::Shown | Surfaced::Pinned => {
                layout.push_glow(pane, now);
                Surfaced::Pinned
            }
            other => other,
        }
    }
}

/// Upgrades wave-0b's `App::surface` (which stays the EXPLICIT "Show X" reveal the palette uses) with
/// the pin/follow-aware automatic variant frame::tick calls on a selection change.
pub(super) fn surface(app: &mut App, pane: Pane) -> Surfaced {
    let r = react(&mut app.layout, is_dynamic(&app.settings), pane, Instant::now());
    if r == Surfaced::Shown {
        app.layout_dirty = true;
    }
    r
}

/// Surface the first candidate pane of `kind` that is on screen (see `panes_for`).
pub(super) fn surface_for_kind(app: &mut App, kind: SelectionKind) {
    for &p in panes_for(kind) {
        if matches!(surface(app, p), Surfaced::Shown | Surfaced::Pinned) {
            return;
        }
    }
}

/// Bring `pane`'s tab to the front only when it shares a tab group with `over` (Preview and Source
/// stacked in one place: a timeline click shows the Preview). Separate groups: nothing. True = switched.
pub(super) fn show_over(layout: &mut Layout, pane: Pane, over: Pane) -> bool {
    let tiles = &layout.tree.tiles;
    let (Some(a), Some(b)) = (tiles.find_pane(&pane), tiles.find_pane(&over)) else { return false };
    let parent = tiles.parent_of(a);
    let tabs = parent
        .and_then(|p| tiles.get(p))
        .is_some_and(|t| matches!(t, egui_tiles::Tile::Container(c) if c.kind() == egui_tiles::ContainerKind::Tabs));
    if !tabs || parent != tiles.parent_of(b) {
        return false;
    }
    layout.reveal(pane);
    true
}

// ---- ws:pages ----

/// A page's built-in arrangement (the blank one for a custom page).
pub(super) fn page_default(page: &str) -> Layout {
    page_layout(page).unwrap_or(Layout::blank_layout)()
}

/// Where a page starts (a first visit, Reset page layout): the default the user saved for it, else its
/// built-in one. A saved default loads like a profile (`from_json_migrating`), so panes added since
/// ride hidden instead of making it unloadable.
pub(super) fn page_start(settings: &Settings, page: &str) -> Layout {
    let saved = settings.page_defaults.get(page).and_then(|j| Layout::from_json_migrating(j));
    // ws:panels-multiscreen: laid out for the screens in use; a default saved with its own screen
    // windows keeps them while there is more than one screen
    let mode = settings.screen_mode.max(1);
    match saved {
        Some(l) if mode > 1 && !l.screens.is_empty() => l,
        Some(l) => l.for_screens(mode),
        None => page_default(page).for_screens(mode),
    }
}

/// Window ▸ Layout ▸ Save as this page's default: the arrangement on screen (restored first if a panel
/// is maximised) becomes what the page resets to.
pub(super) fn save_page_default(settings: &mut Settings, layout: &Layout) {
    let mut l = layout.clone();
    l.unmaximize();
    settings.page_defaults.insert(settings.page.clone(), l.to_json());
}

/// One-time move to pages, before the layout loads: a settings file from before them (no `page`)
/// keeps its old arrangement as the layout profile "Before update" and starts on the page its old
/// workspace maps to, from that page's new default. True when it changed anything.
pub(super) fn migrate_to_pages(settings: &mut Settings) -> bool {
    if settings.pages.is_empty() {
        restore_default_pages(settings); // a hand-edited `"pages": []` - at least one page always exists
    }
    // ws:animator: a pages list from before the Animate page gets it once, after Edit
    if !std::mem::replace(&mut settings.animate_page, true) && !settings.pages.iter().any(|p| p == "Animate") {
        let at = settings.pages.iter().position(|p| p == "Edit").map_or(settings.pages.len(), |i| i + 1);
        settings.pages.insert(at, "Animate".into());
    }
    if settings.pages.contains(&settings.page) || (settings.one_window && settings.page == ONE_WINDOW) {
        return false;
    }
    if settings.page.is_empty() && !settings.layout.is_empty() {
        let json = std::mem::take(&mut settings.layout);
        settings.layout_profiles.retain(|p| p.name != BEFORE_UPDATE);
        settings.layout_profiles.push(crate::settings::LayoutProfile { name: BEFORE_UPDATE.into(), json });
    }
    let old = page_name(&settings.workspace).unwrap_or("Edit");
    settings.page = find_page(settings, old).unwrap_or_else(|| settings.pages[0].clone());
    true
}

/// A page of `Settings.pages` by name, case-insensitively, or by a pre-pages workspace name (`page_name`).
pub(super) fn find_page(settings: &Settings, name: &str) -> Option<String> {
    let hit = |n: &str| settings.pages.iter().find(|p| p.eq_ignore_ascii_case(n.trim())).cloned();
    hit(name).or_else(|| page_name(name).and_then(hit))
}

/// A trimmed, non-empty name no other page has (`except` = the page being renamed).
fn check_name(settings: &Settings, name: &str, except: Option<&str>) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("A page needs a name".into());
    }
    let taken = settings.pages.iter().any(|p| p.eq_ignore_ascii_case(name) && Some(p.as_str()) != except);
    if taken {
        return Err(format!("There is already a page called '{name}'"));
    }
    Ok(name.to_string())
}

/// `base`, or `base 2`, `base 3`… - the first one no page has yet (Duplicate's "Edit copy").
pub(super) fn unique_page_name(settings: &Settings, base: &str) -> String {
    (1..)
        .map(|i| if i == 1 { base.to_string() } else { format!("{base} {i}") })
        .find(|n| check_name(settings, n, None).is_ok())
        .unwrap()
}

/// Add a page at the end of the switcher. `start` = the arrangement it starts from (and resets to: it
/// becomes the page's saved default); `None` = blank (or a built-in's own layout, if the name is one).
pub(super) fn add_page(settings: &mut Settings, name: &str, start: Option<&Layout>) -> Result<String, String> {
    let name = check_name(settings, name, None)?;
    if let Some(l) = start {
        let mut l = l.clone();
        l.unmaximize();
        settings.page_defaults.insert(name.clone(), l.to_json());
    }
    settings.pages.push(name.clone());
    Ok(name)
}

/// Rename a page, carrying its stored tree and saved default along. A renamed built-in keeps its
/// arrangement as its saved default (the new name has no built-in behind it).
pub(super) fn rename_page(settings: &mut Settings, old: &str, new: &str) -> Result<String, String> {
    let new = check_name(settings, new, Some(old))?;
    let Some(i) = settings.pages.iter().position(|p| p == old) else { return Err(format!("No page called '{old}'")) };
    settings.pages[i] = new.clone();
    if let Some(j) = settings.page_layouts.remove(old) {
        settings.page_layouts.insert(new.clone(), j);
    }
    if let Some(k) = settings.track_kinds.remove(old) {
        settings.track_kinds.insert(new.clone(), k);
    }
    let default = settings.page_defaults.remove(old).or_else(|| page_layout(old).map(|b| b().to_json()));
    if let Some(j) = default {
        settings.page_defaults.insert(new.clone(), j);
    }
    if settings.page == old {
        settings.page = new.clone();
    }
    Ok(new)
}

/// Remove a page that is not on screen (`App` switches away first). The last page is refused.
pub(super) fn delete_page(settings: &mut Settings, name: &str) -> Result<(), String> {
    if settings.pages.len() <= 1 {
        return Err("At least one page must stay".into());
    }
    settings.pages.retain(|p| p != name);
    settings.page_layouts.remove(name);
    settings.page_defaults.remove(name);
    settings.track_kinds.remove(name);
    Ok(())
}

/// Move the page at `from` to index `to` (clamped).
pub(super) fn move_page(settings: &mut Settings, from: usize, to: usize) {
    if from < settings.pages.len() {
        let p = settings.pages.remove(from);
        settings.pages.insert(to.min(settings.pages.len()), p);
    }
}

/// Bring back any deleted built-in page, near its usual spot; custom pages stay.
pub(super) fn restore_default_pages(settings: &mut Settings) {
    for (i, &p) in PAGES.iter().enumerate() {
        if !settings.pages.iter().any(|q| q == p) {
            settings.pages.insert(i.min(settings.pages.len()), p.to_string());
        }
    }
}

/// The pure core of `switch_page`: unmaximise, stash the current tree under the current page, bring
/// `page`'s own back (or its default), and forget layout history - the layout's own undo stack and
/// the app's "Rearrange panels" markers (`LAYOUT_STEP`) replay moves of the tree they were made on,
/// so after a switch Ctrl+Z would put another page's arrangement back. False = already there.
pub(super) fn swap_page(
    layout: &mut Layout,
    settings: &mut Settings,
    undo: &mut Vec<UndoEntry>,
    redo: &mut Vec<UndoEntry>,
    page: &str,
) -> bool {
    if settings.page == page {
        return false;
    }
    layout.unmaximize();
    let old = std::mem::replace(&mut settings.page, page.to_string());
    if !old.is_empty() {
        // popped windows ride along in the stash: they belong to the page they were popped on
        settings.page_layouts.insert(old, layout.to_json());
    }
    let stored = settings.page_layouts.remove(page);
    *layout = stored.as_deref().and_then(Layout::from_json).unwrap_or_else(|| page_start(settings, page));
    settings.layout = layout.to_json();
    undo.retain(|e| e.json != LAYOUT_STEP);
    redo.retain(|e| e.json != LAYOUT_STEP);
    true
}

/// The One window workspace's tree is kept as a page of this name, outside `Settings.pages` (so it has no
/// tab, and the pages keep their own trees while it is on).
pub(super) const ONE_WINDOW: &str = "One window";

/// Pages or One window. One window swaps to its own tree (`Layout::one_window_layout` the first time) and
/// remembers the page it left; Pages comes back to that page.
pub(super) fn set_one_window(app: &mut App, on: bool) {
    let App { layout, settings, undo, redo, .. } = app;
    if let Some(to) = one_window_swap(layout, settings, undo, redo, on) {
        app.tools.tool = layout::page_tool(&to);
        app.layout_json = app.settings.layout.clone();
        app.settings.save();
    }
}

/// `set_one_window` without the App: the page it switched to, `None` when already in that mode.
fn one_window_swap(
    layout: &mut Layout,
    settings: &mut Settings,
    undo: &mut Vec<UndoEntry>,
    redo: &mut Vec<UndoEntry>,
    on: bool,
) -> Option<String> {
    if settings.one_window == on {
        return None;
    }
    settings.one_window = on;
    let to = if on {
        settings.pages_page = settings.page.clone();
        ONE_WINDOW.to_string()
    } else {
        find_page(settings, &settings.pages_page).unwrap_or_else(|| settings.pages[0].clone())
    };
    swap_page(layout, settings, undo, redo, &to);
    Some(to)
}

/// Switch to a page by name (see `find_page`); unknown names toast and return false. In One window there
/// are no pages to switch to.
pub(super) fn switch_page(app: &mut App, name: &str) -> bool {
    if app.settings.one_window {
        app.toast("One window has no pages (Window ▸ Layout ▸ Pages turns them back on)");
        return false;
    }
    let Some(page) = find_page(&app.settings, name) else {
        app.toast(format!("No page called '{name}' (try {})", app.settings.pages.join(", ")));
        return false;
    };
    let from = app.settings.page.clone();
    let App { layout, settings, undo, redo, .. } = app;
    if swap_page(layout, settings, undo, redo, &page) {
        // what the page left had set for itself goes back, unless the user changed it there
        if let Some((kind, tab)) = app.page_kept.take() {
            let mine = |t: crate::ui::gallery::GalleryTab| if from == "Audio" { t.is_audio() } else { t == crate::ui::gallery::GalleryTab::Animate };
            if from == "Audio" && app.library.kind_filter == 2 {
                app.library.kind_filter = kind;
            }
            if mine(app.gallery.tab) {
                app.gallery.tab = tab;
            }
        }
        if matches!(page.as_str(), "Audio" | "Animate") {
            app.page_kept = Some((app.library.kind_filter, app.gallery.tab));
        }
        app.tools.tool = layout::page_tool(&page);
        app.preview.crop_mode = false; // tools-panel: a page opens on its plain tool, never a leftover Crop
        if page == "Animate" {
            app.gallery.tab = crate::ui::gallery::GalleryTab::Animate; // the page's Gallery opens on the blocks
            app.gallery.picked = false;
        }
        // ws:panels-multiscreen: the Audio page's music area - the Library's sounds, the Gallery's Audio side
        if page == "Audio" {
            use crate::ui::gallery::GalleryTab::*;
            if app.library.kind_filter == 0 {
                app.library.kind_filter = 2;
            }
            if !matches!(app.gallery.tab, Sounds | AudioAnimate | AudioTransitions | AudioEffects) {
                app.gallery.tab = Sounds;
            }
        }
        app.layout_json = app.settings.layout.clone();
        app.settings.save_async(); // ws:page-switch-freeze: the new page's first frame never waits on the disk
    }
    true
}

/// Back to `page`'s starting arrangement (`page_start`), or with `builtin` its built-in one even when a
/// default is saved. The page on screen resets as one undoable layout step; another page gets it as its
/// stored tree for the next visit.
pub(super) fn reset_page(app: &mut App, page: &str, builtin: bool) {
    let saved = !builtin && app.settings.page_defaults.contains_key(page);
    let fresh = if builtin { page_default(page) } else { page_start(&app.settings, page) };
    if app.settings.page == page {
        let before = app.layout.to_json();
        app.layout.reset(fresh);
        app.layout.push_undo(before);
        push_undo_json(&mut app.undo, &mut app.redo, LAYOUT_STEP.to_owned());
        app.layout_dirty = true;
    } else {
        app.settings.page_layouts.insert(page.into(), fresh.to_json());
        app.settings.save();
    }
    app.toast(format!("{page} page: back to its {} layout", if saved { "saved default" } else { "built-in" }));
}

/// A page's current arrangement: the tree on screen, its stashed one, or where it would start.
fn page_tree(app: &App, page: &str) -> Layout {
    if app.settings.page == page {
        return app.layout.clone();
    }
    let stored = app.settings.page_layouts.get(page).and_then(|j| Layout::from_json(j));
    stored.unwrap_or_else(|| page_start(&app.settings, page))
}

/// What the switcher's right-click (or a drag) asked for, applied after the buttons draw.
enum PageOp {
    Reset(String, bool),
    Duplicate(String),
    Delete(String),
    Move(usize, usize),
    Restore,
    /// ws:simplicity: take a page off the bar (it keeps its layout and key)
    Hide(String),
    /// Open the name dialog: `Some(page)` renames it, `None` makes a new page.
    Name(Option<String>),
}

/// The New Page… / Rename… dialog's state, kept in egui memory (only one is ever open).
#[derive(Clone, Default)]
struct NameDialog {
    open: bool,
    rename: Option<String>,
    name: String,
    copy: bool,
}

fn apply_page_op(app: &mut App, op: PageOp) {
    let result = match op {
        PageOp::Hide(page) => {
            if !app.settings.hidden_pages.contains(&page) {
                app.settings.hidden_pages.push(page.clone());
            }
            if app.settings.page == page {
                let next = app.settings.pages.iter().find(|p| !app.settings.hidden_pages.contains(p)).cloned();
                if let Some(next) = next {
                    switch_page(app, &next);
                }
            }
            app.settings.save();
            Ok(())
        }
        PageOp::Reset(page, builtin) => {
            reset_page(app, &page, builtin);
            Ok(())
        }
        PageOp::Duplicate(page) => {
            let tree = page_tree(app, &page);
            let name = unique_page_name(&app.settings, &format!("{page} copy"));
            add_page(&mut app.settings, &name, Some(&tree)).map(|name| {
                switch_page(app, &name);
            })
        }
        PageOp::Delete(page) => {
            // deleting the page on screen switches to its left neighbour (the right one for the first)
            let i = app.settings.pages.iter().position(|p| *p == page).unwrap_or(0);
            let next = app.settings.pages.get(if i == 0 { 1 } else { i - 1 }).cloned();
            if let Some(next) = next.filter(|_| app.settings.page == page) {
                switch_page(app, &next);
            }
            delete_page(&mut app.settings, &page)
        }
        PageOp::Move(from, to) => {
            move_page(&mut app.settings, from, to);
            Ok(())
        }
        PageOp::Restore => {
            restore_default_pages(&mut app.settings);
            Ok(())
        }
        PageOp::Name(_) => Ok(()),
    };
    match result {
        Ok(()) => app.settings.save(),
        Err(e) => app.toast(e),
    }
}

/// New Page… / Rename…: a small window with the name (and, for a new page, where it starts).
fn name_dialog(app: &mut App, ctx: &egui::Context, id: egui::Id) {
    let mut d: NameDialog = ctx.data(|m| m.get_temp(id)).unwrap_or_default();
    if !d.open {
        return;
    }
    let title = if d.rename.is_some() { "Rename Page" } else { "New Page" };
    let (mut ok, mut cancel) = (false, false);
    let window = egui::Window::new(title).collapsible(false).resizable(false);
    window.anchor(egui::Align2::CENTER_TOP, [0.0, 60.0]).show(ctx, |ui| {
        let r = ui.text_edit_singleline(&mut d.name);
        // read before asking for the focus back: asking makes `lost_focus` false (see `library::inline_edit`)
        ok |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui.memory(|m| m.focused()).is_none() {
            r.request_focus();
            crate::ui::palette::select_text(ctx, r.id, 0..d.name.chars().count());
        }
        cancel |= ui.input(|i| i.key_pressed(egui::Key::Escape));
        if d.rename.is_none() {
            ui.radio_value(&mut d.copy, false, "Blank layout");
            ui.radio_value(&mut d.copy, true, format!("Copy of the {} page", app.settings.page));
        }
        ui.horizontal(|ui| {
            ok |= ui.button(if d.rename.is_some() { "Rename" } else { "Create" }).clicked();
            cancel |= ui.button("Cancel").clicked();
        });
    });
    if ok {
        let result = match &d.rename {
            Some(old) => rename_page(&mut app.settings, old, &d.name).map(|_| ()),
            None => {
                let tree = d.copy.then(|| app.layout.clone());
                add_page(&mut app.settings, &d.name, tree.as_ref()).map(|name| {
                    switch_page(app, &name);
                })
            }
        };
        match result {
            Ok(()) => {
                app.settings.save();
                d.open = false;
            }
            Err(e) => app.toast(e),
        }
    }
    d.open &= !cancel;
    ctx.data_mut(|m| m.insert_temp(id, d));
}

const MORE_PAGES: &str = "More ▾";
/// The room beside a page tab's name, and the least of it on a narrow window.
const TAB_PAD: f32 = 32.0;
const TAB_PAD_MIN: f32 = 12.0;

/// Which page tabs fit in `free` points, and the room beside their names (`text`: how wide those are). They all move
/// closer first; what still has no room is left to a menu `more` wide, but never the page on screen (`on`).
fn fit_tabs(text: &[f32], on: usize, free: f32, more: f32) -> (f32, Vec<usize>) {
    let pad = ((free - text.iter().sum::<f32>()) / text.len().max(1) as f32).min(TAB_PAD);
    if pad >= TAB_PAD_MIN {
        return (pad, (0..text.len()).collect());
    }
    let mut left = free - more;
    let mut shown: Vec<usize> = (0..text.len()).filter(|&i| i == on).collect();
    left -= shown.iter().map(|&i| text[i] + TAB_PAD_MIN).sum::<f32>();
    for i in (0..text.len()).filter(|&i| i != on) {
        left -= text[i] + TAB_PAD_MIN;
        if left < 0.0 {
            break;
        }
        shown.push(i);
    }
    shown.sort_unstable();
    (TAB_PAD_MIN, shown)
}

/// The menu bar's page switcher: one text button per page of `Settings.pages`, centred in the bar, the
/// page on screen filled with the accent. It ends before `right`, where the bar's buttons start: on a narrow
/// window the tabs move closer, and the last ones go into a More menu. Drag a page to reorder it; right-click for New Page… /
/// Rename… / Duplicate / Delete / Move / Reset / Restore Default Pages.
pub(super) fn page_switcher(app: &mut App, ui: &mut egui::Ui, right: f32) {
    // ws:simplicity (change 41): hidden pages leave the bar (the one on screen always shows); `idx` maps
    // a shown slot back to its place in `Settings.pages`, which keys, moves and deletes work on
    let all = app.settings.pages.clone();
    let idx: Vec<usize> = (0..all.len())
        .filter(|&i| all[i] == app.settings.page || !app.settings.hidden_pages.contains(&all[i]))
        .collect();
    let pages: Vec<String> = idx.iter().map(|&i| all[i].clone()).collect();
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text_w = |t: &str| ui.painter().layout_no_wrap(t.to_string(), font.clone(), egui::Color32::PLACEHOLDER).size().x;
    let names: Vec<f32> = pages.iter().map(|p| text_w(p)).collect();
    let more_w = text_w(MORE_PAGES) + TAB_PAD_MIN;
    let bar = ui.max_rect();
    let start = ui.cursor().left() + 8.0;
    let current = pages.iter().position(|p| *p == app.settings.page).unwrap_or(0);
    let (pad, shown) = fit_tabs(&names, current, right - start, more_w);
    let folded = shown.len() < pages.len();
    let gap = 0.0;
    let total = shown.iter().map(|&i| names[i] + pad).sum::<f32>() + if folded { more_w } else { 0.0 };
    // centred in the whole bar (where the eye expects it), but never over the menus or the buttons
    let left = (bar.center().x - total / 2.0).min(right - total).max(start);
    let rect = egui::Rect::from_min_size(egui::pos2(left, bar.top()), egui::vec2(total, bar.height()));
    let (mut pick, mut op) = (None, None);
    let mut rects = Vec::with_capacity(shown.len());
    let mut drag: Option<(usize, bool)> = None; // (the page being dragged, released this frame)
    let accent = ui.visuals().selection.bg_fill;
    // one segmented control: square inside, fully round (pill) on the outer ends (the first page's left, the last's right)
    let r = (rect.height() / 2.0).min(255.0) as u8;
    let (first, last) = (shown.first().copied(), shown.last().copied().filter(|_| !folded));
    let ends = |i: usize| egui::CornerRadius {
        nw: if Some(i) == first { r } else { 0 },
        sw: if Some(i) == first { r } else { 0 },
        ne: if Some(i) == last { r } else { 0 },
        se: if Some(i) == last { r } else { 0 },
    };
    ui.painter().rect_filled(rect, r, ui.visuals().extreme_bg_color);
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.spacing_mut().button_padding.x = (pad / 2.0).min(ui.spacing().button_padding.x);
            for &i in &shown {
                let (page, w) = (&pages[i], names[i] + pad);
                let on = app.settings.page == *page;
                // the switcher's accent is translucent over the bar: measure it as it shows
                let bar_bg = ui.visuals().extreme_bg_color;
                let color = if on { crate::ui::tools::on_accent_over(accent, bar_bg) } else { ui.visuals().text_color() };
                let text = egui::RichText::new(page).color(color);
                let mut b = egui::Button::new(text)
                    .min_size(egui::vec2(w, 0.0))
                    .frame_when_inactive(on)
                    .corner_radius(ends(i))
                    .sense(egui::Sense::click_and_drag());
                if on {
                    b = b.fill(accent);
                }
                let key = PAGE_ACTIONS.get(idx[i]).map(|&a| app.hotkeys.text(a)).unwrap_or_default();
                let r = b.atom_ui(ui).response.on_hover_text(format!("{page} page   {key}\nDrag to reorder, right-click for more"));
                rects.push(r.rect);
                if r.clicked() && !on {
                    pick = Some(page.clone());
                }
                if r.dragged() || r.drag_stopped() {
                    drag = Some((i, r.drag_stopped()));
                }
                let saved = app.settings.page_defaults.contains_key(page.as_str());
                let builtin = PAGES.contains(&page.as_str());
                menu::context(&r, |ui| {
                    if menu::row(ui, None, "New Page…", "").clicked() {
                        op = Some(PageOp::Name(None));
                    }
                    if menu::row(ui, None, "Rename…", "").clicked() {
                        op = Some(PageOp::Name(Some(page.clone())));
                    }
                    if menu::row(ui, None, "Duplicate", "").clicked() {
                        op = Some(PageOp::Duplicate(page.clone()));
                    }
                    if menu::row(ui, None, "Hide", "").on_hover_text("Window ▸ Pages brings it back").clicked() {
                        op = Some(PageOp::Hide(page.clone()));
                    }
                    let del = ui.add_enabled_ui(all.len() > 1, |ui| menu::row(ui, None, "Delete", ""));
                    if del.inner.on_disabled_hover_text("At least one page must stay").clicked() {
                        op = Some(PageOp::Delete(page.clone()));
                    }
                    ui.separator();
                    if ui.add_enabled_ui(i > 0, |ui| menu::row(ui, None, "Move Left", "")).inner.clicked() {
                        op = Some(PageOp::Move(idx[i], idx[i - 1]));
                    }
                    let last = i + 1 == pages.len();
                    if ui.add_enabled_ui(!last, |ui| menu::row(ui, None, "Move Right", "")).inner.clicked() {
                        op = Some(PageOp::Move(idx[i], idx[i + 1]));
                    }
                    ui.separator();
                    if menu::row(ui, None, "Reset Page Layout", "").clicked() {
                        op = Some(PageOp::Reset(page.clone(), false));
                    }
                    let b =
                        ui.add_enabled_ui(saved && builtin, |ui| menu::row(ui, None, "Reset to Built-in Layout", ""));
                    if b.inner.on_disabled_hover_text(NO_SAVED_DEFAULT).clicked() {
                        op = Some(PageOp::Reset(page.clone(), true));
                    }
                    let missing = PAGES.iter().any(|p| !all.iter().any(|q| q == p));
                    let restore = ui.add_enabled_ui(missing, |ui| menu::row(ui, None, "Restore Default Pages", ""));
                    if restore.inner.on_disabled_hover_text("All six built-in pages are here").clicked() {
                        op = Some(PageOp::Restore);
                    }
                });
            }
            if folded {
                menu::button(ui, MORE_PAGES, |ui| {
                    for (i, page) in pages.iter().enumerate().filter(|(i, _)| !shown.contains(i)) {
                        let key = PAGE_ACTIONS.get(idx[i]).map(|&a| app.hotkeys.text(a)).unwrap_or_default();
                        if menu::row(ui, None, page, &key).clicked() {
                            pick = Some(page.clone());
                        }
                    }
                });
            }
        },
    );
    // drag to reorder: the slot is the gap nearest the pointer; a line marks it while dragging
    if let (Some((from, released)), Some(x)) = (drag, ui.ctx().pointer_latest_pos().map(|p| p.x)) {
        let at = rects.iter().position(|r| x < r.center().x).unwrap_or(rects.len());
        let slot = shown.get(at).copied().unwrap_or(shown.last().map_or(0, |l| l + 1));
        let to = if slot > from { slot - 1 } else { slot };
        if released && to != from {
            op = Some(PageOp::Move(idx[from], idx[to]));
        } else if !released && to != from {
            let lx = rects.get(at).map_or(rect.right() + gap, |r| r.left()) - gap / 2.0;
            ui.painter().vline(lx, rect.y_range(), egui::Stroke::new(2.0, accent));
        }
    }
    let dialog = ui.id().with("page-name-dialog");
    if let Some(PageOp::Name(rename)) = &op {
        let name = rename.clone().unwrap_or_else(|| unique_page_name(&app.settings, "New page"));
        let d = NameDialog { open: true, rename: rename.clone(), name, copy: false };
        ui.ctx().data_mut(|m| m.insert_temp(dialog, d));
    }
    if let Some(page) = pick {
        switch_page(app, &page);
    }
    if let Some(op) = op {
        apply_page_op(app, op);
    }
    name_dialog(app, &ui.ctx().clone(), dialog);
}

/// The body of wave-0b's pre-placed `on_viewport` hook in `layout::show`: poll the action table on a
/// popped pane's OWN ctx (each immediate viewport has its own input state, so a keypress in a torn-off
/// Preview is only ever seen here - never by the root ctx's poll at the top of `App::update` - and
/// fires exactly once). Early pass only: the late pass exists so a hovered curve/node editor can claim
/// Delete/copy/paste first, and this hook runs BEFORE the popped pane draws.
pub(super) fn poll_popout(hotkeys: &Hotkeys, ctx: &egui::Context) -> Vec<Action> {
    hotkeys.poll(ctx)
}

// ---------------- WINDOW_DRAWERS glue ----------------

pub(super) fn windows(app: &mut App, ctx: &egui::Context) {
    onboarding_window(app, ctx);
    home_window(app, ctx);
}

fn onboarding_window(app: &mut App, ctx: &egui::Context) {
    let Some(mut st) = app.onboarding.take() else { return };
    let out = onboarding::show(ctx, &mut st, &app.settings, &app.hotkeys);
    match out {
        None => app.onboarding = Some(st),
        Some(Outcome::ShowCheatSheet) => {
            app.cheat_sheet_open = true;
            app.onboarding = Some(st);
        }
        Some(Outcome::Dismiss) => {
            app.settings.onboarded = true;
            app.settings.save();
        }
        Some(Outcome::Finish) => finish_onboarding(app, &st),
    }
}

/// Finish: `onboarding::finish` (consent flag, the guarded install) plus the two things only the app
/// can do - start in the picked format (only while the project is EMPTY) and persist.
fn finish_onboarding(app: &mut App, st: &Onboarding) {
    let allowed = onboarding::install_allowed(cfg!(debug_assertions), crate::contextmenu::is_installed());
    let mut install_err = None;
    let installed = onboarding::finish(st, &mut app.settings, allowed, &mut || {
        if let Err(e) = crate::contextmenu::install() {
            install_err = Some(e.to_string());
        }
    });
    app.settings.save();
    set_one_window(app, st.one_window);
    if st.monitors >= 2 {
        super::screens_ctl::set_mode(app, st.screens); // and screens_answered: no prompt after this
    }
    // the picked format is a new project in it, as Home's cards make one: into the editor, with nothing to save yet
    if let Some(i) = st.template.filter(|_| app.project.is_blank()) {
        app.new_project(Some(i));
    }
    match (installed, install_err) {
        (true, Some(e)) => app.toast(format!("Context menu: {e}")),
        (true, None) => app.toast(crate::paths::per_os!("Added 'Edit with Simple Editor' to Explorer's right-click menu", "Finder's Open With menu lists Simple Editor")),
        _ => {}
    }
    // the live bindings, or where the Help menu has them if the user unbound one
    let key =
        |a: Action| Some(app.hotkeys.text(a)).filter(|k| !k.is_empty()).unwrap_or(format!("Help ▸ {}", a.label()));
    let (keys, palette) = (key(Action::CheatSheet), key(Action::CommandPalette));
    app.toast(format!("Welcome! {keys} lists every shortcut, {palette} searches every command"));
}

fn home_window(app: &mut App, ctx: &egui::Context) {
    if app.onboarding.is_some() {
        return; // the wizard comes first; the cards appear once it is done
    }
    // ---- ws:home-page ---- the card is the Home page's off-switch fallback
    if !super::home_ctl::popup_allowed(app) {
        return;
    }
    // ws:timeline-tabs: the whole project, not the timeline in front (an empty sequence tab showed the cards)
    let empty = app.project.is_blank();
    let Some(action) = home::show(ctx, &app.settings, &app.hotkeys, empty, app.home_dismissed) else { return };
    match action {
        home::HomeAction::Open => app.pending_actions.push(Action::OpenFile),
        home::HomeAction::Import => app.pending_actions.push(Action::ImportMedia),
        home::HomeAction::New(i) => app.new_project(i),
        home::HomeAction::Dismiss => app.home_dismissed = true,
        home::HomeAction::DontShowAgain => {
            app.settings.home_screen = false;
            app.settings.save();
            app.push_toast(super::feedback::Toast::new("Start screen hidden").action("Settings", Action::Settings));
        }
        home::HomeAction::OpenRecent(path) => {
            let path = PathBuf::from(path);
            app.confirm_discard_then(move |app| app.open_project(&path));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::test_app as tests_app;
    use super::*;
    use egui::{Event, Key, Modifiers};

    /// New Page…: the name is typed at once and Enter creates the page; Rename… replaces the old name; Esc leaves.
    #[test]
    fn the_name_dialog_takes_enter_and_esc() {
        use crate::ui::menu::typed;
        let mut app = tests_app("name-dialog");
        // (it saves the settings: never into the user's)
        let scratch = std::env::temp_dir().join(format!("se-name-dialog-{}", std::process::id()));
        *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(scratch);
        let (ctx, id) = (egui::Context::default(), egui::Id::new("t"));
        let open = |rename: Option<&str>| {
            let name = rename.unwrap_or_default().to_string();
            let d = NameDialog { open: true, rename: rename.map(Into::into), name, copy: false };
            ctx.data_mut(|m| m.insert_temp(id, d));
        };
        let mut draw = |ctx: &egui::Context| name_dialog(&mut app, ctx, id);
        for (rename, typed) in [(None, "Shorts"), (Some("Shorts"), "Reels"), (None, "Dropped")] {
            open(rename);
            typed::frame(&ctx, vec![], &mut draw);
            typed::frame(&ctx, vec![], &mut draw);
            typed::text(&ctx, typed, &mut draw);
            let key = if typed == "Dropped" { Key::Escape } else { Key::Enter };
            typed::press(&ctx, key, &mut draw);
            assert!(!ctx.data(|m| m.get_temp::<NameDialog>(id)).unwrap().open, "{typed}");
        }
        let has = |n: &str| app.settings.pages.iter().any(|p| p == n);
        *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = None;
        assert!(has("Reels") && !has("Shorts") && !has("Dropped"), "{:?}", app.settings.pages);
    }

    /// Table-driven: the pane a selection kind auto-surfaces (first candidate), and the kinds that
    /// deliberately surface nothing.
    #[test]
    fn selection_kind_maps_to_expected_pane() {
        for (kind, want) in [
            (SelectionKind::Text, Some(Pane::Inspector)),
            (SelectionKind::Video, Some(Pane::Inspector)),
            (SelectionKind::Shape, Some(Pane::Inspector)),
            (SelectionKind::Sequence, Some(Pane::Inspector)),
            (SelectionKind::Adjustment, Some(Pane::Inspector)),
            (SelectionKind::Audio, Some(Pane::Mixer)),
            (SelectionKind::Transition, Some(Pane::Inspector)),
            (SelectionKind::Cue, Some(Pane::Subtitles)),
            (SelectionKind::None, None),
            (SelectionKind::Mixed, None),
            (SelectionKind::EditPoint, None),
        ] {
            assert_eq!(panes_for(kind).first().copied(), want, "{kind:?}");
        }
        // Audio falls back to the Inspector's audio section where the Mixer is stacked away (Edit)
        assert_eq!(panes_for(SelectionKind::Audio), &[Pane::Mixer, Pane::Inspector]);
        let mut edit = Layout::default_layout();
        let now = Instant::now();
        assert_eq!(react(&mut edit, true, Pane::Mixer, now), Surfaced::Hidden, "Mixer is stacked hidden on Edit");
        assert_eq!(react(&mut edit, true, Pane::Inspector, now), Surfaced::Shown);
    }

    /// A synthetic keydown on a popped viewport's ctx yields exactly one Action from `poll_popout`,
    /// and the same frame's root-style `hotkeys.poll(ctx)` does not emit it again (the event was
    /// consumed) - so a torn-off Preview's Space/J/K/L never double-fire.
    #[test]
    fn popout_hotkeys_reach_pending_actions_once() {
        let hk = Hotkeys::defaults();
        let ctx = egui::Context::default();
        let press = |key: Key| egui::RawInput {
            events: vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            ..Default::default()
        };
        for (key, want) in [
            (Key::Space, Action::PlayPause),
            (Key::J, Action::ShuttleBack),
            (Key::L, Action::ShuttleFwd),
            (Key::K, Action::Stop),
        ] {
            let (mut popped, mut root) = (Vec::new(), Vec::new());
            let _ = ctx.run(press(key), |ctx| {
                popped = poll_popout(&hk, ctx);
                root = hk.poll(ctx);
            });
            assert_eq!(popped, vec![want], "{key:?} on the popped ctx");
            assert!(root.is_empty(), "{key:?} must not fire a second time from the root poll");
        }
        // and a second, separate context (the root viewport) sees nothing of it at all
        let other = egui::Context::default();
        let mut root = Vec::new();
        let _ = other.run(egui::RawInput::default(), |ctx| root = hk.poll(ctx));
        assert!(root.is_empty());
    }

    #[test]
    fn is_dynamic_reads_the_mode_string() {
        let mut s = Settings::default();
        assert!(is_dynamic(&s), "fresh settings follow the selection");
        s.layout_mode = "granular".into();
        assert!(!is_dynamic(&s));
        s.layout_mode = "anything-else".into();
        assert!(is_dynamic(&s), "only an explicit 'granular' switches auto-surfacing off");
    }

    /// Picked in the wizard (or Window ▸ Layout): One window has its own tree with every panel in it and no
    /// page of its own in the switcher; Pages comes back to the page it left, with that page's edits.
    #[test]
    fn one_window_keeps_the_pages_and_reaches_every_panel() {
        let mut st = Onboarding::new(&Settings::default());
        st.one_window = true; // the wizard's One window card
        let mut s = Settings { page: "Color".into(), ..Default::default() };
        onboarding::finish(&st, &mut s, false, &mut || {});
        let (mut undo, mut redo) = (Vec::new(), Vec::new());
        let mut l = Layout::color_layout();
        l.toggle(Pane::Scopes); // an edit on the Color page
        let color = tree_value(&l);
        assert_eq!(one_window_swap(&mut l, &mut s, &mut undo, &mut redo, st.one_window).as_deref(), Some(ONE_WINDOW));
        assert!(s.one_window && s.page == ONE_WINDOW);
        assert!(!s.pages.iter().any(|p| p == ONE_WINDOW), "no page tab for it");
        for &p in Pane::ALL {
            // Window ▸ <pane> / Ctrl+P: a hidden panel comes up in the one window
            let mut shown = l.clone();
            if !shown.is_visible(p) {
                shown.toggle(p);
            }
            assert!(shown.is_visible(p), "{p:?} is reachable in One window");
        }
        for p in [Pane::Library, Pane::Preview, Pane::Inspector, Pane::Timeline] {
            assert!(l.is_visible(p), "{p:?} on screen");
        }
        // back to Pages: the Color page with its edit
        assert_eq!(one_window_swap(&mut l, &mut s, &mut undo, &mut redo, false).as_deref(), Some("Color"));
        assert_eq!(tree_value(&l), color);
        assert!(!s.one_window);
        // a restart in One window stays there (the page is not "migrated" to a real one)
        let mut again = Settings { one_window: true, page: ONE_WINDOW.into(), ..Default::default() };
        assert!(!migrate_to_pages(&mut again));
        assert_eq!(again.page, ONE_WINDOW);
    }

    // ---- ws:pages ----

    fn tree_value(l: &Layout) -> serde_json::Value {
        let mut v: serde_json::Value = serde_json::from_str(&serde_json::to_string(&l.tree).unwrap()).unwrap();
        if let Some(inv) = v.pointer_mut("/tiles/invisible").and_then(|i| i.as_array_mut()) {
            inv.sort_by_key(|x| x.as_u64());
        }
        v
    }

    fn layout_step() -> UndoEntry {
        UndoEntry { json: LAYOUT_STEP.into(), label: String::new(), at: 0.0, category: HistoryCategory::Layout }
    }

    /// Every page keeps its own arrangement through switches: edit A, visit B, come back - A's edit
    /// (and its popped-out window) is still there, B came up as its default, and the page names land
    /// in Settings the way `App::new` reads them back.
    #[test]
    fn each_page_round_trips_its_own_layout() {
        let mut s = Settings { page: "Edit".into(), ..Default::default() };
        let (mut undo, mut redo) = (Vec::new(), Vec::new());
        let mut l = Layout::default_layout();
        l.toggle(Pane::Inspector);
        l.popout(Pane::Library);
        let edited = tree_value(&l);
        for &other in PAGES.iter().filter(|&&p| p != "Edit") {
            assert!(swap_page(&mut l, &mut s, &mut undo, &mut redo, other));
            assert_eq!(s.page, other);
            assert_eq!(tree_value(&l), tree_value(&page_default(other)), "{other} starts from its default");
            assert!(l.popped.is_empty(), "Edit's popped window stays with Edit");
            assert_eq!(s.layout, l.to_json(), "Settings.layout is the page on screen");
            assert!(s.page_layouts.contains_key("Edit") && !s.page_layouts.contains_key(other));
            // an edit on this page too (the Inspector is on every page), to prove it survives the next hop
            let shown = l.is_visible(Pane::Inspector); // hidden by default on Media
            l.toggle(Pane::Inspector);
            assert!(swap_page(&mut l, &mut s, &mut undo, &mut redo, "Edit"));
            assert_eq!(tree_value(&l), edited, "Edit's own edits are back after visiting {other}");
            assert_eq!(l.popped, vec![Pane::Library]);
            assert!(swap_page(&mut l, &mut s, &mut undo, &mut redo, other));
            assert_eq!(l.is_visible(Pane::Inspector), !shown, "{other}'s edit survived too");
            l.toggle(Pane::Inspector);
            assert!(swap_page(&mut l, &mut s, &mut undo, &mut redo, "Edit"));
        }
        assert!(!swap_page(&mut l, &mut s, &mut undo, &mut redo, "Edit"), "already there");
        // a maximised page is restored before it is stashed
        l.maximize(Pane::Timeline);
        swap_page(&mut l, &mut s, &mut undo, &mut redo, "Color");
        swap_page(&mut l, &mut s, &mut undo, &mut redo, "Edit");
        assert!(l.maximized.is_none());
        assert_eq!(tree_value(&l), edited);
    }

    /// After a switch neither Ctrl+Z path can bring another page's tree onto this one: the layout's own
    /// history is gone and the app's "Rearrange panels" markers are stripped (project edits stay).
    #[test]
    fn undo_after_a_switch_cannot_restore_another_pages_tree() {
        let mut s = Settings { page: "Edit".into(), ..Default::default() };
        let mut l = Layout::default_layout();
        let edit_json = l.to_json();
        l.toggle(Pane::Library); // a rearrangement on Edit, undoable while we stay here
        l.push_undo(edit_json);
        let project =
            UndoEntry { json: "{}".into(), label: String::new(), at: 0.0, category: HistoryCategory::Editing };
        let (mut undo, mut redo) = (vec![project.clone(), layout_step()], vec![layout_step()]);
        swap_page(&mut l, &mut s, &mut undo, &mut redo, "Audio");
        assert!(undo.iter().chain(&redo).all(|e| e.json != LAYOUT_STEP), "layout markers stripped");
        assert_eq!(undo.len(), 1, "the project edit stays undoable");
        assert!(!l.undo() && !l.redo(), "no layout history crossed the switch");
        assert_eq!(tree_value(&l), tree_value(&Layout::audio_layout()));
    }

    /// Save as this page's default: a first visit and Reset page layout start from it (restored first if
    /// saved while maximised), the other pages keep their built-in one, and a default that no longer
    /// parses falls back to the built-in one instead of an empty page.
    #[test]
    fn a_saved_page_default_is_where_the_page_starts() {
        let mut s = Settings { page: "Plan".into(), ..Default::default() };
        let mut l = Layout::cut_layout();
        l.toggle(Pane::Inspector);
        let mine = tree_value(&l);
        l.maximize(Pane::Timeline);
        save_page_default(&mut s, &l);
        assert_eq!(tree_value(&page_start(&s, "Plan")), mine, "the arrangement under the maximised panel");
        assert!(page_start(&s, "Plan").maximized.is_none());
        assert_eq!(tree_value(&page_start(&s, "Media")), tree_value(&Layout::media_layout()), "no default saved");
        // a first visit (nothing stored for Plan) starts from the saved default
        let (mut undo, mut redo) = (Vec::new(), Vec::new());
        let mut l = Layout::default_layout();
        s.page = "Edit".into();
        swap_page(&mut l, &mut s, &mut undo, &mut redo, "Plan");
        assert_eq!(tree_value(&l), mine);
        s.page_defaults.insert("Plan".into(), "not json".into());
        assert_eq!(tree_value(&page_start(&s, "Plan")), tree_value(&Layout::cut_layout()));
    }

    /// A timeline click shows the Preview only over a Source tab stacked in the Preview's own group.
    #[test]
    fn preview_shows_over_a_stacked_source_only() {
        let front = |l: &Layout, p: Pane| {
            let id = l.tree.tiles.find_pane(&p).unwrap();
            l.tree.active_tiles().contains(&id)
        };
        let mut l = Layout::default_layout();
        l.reveal(Pane::Source);
        let preview_group = l.tree.tiles.parent_of(l.tree.tiles.find_pane(&Pane::Preview).unwrap());
        if l.tree.tiles.parent_of(l.tree.tiles.find_pane(&Pane::Source).unwrap()) != preview_group {
            assert!(!show_over(&mut l, Pane::Preview, Pane::Source), "separate groups: nothing");
        }
        // stack them (what `surface_source` does) with the Source in front
        let s = l.tree.tiles.find_pane(&Pane::Source).unwrap();
        l.tree.move_tile_to_container(s, preview_group.unwrap(), usize::MAX, false);
        l.reveal(Pane::Source);
        assert!(front(&l, Pane::Source) && !front(&l, Pane::Preview));
        assert!(show_over(&mut l, Pane::Preview, Pane::Source));
        assert!(front(&l, Pane::Preview) && !front(&l, Pane::Source), "the Preview tab is in front");
    }

    /// Everything a page arrangement is survives a restart - the Settings file written and read back:
    /// the page on screen (maximised, with an undocked window's rect), the other pages' trees and the
    /// saved defaults.
    #[test]
    fn page_layouts_survive_a_restart() {
        let mut s = Settings { page: "Media".into(), ..Default::default() };
        let (mut undo, mut redo) = (Vec::new(), Vec::new());
        let mut l = Layout::media_layout();
        l.toggle(Pane::Source);
        swap_page(&mut l, &mut s, &mut undo, &mut redo, "Color");
        l.popout(Pane::Scopes);
        l.set_popped_rect(Pane::Scopes, [40.0, 50.0, 700.0, 400.0]);
        l.maximize(Pane::Preview);
        s.layout = l.to_json();
        save_page_default(&mut s, &Layout::export_layout());
        let back: Settings = serde_json::from_str(&serde_json::to_string_pretty(&s).unwrap()).unwrap();
        assert_eq!(back.page, "Color");
        let mut now = Layout::from_json(&back.layout).expect("the page on screen loads");
        assert_eq!(now.maximized.as_ref().map(|(p, _)| *p), Some(Pane::Preview), "still maximised");
        assert_eq!(
            (now.popped.clone(), now.popped_rects.clone()),
            (vec![Pane::Scopes], vec![(Pane::Scopes, [40.0, 50.0, 700.0, 400.0])])
        );
        now.unmaximize();
        assert!(now.is_visible(Pane::Timeline), "and restores to the real arrangement");
        let media = Layout::from_json(&back.page_layouts["Media"]).expect("the stashed Media page loads");
        assert!(!media.is_visible(Pane::Source), "with its edit");
        assert_eq!(tree_value(&page_start(&back, "Color")), tree_value(&Layout::export_layout()));
    }

    /// A settings file from before pages keeps its arrangement as the "Before update" profile and
    /// starts on the page its workspace maps to, from that page's default; a second run changes nothing.
    #[test]
    fn old_workspace_settings_migrate_to_pages() {
        let old_tree = Layout::default_layout().to_json();
        for (workspace, page) in [
            ("Simple", "Edit"),
            ("Edit", "Edit"),
            ("Text", "Edit"),
            ("Color", "Color"),
            ("Audio", "Audio"),
            ("Deliver", "Export"),
        ] {
            let json = serde_json::json!({ "workspace": workspace, "layout": old_tree, "layout_profiles": [
                { "name": BEFORE_UPDATE, "json": "stale" }, { "name": "Mine", "json": "{}" } ] });
            let mut s: Settings = serde_json::from_value(json).unwrap();
            assert!(migrate_to_pages(&mut s), "{workspace}");
            assert_eq!(s.page, page, "{workspace} maps to {page}");
            assert!(s.layout.is_empty(), "{workspace}: the page starts from its new default");
            let names: Vec<&str> = s.layout_profiles.iter().map(|p| p.name.as_str()).collect();
            assert_eq!(names, ["Mine", BEFORE_UPDATE], "one 'Before update', the user's own profile kept");
            assert_eq!(s.layout_profiles[1].json, old_tree, "the old arrangement itself is kept");
            assert!(Layout::from_json_migrating(&s.layout_profiles[1].json).is_some(), "and loads as a profile");
            assert!(!migrate_to_pages(&mut s), "one-time");
        }
        // a fresh install: Edit, no profile
        let mut s = Settings::default();
        assert!(migrate_to_pages(&mut s));
        assert_eq!(s.page, "Edit");
        assert!(s.layout_profiles.is_empty());
    }

    /// Custom pages: create (blank or a copy, which is also what it resets to), rename (carrying its
    /// trees), reorder, delete (the last page is refused), restore the built-ins, and a settings round-trip.
    #[test]
    fn custom_pages_create_rename_reorder_delete_persist() {
        let vis = |l: &Layout| Pane::ALL.iter().filter(|&&p| l.is_visible(p)).copied().collect::<Vec<_>>();
        let mut s = Settings::default();
        assert_eq!(s.pages, PAGES);
        assert_eq!(add_page(&mut s, "  Mine ", None).unwrap(), "Mine");
        assert!(add_page(&mut s, "mine", None).is_err() && add_page(&mut s, " ", None).is_err());
        assert_eq!(vis(&page_start(&s, "Mine")), vis(&Layout::blank_layout()), "blank start");
        add_page(&mut s, "Grade", Some(&Layout::color_layout())).unwrap();
        assert_eq!(vis(&page_start(&s, "Grade")), vis(&Layout::color_layout()), "a copy resets to itself");
        assert_eq!(unique_page_name(&s, "Mine"), "Mine 2");
        // rename carries the stashed tree, and a renamed built-in keeps its arrangement
        s.page_layouts.insert("Mine".into(), "tree".into());
        s.track_kinds.insert("Mine".into(), (false, true));
        rename_page(&mut s, "Mine", "Ours").unwrap();
        assert!(rename_page(&mut s, "Ours", "grade").is_err(), "taken");
        assert_eq!(s.page_layouts.get("Ours").map(String::as_str), Some("tree"));
        assert_eq!(s.track_kinds.get("Ours"), Some(&(false, true)), "track visibility follows the rename");
        rename_page(&mut s, "Audio", "Sound").unwrap();
        assert_eq!(vis(&page_start(&s, "Sound")), vis(&Layout::audio_layout()));
        assert_eq!(find_page(&s, "sound").as_deref(), Some("Sound"));
        // reorder
        move_page(&mut s, 8, 0);
        assert_eq!(s.pages, ["Grade", "Media", "Plan", "Edit", "Animate", "Color", "Sound", "Export", "Ours"]);
        // round-trip through the settings file
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.pages, s.pages);
        // delete down to one page, then the last is refused; Restore brings the built-ins back
        for p in s.pages.clone().iter().skip(1) {
            delete_page(&mut s, p).unwrap();
        }
        assert!(!s.page_layouts.contains_key("Ours") && !s.page_defaults.contains_key("Sound"));
        assert!(s.track_kinds.is_empty(), "a deleted page's track visibility goes with it");
        assert!(delete_page(&mut s, "Grade").is_err(), "at least one page stays");
        assert_eq!(s.pages, ["Grade"]);
        restore_default_pages(&mut s);
        assert_eq!(s.pages, ["Media", "Plan", "Edit", "Animate", "Color", "Audio", "Export", "Grade"]);
    }

    /// Old settings: no `pages` = the six built-ins; an emptied list is refilled; a page the list lost
    /// falls back to the first page.
    #[test]
    fn page_list_migrates_and_custom_pages_swap_in() {
        let vis = |l: &Layout| Pane::ALL.iter().filter(|&&p| l.is_visible(p)).copied().collect::<Vec<_>>();
        let mut s: Settings = serde_json::from_str(r#"{"page": "Color"}"#).unwrap();
        assert!(!migrate_to_pages(&mut s) && s.pages == PAGES && s.page == "Color");
        let mut s: Settings = serde_json::from_str(r#"{"page": "Color", "pages": []}"#).unwrap();
        migrate_to_pages(&mut s);
        assert_eq!((s.pages.len(), s.page.as_str()), (7, "Color"));
        // a list from before the Animate page gets it once, after Edit; deleting it afterwards sticks
        let mut s: Settings = serde_json::from_str(r#"{"page": "Edit", "pages": ["Media", "Edit", "Mine"]}"#).unwrap();
        migrate_to_pages(&mut s);
        assert_eq!(s.pages, ["Media", "Edit", "Animate", "Mine"]);
        s.pages.retain(|p| p != "Animate");
        migrate_to_pages(&mut s);
        assert_eq!(s.pages, ["Media", "Edit", "Mine"]);
        let mut s: Settings = serde_json::from_str(r#"{"page": "Gone", "pages": ["Mine", "Color"]}"#).unwrap();
        assert!(migrate_to_pages(&mut s));
        assert_eq!(s.page, "Mine");
        // a custom page swaps in like a built-in, starting blank
        let (mut layout, mut undo, mut redo) = (Layout::default_layout(), vec![], vec![]);
        s.page = "Color".into();
        assert!(swap_page(&mut layout, &mut s, &mut undo, &mut redo, "Mine"));
        assert_eq!(vis(&layout), vis(&Layout::blank_layout()));
        assert!(s.page_layouts.contains_key("Color"));
        // an old settings file from before the Cut page was renamed Plan keeps its page and arrangements
        let mut s: Settings = serde_json::from_str(
            r#"{"page": "Cut", "pages": ["Media", "Cut", "Edit"], "page_layouts": {"Cut": "tree"}, "page_defaults": {"Cut": "mine"}}"#,
        )
        .unwrap();
        s.rename_cut_page();
        migrate_to_pages(&mut s);
        assert_eq!((s.page.as_str(), s.pages[1].as_str()), ("Plan", "Plan"));
        assert!(!s.pages.iter().any(|p| p == "Cut"), "{:?}", s.pages);
        assert_eq!(s.page_layouts.get("Plan").map(String::as_str), Some("tree"));
        assert_eq!(s.page_defaults.get("Plan").map(String::as_str), Some("mine"));
        assert!(!s.page_layouts.contains_key("Cut") && !s.page_defaults.contains_key("Cut"));
        assert_eq!(tree_value(&page_layout("Cut").unwrap()()), tree_value(&Layout::cut_layout()));
    }

    /// Welcome's format is the project the user gets: straight into the editor, in that format, and nothing asks to
    /// save a project nobody has touched.
    #[test]
    fn the_welcome_format_is_kept_and_asks_nothing() {
        let mut app = tests_app("welcome-format");
        // (it saves the settings: never into the user's)
        let scratch = std::env::temp_dir().join(format!("se-welcome-format-{}", std::process::id()));
        *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(scratch);
        (app.settings.home_page, app.home.open) = (true, true);
        let mut st = Onboarding::new(&app.settings);
        let vertical = crate::ui::guides::PRESETS.iter().position(|p| p.guide.is_none() && p.h > p.w).unwrap();
        st.template = Some(vertical);
        finish_onboarding(&mut app, &st);
        let p = &crate::ui::guides::PRESETS[vertical];
        assert_eq!((app.project.width, app.project.height, app.project.fps), (p.w, p.h, p.fps));
        assert!(!super::super::home_ctl::showing(&mut app), "not back to Home, whose cards would replace it");
        assert!(!app.dirty, "nothing to save yet");
        // run again (Help) with work in the project: the format stays out of it
        app.project.add_text_clip(0.0, 5.0);
        st.template = Some(crate::ui::guides::PRESETS.iter().position(|p| p.guide.is_none() && p.w > p.h).unwrap());
        finish_onboarding(&mut app, &st);
        assert_eq!((app.project.width, app.project.height), (p.w, p.h));
        assert!(!app.project.is_blank());
        *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}
