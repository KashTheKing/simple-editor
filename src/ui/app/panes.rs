use super::*;

impl App {
    pub(super) fn draw_pane(&mut self, ui: &mut egui::Ui, pane: Pane) {
        if self.failed_panes.contains(&pane) {
            ui.weak(format!("{} hit an error and is off until Simple Editor is restarted.", pane.title()));
            return;
        }
        self.panes_drawing.push(pane);
        let t = Instant::now();
        let ok = guarded(|| self.draw_pane_inner(ui, pane)).is_some();
        if crate::perf::frame_trace_on().is_some() {
            crate::perf::frame_trace(format!("{pane:?}"), t); // ws:page-switch-freeze
        }
        if !ok {
            self.failed_panes.push(pane);
            error_popup(self);
        }
    }

    /// Was `pane` on screen last frame? Panels act only while they are (`App.panes_shown`).
    pub(crate) fn pane_drawn(&self, pane: Pane) -> bool {
        self.panes_shown.contains(&pane)
    }

    pub(super) fn draw_pane_inner(&mut self, ui: &mut egui::Ui, pane: Pane) {
        // ---- ws:registries-schema-hooks ----
        // A new Pane gets its own PANE_DRAWERS entry instead of an arm in this match (which every
        // wave-2+ workstream would otherwise share). Nothing is registered yet, so this is a no-op.
        for f in PANE_DRAWERS {
            if f(self, ui, pane) {
                return;
            }
        }
        match pane {
            Pane::Preview => preview_pane::draw(self, ui),
            Pane::Timeline => timeline_pane::draw(self, ui),
            Pane::Library => library_pane::draw(self, ui, false),
            Pane::MediaBrowser => library_pane::draw(self, ui, true),
            Pane::Inspector => {
                // ws:simplicity (change 202): with nothing selected the Inspector gets out of the way - a
                // calm empty state, not a wall of project fields. Project settings are one click away.
                let nothing = self.selection.is_empty() && self.sel_transitions.is_empty();
                let show_project_id = egui::Id::new("inspector_show_project");
                let show_project = ui.data(|d| d.get_temp::<bool>(show_project_id)).unwrap_or(false);
                if self.settings.inspector_auto && nothing && !show_project {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.label(egui::RichText::new("Nothing selected").size(18.0).strong());
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new("Click a clip to change it here.").weak());
                        ui.add_space(12.0);
                        let b = egui::Button::new(egui::RichText::new("Project settings").size(14.0)).min_size(egui::vec2(160.0, 30.0));
                        if ui.add(b).on_hover_text("Size, frame rate, length and colour of the whole project").clicked() {
                            ui.data_mut(|d| d.insert_temp(show_project_id, true));
                        }
                    });
                    return;
                }
                if !nothing && show_project {
                    ui.data_mut(|d| d.insert_temp(show_project_id, false));
                }
                if self.settings.inspector_auto && nothing && show_project {
                    if ui.button("← Back").on_hover_text("Hide the project settings").clicked() {
                        ui.data_mut(|d| d.insert_temp(show_project_id, false));
                    }
                }
                let changed = {
                    let App {
                        project, selection, sel_transitions, playhead, undo, redo, fonts, palette, settings, ..
                    } = self;
                    let mut push = |p: &Project| push_undo_json(undo, redo, p.to_json());
                    let mut changed = false;
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        changed = inspector::show(
                            ui,
                            project,
                            selection,
                            sel_transitions,
                            *playhead,
                            fonts,
                            palette,
                            settings,
                            &mut push,
                        );
                    });
                    changed
                };
                if changed {
                    self.after_edit();
                }
                if let Some(a) = inspector::take_pending_action() {
                    self.pending_actions.push(a);
                }
                if crate::ui::effects_ui::take_open_effects() {
                    super::tools_gallery::open_tab(self, crate::ui::gallery::GalleryTab::Effects);
                }
                // a keyframe menu's Previous / Next key
                if let Some(t) = inspector::take_pending_seek() {
                    self.player.pause();
                    self.seek(t);
                }
                // the Effects section's stack (effects_ui::stack): an effect's own mask, a shader's GLSL
                if let Some((id, i)) = inspector::take_effect_mask() {
                    // ponytail: the viewport's mask tool edits clip.mask, not the effect's own mask -
                    // targeting an effect index is a preview.rs change, not an app one.
                    let shape = self
                        .project
                        .clip(id)
                        .and_then(|c| c.effects.get(i))
                        .and_then(|fx| fx.mask.as_ref())
                        .map(|m| m.shape)
                        .unwrap_or(MaskShape::Ellipse);
                    // ws:pages: no page shows the Tools pane any more - the viewer paints the mask tool
                    self.tools.tool = Tool::Mask(shape);
                }
                if let Some((id, i)) = inspector::take_save_effect() {
                    self.selection = vec![id];
                    gallery_mine::open_dialog(self, Some(gallery_mine::Save::Effect(Some(i))));
                }
                if let Some((id, i)) = inspector::take_edit_shader() {
                    let src = self
                        .project
                        .clip(id)
                        .and_then(|c| c.effects.get(i))
                        .filter(|fx| fx.kind == EffectKind::Shader)
                        .map(|fx| fx.shader.clone());
                    if let Some(src) = src {
                        self.shader_ui.edit(id, i, &src);
                        // a source the renderer already rejected opens with its log, not blank
                        let known = self.gpu.as_ref().and_then(|g| g.shader_error(&src));
                        self.shader_ui.error = known.unwrap_or_default().to_string();
                    }
                }
            }
            Pane::Curves => {
                let resp = {
                    let App { project, selection, playhead, undo, redo, curves: st, palette, mixer, .. } = self;
                    let bus = mixer.selected_bus;
                    let mut push = |p: &Project| push_undo_json(undo, redo, p.to_json());
                    curves::show(ui, st, project, selection, bus, playhead, palette, &mut push)
                };
                if resp.seeked {
                    self.player.pause();
                    self.player.seek(self.playhead);
                }
                if resp.edited {
                    self.after_edit();
                }
            }
            Pane::Subtitles => {
                let resp = {
                    let App { project, playhead, selection, undo, redo, subtitles_ui: st, fonts, palette, .. } = self;
                    let mut push = |p: &Project| push_undo_json(undo, redo, p.to_json());
                    subtitles_ui::show(ui, st, project, playhead, selection, fonts, palette, &mut push)
                };
                if resp.seeked {
                    self.player.seek(self.playhead);
                    if resp.play {
                        self.play_gated(1.0);
                    } else {
                        self.player.pause();
                    }
                }
                if resp.open_folder {
                    self.open_subtitle_folder();
                }
                if resp.edited {
                    self.after_edit();
                }
                // ---- ws:forgiveness ----
                if resp.cleared_subtitles {
                    self.toast_undo("Cleared subtitles", Action::Undo);
                }
                if resp.import {
                    timeline_pane::import_subtitles(self);
                }
                // ---- ws:parity-formats ----
                if resp.import_media {
                    formats_ctl::extract_dialog(self);
                }
                if resp.embed {
                    formats_ctl::embed_dialog(self);
                }
                // ws:panels-multiscreen
                if resp.open_transcript {
                    transcript_pane::open(self, None, false);
                }
            }
            Pane::Planner => {
                let resp = {
                    let App { project, undo, redo, planner: st, thumbs, palette, .. } = self;
                    let mut push = |p: &Project| push_undo_json(undo, redo, p.to_json());
                    planner::show(ui, st, project, thumbs, palette, &mut push)
                };
                if !resp.add_to_timeline.is_empty() {
                    self.push_undo();
                    self.place_assets(&resp.add_to_timeline, self.playhead, None, DropMode::Place);
                    self.after_edit();
                }
                if resp.edited {
                    self.after_edit();
                }
            }
            Pane::Moodboard => {
                let resp = {
                    let App { project, undo, redo, moodboard: st, thumbs, palette, .. } = self;
                    let mut push = |p: &Project| push_undo_json(undo, redo, p.to_json());
                    moodboard_ui::show(ui, st, project, thumbs, palette, &mut push)
                };
                if !resp.add_to_timeline.is_empty() {
                    self.push_undo();
                    self.place_assets(&resp.add_to_timeline, self.playhead, None, DropMode::Place);
                    self.after_edit();
                }
                // Import button / dragged-in linked-folder files: import, then board them - same
                // two-steps-when-fresh/one-when-not undo shape as the OS-file-drop path in handle_drops
                if !resp.import_paths.is_empty() {
                    let ids = self.import_files(&resp.import_paths);
                    let snap = self.project.to_json();
                    let mut changed = false;
                    for &id in &ids {
                        changed |= moodboard_ui::moodboard_add(&mut self.project, id);
                    }
                    if changed {
                        push_undo_json(&mut self.undo, &mut self.redo, snap);
                        self.after_edit();
                    }
                }
                if resp.edited {
                    self.after_edit();
                }
            }
            Pane::History => {
                // deleting entries mutates the undo stack directly, not the project - no undo/push_undo
                // of its own (history bookkeeping isn't itself a project edit).
                let resp = {
                    let App { history, undo, project, .. } = self;
                    history_ui::show(ui, history, undo, project)
                };
                // ---- ws:forgiveness ----
                if let Some(i) = resp.restore {
                    let live = self.project.to_json();
                    if let Some((before, restored)) = history_ui::restore_at(&self.undo, i, &live) {
                        self.project = restored;
                        self.push_undo_labeled(before, "Restore history entry");
                        self.after_edit();
                    }
                }
            }
            Pane::AutoCut => {
                let (changed, marked) = {
                    let App { project, selection, undo, redo, autocut: st, waveforms, settings, palette, .. } = self;
                    let mut push = |p: &Project| push_undo_json(undo, redo, p.to_json());
                    autocut_ui::show(ui, st, project, selection, waveforms, settings, palette, &mut push)
                };
                // ---- ws:audio-analysis ----
                // Every marker this pane creates (silence "Mark instead", Detect Beats, Scene cuts'
                // "Mark instead") fires marker_added exactly once per id - same shared fn the
                // Action/MCP-tool entry points use, so this never drifts from them.
                self.fire_markers_added(&marked);
                if changed {
                    self.after_edit();
                }
            }
            Pane::Tracking => {
                let backend = self.backend();
                let changed = {
                    let App { project, selection, undo, redo, tracking: st, palette, .. } = self;
                    let mut push = |p: &Project| push_undo_json(undo, redo, p.to_json());
                    tracking_ui::show(ui, st, project, selection, backend, palette, &mut push)
                };
                if changed {
                    self.after_edit();
                }
            }
            // ---- ws:viewer-surface ----
            // out of `Pane::ALL` and dropped from stored layouts on load: nothing opens it any more
            Pane::Tools => {
                ui.weak("The tools are on the Preview's left edge now.");
            }
            Pane::Nodes => {
                let resp = {
                    let App { project, selection, playhead, undo, redo, nodes: st, palette, .. } = self;
                    let mut push = |p: &Project| push_undo_json(undo, redo, p.to_json());
                    nodes::show(ui, st, project, selection, *playhead, palette, &mut push)
                };
                if resp.edited {
                    self.after_edit();
                }
            }
            Pane::Mixer => {
                let changed = {
                    let App { project, selection, playhead, mixer: st, buses, palette, undo, redo, .. } = self;
                    let mut push = |p: &Project| push_undo_json(undo, redo, p.to_json());
                    mixer_ui::show(ui, st, project, selection, buses, *playhead, palette, &mut push)
                };
                if changed {
                    self.after_edit();
                }
            }
            Pane::Markers => {
                let resp = {
                    let App { project, selection, playhead, markers: st, palette, undo, redo, .. } = self;
                    let mut push = |p: &Project| push_undo_json(undo, redo, p.to_json());
                    markers_ui::show(ui, st, project, selection, *playhead, palette, &mut push)
                };
                if let Some(t) = resp.seek {
                    self.player.pause();
                    self.seek(t);
                }
                if resp.edited {
                    self.after_edit();
                }
            }
            // ---- ws:registries-schema-hooks ----
            // Source / Jobs / the Gallery (Presets) / Scopes / Export are PANE_DRAWERS entries (tried
            // above); this only shows if one of them is ever unregistered.
            _ => {
                ui.weak(format!("{} isn't wired up yet.", pane.title()));
            }
        }
    }

    /// Hand the saved curve/motion presets (built-ins first) to the curve editor. Called on start and
    /// whenever the lists change - never per frame.
    pub(super) fn refresh_presets(&self) {
        curves::set_available_presets(self.settings.curve_presets.clone());
        let motions: Vec<crate::settings::MotionPreset> = crate::engine::presets::builtin_motions()
            .into_iter()
            .chain(self.settings.motion_presets.iter().cloned())
            .collect();
        curves::set_available_motions(motions);
    }
}

