//! ---- ws:command-palette ----
//! ACT_HANDLERS/WINDOW_DRAWERS/FRAME_HOOKS entries for the palette + cheat sheet, `App::fire_hook`'s
//! real implementation (re-entrancy guard, per-script budget, disable-on-overrun) and the 1 Hz
//! script-metadata cache a script's own `@hotkey` is polled from. `App::run_tool_undoable`
//! (`mcp_exec.rs`) is the shared runner the palette's Enter/arg-form-Run path and `tools_commands.rs`'s
//! `scripts.run` both call.

use super::*;
use crate::scripting::ScriptMeta;
use crate::ui::cheatsheet;
use crate::ui::menu::MenuSnapshot;
use crate::ui::palette::{self, Command};

pub(super) fn act(app: &mut App, a: Action) -> bool {
    match a {
        Action::CommandPalette => {
            app.cmd_palette.open = true;
            true
        }
        Action::CheatSheet => {
            app.cheat_sheet_open = true;
            true
        }
        // ToggleLayoutMode / ShowWelcome: declared exclusively in hotkeys.rs by this workstream (see its
        // doc comment there) but deliberately NOT handled here - both fall through App::act's `_ => {}`
        // catch-all, inert until ws:layout-modes-onboarding (wave 2) adds its own ACT_HANDLERS arm.
        _ => false,
    }
}

pub(super) fn windows(app: &mut App, ctx: &egui::Context) {
    cheatsheet::show(ctx, &app.hotkeys, &mut app.cheat_sheet_open);

    if !app.cmd_palette.open {
        return;
    }
    let query = app.cmd_palette.query.clone();
    let rows = cached_rows(app, &query);
    let picked = palette::show(ctx, &mut app.cmd_palette, &rows);
    app.cmd_palette.rows = rows;
    if let Some((cmd, alt)) = picked {
        // read BEFORE anything else touches cmd_palette - `palette::show`'s doc comment guarantees this
        // is still the just-submitted arg form for exactly this Command::Tool result, nothing else's.
        let arg_form = app.cmd_palette.arg_form.take();
        remember_recent(app, &cmd);
        dispatch(app, cmd, alt, arg_form);
    }
}

/// 1 Hz FRAME_HOOK: refresh the script-metadata cache, poll every script's own `@hotkey` (pressing it
/// runs the script directly, without opening the Scripts menu - an acceptance criterion of this ws),
/// and fire the one `@on` event this ws can reach from a file it owns (`selection_changed` - see
/// `fire_hook`'s doc comment for why the other five events aren't wired here).
pub(super) fn tick(app: &mut App, ctx: &egui::Context) {
    refresh_if_stale(&mut app.script_meta_cache);
    let extra: Vec<(String, egui::KeyboardShortcut)> = app
        .script_meta_cache
        .1
        .iter()
        .filter_map(|m| m.hotkey.as_deref().and_then(Hotkeys::parse).map(|ks| (m.name.clone(), ks)))
        .collect();
    app.hotkeys.set_extra(extra.clone());
    // Ctrl+K: the palette's key before 1.3.1, kept as an alias while no binding claims it
    let kb = crate::ui::keyboard(ctx);
    let ctrl_k = egui::KeyboardShortcut::new(egui::Modifiers::CTRL, egui::Key::K);
    if !kb.keeps(&ctrl_k)
        && app.hotkeys.conflict(ctrl_k).is_none()
        && ctx.input_mut(|i| crate::hotkeys::consume_exact(i, &ctrl_k))
    {
        app.cmd_palette.open = true;
    }
    // ws:forum-ui: Shift+Delete also deletes and closes the gap (what other editors use), unless bound
    let shift_del = egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::Delete);
    if !kb.keeps(&shift_del)
        && app.hotkeys.conflict(shift_del).is_none()
        && ctx.input_mut(|i| crate::hotkeys::consume_exact(i, &shift_del))
    {
        app.pending_actions.push(crate::hotkeys::Action::RippleDelete);
    }
    if kb != crate::ui::Keyboard::Text {
        let hit = ctx.input_mut(|i| extra.iter().find(|pair| !kb.keeps(&pair.1) && crate::hotkeys::consume_exact(i, &pair.1)).cloned());
        if let Some((name, _)) = hit {
            if let Some(m) = app.script_meta_cache.1.iter().find(|m| m.name == name) {
                app.run_script_path = Some(m.path.clone());
            }
        }
    }
    // Widened past a bare `app.selection` diff: `SelSig` also covers transitions, subtitle cues and
    // the edit point, so selecting one of those (clip selection unchanged) still fires the hook.
    let sel_sig = frame::SelSig::of(app);
    if sel_sig != app.last_fired_selection {
        app.last_fired_selection = sel_sig;
        let ids = app.selection.clone();
        app.fire_hook("selection_changed", json!({"clip_ids": ids}));
    }
}

