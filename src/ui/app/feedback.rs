//! ---- ws:forgiveness ----
//! Toast notifications: bottom-right, non-blocking, auto-expiring egui::Area (unchanged from the
//! pre-wave-0a behaviour, just extracted out of `mod.rs` per the split-god-files plan). Extends the
//! original `msg`/`at`/`open_path` shape with a `kind` (colour), an optional `(label, Action)` button
//! (Undo etc.) and an optional progress bar - `Toast::new`/`with_folder` keep their old signatures, so
//! every existing `App::toast`/`toast_with_folder` call site compiles unchanged.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ToastKind {
    Info,
    Success,
    Warn,
    Error,
}

/// One toast notification. `open_path` offers an "Open Folder" button for a file (or folder) it just
/// finished writing; `action` offers a second button (label, Action) - used for Undo today.
pub(super) struct Toast {
    pub(super) msg: String,
    pub(super) kind: ToastKind,
    pub(super) at: Instant,
    pub(super) open_path: Option<PathBuf>,
    pub(super) action: Option<(String, Action)>,
    pub(super) progress: Option<Arc<Progress>>,
    /// The undo step an Undo button is about, taken when the toast is first drawn (`undo_top`).
    mark: Option<UndoTop>,
    /// "Undid ..." / "Redid ...": the next one takes its place.
    step: bool,
}

/// Which step Undo would take back: the top entry's snapshot and time. `None` = nothing to undo.
pub(super) type UndoTop = Option<(usize, u64)>;

pub(super) fn undo_top(undo: &[UndoEntry]) -> UndoTop {
    undo.last().map(|e| (e.json.key(), e.at.to_bits()))
}

/// Would this toast's Undo take back something else by now: another edit, an undo or redo, another project?
fn undo_toast_stale(mark: Option<UndoTop>, top: UndoTop) -> bool {
    mark.is_some_and(|m| m != top)
}

impl Toast {
    pub(super) fn new(msg: impl Into<String>) -> Self {
        Toast {
            msg: msg.into(),
            kind: ToastKind::Info,
            at: Instant::now(),
            open_path: None,
            action: None,
            progress: None,
            mark: None,
            step: false,
        }
    }

    pub(super) fn with_folder(msg: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        Toast {
            msg: msg.into(),
            kind: ToastKind::Info,
            at: Instant::now(),
            open_path: Some(path.into()),
            action: None,
            progress: None,
            mark: None,
            step: false,
        }
    }

    pub(super) fn kind(mut self, kind: ToastKind) -> Self {
        self.kind = kind;
        self
    }

    pub(super) fn undo(mut self, action: Action) -> Self {
        self.action = Some(("Undo".into(), action));
        self
    }
    /// ws:panels-multiscreen: a button that runs `action` (the Audio page's Reset Page Layout).
    pub(super) fn action(mut self, label: &str, action: Action) -> Self {
        self.action = Some((label.into(), action));
        self
    }
}

impl App {
    /// 122 existing call sites, unchanged.
    pub(super) fn toast(&mut self, msg: impl Into<String>) {
        self.push_toast(Toast::new(msg));
    }

    /// Like `toast`, but offers an "Open Folder" button for a file (or folder) just written to disk.
    pub(super) fn toast_with_folder(&mut self, msg: impl Into<String>, path: impl Into<PathBuf>) {
        self.push_toast(Toast::with_folder(msg, path));
    }

    /// An Undo-actioned toast (Delete, Remove unused, Clear subtitles, …) - clicking its button appends
    /// `Action::Undo` (or whichever undo-style action the caller passes) to `pending_actions`, reusing
    /// the existing undo stack verbatim.
    /// ponytail: no per-op revert logic - every caller passes `Action::Undo`, which pops the same undo
    /// stack a Ctrl+Z would. A per-op-specific undo action isn't needed until something can't be undone
    /// that way.
    pub(crate) fn toast_undo(&mut self, msg: impl Into<String>, undo: Action) {
        self.push_toast(Toast::new(msg).undo(undo));
    }

