//! FFmpeg and yt-dlp on a Mac: the "Download it now?" question wherever one is missed, their rows in Settings ▸
//! Add-ons, and what the app looks at again once one is there. (The Windows installer brings them.)

use super::*;
use crate::mac::programs::{self, Program};

/// Ask to download `p`, for a click on something that needs it.
pub(crate) fn offer(p: Program) {
    if let Some(j) = programs::installing(p) {
        let pct = (j.fraction() * 100.0) as u32;
        NOTE.with(|n| *n.borrow_mut() = Some(format!("{} is downloading ({pct}%)", p.label())));
        return;
    }
    let what = match p {
        Program::Ffmpeg => "Exports, proxies and some imports run on FFmpeg, a free program this Mac does not have.",
        Program::YtDlp => "Import from URL runs on yt-dlp, a free program this Mac does not have.",
    };
    crate::ui::confirm::ask_app(
        format!("Download {}?", p.label()),
        format!(
            "{what}\nDownload it now (about {} MB)? Nothing else is sent anywhere. Uninstall any time in Settings ▸ Add-ons.",
            p.mb()
        ),
        move |app| {
            programs::start_install(p);
            app.toast(format!("Downloading {} - see Jobs; try again when it is done", p.label()));
        },
    );
}

thread_local! {
    /// A line for a toast from code that has no `App`.
    static NOTE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// `programs::generation` last frame, and the installs that were running then.
    static SEEN: std::cell::RefCell<(u32, Vec<Program>)> = const { std::cell::RefCell::new((0, Vec::new())) };
}

/// FRAME_HOOK (through `addons_ctl::tick`): say when one is installed, and look again at what was missing.
pub(super) fn tick(app: &mut App, ctx: &egui::Context) {
    if let Some(n) = NOTE.with(|n| n.borrow_mut().take()) {
        app.toast(n);
    }
    let now = (programs::generation(), Program::ALL.into_iter().filter(|p| programs::installing(*p).is_some()).collect::<Vec<_>>());
    let was = SEEN.with(|s| s.replace(now.clone()));
    for p in was.1.iter().filter(|p| !now.1.contains(p) && programs::install_error(**p).is_none() && p.downloaded()) {
        app.push_toast(feedback::Toast::new(format!("{} is installed", p.label())).kind(feedback::ToastKind::Success));
    }
    if was.0 != now.0 {
        app.detect_ytdlp(ctx);
        app.settings_ui.recheck_programs();
        if let Some(o) = app.onboarding.as_mut() {
            o.recheck_ffmpeg();
        }
    }
}

/// Settings ▸ Add-ons: one program's row.
pub(crate) fn row(ui: &mut egui::Ui, p: Program) {
    if let Some(j) = programs::installing(p) {
        progress(ui, &j);
        return;
    }
    let id = egui::Id::new(("program_row", p.label()));
    if p.downloaded() {
        ui.weak(match p.version() {
            Some(v) => format!("installed ({v})"),
            None => "installed".into(),
        });
        if p == Program::YtDlp {
            update_button(ui, p, "Update").on_hover_text("Video sites change often; a download that stopped working usually needs the newest yt-dlp");
        }
        if ui.button("Uninstall").on_hover_text("Removes the app's own copy; one you installed elsewhere stays").clicked() {
            let r = programs::uninstall(p).err();
            ui.data_mut(|d| d.insert_temp(id, r));
        }
        if let Some(e) = ui.data(|d| d.get_temp::<Option<String>>(id)).flatten() {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
    } else {
        let tip = match p {
            Program::Ffmpeg => {
                "A complete FFmpeg for exports, proxies and unusual formats (Martin Riedl's signed macOS build). \
                 Used before the one from Homebrew, which leaves out HDR video and WebP. Downloaded once."
            }
            Program::YtDlp => "Downloads a video from its link: Library ▸ Import from URL. Downloaded once.",
        };
        update_button(ui, p, "Install").on_hover_text(tip);
        match programs::found_quick(p) {
            Some(exe) => {
                let missing = if p == Program::Ffmpeg { programs::gaps_soon(ui.ctx()) } else { Vec::new() };
                let note = if missing.is_empty() { "using your own".to_string() } else { format!("yours has no {}", missing.join(", ")) };
                ui.weak(note).on_hover_text(exe.display().to_string());
            }
            None => {
                ui.weak(format!("{} MB", p.mb()));
            }
        }
    }
    if let Some(e) = programs::install_error(p) {
        ui.colored_label(ui.visuals().error_fg_color, "Install failed").on_hover_text(e);
    }
}

fn update_button(ui: &mut egui::Ui, p: Program, text: &str) -> egui::Response {
    let r = ui.button(text);
    if r.clicked() {
        if text == "Update" {
            programs::start_update();
        } else {
            programs::start_install(p);
        }
    }
    r
}

fn progress(ui: &mut egui::Ui, j: &crate::engine::export::Progress) {
    ui.add(egui::Spinner::new());
    ui.weak(format!("{:.0}% · {}", j.fraction() * 100.0, j.status()));
    if ui.small_button("Cancel").clicked() {
        j.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The welcome window's FFmpeg card: Download, or how far it is.
pub(crate) fn card(ui: &mut egui::Ui) {
    let p = Program::Ffmpeg;
    ui.horizontal(|ui| match programs::installing(p) {
        Some(j) => progress(ui, &j),
        None => {
            update_button(ui, p, "Install").on_hover_text("Martin Riedl's signed macOS build, checked before it is used");
            ui.weak(format!("{} MB", p.mb()));
        }
    });
    if let Some(e) = programs::install_error(p) {
        ui.colored_label(ui.visuals().error_fg_color, e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rows sit still: Settings open on Add-ons asks for no frames of its own once the first look is done.
    #[test]
    fn assert_no_idle_repaint_program_rows() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts());
        let mut texts = String::new();
        for i in 0..400 {
            let out = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    for p in Program::ALL {
                        ui.horizontal(|ui| row(ui, p));
                    }
                    card(ui);
                });
            });
            texts = format!("{:?}", out.shapes);
            if i > 5 && !ctx.has_requested_repaint() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!ctx.has_requested_repaint(), "the rows keep asking for frames");
        assert!(texts.contains("Install") || texts.contains("installed"));
    }
}