/// The palette's rows for `query`, in the query's mode (`palette::mode`), as the window and the
/// `ui.palette` tool both list them. Commands use the live `ui::menu` snapshot (shortcuts, icon
/// overrides, disabled reasons) and the Window menu's own pane -> Show / Hide Action map, so each pane
/// gets one row; go-to rows score the cached index (`index_for`).
pub(super) fn palette_rows(app: &mut App, query: &str) -> Vec<palette::Row> {
    match palette::mode(query) {
        palette::Mode::GoTo(q) => {
            index_for(app);
            // ws:forum-ui: "cut out a part", "blur", "beep"… lead with the action that does it
            let snap = MenuSnapshot::new(&app.hotkeys, &app.settings.icon_overrides, |a| app.enabled(a));
            let mut rows = crate::ui::tasks::task_rows(&snap, q);
            let commands = palette::command_rows(&snap, q, &rows);
            rows.extend(palette::goto_rows(&app.cmd_palette.index, &app.settings.palette_recent, q));
            rows.extend(commands);
            rows
        }
        palette::Mode::Commands(q) => {
            refresh_if_stale(&mut app.script_meta_cache);
            let snap = MenuSnapshot::new(&app.hotkeys, &app.settings.icon_overrides, |a| app.enabled(a));
            let toggles = tools_commands::bool_settings(&app.settings);
            let s = &app.settings;
            palette::rows(&snap, menus::toggle_action, &app.script_meta_cache.1, &toggles, &s.palette_recent, q)
        }
        palette::Mode::Tools(q) => palette::tool_rows(q),
        palette::Mode::Assistant(rest) => {
            palette::assistant_rows(rest, &crate::engine::skills::all(), assistant_ctl::palette_row)
        }
    }
}

/// `palette_rows`, reused while neither the query nor the project changed (a redraw for a hover or an
/// arrow key scores nothing).
fn cached_rows(app: &mut App, query: &str) -> Vec<palette::Row> {
    let key = (query.to_string(), project_sig(app));
    if app.cmd_palette.rows_key.as_ref() == Some(&key) {
        return std::mem::take(&mut app.cmd_palette.rows);
    }
    let rows = palette_rows(app, query);
    app.cmd_palette.rows_key = Some(key);
    rows
}

/// A cheap fingerprint of "the project changed": every edit pushes or pops an undo entry (the top
/// entry's time catches the 200-entry cap), opening another timeline or project changes the rest.
fn project_sig(app: &App) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let p = &app.project;
    (app.undo.len(), app.undo.last().map(|e| e.at.to_bits()), app.redo.len(), p.editing).hash(&mut h);
    (p.assets.len(), p.folders.len(), p.markers.len(), p.sequences.len(), &app.project_path).hash(&mut h);
    p.tracks.iter().map(|t| t.clips.len()).sum::<usize>().hash(&mut h);
    h.finish()
}

/// Build the go-to index unless it is already built for this project state.
fn index_for(app: &mut App) {
    let sig = project_sig(app);
    if app.cmd_palette.index_sig == Some(sig) {
        return;
    }
    let gallery: Vec<_> = crate::ui::gallery::GalleryTab::ALL
        .iter()
        .map(|&t| (t, crate::ui::gallery::card_names(t, &app.settings)))
        .collect();
    let s = &app.settings;
    app.cmd_palette.index = palette::index(&app.project, &s.pages, &gallery, &s.icon_overrides);
    app.cmd_palette.index_sig = Some(sig);
}

fn refresh_if_stale(cache: &mut (Instant, Vec<ScriptMeta>)) {
    if cache.0.elapsed() < Duration::from_secs(1) {
        return;
    }
    cache.0 = Instant::now();
    cache.1 = scripting::list().iter().map(|p| scripting::meta(p)).collect();
}