// ---- ws:forgiveness ----
#[cfg(test)]
mod tests {
    /// Structural (source-scan): this crate has no headless App-construction path anywhere (see
    /// tools_registry_tests.rs's doc comment for why), so - the same technique files.rs's own
    /// App-level tests already use - this checks both wiring sites directly instead of driving a
    /// live App through the Library and Subtitles panes.
    #[test]
    fn panes_wires_toast_undo_for_library_and_subtitles() {
        let subtitles_src = include_str!("panes.rs");
        let start = subtitles_src.find("if resp.cleared_subtitles {").expect("the cleared_subtitles arm must exist");
        let after = &subtitles_src[start..];
        let end = after.find("\n                }").expect("the arm must close");
        let body = &after[..end];
        assert_eq!(body.matches("self.toast_undo(").count(), 1, "cleared_subtitles must toast exactly one Undo");
        assert!(body.contains("Action::Undo"));

        let library_src = include_str!("library_pane.rs");
        let start =
            library_src.find("if let Some(n) = resp.removed_unused {").expect("the removed_unused arm must exist");
        let after = &library_src[start..];
        let end = after.find("\n    }").expect("the arm must close");
        let body = &after[..end];
        assert_eq!(body.matches("app.toast_undo(").count(), 1, "removed_unused must toast exactly one Undo");
        assert!(body.contains("Action::Undo"));
    }

