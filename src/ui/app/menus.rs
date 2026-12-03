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

/// `acts`, greyed unless `on` - a guard only this menu knows ("something is selected").
fn acts_if(ui: &mut egui::Ui, on: bool, items: &[Option<Action>]) {
    ui.add_enabled_ui(on, |ui| acts(ui, items));
}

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
const DOCS_URL: &str = "https://kashtheking.com/simple-editor/guide/";
/// Where Help ▸ Report a Bug… goes (`.github/ISSUE_TEMPLATE/`).
const ISSUES_URL: &str = "https://github.com/KashTheKing/simple-editor/issues/new";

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
        // menus, pages or tool buttons (nothing there applies before a project is open)
        if home_ctl::showing(self) {
            return out;
        }
        // MenuBar lays its row out at the outer widget height first: the full bar's, so nothing starts below the top
        ui.spacing_mut().interact_size.y = titlebar::BUTTON.y;
        egui::MenuBar::new().style(titlebar::bar_style).ui(ui, |ui| {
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
                layout_ctl::page_switcher(self, ui);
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
            });
        });
        out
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
            acts_if(ui, has_clips, &[Some(QuickExportAs), Some(QuickExport), Some(ExportFrame), Some(ExportXml), Some(ExportEdl), Some(ExportLossless)]);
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
        acts(ui, &[None, Some(Settings), None]);
        if menu::row(ui, None, "Exit", "").clicked() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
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
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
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
                let folder = p.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
                let resp = menu::row(ui, None, &name, &folder);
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
        acts(ui, &[Some(Undo), Some(Redo), None]);
        acts_if(ui, has_sel, &[Some(CutClips), Some(CopyClips)]);
        acts_if(ui, pasteable, &[Some(PasteClips)]);
        menu::sub(ui, Some(tools::Glyph::Paste), "Paste Special", |ui| {
            acts_if(ui, pasteable, &[Some(PasteInsert), Some(PasteAtTop), Some(PasteInPlace)]);
            acts_if(ui, has_sel, &[Some(PasteAttributes)]);
        });
        acts_if(ui, has_sel, &[Some(CopyAttributes), None, Some(Delete), Some(RippleDelete), None]);
        acts_if(ui, has_clips, &[Some(SelectAll)]);
        acts_if(ui, has_sel, &[Some(Deselect)]);
        menu::sub(ui, None, "Select", |ui| {
            acts_if(ui, has_clips, &[Some(SelectForward), Some(SelectBackward), Some(SelectAtPlayhead)]);
        });
        acts(ui, &[None, Some(Find)]);
    }

    fn clip_menu(&mut self, ui: &mut egui::Ui) {
        use Action::*;
        let has_sel = !self.selection.is_empty();
        acts_if(ui, !self.timeline_is_empty(), &[Some(Split)]);
        acts_if(ui, has_sel, &[Some(DuplicateClips), Some(ToggleEnabled), Some(LinkToggle)]);
        acts_if(ui, has_sel, &[Some(GroupClips), Some(UngroupClips), Some(SyncByAudio), None]); // ws:gap-group-sync
        acts_if(ui, has_sel, &[Some(Retime), Some(FreezeFrame), None]);
        menu::sub(ui, None, "Add", |ui| {
            acts(ui, &[Some(AddText), Some(AddShape), Some(AddAdjustment)]);
            acts_if(ui, has_sel, &[Some(AddMask)]);
            acts(ui, &[Some(AddSubtitle), Some(AddContainer)]);
            acts(ui, &[None, Some(AddHtmlLayer), Some(AddHtmlScene), Some(AddChatThread), Some(AddForumThread), Some(AddVideoComments), Some(ImportHtml), Some(SnapshotWeb)]); // ws:html-layer
            acts(ui, &[None, Some(AddBrowser), Some(ImportWebPage), Some(RecordMouse), Some(CursorWaypoints)]); // ws:browser-layer
            acts(ui, &[None, Some(ToneGenerator)]); // ws:parity-audio
        });
        menu::sub(ui, Some(tools::Glyph::Transition), "Transition", |ui| {
            acts_if(ui, has_sel, &[Some(AddTransition), Some(AddLastTransition), Some(AddTransitionEnd)]);
        });
        ui.separator();
        acts_if(ui, has_sel, &[Some(NestSequence), Some(UnnestClip)]);
        acts_if(ui, self.selection.len() >= 2, &[Some(MulticamCreate)]);
        acts_if(ui, tools_monitor::multicam_available(self), &[Some(MulticamAngles)]);
        acts(ui, &[None, Some(MatchFrame), Some(RevealInLibrary), None]);
        acts_if(ui, has_sel || !self.sel_transitions.is_empty(), &[Some(SaveToGallery)]);
        acts(ui, &[Some(SaveTemplate)]); // ws:animator-templates: the builder (selection, or the timeline)
        acts_if(ui, self.selection.len() == 2, &[Some(ApplyFlow)]);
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
        acts_if(ui, has_clips, &[Some(LiftInOut), Some(ExtractInOut), Some(TrimToInOut), Some(CloseGapAtPlayhead)]);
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
        acts(ui, &[None, Some(ZoomIn), Some(ZoomOut), Some(ZoomFit)]);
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
        acts_if(ui, !self.selection.is_empty(), &[Some(BakeSelection)]);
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
            let mut q: String = ui.data(|d| d.get_temp(fid)).unwrap_or_default();
            ui.add(egui::TextEdit::singleline(&mut q).hint_text("Find a panel").desired_width(160.0)).request_focus();
            ui.data_mut(|d| d.insert_temp(fid, q.clone()));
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
        if menu::check(ui, !one, "Pages", "").on_hover_text("Media, Plan, Edit, Animate, Color, Audio and Export tabs in the top bar, each with its own layout").clicked() {
            layout_ctl::set_one_window(self, false);
        }
        if menu::check(ui, one, "One Window", "").on_hover_text("One workspace with no page tabs: every panel is in Window and Ctrl+P, and stays where you dock it").clicked() {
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
            None => "ffmpeg: not found (export disabled)".into(),
        });
    }
}