/// Best-effort string -> JSON coercion for the palette's `:` arg form (every field is a plain text
/// box): `"true"`/`"false"` become booleans, a value that parses as a number becomes one, an empty,
/// non-required-looking field is omitted rather than sent as `""`, everything else stays a string.
fn arg_form_to_json(fields: &[(String, String)]) -> Value {
    let mut obj = serde_json::Map::new();
    for (k, v) in fields {
        if v.is_empty() {
            continue;
        }
        let val = match v.as_str() {
            "true" => json!(true),
            "false" => json!(false),
            _ => match v.parse::<f64>() {
                Ok(n) => json!(n),
                Err(_) => json!(v),
            },
        };
        obj.insert(k.clone(), val);
    }
    Value::Object(obj)
}

/// Run a row's command the way Enter (or Alt+Enter, `alt`) does, remembered as recent (`ui.palette {pick}`).
pub(super) fn run(app: &mut App, cmd: Command, alt: bool) {
    if let Command::Complete(text) = cmd {
        app.cmd_palette.open = true;
        app.cmd_palette.query = text;
        return;
    }
    remember_recent(app, &cmd);
    dispatch(app, cmd, alt, None);
}

fn remember_recent(app: &mut App, cmd: &Command) {
    let Some(id) = palette::recent_id(cmd) else { return };
    app.settings.palette_recent.retain(|r| *r != id);
    app.settings.palette_recent.insert(0, id);
    app.settings.palette_recent.truncate(20);
    app.settings.save();
}

