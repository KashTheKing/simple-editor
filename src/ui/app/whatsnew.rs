//! ---- ws:size-diet ----
//! Version-gate + the winpos window-rect debounce (FRAME_HOOK: `tick` - the sole call site that turns
//! `winpos::tick`'s returned wake `Instant` into `app.animate_until(..)`, so every NEW timed-repaint
//! request this PR adds stays behind that one sanctioned funnel), the non-blocking "What's New" window
//! (WINDOW_DRAWER: `window`), its `Action::WhatsNew` (ACT_HANDLER: `act`), and two MCP tools:
//! `help.changelog` (read-only) and `templates.save` (closes the capability gap left by deleting
//! `presets_ui.rs`'s "Save from selection" button).

use super::tools_helpers::*;
use super::*;
use crate::mcp::tools::{ToolDef, ToolKind, ToolOutcome};
use crate::ui::markdown;

/// Version-gate (offers What's New once per version bump) + the winpos window-rect debounce.
pub(super) fn tick(app: &mut App, ctx: &egui::Context) {
    let current = env!("CARGO_PKG_VERSION");
    if app.settings.last_seen_version != current && !crate::winpos::quiet() {
        let news = should_show(&app.settings.last_seen_version, current);
        app.settings.last_seen_version = current.to_string();
        app.settings.save();
        // ws:simplicity (change 99): a toast with a button, not a window over the work
        if news {
            let t = super::feedback::Toast::new(format!("Updated to {current}")).action("What's new", Action::WhatsNew);
            app.push_toast(t);
        }
    }
    if let Some(at) = crate::winpos::tick(ctx, &mut app.settings, &mut app.winpos_pending) {
        app.animate_until(ctx, at);
    }
}

/// Is `current` news against what was there `last`? Not on a first launch (nothing yet): the welcome and an
/// empty project are enough to look at. Also for the graphics card's name (`gpu.rs`).
pub(super) fn should_show(last: &str, current: &str) -> bool {
    !last.is_empty() && last != current
}

/// CHANGELOG.md, with a Mac's keys on a Mac. (A line that has ⌘ in it already speaks of both.)
fn changelog() -> &'static str {
    const TEXT: &str = include_str!("../../../CHANGELOG.md");
    #[cfg(windows)]
    return TEXT;
    #[cfg(target_os = "macos")]
    {
        static MADE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        MADE.get_or_init(|| {
            let line = |l: &str| if l.contains('⌘') { l.to_string() } else { crate::mac::keys::words(l) };
            TEXT.lines().map(line).collect::<Vec<_>>().join("\n")
        })
    }
}

/// Non-blocking "What's New" window: CHANGELOG.md rendered through the new in-house markdown painter
/// (replaces `egui_commonmark`). Closable; opened by `Action::WhatsNew` (a version bump offers it in a toast: `tick`, above).
pub(super) fn window(app: &mut App, ctx: &egui::Context) {
    if !app.whatsnew_open {
        return;
    }
    let mut open = true;
    egui::Window::new("What's New").open(&mut open).default_width(480.0).default_height(420.0).show(ctx, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            markdown::show(ui, changelog(), &app.palette);
        });
    });
    crate::ui::esc_closes(ctx, &mut open);
    app.whatsnew_open = open;
}

pub(super) fn act(app: &mut App, a: Action) -> bool {
    match a {
        Action::WhatsNew => {
            app.whatsnew_open = true;
            true
        }
        _ => false,
    }
}

pub const TOOLS: &[ToolDef] = &[
    ToolDef {
        name: "help.changelog",
        desc: "Current app version and the full CHANGELOG.md text (what the What's New window shows).",
        args: &[],
        kind: ToolKind::Read,
        run: |_app, _args| {
            Ok(ToolOutcome::Done(json!({
                "version": env!("CARGO_PKG_VERSION"),
                "changelog": changelog(),
            })))
        },
    },
    ToolDef {
        name: "templates.save",
        desc: "Save the given (or currently selected) clips as a reusable effect chain / node graph / clip \
               template in settings.json (mirrors the deleted presets_ui.rs \"Save from selection\" button).",
        args: &["name:string:true:preset/template name", "clip_ids:array:false:defaults to current selection"],
        kind: ToolKind::Ui,
        run: |app, args| {
            let name = req(arg_str(args, "name"), "name")?;
            let ids = arg_ids(args, "clip_ids").unwrap_or_else(|| app.selection.clone());
            app.save_preset(name, &ids);
            Ok(ToolOutcome::Done(json!({"ok": true})))
        },
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_first_launch_shows_no_whats_new() {
        assert!(!should_show("", "1.4.0"), "nothing was there before");
        assert!(!should_show("1.4.0", "1.4.0"));
        assert!(should_show("1.3.0", "1.4.0"));
    }
}
