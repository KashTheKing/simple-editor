//! ---- ws:pages ----
//! The menu bar: File / Edit / Clip / Timeline / Playback / Window / Help, then the page switcher
//! (centred) and the running-jobs indicator (right). Every Action row is `ui::menu::action_item` and
//! every other row `ui::menu::row` / `check` / `sub`, so labels, icons and shortcut text line up and
//! match the right-click menus and the palette. The panes each menu reaches the rest through Ctrl+K.

use super::thumbs::*;
use super::*;
use crate::ui::{menu, titlebar};
use std::sync::atomic::Ordering;

/// Action rows (`None` = separator): `menu::action_menu`'s rows without its own scroll area, so a menu
/// mixing them with submenus and plain rows scrolls once and every row shares one width.
fn acts(ui: &mut egui::Ui, items: &[Option<Action>]) {
    for &it in items {
        match it {
            Some(a) => {
                menu::action_item(ui, a);
            }
            None => {
                ui.separator();
            }
        }
    }
}

/// `acts`, greyed unless `on` - a guard only this menu knows, said in the rows' tooltips (`why`).
fn acts_if(ui: &mut egui::Ui, on: bool, why: &'static str, items: &[Option<Action>]) {
    for &it in items {
        match it {
            Some(a) => {
                menu::action_item_if(ui, a, on, why);
            }
            None => {
                ui.separator();
            }
        }
    }
}

const NO_SEL: &str = "Select a clip first";
const NO_CLIPS: &str = "The timeline is empty";

/// Window menu: the eight everyday panels first, then every other one under More panels ▸ (hidden,
/// not deleted), alphabetical with a filter box (ws:simplicity change 27).
const MAIN_PANES: [Pane; 8] = [
    Pane::Library,
    Pane::Presets,
    Pane::Preview,
    Pane::Inspector,
    Pane::Timeline,
    Pane::Mixer,
    Pane::Subtitles,
    Pane::Export,
];
const MORE_PANES: [Pane; 25] = [
    Pane::MediaBrowser,
    Pane::Source,
    Pane::AudioScopes,
    Pane::Markers,
    Pane::Scopes,
    Pane::Jobs,
    Pane::Performance,
    Pane::Assistant,
    Pane::Context,
    Pane::Voiceover,
    Pane::Transcript,
    Pane::Rendering,
    Pane::ScreenRecording,
    Pane::Emulator,
    Pane::References,
    Pane::Grade,
    Pane::Clips,
    Pane::Curves,
    Pane::Nodes,
    Pane::Tracking,
    Pane::Planner,
    Pane::Moodboard,
    Pane::History,
    Pane::AutoCut,
    Pane::ScriptEditor,
];

/// The Action that toggles a pane: its Window-menu row's shortcut text, and its one palette row.
pub(super) fn toggle_action(p: Pane) -> Option<Action> {
    use Action::*;
    Some(match p {
        Pane::Library => ToggleLibrary,
        Pane::Inspector => ToggleInspector,
        Pane::Curves => ToggleCurves,
        Pane::Subtitles => ToggleSubtitles,
        Pane::Planner => TogglePlanner,
        Pane::Markers => ToggleMarkers,
        Pane::Nodes => ToggleNodes,
        Pane::Mixer => ToggleMixer,
        Pane::Tools => ToggleTools,
        Pane::Source => ToggleSource,
        Pane::Jobs => ToggleJobs,
        Pane::Scopes => ToggleScopes,
        Pane::Performance => PerfWindow, // ws:perf-window
        // ---- ws:pro-schema ----
        Pane::Assistant => ToggleAssistant,
        // ---- ws:panels-multiscreen ----
        Pane::Voiceover => Voiceover,
        Pane::Transcript => ToggleTranscript,
        Pane::ScreenRecording => ScreenCapture,
        Pane::ScriptEditor => ToggleScriptEditor, // feat/scripts-editor
        _ => return None,
    })
}

/// Where Help ▸ Tutorial & docs goes (the Docusaurus site, wave 2 of plans/simplify).
pub(super) const DOCS_URL: &str = "https://kashtheking.com/simple-editor/guide/";
/// Where Help ▸ Report a Bug… goes (`.github/ISSUE_TEMPLATE/`).
pub(super) const ISSUES_URL: &str = "https://github.com/KashTheKing/simple-editor/issues/new";

/// Room for the unsaved dot, kept without it so the name does not jump.
const NAME_DOT: f32 = 12.0;

/// A folder as Open Recent shows it: `~` for the home folder, and only the last two names of a deep one (the tooltip
/// has the whole path).
fn short_folder(dir: &Path) -> String {
    let home = std::env::var_os(crate::paths::per_os!("USERPROFILE", "HOME")).filter(|h| !h.is_empty());
    let dir = match home.and_then(|h| dir.strip_prefix(h).ok().map(|d| Path::new("~").join(d))) {
        Some(d) => d,
        None => dir.to_path_buf(),
    };
    let parts: Vec<_> = dir.components().collect();
    if parts.len() <= 3 {
        return dir.display().to_string();
    }
    let last: PathBuf = parts[parts.len() - 2..].iter().collect();
    Path::new("…").join(last).display().to_string()
}

/// `App::name_tag`'s place in `free` (the bar between the pages and the buttons) for a name `text_w` wide: cut short
/// when it has to be, `None` when even a few letters would not fit.
fn name_rect(free: egui::Rect, text_w: f32) -> Option<egui::Rect> {
    const GAP: f32 = 12.0;
    let want = text_w.ceil() + 1.0 + NAME_DOT;
    let w = want.min(free.width() - 2.0 * GAP);
    (w >= want.min(NAME_DOT + 48.0)).then(|| {
        egui::Rect::from_min_size(egui::pos2(free.left() + GAP, free.top()), egui::vec2(w, free.height()))
    })
}