    /// Structural, same reason as above: Space/JKL reach the Source monitor only while it was drawn
    /// last frame, and the pane going off screen hands transport focus back to the timeline.
    #[test]
    fn source_transport_needs_the_pane_on_screen() {
        let src = include_str!("source_pane.rs");
        let body = &src[src.find("fn source_active").expect("source_active exists")..];
        let body = &body[..body.find("\n    }").expect("the fn closes")];
        assert!(body.contains("self.pane_drawn(Pane::Source)"), "a hidden Source tab must not take the keys");
        let update = include_str!("mod.rs");
        assert!(update.contains("if source_was && !self.pane_drawn(Pane::Source) {"));
        let draw = include_str!("panes.rs");
        assert!(draw.contains("self.panes_drawing.push(pane);"), "draw_pane records what it drew");
    }
}

// ---- ws:page-switch-freeze ----
/// The UI's context, for background probes to repaint it when they land (`wake_ui`).
static UI_CTX: std::sync::OnceLock<egui::Context> = std::sync::OnceLock::new();
pub(super) fn wake_ui() {
    if let Some(c) = UI_CTX.get() {
        c.request_repaint();
    }
}
/// First frame: start the slow child-process probes in the background, so the first visit to the Audio
/// page (Voiceover: the microphone list) or the Export page (the encoder list) finds them ready.
pub(super) fn warm_probes(ctx: &egui::Context) {
    let _ = UI_CTX.set(ctx.clone());
    if cfg!(test) {
        return; // headless tests never spawn ffmpeg for a pane they don't draw
    }
    let _ = crate::engine::capture::audio_devices_nonblocking(wake_ui);
    let _ = export::encoders_nonblocking(wake_ui);
}