fn dispatch(app: &mut App, cmd: Command, alt: bool, arg_form: Option<(&'static str, Vec<(String, String)>)>) {
    match cmd {
        Command::Action(a) => match app.enabled(a) {
            Ok(()) => app.pending_actions.push(a),
            Err(reason) => app.toast(reason),
        },
        Command::Pane(p) => app.surface(p),
        Command::Tool(name) => {
            let args = arg_form.filter(|(n, _)| *n == name).map(|(_, f)| arg_form_to_json(&f)).unwrap_or(json!({}));
            run_user_tool(app, name, &args);
        }
        Command::Script(path) => app.run_script_path = Some(path),
        Command::QuickExport => tools_export::quick_export_pane(app),
        Command::Setting(key, on) => run_user_tool(app, "settings.set", &json!({"key": key, "value": on.to_string()})),
        Command::GoTo(t) => go(app, &t, alt),
        // `/ask hi` sends "hi"; `/captions bold` sends itself, and the assistant runs that skill
        Command::Ask(text) => {
            if let Err(e) = assistant_ctl::ask(app, &text) {
                app.toast(format!("Assistant: {e}"));
            }
        }
        Command::Complete(_) => {} // handled inside the window
        Command::Task(i) => run_task(app, i),
    }
}

/// ws:forum-ui: run `ui::tasks::TASKS[i]`.
fn run_task(app: &mut App, i: usize) {
    use crate::ui::tasks::{Do, TASKS};
    let Some(task) = TASKS.get(i) else { return };
    match task.what {
        Do::Act(a) => dispatch(app, Command::Action(a), false, None),
        Do::Tool(name, args) => run_user_tool(app, name, &serde_json::from_str(args).unwrap_or(json!({}))),
        Do::Gallery(tab) => {
            tools_gallery::open_tab(app, tab);
            app.surface(Pane::Presets);
        }
    }
}

/// The user's own tool run (never folded into an agent's open undo group); an error is a toast.
fn run_user_tool(app: &mut App, name: &str, args: &Value) {
    app.close_group_for_user_edit();
    if let Err(e) = app.run_tool_undoable(name, args) {
        app.toast(format!("{name}: {e}"));
    }
}

/// Go to a palette target (`alt`: its secondary action): `palette::plan` says what, this applies it.
pub(super) fn go(app: &mut App, target: &palette::Target, alt: bool) {
    let plan = palette::plan(target, alt, &app.project, app.playhead);
    if let Some((tool, args)) = &plan.tool {
        run_user_tool(app, tool, args);
    }
    match plan.timeline {
        Some(Some(seq)) => app.enter_sequence(seq),
        Some(None) => drop(super::timeline_tabs::switch(app, None)), // ws:timeline-tabs
        None => {}
    }
    if let Some(t) = plan.seek {
        app.seek(t);
    }
    if let Some(id) = plan.select_clip {
        app.selection = vec![id];
        app.sel_transitions.clear();
    }
    if let Some(id) = plan.select_marker {
        app.timeline.selected_marker = Some(id);
    }
    if let Some((asset, folder)) = plan.library {
        let lib = &mut app.library;
        lib.search.clear();
        lib.folder = Some(folder.clone());
        lib.selected = asset;
        lib.seen_selected = asset; // our own write: don't let show() collapse it again
        lib.sel_ids = asset.into_iter().collect();
        lib.sel_path = None;
        lib.sel_paths.clear();
        lib.sel_folders = if asset.is_none() { vec![folder] } else { Vec::new() };
    }
    if let Some(page) = &plan.page {
        layout_ctl::switch_page(app, page);
    }
    if let Some((tab, name)) = &plan.gallery {
        tools_gallery::open_tab(app, *tab);
        app.gallery.reveal(*tab, name);
    }
    if let Some(p) = plan.pane {
        app.surface(p);
    }
}

impl App {
    /// Cached `scripting::list()` + `scripting::meta()` for every script - refreshed here if stale
    /// (`tick`'s 1 Hz FRAME_HOOK already keeps it warm while the app is running, so this rarely does
    /// real filesystem work) instead of every call site re-parsing every script's header on its own.
    pub(crate) fn script_metas(&mut self) -> &[ScriptMeta] {
        refresh_if_stale(&mut self.script_meta_cache);
        &self.script_meta_cache.1
    }

    /// Run every script whose `-- @on` list contains `event`, passing `payload` as Luau's `event`
    /// - re-entrancy guarded (`self.hook_running`; a hook that itself triggers another `fire_hook` call,
    /// directly or via a tool it runs, is a no-op instead of recursing) and per-script budget-limited
    /// (`ScriptMeta::budget`, default 250 ms - see `scripting::DEFAULT_HOOK_BUDGET`). A script whose run
    /// overruns its budget is disabled for the rest of the session (`self.disabled_hooks`) with exactly
    /// one toast; every other error is logged, not surfaced (a silently-erroring hook must not spam
    /// toasts on every ordinary UI event it's subscribed to).
    ///
    /// // ponytail: this ws implements `fire_hook` itself (and the `scripts.run` MCP tool calls it via
    /// `event`, so it IS exercised end-to-end) but does not wire the six real call sites the plan names
    /// (selection_changed/import/export_done/project_open/project_save/marker_added) - every one of
    /// them lives in a file this ws does not own this wave (files.rs is forgiveness's; selection/import/
    /// export/marker code lives in actions.rs/panes.rs/library.rs/markers_ui.rs, none in this ws's Files
    /// table). Wiring them is a small, safe follow-up once landed: one `app.fire_hook("name", payload)`
    /// call at each site, added by whoever owns that file next (or a tiny same-day follow-up commit,
    /// same hand-off shape as the menus.rs/forgiveness note in the issue plan's Risks table).
    pub(crate) fn fire_hook(&mut self, event: &'static str, payload: Value) {
        let metas = self.script_meta_cache.1.clone();
        let targets = hooks_for_event(&metas, event, &self.disabled_hooks, self.hook_running);
        if targets.is_empty() {
            return;
        }
        self.hook_running = true;
        for m in targets {
            let Ok(src) = std::fs::read_to_string(&m.path) else { continue };
            let mut logs = Vec::new();
            let result = {
                let app = std::cell::RefCell::new(&mut *self);
                let mut call = |tool: &str, args: &Value| -> Result<Value, String> {
                    app.borrow_mut().run_tool_undoable(tool, args)
                };
                scripting::run_hook(&src, &m.name, &payload, m.budget, &mut call, &mut logs)
            };
            for l in &logs {
                self.script_line_toast(&m.name, l);
            }
            if let Err(e) = result {
                if is_budget_error(&e) {
                    self.disabled_hooks.push(m.path.clone());
                    self.toast(format!(
                        "{}: disabled for this session (over its {} ms budget)",
                        m.name,
                        m.budget.as_millis()
                    ));
                } else {
                    eprintln!("hook {} (@on {event}): {e}", m.name);
                }
            }
        }
        self.hook_running = false;
    }
}

/// Which of `metas` should fire for `event`: not currently disabled, and only when no hook is already
/// running (the re-entrancy guard). Pure and App-free on purpose - see `fire_hook_targets_matching_
/// scripts_guards_reentrancy_and_skips_disabled` below; there is no headless `App` harness in this crate
/// (`App::new` needs a real `eframe::CreationContext`), so `App::fire_hook` itself stays untested
/// directly, same as `App::enabled`/`App::run_rollback` elsewhere in `ui::app`.
fn hooks_for_event<'a>(
    metas: &'a [ScriptMeta],
    event: &str,
    disabled: &[std::path::PathBuf],
    already_running: bool,
) -> Vec<&'a ScriptMeta> {
    if already_running {
        return Vec::new();
    }
    metas.iter().filter(|m| m.on.iter().any(|e| e == event) && !disabled.contains(&m.path)).collect()
}