impl App {
    /// (Re)load the editor background image texture when the path or blur setting changed.
    pub(super) fn ensure_bg_texture(&mut self, ctx: &egui::Context) {
        let (path, blur) = (self.settings.bg_image.clone(), self.settings.bg_blur);
        if path.is_empty() {
            self.bg_tex = None;
            return;
        }
        if matches!(&self.bg_tex, Some((p, b, _)) if *p == path && *b == blur) {
            return;
        }
        let mut f = Frame::default();
        let ok = media::open_video(&path, self.backend())
            .ok()
            .map(|mut src| src.frame_at(0.0, 1280, 720, &mut f) && !f.is_empty())
            .unwrap_or(false);
        if !ok {
            self.toast("Background image could not be read");
            self.settings.bg_image.clear();
            self.settings.save();
            self.bg_tex = None;
            return;
        }
        if blur > 0 {
            box_blur(&mut f.rgba, f.width as usize, f.height as usize, blur as usize);
        }
        let img = egui::ColorImage::from_rgba_premultiplied([f.width as usize, f.height as usize], &f.rgba);
        let tex = ctx.load_texture("editor-bg", img, egui::TextureOptions::LINEAR);
        self.bg_tex = Some((path, blur, tex));
    }

    /// The menu bar. Action rows queue through `ui::menu`; the few check rows that flip an Action
    /// return it here.
    /// It is the window's title bar too (`ui::titlebar`): the empty bar drags the window, the window
    /// buttons sit at its right.
    pub(super) fn menu_bar(&mut self, ui: &mut egui::Ui) -> Vec<Action> {
        let mut out = Vec::new();
        let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        let bar = egui::Rect::from_x_y_ranges(ui.ctx().content_rect().x_range(), ui.max_rect().y_range());
        titlebar::drag_area(ui, bar, maximized);
        let caption = titlebar::caption_buttons(ui, &self.palette, bar, maximized);
        let caption_w = ui.max_rect().right() - caption.left();
        // ---- ws:home-page ---- on the Home page the bar is just the window: drag area + caption buttons, no
        // menus, pages or tool buttons (nothing there applies before a project is open), but for the jobs that go on
        if home_ctl::showing(self) {
            if self.jobs.running() > 0 {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(caption_w);
                    jobs_pane::indicator(self, ui);
                });
            }
            return out;
        }
        // MenuBar lays its row out at the outer widget height first: the full bar's, so nothing starts below the top
        ui.spacing_mut().interact_size.y = titlebar::BUTTON.y;
        egui::MenuBar::new().style(titlebar::bar_style).ui(ui, |ui| {
            #[cfg(target_os = "macos")]
            mac_ctl::home_button(self, ui, &mut out);
            #[cfg(windows)]
            if let Some(icon) = titlebar::app_icon(ui.ctx()) {
                // ---- ws:home-page ---- the app icon goes to the Home page (while it's on)
                let sense = if self.settings.home_page { egui::Sense::click() } else { egui::Sense::hover() };
                let (r, resp) = ui.allocate_exact_size(egui::vec2(24.0, 16.0), sense);
                titlebar::paint_icon(ui, &icon, r.left_center());
                if self.settings.home_page && resp.on_hover_text("Home").clicked() {
                    out.push(Action::GoHome);
                }
            }
            menu::button(ui, "File", |ui| menu::scroll(ui, |ui| self.file_menu(ui)));
            menu::button(ui, "Edit", |ui| menu::scroll(ui, |ui| self.edit_menu(ui)));
            menu::button(ui, "Clip", |ui| menu::scroll(ui, |ui| self.clip_menu(ui)));
            menu::button(ui, "Timeline", |ui| menu::scroll(ui, |ui| self.timeline_menu(ui, &mut out)));
            menu::button(ui, "Playback", |ui| menu::scroll(ui, |ui| self.playback_menu(ui, &mut out)));
            menu::button(ui, "Window", |ui| menu::scroll(ui, |ui| self.window_menu(ui)));
            menu::button(ui, "Help", |ui| self.help_menu(ui));
            if !self.settings.one_window {
                // (what the buttons below take at least: the page tabs end before them)
                let failed = if self.failed_panes.is_empty() { 0.0 } else { titlebar::ICON_W };
                let buttons = caption_w + failed + 3.0 * titlebar::ICON_W + jobs_pane::indicator_w(self, ui);
                layout_ctl::page_switcher(self, ui, ui.max_rect().right() - buttons);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(caption_w); // clear of the window buttons
                // a pane that crashed this session: the warning sits right-most, next to the window buttons
                panes::error_icon(self, ui);
                // right to left: Quick Export (right-most), Performance, then Jobs on its left (always shown)
                // ---- ws:quick-export ----
                quick_export::button(self, ui);
                // ---- ws:perf-window ----
                perf_ctl::button(self, ui);
                // ---- feat/scripts-editor ----
                scripts_ctl::button(self, ui);
                // ---- ws:jobs-panel ----
                jobs_pane::indicator(self, ui);
                self.name_tag(ui);
            });
        });
        out
    }

    /// The open project's name between the pages and the buttons, a dot before it while it has unsaved changes.
    fn name_tag(&self, ui: &mut egui::Ui) {
        let stem = self.project_path.as_ref().and_then(|p| p.file_stem());
        let name = stem.map_or_else(|| self.project.name.clone(), |n| n.to_string_lossy().into_owned());
        let font = egui::TextStyle::Button.resolve(ui.style());
        let color = ui.visuals().weak_text_color();
        let full = ui.painter().layout_no_wrap(name.clone(), font.clone(), color);
        let Some(rect) = name_rect(ui.available_rect_before_wrap(), full.size().x) else { return };
        let text = egui::Rect::from_min_max(egui::pos2(rect.left() + NAME_DOT, rect.top()), rect.max);
        if self.dirty {
            ui.painter().circle_filled(egui::pos2(rect.left() + 4.0, rect.center().y), 3.5, self.palette.accent);
        }
        let r = ui.put(text, egui::Label::new(egui::RichText::new(name).color(color)).truncate().halign(egui::Align::LEFT));
        let r = r.union(ui.interact(rect, ui.id().with("project-name"), egui::Sense::hover()));
        let mut tip = self.project_path.as_ref().map_or_else(|| "Not saved yet".into(), |p| p.display().to_string());
        if self.dirty {
            tip += "\nUnsaved changes";
        }
        r.on_hover_text(tip);
    }

    fn file_menu(&mut self, ui: &mut egui::Ui) {
        use Action::*;
        let has_clips = !self.timeline_is_empty();
        // ---- ws:home-page ----
        if self.settings.home_page {
            acts(ui, &[Some(GoHome)]);
        }
        acts(ui, &[Some(NewProject), Some(OpenProject), Some(OpenFile)]);
        self.recent_menu(ui);
        acts(ui, &[Some(Save), Some(SaveProjectAs), None]);
        menu::sub(ui, Some(tools::Glyph::ImportArrow), "Import", |ui| {
            acts(ui, &[Some(ImportMedia), Some(ImportFolder), Some(ImportTimeline)]);
            acts(ui, &[Some(OpenStream)]); // ws:parity-io
            let yt = self.ytdlp_available.load(Ordering::Relaxed);
            let url = ui.add_enabled_ui(yt, |ui| menu::row(ui, None, "From URL…", "")).inner;
            if url.on_disabled_hover_text("yt-dlp not found - set its folder in Settings ▸ General").clicked() {
                self.url_dialog = Some((String::new(), false));
            }
        });
        menu::sub(ui, Some(tools::Glyph::ExportArrow), "Export", |ui| {
            acts(ui, &[Some(ExportVideo)]);
            acts_if(ui, has_clips, NO_CLIPS, &[Some(QuickExportAs), Some(QuickExport), Some(ExportFrame), Some(ExportXml), Some(ExportEdl), Some(ExportLossless)]);
            let can_overwrite = self.project.source_video.is_some() && has_clips;
            let r = ui.add_enabled_ui(can_overwrite, |ui| menu::row(ui, None, "Overwrite Original Video…", "")).inner;
            if r.on_disabled_hover_text("Only for a project opened from a single video").clicked() {
                self.act_overwrite();
            }
            acts(ui, &[None, Some(ExportMarkers)]);
            if menu::row(ui, None, "Style Summary (.md)…", "").clicked() {
                self.act_export_style();
            }
        });
        menu::sub(ui, Some(tools::Glyph::Record), "Record", |ui| acts(ui, &[Some(Voiceover), Some(ScreenCapture), Some(ScreenSnapshot)]));
        acts(ui, &[None, Some(Settings)]);
        #[cfg(windows)] // (macOS: Quit is in the app's own menu)
        {
            ui.separator();
            if menu::row(ui, None, "Exit", "").clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// File ▸ Open Recent ▸: a row per project (folder as the shortcut text, full path on hover,
    /// right-click to forget it).
    fn recent_menu(&mut self, ui: &mut egui::Ui) {
        let recents = self.settings.recent_projects.clone();
        let mut forget: Option<Option<String>> = None; // Some(path) = drop one, None = clear all
        let mut open = None;
        menu::sub(ui, Some(tools::Glyph::Folder), "Open Recent", |ui| {
            ui.set_max_width(420.0);
            if recents.is_empty() {
                ui.add_enabled_ui(false, |ui| menu::row(ui, None, "(none)", ""));
            }
            // ws:parity-io: search in recent files (a long list only)
            let qid = egui::Id::new("recent_menu_search");
            let mut query: String = ui.data(|d| d.get_temp(qid)).unwrap_or_default();
            if recents.len() > 6 {
                let r = ui.add(egui::TextEdit::singleline(&mut query).hint_text("Search").desired_width(f32::INFINITY));
                if r.on_hover_text("Find a recent project by its name or folder").changed() {
                    ui.data_mut(|d| d.insert_temp(qid, query.clone()));
                }
            }
            for r in recents.iter().filter(|r| crate::ui::home_page::matches_recent(r, &query)) {
                let p = Path::new(r);
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| r.clone());
                let folder = p.parent().map(short_folder).unwrap_or_default();
                let resp = menu::file_row(ui, &name, &folder);
                menu::context(&resp, |ui| {
                    if menu::row(ui, Some(tools::Glyph::Cross), "Remove from recent", "").clicked() {
                        forget = Some(Some(r.clone()));
                    }
                });
                if resp.on_hover_text(r).clicked() {
                    open = Some(Path::new(r).to_path_buf());
                }
            }
            if !recents.is_empty() {
                ui.separator();
                if menu::row(ui, None, "Clear history", "").clicked() {
                    forget = Some(None);
                }
            }
        });
        if let Some(path) = open {
            self.confirm_discard_then(move |app| app.open_project(&path));
        }
        if let Some(one) = forget {
            match one {
                Some(path) => self.settings.recent_projects.retain(|p| *p != path),
                None => self.settings.recent_projects.clear(),
            }
            self.settings.save();
        }
    }

    fn edit_menu(&mut self, ui: &mut egui::Ui) {
        use Action::*;
        let has_sel = !self.selection.is_empty();
        let has_clips = !self.timeline_is_empty();
        let pasteable = self.clipboard.is_some();
        // what they would do, read off while the menu is open (once per step: `HistoryState::label_for`)
        let top = feedback::undo_top(&self.undo);
        if self.history.checked != top {
            skip_unchanged(&mut self.undo, &self.project);
            self.history.checked = feedback::undo_top(&self.undo);
        }
        let (undo, redo) = (self.undo_name(), self.redo_name());
        menu::action_item_as(ui, Undo, format!("Undo {undo}").trim_end());
        menu::action_item_as(ui, Redo, format!("Redo {redo}").trim_end());
        ui.separator();
        acts_if(ui, has_sel, NO_SEL, &[Some(CutClips), Some(CopyClips)]);
        acts_if(ui, pasteable, "Copy clips first", &[Some(PasteClips)]);
        menu::sub(ui, Some(tools::Glyph::Paste), "Paste Special", |ui| {
            acts_if(ui, pasteable, "Copy clips first", &[Some(PasteInsert), Some(PasteAtTop), Some(PasteInPlace)]);
            acts_if(ui, has_sel, NO_SEL, &[Some(PasteAttributes)]);
        });
        acts_if(ui, has_sel, NO_SEL, &[Some(CopyAttributes), None, Some(Delete), Some(RippleDelete), None]);
        acts_if(ui, has_clips, NO_CLIPS, &[Some(SelectAll)]);
        acts_if(ui, has_sel, NO_SEL, &[Some(Deselect)]);
        menu::sub(ui, None, "Select", |ui| {
            acts_if(ui, has_clips, NO_CLIPS, &[Some(SelectForward), Some(SelectBackward), Some(SelectAtPlayhead)]);
        });
        acts(ui, &[None, Some(Find)]);
    }

    fn clip_menu(&mut self, ui: &mut egui::Ui) {
        use Action::*;
        let has_sel = !self.selection.is_empty();
        acts_if(ui, !self.timeline_is_empty(), NO_CLIPS, &[Some(Split)]);
        acts_if(ui, self.library.has_media_selected(), media_sync::NO_MEDIA, &[Some(AddToTimeline)]);
        acts_if(ui, has_sel, NO_SEL, &[Some(DuplicateClips), Some(MoveEarlier), Some(MoveLater), Some(ToggleEnabled), Some(LinkToggle)]);
        acts_if(ui, has_sel, NO_SEL, &[Some(GroupClips), Some(UngroupClips), Some(SyncByAudio), None]); // ws:gap-group-sync
        acts_if(ui, has_sel, NO_SEL, &[Some(Retime), Some(FreezeFrame), None]);
        menu::sub(ui, None, "Add", |ui| {
            acts(ui, &[Some(AddText), Some(AddShape), Some(AddAdjustment)]);
            acts_if(ui, has_sel, NO_SEL, &[Some(AddMask)]);
            acts(ui, &[Some(AddSubtitle), Some(AddContainer)]);
            acts(ui, &[None, Some(AddHtmlLayer), Some(AddHtmlScene), Some(AddChatThread), Some(AddForumThread), Some(AddVideoComments), Some(ImportHtml), Some(SnapshotWeb)]); // ws:html-layer
            acts(ui, &[None, Some(AddBrowser), Some(ImportWebPage), Some(RecordMouse), Some(CursorWaypoints)]); // ws:browser-layer
            acts(ui, &[None, Some(ToneGenerator)]); // ws:parity-audio
        });
        menu::sub(ui, Some(tools::Glyph::Transition), "Transition", |ui| {
            acts_if(ui, has_sel, NO_SEL, &[Some(AddTransition), Some(AddLastTransition), Some(AddTransitionEnd)]);
        });
        ui.separator();
        acts_if(ui, has_sel, NO_SEL, &[Some(NestSequence), Some(UnnestClip)]);
        acts_if(ui, self.selection.len() >= 2, "Select two or more clips first", &[Some(MulticamCreate)]);
        acts_if(ui, tools_monitor::multicam_available(self), "Select a multicam clip first", &[Some(MulticamAngles)]);
        acts(ui, &[None, Some(MatchFrame), Some(RevealInLibrary), None]);
        acts_if(ui, has_sel || !self.sel_transitions.is_empty(), "Select a clip or a transition first", &[Some(SaveToGallery)]);
        acts(ui, &[Some(SaveTemplate)]); // ws:animator-templates: the builder (selection, or the timeline)
        acts_if(ui, self.selection.len() == 2, "Select two clips first", &[Some(ApplyFlow)]);
    }

    // ---- ws:parity-preview-tools ----
    /// Timeline ▸ Clean Up: the bakes that write a fixed copy of the selection's media and swap it in
    /// (Jobs pane shows them; one undo each). Denoise Video and Deinterlace filter the source file and
    /// keep the clips' edits; Stabilize and Denoise Audio render the clips first.
    fn cleanup_menu(&mut self, ui: &mut egui::Ui) {
        use super::tools_export::{BakeKind, bake_from_menu};
        let mut pick = None;
        menu::sub(ui, None, "Clean Up", |ui| {
            menu::sub(ui, None, "Denoise Video", |ui| {
                for (best, name, tip) in [
                    (false, "Fast", "hqdn3d: quick spatial and temporal smoothing"),
                    (true, "Best", "nlmeans: keeps more detail, many times slower"),
                ] {
                    menu::sub(ui, None, name, |ui| {
                        for (strength, s) in [(0u8, "Light"), (1, "Medium"), (2, "Strong")] {
                            if menu::row(ui, None, s, "").on_hover_text(tip).clicked() {
                                pick = Some(BakeKind::DenoiseVideo { strength, best });
                            }
                        }
                    });
                }
            });
            let rows = [
                (BakeKind::Deinterlace, "Deinterlace", "Turn interlaced fields into whole frames (bwdif), frame rate kept"),
                (BakeKind::Stabilize, "Stabilize", "Smooth out camera shake (deshake); the clip's effects are rendered in"),
                (
                    // ws:addon-deepfilternet: DeepFilterNet when installed, else afftdn (export.denoise's default)
                    BakeKind::Denoise(super::denoise_ctl::bake_engine(&serde_json::json!({})).unwrap_or(None)),
                    "Denoise Audio",
                    "Reduce background noise (DeepFilterNet when installed, else afftdn); the clip's effects are rendered in",
                ),
            ];
            for (kind, name, tip) in rows {
                if menu::row(ui, None, name, "").on_hover_text(tip).clicked() {
                    pick = Some(kind);
                }
            }
        });
        if let Some(kind) = pick {
            ui.close();
            bake_from_menu(self, kind);
        }
    }

    fn timeline_menu(&mut self, ui: &mut egui::Ui, out: &mut Vec<Action>) {
        use Action::*;
        let has_clips = !self.timeline_is_empty();
        menu::sub(ui, None, "Mark", |ui| {
            let items = [MarkIn, MarkOut, MarkClip, ClearInOut].map(Some);
            acts(ui, &items);
            acts(ui, &[None, Some(GoToIn), Some(GoToOut)]);
        });
        acts_if(ui, has_clips, NO_CLIPS, &[Some(LiftInOut), Some(ExtractInOut), Some(TrimToInOut), Some(CloseGapAtPlayhead)]);
        menu::sub(ui, None, "Trim", |ui| {
            acts(ui, &[Some(SelectEditPoint), Some(CycleEditSide), None]);
            acts(ui, &[TrimLeft1, TrimRight1, TrimLeft10, TrimRight10].map(Some));
            acts(ui, &[None, Some(ExtendEdit), Some(TrimTop), Some(TrimTail), None, Some(SlipLeft), Some(SlipRight)]);
        });
        acts(ui, &[Some(AddMarker), Some(AddComment), None]); // ws:mcp-context: AddComment
        menu::sub(ui, Some(tools::Glyph::Waveform), "Auto", |ui| {
            acts(ui, &[Some(Action::AutoCut)]);
            // scene detection lives in the Auto-cut panel, beside silence detection
            if menu::row(ui, None, "Scene Cuts…", "").clicked() {
                out.push(Action::AutoCut);
            }
            acts(ui, &[Some(DetectBeats), Some(SplitAtBeats), Some(RemoveFillers), Some(TranscribeClip), None]);
            acts(ui, &[Some(AutoDuck), Some(Normalize), Some(MatchLoudness), None, Some(AutoColor), Some(ColorMatch)]);
        });
        menu::sub(ui, None, "Tracks", |ui| {
            acts(ui, &[Some(AddVideoTrack), Some(AddAudioTrack), None]);
            acts(ui, &[ToggleTrackLock, ToggleTrackRipple, ToggleTrackMagnetic, RenameTrack].map(Some));
        });
        acts(ui, &[None, Some(ZoomIn), Some(ZoomOut), Some(ZoomToSelection), Some(ZoomFit)]);
        if menu::check(ui, self.settings.snap, "Snapping", &menu::shortcut(ToggleSnap)).clicked() {
            out.push(ToggleSnap);
        }
        let linked = menu::shortcut(ToggleLinkedSelection);
        if menu::check(ui, self.settings.linked_selection, "Linked Selection", &linked).clicked() {
            out.push(ToggleLinkedSelection);
        }
        let gaps = menu::shortcut(ToggleAutoCloseGaps);
        if menu::check(ui, self.settings.auto_close_gaps, "Auto Close Gaps", &gaps).clicked() {
            out.push(ToggleAutoCloseGaps);
        }
        ui.separator();
        acts(ui, &[Some(RenderSelection)]);
        acts_if(ui, !self.selection.is_empty(), NO_SEL, &[Some(BakeSelection)]);
        // ---- ws:parity-preview-tools ----
        ui.add_enabled_ui(!self.selection.is_empty(), |ui| self.cleanup_menu(ui));
        menu::sub(ui, None, "Scaling Quality", |ui| {
            for s in Scaler::ALL {
                if menu::check(ui, self.project.scaler == s, s.name(), "").clicked() && self.project.scaler != s {
                    self.push_undo();
                    self.project.scaler = s;
                    self.after_edit();
                }
            }
        });
    }

    fn playback_menu(&mut self, ui: &mut egui::Ui, out: &mut Vec<Action>) {
        use Action::*;
        acts(ui, &[Some(PlayPause), Some(ShuttleBack), Some(Stop), Some(ShuttleFwd), None]);
        acts(ui, &[Some(PlayInOut), Some(LoopInOut), Some(PlayAround), None]);
        acts(ui, &[StepBack, StepForward, StepBack10, StepFwd10, PrevCut, NextCut, GoStart, GoEnd].map(Some));
        ui.separator();
        if menu::check(ui, self.settings.use_proxies, "Proxies", &menu::shortcut(ToggleProxies)).clicked() {
            out.push(ToggleProxies);
        }
        if menu::check(ui, self.settings.movie_mode, "Pre-render", &menu::shortcut(MovieMode)).on_hover_text("Renders the timeline ahead in the background so heavy effects play smoothly").clicked() {
            out.push(MovieMode);
        }
        // ws:preview-audio-only
        if menu::check(ui, self.project.audio_only_preview, "Audio Only", &menu::shortcut(AudioOnlyPreview)).clicked() {
            out.push(AudioOnlyPreview);
        }
        // ws:perf-baseline
        if menu::check(ui, self.settings.hud, "Performance HUD", &menu::shortcut(ToggleHud)).clicked() {
            out.push(ToggleHud);
        }
        menu::sub(ui, None, "Playback Resolution", |ui| {
            let tip = "Lower while playing when frames drop, full while paused";
            if menu::check(ui, self.settings.preview_quality == 0, "Auto", "").on_hover_text(tip).clicked() {
                self.settings.preview_quality = 0;
                self.settings.save();
            }
            for q in crate::ui::preview::QUALITIES {
                if menu::check(ui, self.settings.preview_quality == q, &format!("{q} %"), "").clicked() {
                    self.settings.preview_quality = q;
                    self.settings.save();
                }
            }
        });
        acts(ui, &[None, Some(Fullscreen)]);
    }

    fn window_menu(&mut self, ui: &mut egui::Ui) {
        menu::sub(ui, None, "Pages", |ui| {
            for (i, page) in self.settings.pages.clone().iter().enumerate() {
                let key = layout_ctl::PAGE_ACTIONS.get(i).map(|&a| menu::shortcut(a)).unwrap_or_default();
                if menu::check(ui, &self.settings.page == page, &format!("{page} page"), &key).clicked() {
                    layout_ctl::switch_page(self, page);
                }
            }
            // ws:simplicity (change 41): which pages the page bar shows
            ui.separator();
            menu::sub(ui, None, "Show in the page bar", |ui| {
                for page in self.settings.pages.clone() {
                    let shown = !self.settings.hidden_pages.contains(&page);
                    if menu::check(ui, shown, &page, "").clicked() {
                        if shown {
                            self.settings.hidden_pages.retain(|p| p != &page);
                            self.settings.hidden_pages.push(page);
                        } else {
                            self.settings.hidden_pages.retain(|p| p != &page);
                        }
                        self.settings.save();
                    }
                }
            });
        });
        ui.separator();
        for p in MAIN_PANES {
            self.pane_row(ui, p);
        }
        menu::sub(ui, None, "More panels", |ui| {
            let fid = egui::Id::new("more_panels_filter");
            // (typed for this opening only: left behind, it would hide most panels the next time)
            let (now, mut q): (u64, String) = (ui.ctx().cumulative_pass_nr(), String::new());
            if let Some((at, t)) = ui.data(|d| d.get_temp::<(u64, String)>(fid)).filter(|(at, _)| now <= at + 2) {
                (_, q) = (at, t);
            }
            ui.add(egui::TextEdit::singleline(&mut q).hint_text("Find a panel").desired_width(160.0)).request_focus();
            ui.data_mut(|d| d.insert_temp(fid, (now, q.clone())));
            let ql = q.to_lowercase();
            let mut more: Vec<Pane> = MORE_PANES.iter().copied().filter(|p| p.title().to_lowercase().contains(&ql)).collect();
            more.sort_by_key(|p| p.title().to_lowercase());
            for p in more {
                self.pane_row(ui, p);
            }
        });
        ui.separator();
        menu::sub(ui, None, "Layout", |ui| self.layout_menu(ui));
        // ---- ws:panels-multiscreen ----
        acts(ui, &[Some(Action::ScreenSetup)]);
        if self.screens.monitors.len() >= 2 || !self.layout.screens.is_empty() {
            menu::sub(ui, None, "Move to window", |ui| self.move_to_menu(ui));
        }
        acts(ui, &[Some(Action::MaximizePane)]);
        let keep = menu::check(ui, self.settings.keep_controls, "Keep Controls Visible", "")
            .on_hover_text("Icon buttons show their names, and what else appears under the pointer stays on screen");
        if keep.clicked() {
            self.settings.keep_controls = !self.settings.keep_controls;
            crate::ui::set_always_show(self.settings.keep_controls);
            self.settings.save();
        }
        // ---- feat/plugins ---- Window ▸ Plugins: the Plugins pane, Install from URL, each plugin's panels / scripts
        plugins_ctl::window_menu(self, ui);
        // ---- ws:command-palette ---- (per-script icon/hotkey/desc from ScriptMeta)
        // ---- feat/scripts-editor ---- shown with no scripts too, so Add Script is always reachable
        menu::sub(ui, Some(tools::Glyph::Terminal), "Scripts", |ui| scripts_ctl::menu(self, ui));
    }

    /// ---- ws:panels-multiscreen ---- Window ▸ Move to window ▸ <pane> ▸ Main window / Screen N.
    fn move_to_menu(&mut self, ui: &mut egui::Ui) {
        let screens = (self.screens.monitors.len().clamp(1, 3) as u8).max(self.layout.screens.iter().map(|s| s.screen).max().unwrap_or(1));
        for p in MAIN_PANES.iter().chain(MORE_PANES.iter()).copied() {
            let at = self.layout.screen_of(p).map_or(1, |i| self.layout.screens[i].screen);
            menu::sub(ui, None, p.title(), |ui| {
                for n in 1..=screens {
                    let name = if n == 1 { "Main window".to_string() } else { format!("Screen {n}") };
                    if menu::check(ui, n == at && self.layout.is_visible(p), &name, "").clicked() {
                        self.layout.move_to_screen(p, n);
                        self.layout_dirty = true;
                    }
                }
            });
        }
    }

    /// A Window-menu row: the pane's name, ticked while it is on screen; a click shows or hides it.
    fn pane_row(&mut self, ui: &mut egui::Ui, p: Pane) {
        let key = toggle_action(p).map(menu::shortcut).unwrap_or_default();
        if menu::check(ui, self.layout.is_visible(p), p.title(), &key).clicked() {
            self.toggle_pane(p);
        }
    }

    /// Window ▸ Layout ▸: Lock panels, this page's reset / saved default, and the layout profiles (which
    /// load onto the page on screen).
    fn layout_menu(&mut self, ui: &mut egui::Ui) {
        let one = self.settings.one_window;
        if menu::check(ui, !one, "Pages", "").on_hover_text("Edit, Color, Audio and Export tabs in the top bar, each with its own layout; Media, Plan and Animate are under Window ▸ Pages").clicked() {
            layout_ctl::set_one_window(self, false);
        }
        if menu::check(ui, one, "One Window", "").on_hover_text(crate::hotkeys::words("One workspace with no page tabs: every panel is in Window and Ctrl+P, and stays where you dock it")).clicked() {
            layout_ctl::set_one_window(self, true);
        }
        ui.separator();
        let lock = menu::check(ui, self.settings.panels_locked, "Lock Panels", "")
            .on_hover_text("Tabs only click. Unlocked, drag a tab to re-dock it; dividers resize either way.");
        if lock.clicked() {
            self.settings.panels_locked = !self.settings.panels_locked;
            self.settings.save();
        }
        ui.separator();
        let page = self.settings.page.clone();
        let page = page.as_str();
        let saved = self.settings.page_defaults.contains_key(page);
        let hint =
            if saved { "Back to the default you saved for this page" } else { "Back to this page's built-in layout" };
        if menu::row(ui, None, "Reset Page Layout", "").on_hover_text(hint).clicked() {
            layout_ctl::reset_page(self, page, false);
        }
        let builtin = ui
            .add_enabled_ui(saved && layout::PAGES.contains(&page), |ui| {
                menu::row(ui, None, "Reset to Built-in Layout", "")
            })
            .inner;
        if builtin.on_disabled_hover_text(layout_ctl::NO_SAVED_DEFAULT).clicked() {
            layout_ctl::reset_page(self, page, true);
        }
        let save = menu::row(ui, None, "Save as This Page's Default", "")
            .on_hover_text("Reset Page Layout comes back to this arrangement");
        if save.clicked() {
            layout_ctl::save_page_default(&mut self.settings, &self.layout);
            self.settings.save();
            self.toast(format!("Saved as the {page} page's default"));
        }
        ui.separator();
        if menu::row(ui, None, "Save Profile…", "").clicked() {
            self.profile_name = Some(String::new());
        }
        let profiles = self.settings.layout_profiles.clone();
        menu::sub(ui, None, "Load Profile", |ui| {
            if profiles.is_empty() {
                ui.add_enabled_ui(false, |ui| menu::row(ui, None, "(none)", ""));
            }
            for p in profiles {
                if layout::profile_button(ui, &p.name).clicked() {
                    ui.close();
                    match Layout::from_json_migrating(&p.json) {
                        Some(l) => {
                            self.layout = l;
                            self.layout_dirty = true;
                        }
                        None => self.toast(format!("Profile '{}' could not be read", p.name)),
                    }
                }
            }
        });
        if menu::row(ui, None, "Export Profile to File…", "").clicked() {
            if let Some(out) = rfd::FileDialog::new()
                .add_filter("Simple Editor layout", &["sedit-layout"])
                .set_file_name("layout.sedit-layout")
                .save_file()
            {
                match std::fs::write(&out, self.layout.to_json()) {
                    Ok(()) => self.toast_with_folder("Layout exported", out),
                    Err(e) => self.toast(format!("Layout export failed: {e}")),
                }
            }
        }
        if menu::row(ui, None, "Import Profile from File…", "").clicked() {
            if let Some(p) =
                rfd::FileDialog::new().add_filter("Simple Editor layout", &["sedit-layout", "json"]).pick_file()
            {
                match std::fs::read_to_string(&p).ok().and_then(|s| Layout::from_json_migrating(&s)) {
                    Some(l) => {
                        let name = p
                            .file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "Imported".into());
                        self.settings.layout_profiles.retain(|x| x.name != name);
                        self.settings.layout_profiles.push(crate::settings::LayoutProfile { name, json: l.to_json() });
                        self.settings.save();
                        self.layout = l;
                        self.layout_dirty = true;
                    }
                    None => self.toast("Not a valid layout file"),
                }
            }
        }
    }

    fn help_menu(&mut self, ui: &mut egui::Ui) {
        use Action::*;
        if menu::row(ui, None, "Tutorial & Docs", "").on_hover_text(DOCS_URL).clicked() {
            crate::engine::browsers::open_url(DOCS_URL);
        }
        // the issue form on GitHub, with the version filled in (`version` is that form's field id)
        let report = format!("{ISSUES_URL}?template=bug_report.yml&labels=bug+report&version={}", env!("CARGO_PKG_VERSION"));
        if menu::row(ui, None, "Report a Bug…", "").on_hover_text("Opens the GitHub issue form").clicked() {
            crate::engine::browsers::open_url(&report);
        }
        acts(ui, &[Some(CheatSheet), Some(CommandPalette), None, Some(WhatsNew), Some(ShowWelcome), None]);
        ui.weak(format!("Simple Editor {}", env!("CARGO_PKG_VERSION")));
        ui.weak(match media::ffpipe::ffmpeg_exe() {
            Some(p) => format!("ffmpeg: {}", p.display()),
            #[cfg(target_os = "macos")]
            None => "ffmpeg: not found (Settings ▸ Add-ons)".into(),
            #[cfg(windows)]
            None => "ffmpeg: not found (export disabled)".into(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bar's free stretch: from the pages (they end at 962 pt until the window is wide enough to centre them) to
    /// the buttons (165 pt).
    #[test]
    fn the_project_name_shows_where_there_is_room() {
        let free = |w: f32| egui::Rect::from_min_max(egui::pos2((w / 2.0 + 228.0).max(962.0), 0.0), egui::pos2(w - 165.0, 32.0));
        assert_eq!(name_rect(free(1024.0), 60.0), None, "no room on a small window");
        let full = name_rect(free(1600.0), 60.0).unwrap();
        assert!(full.width() >= 60.0 + NAME_DOT && free(1600.0).contains_rect(full));
        let cut = name_rect(free(1280.0), 400.0).unwrap();
        assert!(cut.width() < 400.0 && free(1280.0).contains_rect(cut), "{cut:?}");
    }

    /// The pointer over a greyed Clip row says what to do first.
    #[test]
    fn a_greyed_row_says_why() {
        menu::publish(Default::default());
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts());
        let mut texts = Vec::new();
        for i in 0..40 {
            let input = egui::RawInput {
                time: Some(i as f64 * 0.1),
                events: if i == 1 { vec![egui::Event::PointerMoved(egui::pos2(40.0, 18.0))] } else { vec![] },
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| acts_if(ui, false, NO_SEL, &[Some(Action::DuplicateClips)]));
            });
            texts = out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            }).collect();
        }
        assert!(texts.iter().any(|t| t == "Duplicate Clips") && texts.iter().any(|t| t == NO_SEL), "{texts:?}");
        assert!(menu::take_queued().is_empty());
    }

    /// The texts of a frame and where they are.
    fn texts(out: &egui::FullOutput) -> Vec<(String, egui::Rect)> {
        fn walk(s: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
            match s {
                egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut v = Vec::new();
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut v));
        v
    }

    fn click(pos: egui::Pos2) -> [Vec<egui::Event>; 3] {
        let press = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        [vec![egui::Event::PointerMoved(pos)], vec![press(true)], vec![press(false)]]
    }

    /// The menu bar of an app in the editor, drawn as `App::update` does, `w` wide.
    fn bar_frame(app: &mut App, ctx: &egui::Context, w: f32, events: Vec<egui::Event>) -> egui::FullOutput {
        let size = egui::vec2(w, 700.0);
        let t = ctx.input(|i| i.time) + 0.1;
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)), time: Some(t), events, ..Default::default() };
        ctx.run(input, |ctx| {
            let frame = egui::Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin { left: 8, ..Default::default() });
            egui::TopBottomPanel::top("menu").frame(frame).exact_height(titlebar::BUTTON.y).show(ctx, |ui| {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    app.menu_bar(ui);
                });
            });
        })
    }

    const BAR_BUTTONS: [&str; 4] = ["se-jobs-indicator", "se-script-editor-button", "se-perf-button", "se-quick-export"];

    /// From the smallest window up, with names under the icons or not, the page tabs are clear of the menus and of the
    /// buttons at the right: a click on a page's name opens that page.
    #[test]
    fn page_tabs_are_never_under_the_buttons() {
        let mut app = super::super::tests::test_app("page-tabs");
        app.home.open = false;
        app.settings.one_window = false;
        app.settings.hidden_pages.clear(); // (all seven, the tightest case)
        let ctx = egui::Context::default();
        for (keep, look) in [(false, "cozy"), (true, "cozy"), (false, "aero"), (true, "aero")] {
            crate::theme::apply(&ctx, "dark", &Default::default(), look);
            crate::ui::set_always_show(keep);
            for w in (900..1700).step_by(10) {
                bar_frame(&mut app, &ctx, w as f32, vec![]);
                let out = bar_frame(&mut app, &ctx, w as f32, vec![]);
                let texts = texts(&out);
                let buttons: Vec<egui::Rect> = BAR_BUTTONS.iter().map(|id| ctx.read_response(egui::Id::new(*id)).expect(id).rect).collect();
                for (i, a) in buttons.iter().enumerate() {
                    assert!(buttons[i + 1..].iter().all(|b| !a.shrink(0.5).intersects(*b)), "{w} pt, {look}, names {keep}: {buttons:?}");
                }
                let help = texts.iter().find(|t| t.0 == "Help").expect("Help").1;
                let more = texts.iter().any(|t| t.0.starts_with("More"));
                for page in app.settings.pages.clone() {
                    // ("Edit" is a menu too: the page is the one right of Help)
                    let Some((_, r)) = texts.iter().find(|t| t.0 == page && t.1.left() > help.right()) else {
                        assert!(more && page != app.settings.page, "{w} pt: {page} is nowhere: {texts:?}");
                        continue;
                    };
                    let hit = buttons.iter().find(|b| b.intersects(*r));
                    assert!(hit.is_none(), "{w} pt, {look}, names {keep}: {page} at {r:?} is under a button at {hit:?}");
                }
            }
        }
        crate::ui::set_always_show(false);
        let out = bar_frame(&mut app, &ctx, 1024.0, vec![]);
        if let Some((_, r)) = texts(&out).into_iter().find(|t| t.0 == "Audio") {
            click(r.center()).map(|e| bar_frame(&mut app, &ctx, 1024.0, e));
            assert_eq!(app.settings.page, "Audio");
        }
    }

    /// File ▸ Open Recent: the project's name is whole however long its folder's path is, and two folders tell apart.
    #[test]
    fn a_recent_project_keeps_its_name() {
        let mut app = super::super::tests::test_app("recent-names");
        let deep = "/Users/somebody/Library/Mobile Documents/com~apple~CloudDocs/Videos";
        app.settings.recent_projects = ["Holiday 2026", "Holiday 2025"].map(|d| format!("{deep}/{d}/A trip with a fairly long name.sedit")).into();
        app.settings.recent_projects.push(format!("/{}/short.sedit", "one-very-long-folder-name".repeat(6)));
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts());
        let mut frame = |events| {
            let t = ctx.input(|i| i.time) + 0.1;
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 700.0))), time: Some(t), events, ..Default::default() };
            ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.recent_menu(ui));
            })
        };
        let row = texts(&frame(vec![])).into_iter().find(|t| t.0.starts_with("Open Recent")).unwrap().1;
        click(row.center()).map(&mut frame);
        frame(vec![]);
        let out = frame(vec![]);
        let mut rows = Vec::new();
        for c in &out.shapes {
            if let egui::Shape::Text(t) = &c.shape {
                rows.push((t.galley.text().to_string(), t.galley.elided, t.galley.rect.translate(t.pos.to_vec2())));
            }
        }
        let names: Vec<_> = rows.iter().filter(|r| r.0.ends_with(".sedit")).collect();
        assert_eq!(names.len(), 3, "{rows:?}");
        for (name, elided, r) in &names {
            assert!(!elided && r.width() > 5.0 * name.len() as f32, "{name} is cut: {rows:?}");
        }
        for folder in ["Holiday 2026", "Holiday 2025"] {
            assert!(rows.iter().any(|r| r.0.contains(folder) && !r.1), "{folder}: {rows:?}");
        }
        let widest = rows.iter().fold(egui::Rect::NOTHING, |a, r| a.union(r.2)).width();
        assert!(widest <= 440.0, "the menu keeps its width: {widest}");
    }

    /// The File menu ends with a row, not with a separator that has nothing under it.
    #[test]
    fn the_file_menu_ends_with_a_row() {
        let mut app = super::super::tests::test_app("file-menu");
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts());
        let out = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.file_menu(ui));
        });
        let last = texts(&out).iter().map(|t| t.1.bottom()).fold(0.0, f32::max);
        let line = out.shapes.iter().filter_map(|c| match &c.shape {
            egui::Shape::LineSegment { points, .. } => Some(points[0].y),
            _ => None,
        });
        assert!(line.fold(0.0, f32::max) < last, "a line under the last row");
    }
}