    /// What Undo / Redo just did, in one toast however often it is pressed.
    pub(super) fn toast_step(&mut self, msg: String) {
        self.toasts.retain(|t| !t.step);
        self.toasts.push(Toast { step: true, ..Toast::new(msg) });
    }

    /// One `print` / `warn` line of a script run by `who`: a `warn` line (`scripting::WARN`) is a warning
    /// toast, a `print` line a plain one.
    pub(super) fn script_line_toast(&mut self, who: &str, line: &str) {
        match crate::scripting::warning(line) {
            Some(w) => self.push_toast(Toast::new(format!("{who}: {w}")).kind(ToastKind::Warn)),
            None => self.toast(format!("{who}: {line}")),
        }
    }

    /// Push a toast, deduping by (msg, kind) via `dedupe_push` below.
    pub(super) fn push_toast(&mut self, t: Toast) {
        dedupe_push(&mut self.toasts, t);
    }
}

/// A repeat of the same (msg, kind) within its lifetime just refreshes `at` (and adopts the new one's
/// open_path/action/progress if it has one) instead of stacking a duplicate - useful for a
/// fast-repeating source like a progress toast or a hammered hotkey. Free function (not a method) so
/// the dedupe rule itself is testable without a live `App`.
fn dedupe_push(toasts: &mut Vec<Toast>, mut t: Toast) {
    if let Some(existing) = toasts.iter_mut().find(|e| e.msg == t.msg && e.kind == t.kind) {
        existing.at = Instant::now();
        if t.open_path.is_some() {
            existing.open_path = t.open_path.take();
        }
        if t.action.is_some() {
            existing.action = t.action.take();
            existing.mark = None; // the newer edit's button
        }
        if t.progress.is_some() {
            existing.progress = t.progress.take();
        }
        return;
    }
    toasts.push(t);
}

/// Where a message wraps.
const TOAST_WIDTH: f32 = 340.0;

/// WINDOW_DRAWER: renders every live toast, oldest first, bottom-right - verbatim behaviour from the
/// pre-extraction inline block, plus the kind colour / Undo button / progress bar this workstream adds.
pub(super) fn draw(app: &mut App, ctx: &egui::Context) {
    drop_stale_undo(&mut app.toasts, undo_top(&app.undo));
    app.toasts.retain(|t| t.at.elapsed().as_secs_f32() < lifetime(t));
    if app.toasts.is_empty() {
        return;
    }
    let palette = app.palette.clone();
    let mut clicked_undo: Option<Action> = None;
    let mut copied = false;
    let mut add: Option<PathBuf> = None;
    // (clear of the status line)
    let line = if app.settings.status_bar && !app.fullscreen { crate::ui::status_bar::HEIGHT } else { 0.0 };
    let area = egui::Area::new(egui::Id::new("toasts"))
        .anchor(egui::Align2::RIGHT_BOTTOM, [-12.0, -12.0 - line])
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            // (an Area lays out in the width it had last time: a long message after a short one became a column)
            ui.set_max_width(TOAST_WIDTH.min(ctx.content_rect().width() - 24.0));
            for t in &app.toasts {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    let color = match t.kind {
                        ToastKind::Info => ui.visuals().text_color(),
                        ToastKind::Success => crate::theme::accent_ink(palette.selection),
                        ToastKind::Warn => ui.visuals().warn_fg_color,
                        ToastKind::Error => ui.visuals().error_fg_color,
                    };
                    // selectable: drag over the text and Ctrl+C copies just that part
                    ui.add(egui::Label::new(egui::RichText::new(&t.msg).color(color)).selectable(true));
                    if let Some(p) = &t.progress {
                        ui.add(egui::ProgressBar::new(p.fraction()).show_percentage());
                    }
                    ui.horizontal(|ui| {
                        if ui.small_button("Copy").on_hover_text("Copy this message").clicked() {
                            ui.ctx().copy_text(t.msg.clone());
                            copied = true;
                        }
                        if let Some(p) = &t.open_path {
                            if ui.small_button("Open Folder").clicked() {
                                crate::contextmenu::reveal(p);
                            }
                            // a saved video, sound or picture: open it in its default program, or import it
                            if is_media_file(p) {
                                if ui.small_button("Open").clicked() {
                                    #[cfg(target_os = "macos")]
                                    crate::mac::workspace::open(&p.to_string_lossy());
                                    #[cfg(windows)]
                                    let _ = std::process::Command::new("explorer").arg(p).spawn();
                                }
                                if ui.small_button("Add to Project").clicked() {
                                    add = Some(p.clone());
                                }
                            }
                        }
                        if let Some((label, action)) = &t.action {
                            if ui.small_button(label).clicked() {
                                clicked_undo = Some(*action);
                            }
                        }
                    });
                });
            }
        });
    // reading or selecting a toast keeps every toast open: the clock restarts while the pointer is on them
    if area.response.contains_pointer() {
        let now = Instant::now();
        for t in &mut app.toasts {
            t.at = now;
        }
    }
    if let Some(a) = clicked_undo {
        app.pending_actions.push(a);
    }
    if copied {
        app.push_toast(Toast::new("Copied").kind(ToastKind::Success));
    }
    if let Some(p) = add {
        if !app.import_files(std::slice::from_ref(&p)).is_empty() {
            app.toast("Added to the project");
        }
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(500));
}

