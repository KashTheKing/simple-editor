use super::*;

/// `browser`: draw the Media Browser pane (its own state, the disk view) instead of the Library.
pub(super) fn draw(app: &mut App, ui: &mut egui::Ui, browser: bool) {
    let resp = {
        let App { project, settings, library, media_browser, ytdlp_available, thumbs, undo, redo, palette, .. } = app;
        let lib = if browser { media_browser } else { library };
        let mut push = |p: &Project| push_undo_json(undo, redo, p.to_json());
        // (a Mac always offers it: without yt-dlp the click asks to download it)
        let ytdlp = ytdlp_available.load(std::sync::atomic::Ordering::Relaxed) || cfg!(target_os = "macos");
        library::show(ui, lib, project, settings, Some(thumbs), palette, ytdlp, &mut push)
    };
    if resp.edited {
        app.after_edit();
    }
    if resp.settings_changed {
        app.settings.save();
    }
    if resp.import {
        app.act_import();
    }
    if resp.import_folder {
        app.act_import_folder();
    }
    if resp.show_browser {
        app.layout.reveal(Pane::MediaBrowser);
    }
    // ---- ws:source-monitor ----
    // ---- ws:library-surface ----
    // clicked in the Library: the Source monitor (Pane::Source) is the one preview - paused on the
    // first frame, or playing for a double-click. By asset id when there is one: a subclip shares its
    // parent's path, so a path alone would open the parent.
    if let Some((path, id, play)) = resp.source.clone() {
        let seek = if play { None } else { Some(0.0) };
        if !id.is_some_and(|id| app.open_asset_in_source(id, seek)) {
            app.open_in_source(path, seek);
        }
    }
    if let Some(id) = resp.add_sequence {
        let snap = app.project.to_json();
        if app.project.insert_sequence_clip(id, app.playhead, None).is_none() {
            app.toast("A sequence can't contain itself");
        } else {
            push_undo_json(&mut app.undo, &mut app.redo, snap);
            app.after_edit();
        }
    }
    if let Some(name) = resp.deleted_sequence {
        app.toast_undo(format!("Deleted sequence \"{name}\""), Action::Undo);
    }
    // ---- ws:player-metadata ----
    if let Some((ids, n)) = resp.metadata_preset.clone() {
        if let Some(p) = app.settings.metadata_presets.get(n).cloned() {
            super::music_ctl::apply_preset(app, &ids, p);
        }
    }
    if resp.metadata_settings {
        app.settings_ui.open = true;
        app.settings_ui.tab = 9;
    }
    // ---- ws:audio-visualizer ----
    if !resp.add_with_visualizer.is_empty() {
        let at = app.playhead;
        super::audio_actions::add_songs_with_visualizer(app, &resp.add_with_visualizer, at);
    }
    if !resp.add_to_timeline.is_empty() || !resp.add_paths.is_empty() {
        let at = if resp.place == library::PlaceAt::End { app.project.duration() } else { app.playhead };
        app.add_in_order(resp.add_to_timeline.clone(), &resp.add_paths, at, resp.place, resp.new_sequence);
    }
    if !resp.open_paths.is_empty() {
        let ids = app.open_or_import(&resp.open_paths);
        if !ids.is_empty() {
            app.library.selected = ids.last().copied();
            app.library.tab = 0;
        }
    }
    // linked bins: a file made an asset from its menu, and Convert to regular bin
    if !resp.import_paths.is_empty() {
        let ids = app.import_files(&resp.import_paths);
        if !ids.is_empty() {
            app.library.selected = ids.last().copied();
        }
    }
    if let Some(bin) = resp.convert_bin {
        app.convert_linked_bin(&bin);
    }
    if !resp.remove.is_empty() {
        app.push_undo();
        let n = resp.remove.len();
        for id in resp.remove {
            app.project.remove_asset(id);
        }
        app.after_edit();
        let s = if n == 1 { "" } else { "s" };
        app.toast_undo(format!("Removed {n} asset{s}"), Action::Undo);
    }
    // ---- ws:forgiveness ----
    // "Clear recent" now goes through confirm::ask(ConfirmAction::ClearRecent) -> App::resolve_confirm
    // directly (library.rs), not this response field - the old clear_recent bool/recent_clear() fn
    // were deleted as dead code once that landed.
    if let Some(n) = resp.removed_unused {
        let s = if n == 1 { "" } else { "s" };
        app.toast_undo(format!("Removed {n} unused asset{s}"), Action::Undo);
    }
    for (id, ext) in resp.convert {
        app.start_asset_convert(id, &ext);
    }
    if let Some(ids) = resp.montage {
        make_montage(app, &ids); // ws:parity-editing
    }
    if let Some((ids, ext)) = resp.batch_export {
        batch_export::start(app, &ids, &ext); // ws:parity-editing
    }
    for (id, mode) in resp.proxy_mode {
        if let Some(a) = app.project.asset_mut(id) {
            a.proxy = mode;
            crate::media::proxy::retry(&a.path);
        }
        app.proxy_scan_at = None;
    }
    if !resp.regen_proxy.is_empty() {
        // decoders hold the proxy files open on Windows: release them before deleting
        app.player.set_proxies(std::collections::HashMap::new());
        app.player.release_files();
        if let Some(s) = app.source.as_mut() {
            s.player.set_proxies(std::collections::HashMap::new());
            s.player.release_files();
        }
        for src in resp.regen_proxy {
            crate::media::proxy::retry(&src);
            // ws:html-layer: an alpha source lower than the proxy height has its proxy at its own height
            let h = app.settings.proxy_height;
            let h = app.project.assets.iter().find(|a| a.path == src).map_or(h, |a| crate::media::proxy::height_for(a, h));
            let _ = std::fs::remove_file(crate::media::proxy::proxy_path(&src, h));
        }
        app.proxy_map.clear();
        crate::media::proxy::set_ready(Vec::new()); // regen: nothing is proxied right now
        app.proxy_scan_at = None; // rebuild + re-push on the next update
    }
    if let Some(id) = resp.convert_dialog {
        app.convert_dialog = Some((id, "mp4".into()));
    }
    if let Some(p) = resp.compress.and_then(|id| app.project.asset(id)).map(|a| a.path.clone()) {
        app.compress = Some(Compress::new(PathBuf::from(p), app.settings.crf));
    }
    if let Some(id) = resp.open_sequence {
        app.enter_sequence(id);
    }
    if resp.import_url {
        app.url_dialog = Some((String::new(), false));
    }
    if resp.find_reference {
        app.surface(Pane::References); // feat/reference-clips
    }
    // ---- ws:parity-formats ----
    if let Some(kind) = resp.generate {
        if !app.ffmpeg_missing() {
            let p = &app.project;
            let spec = crate::engine::synth::GenSpec::new(kind, p.width, p.height, p.fps);
            formats_ctl::start_generate(app, spec);
            app.toast(format!("Generating {}…", kind.label()));
        }
    }
    for name in resp.place_template {
        app.place_template(&name, app.playhead);
    }
    // Recent tab, reusable sections: an effect / saved preset / node graph goes onto the
    // selection (a clip rendering from a graph ignores its linear stack, so it is skipped).
    if let Some(kind) = resp.add_effect {
        let targets: Vec<Id> = app
            .selection
            .iter()
            .copied()
            .filter(|&id| app.project.clip(id).is_some_and(|c| c.is_visual() && !c.uses_graph()))
            .collect();
        if targets.is_empty() {
            app.toast("Select a clip first");
        } else {
            app.push_undo();
            for id in targets {
                if let Some(c) = app.project.clip_mut(id) {
                    c.effects.push(Effect::new(kind));
                }
            }
            app.after_edit();
        }
    }
    if let Some(i) = resp.apply_preset {
        app.apply_effect_preset(i);
    }
    if let Some(from) = resp.copy_graph {
        let graph = app.project.clip(from).and_then(|c| c.graph.clone());
        let targets: Vec<Id> = app
            .selection
            .iter()
            .copied()
            .filter(|&id| id != from && app.project.clip(id).is_some_and(|c| c.is_visual()))
            .collect();
        match graph {
            Some(g) if !targets.is_empty() => {
                app.push_undo();
                for id in targets {
                    if let Some(c) = app.project.clip_mut(id) {
                        c.graph = Some(g.clone());
                    }
                }
                app.after_edit();
            }
            _ => app.toast("Select another clip to copy this node graph onto"),
        }
    }
    // ---- ws:forum-ui ----
    if let Some(id) = resp.replace_media {
        if let Some(path) = rfd::FileDialog::new().set_title("Replace media").pick_file() {
            let args = serde_json::json!({"id": id, "path": path.to_string_lossy()});
            match app.run_tool_undoable("media.replace", &args) {
                Ok(_) => {
                    app.offline_scan_at = None;
                    app.toast("Media replaced; the clips keep their cuts");
                }
                Err(e) => app.toast(format!("Replace media: {e}")),
            }
        }
    }
    // ---- ws:media-library ----
    if !resp.relink.is_empty() {
        if let Some(dir) = rfd::FileDialog::new().set_title("Relink media: pick the folder").pick_folder() {
            media_sync::start_relink(app, &resp.relink, &dir);
        }
    }
    // ---- ws:parity-io ----
    if let Some(id) = resp.properties {
        io_ctl::open_props_for_asset(app, id);
    }
}