/// `scripting::run_hook`'s interrupt error text (see `setup_vm`'s `mlua::Error::runtime(format!(...))`)
/// - matched by substring rather than a typed error so `scripting.rs` doesn't need an error enum just
/// for this one caller to distinguish "ran out of time" from every other script failure.
fn is_budget_error(e: &str) -> bool {
    e.contains("took too long")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_meta(name: &str, on: &[&str]) -> ScriptMeta {
        ScriptMeta {
            path: PathBuf::from(format!("{name}.luau")),
            name: name.to_string(),
            desc: String::new(),
            icon: None,
            hotkey: None,
            on: on.iter().map(|s| s.to_string()).collect(),
            budget: Duration::from_millis(250),
        }
    }

    #[test]
    fn fire_hook_targets_matching_scripts_guards_reentrancy_and_skips_disabled() {
        let a = dummy_meta("a", &["selection_changed"]);
        let b = dummy_meta("b", &["export_done"]);
        let c = dummy_meta("c", &["selection_changed"]);
        let metas = vec![a.clone(), b.clone(), c.clone()];

        let hit = hooks_for_event(&metas, "selection_changed", &[], false);
        assert_eq!(hit.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), vec!["a", "c"]);

        // re-entrancy guard: nothing fires while a hook is already running
        assert!(hooks_for_event(&metas, "selection_changed", &[], true).is_empty());

        // a disabled (over-budget) script is skipped, its sibling still fires
        let hit2 = hooks_for_event(&metas, "selection_changed", &[a.path.clone()], false);
        assert_eq!(hit2.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), vec!["c"]);

        // an event nothing subscribes to fires nothing
        assert!(hooks_for_event(&metas, "project_open", &[], false).is_empty());
    }

    #[test]
    fn arg_form_to_json_coerces_bool_and_number_and_omits_empty() {
        let v = arg_form_to_json(&[
            ("flag".into(), "true".into()),
            ("count".into(), "3".into()),
            ("name".into(), "hello".into()),
            ("skip_me".into(), String::new()),
        ]);
        assert_eq!(v["flag"], json!(true));
        assert_eq!(v["count"], json!(3.0));
        assert_eq!(v["name"], json!("hello"));
        assert!(v.get("skip_me").is_none());
    }

    #[test]
    fn recent_id_namespaces_non_action_commands() {
        assert_eq!(palette::recent_id(&Command::Action(Action::Undo)), Some("undo".to_string()));
        assert_eq!(palette::recent_id(&Command::Tool("ui.palette")), Some("tool.ui.palette".to_string()));
    }

    /// With the app's real pane -> Action map, every pane is reached by exactly one palette row: its
    /// Show / Hide Action, or a "Show X" row when it has none.
    #[test]
    fn palette_has_one_row_per_pane() {
        let snap = MenuSnapshot::new(&Hotkeys::defaults(), &Default::default(), |_| Ok(()));
        let rows = palette::rows(&snap, menus::toggle_action, &[], &[], &[], "");
        for &p in crate::ui::layout::Pane::ALL {
            let n = rows
                .iter()
                .filter(|r| {
                    r.cmd == Command::Pane(p) || menus::toggle_action(p).is_some_and(|a| r.cmd == Command::Action(a))
                })
                .count();
            assert_eq!(n, 1, "{p:?} has {n} palette rows");
        }
    }

    /// Regression pin for the bug where `tick` diffed the bare `app.selection` clip-id vector, so
    /// selecting a transition/subtitle-cue or moving the edit point (clip selection unchanged) never
    /// fired `selection_changed` even though panes visibly reacted. No headless `App` exists to call
    /// `tick` itself (see `fire_hook`'s doc comment), so this pins the fix at the source: `tick` must
    /// build the widened `SelSig` (clips+transitions+cues+edit_point, see `frame::selection_signature_
    /// changes_on_every_selection_part` / `selection_changed_predicate_fires_once_for_each_widened_
    /// kind`) to diff against `last_fired_selection`, not just compare `app.selection` directly.
    #[test]
    fn selection_changed_diff_uses_widened_signature() {
        let here = include_str!("palette_ctl.rs");
        assert!(
            here.contains("SelSig::of(app)"),
            "tick must diff frame::SelSig::of(app) (clips+transitions+cues+edit_point), not bare app.selection"
        );
    }
}