/// An Undo button only stays while it takes back the edit its toast tells about. The toast goes with it, unless
/// it says more than that edit (a warning, a saved file).
fn drop_stale_undo(toasts: &mut Vec<Toast>, top: UndoTop) {
    toasts.retain_mut(|t| {
        if !matches!(t.action, Some((_, Action::Undo))) {
            return true;
        }
        if !undo_toast_stale(t.mark, top) {
            t.mark.get_or_insert(top);
            return true;
        }
        t.action = None;
        t.open_path.is_some() || matches!(t.kind, ToastKind::Warn | ToastKind::Error)
    });
}

/// A file the Library imports: video, audio or an image (not a project, preset or text file).
fn is_media_file(p: &std::path::Path) -> bool {
    let e = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    p.is_file() && crate::engine::folder_import::MEDIA_EXTS.contains(&e.as_str())
}

/// How long a toast stays (seconds): errors and toasts with a button get longer to read/act on.
fn lifetime(t: &Toast) -> f32 {
    if t.kind == ToastKind::Error {
        12.0
    } else if t.open_path.is_some() || t.action.is_some() || t.kind == ToastKind::Warn {
        10.0
    } else {
        5.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_dedupes_by_message() {
        let mut toasts: Vec<Toast> = Vec::new();
        dedupe_push(&mut toasts, Toast::new("Saved"));
        let first_at = toasts[0].at;
        std::thread::sleep(std::time::Duration::from_millis(5));
        dedupe_push(&mut toasts, Toast::new("Saved"));
        assert_eq!(toasts.len(), 1, "same message must refresh, not append");
        assert!(toasts[0].at > first_at, "the refresh must bump `at`");
        // a different kind is a different toast, even with the same text
        dedupe_push(&mut toasts, Toast::new("Saved").kind(ToastKind::Error));
        assert_eq!(toasts.len(), 2);
    }

    /// Errors stay longest, then toasts with a button / warnings, then plain info.
    #[test]
    fn errors_stay_up_longer() {
        assert!(lifetime(&Toast::new("x").kind(ToastKind::Error)) > lifetime(&Toast::new("x").undo(Action::Undo)));
        assert!(lifetime(&Toast::new("x").kind(ToastKind::Warn)) > lifetime(&Toast::new("x")));
    }

    /// A long message is not squeezed into the width the short one before it had.
    #[test]
    fn a_long_toast_after_a_short_one_keeps_its_width() {
        let mut app = super::super::tests::test_app("toast-width");
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts());
        let mut width = |app: &mut App| {
            for _ in 0..3 {
                let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0)));
                let _ = ctx.run(egui::RawInput { screen_rect: screen, ..Default::default() }, |ctx| draw(app, ctx));
            }
            ctx.memory(|m| m.area_rect(egui::Id::new("toasts"))).unwrap().width()
        };
        app.toasts.clear();
        app.push_toast(Toast::new("Hi"));
        let short = width(&mut app);
        app.toasts.clear();
        app.push_toast(Toast::new("Little free space on the cache drive: lower the cache budget").kind(ToastKind::Warn));
        let long = width(&mut app);
        assert!(short < 120.0 && (250.0..=370.0).contains(&long), "{short} then {long}");
    }

    /// Open / Add to Project are offered for saved media only.
    #[test]
    fn media_files_get_open_and_add() {
        let dir = std::env::temp_dir().join(format!("se-toast-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (png, json) = (dir.join("shot.png"), dir.join("layout.json"));
        std::fs::write(&png, b"x").unwrap();
        std::fs::write(&json, b"{}").unwrap();
        assert!(is_media_file(&png));
        assert!(!is_media_file(&json), "a layout is not media");
        assert!(!is_media_file(&dir), "a folder is not media");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Undo of "Deleted 1 clip" goes with the first edit, undo or redo after it: it would take back that one.
    #[test]
    fn a_stale_undo_button_goes() {
        let (mut undo, mut redo) = (Vec::new(), Vec::new());
        push_undo_json(&mut undo, &mut redo, Project::new());
        push_undo_json(&mut undo, &mut redo, Project::new());
        let deleted = || vec![Toast::new("Deleted 1 clip").undo(Action::Undo)];
        let mut toasts = deleted();
        drop_stale_undo(&mut toasts, undo_top(&undo));
        drop_stale_undo(&mut toasts, undo_top(&undo));
        assert_eq!(toasts.len(), 1, "nothing happened since");
        let top = undo.pop().unwrap(); // undone
        drop_stale_undo(&mut toasts, undo_top(&undo));
        assert!(toasts.is_empty(), "undone: the button is about the edit before it now");

        undo.push(top);
        toasts = deleted();
        drop_stale_undo(&mut toasts, undo_top(&undo));
        push_undo_json(&mut undo, &mut redo, Project::new());
        // the same words again before the next draw: the newer edit's button, kept
        dedupe_push(&mut toasts, Toast::new("Deleted 1 clip").undo(Action::Undo));
        drop_stale_undo(&mut toasts, undo_top(&undo));
        assert_eq!(toasts.len(), 1);
        // the stack is full: every push drops the oldest entry and the length stays
        while undo.len() < 200 {
            push_undo_json(&mut undo, &mut redo, Project::new());
        }
        let mark = Some(undo_top(&undo));
        push_undo_json(&mut undo, &mut redo, Project::new());
        assert_eq!(undo.len(), 200);
        assert!(undo_toast_stale(mark, undo_top(&undo)));
        assert!(undo_toast_stale(mark, None), "another project");

        // a warning keeps its words and loses the button; other actions are never stale
        toasts = vec![Toast::new("2 files could not be copied").kind(ToastKind::Warn).undo(Action::Undo)];
        toasts.push(Toast::new("The panels were laid out again").action("Reset", Action::ZoomFit));
        drop_stale_undo(&mut toasts, undo_top(&undo));
        undo.pop();
        drop_stale_undo(&mut toasts, undo_top(&undo));
        assert_eq!(toasts.len(), 2);
        assert!(toasts[0].action.is_none() && toasts[1].action.is_some());
    }

    #[test]
    fn toast_undo_button_carries_the_action() {
        let t = Toast::new("Deleted 3 clips").undo(Action::Undo);
        assert_eq!(t.action, Some(("Undo".to_string(), Action::Undo)));
    }
}