impl App {
    /// Library items onto the timeline back to back in the given order - `ids`, then `paths` imported
    /// first - at `at` (Insert / Overwrite edits for those verbs), or into a new sequence it opens.
    pub(super) fn add_in_order(
        &mut self,
        mut ids: Vec<Id>,
        paths: &[PathBuf],
        at: f64,
        place: library::PlaceAt,
        new_seq: bool,
    ) {
        if !paths.is_empty() {
            ids.extend(self.import_files(paths));
        }
        if ids.is_empty() {
            return;
        }
        self.push_undo();
        let at = if new_seq {
            let n = self.project.sequences.len() + 1;
            let (w, h, fps) = (self.project.width, self.project.height, self.project.fps);
            let id = self.project.new_sequence(format!("Sequence {n}"), w, h, fps);
            self.enter_sequence(id);
            0.0
        } else {
            at
        };
        let mode = match place {
            library::PlaceAt::Insert => DropMode::Splice,
            library::PlaceAt::Overwrite => DropMode::Overwrite,
            _ => DropMode::Place,
        };
        self.place_assets(&ids, at, None, mode);
        self.after_edit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// New Subclip must push its undo snapshot BEFORE mutating, so one Ctrl+Z restores the exact
    /// pre-subclip project. `App::new_subclips` needs a live `App` (none is buildable headlessly -
    /// see tools_registry_tests.rs), so this pins both halves separately: the project-level round
    /// trip through the same `Project::add_subclip` + JSON snapshot the method uses, and the method's
    /// own source order (push before the first `add_subclip`, never after).
    #[test]
    fn new_subclip_undo_restores_pre_subclip_project() {
        let mut p = Project::new();
        let a = p.add_asset(crate::engine::import::placeholder("C:/x.mp4"));
        p.asset_mut(a).unwrap().duration = 8.0;
        p.in_point = Some(1.0);
        p.out_point = Some(3.0);
        let before = p.to_json();
        let sub = p.add_subclip(a, 1.0, 3.0, Some("x".into())).unwrap();
        assert_ne!(p.to_json(), before);
        assert_eq!(p.asset(sub).unwrap().range, Some((1.0, 3.0)));
        // Ctrl+Z = restore the snapshot taken before the subclip existed
        let restored = Project::from_json(&before).unwrap();
        assert_eq!(restored.to_json(), before);
        assert!(restored.asset(sub).is_none() && restored.assets.len() == 1);

        let src = include_str!("media_sync.rs");
        let start = src.find("pub(crate) fn new_subclips").expect("new_subclips exists");
        let body = &src[start..start + src[start..].find("\n    }\n").unwrap()];
        let push = body.find("push_undo_labeled").expect("pushes a labelled undo");
        let add = body.find("add_subclip(").expect("adds subclips");
        assert!(push < add, "the undo snapshot must be pushed BEFORE the first subclip is added");
        assert_eq!(body.matches("push_undo").count(), 1, "exactly one undo step for the whole batch");
    }
}

// ---- ws:parity-editing ----
/// Library ▸ Make Montage: the first song in the selection plays under the rest. One undo step.
fn make_montage(app: &mut App, ids: &[Id]) {
    let music = ids.iter().copied().find(|&id| app.project.asset(id).is_some_and(|a| !a.has_video() && a.kind == ClipKind::Audio));
    let o = crate::model::ops::montage::MontageOpts { at: app.project.duration(), music, ..Default::default() };
    if crate::model::ops::montage::montage_plan(&app.project, ids, &o).is_empty() {
        app.toast("Select photos or video clips to make a montage");
        return;
    }
    app.push_undo();
    let made = app.project.make_montage(ids, &o);
    app.after_edit();
    app.selection = made;
    app.toast_undo("Montage added at the end of the timeline", Action::Undo);
}