/// "Simple Editor encountered an error and these features will not work in this session until the
/// program is restarted: Inspector, Animator".
fn error_text(app: &App) -> String {
    let names: Vec<&str> = app.failed_panes.iter().map(|p| p.title()).collect();
    format!(
        "Simple Editor encountered an error and these features will not work in this session until the program is restarted: {}",
        names.join(", ")
    )
}

/// The popup a pane's failure brings up (and the warning icon's click brings back).
fn error_popup(app: &App) {
    let ok: Box<dyn FnOnce(&mut App)> = Box::new(|_| {});
    crate::ui::confirm::ask_many("Something went wrong", error_text(app), vec![("OK", "", ok)]);
}

/// The title bar's warning icon, right of the tool buttons, while a pane is off: hover lists them, a click
/// shows the popup again.
pub(super) fn error_icon(app: &mut App, ui: &mut egui::Ui) {
    if app.failed_panes.is_empty() {
        return;
    }
    let tip = error_text(app);
    let r = crate::ui::titlebar::icon_button(ui, &app.palette, egui::Id::new("pane_error_icon"), crate::ui::tools::Glyph::Warning, &tip);
    // the warning colour over the icon, so it reads as a problem
    let c = ui.visuals().warn_fg_color;
    ui.painter().rect_stroke(r.rect.shrink(3.0), 4.0, egui::Stroke::new(1.5, c), egui::StrokeKind::Inside);
    if r.clicked() {
        error_popup(app);
    }
}
