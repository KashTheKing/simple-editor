use super::*;

// ---- ws:canvas-handles-monitor ----
/// Where a file drop landed, from the drop point against last frame's pane rects (all one-frame-stale
/// - see `MoodboardState::content_rect`'s doc comment). The monitor is checked before the moodboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DropTarget {
    Timeline,
    Monitor,
    Moodboard,
    Library,
}

pub(super) fn drop_target(
    pos: Option<egui::Pos2>,
    timeline: egui::Rect,
    monitor: egui::Rect,
    moodboard: egui::Rect,
) -> DropTarget {
    match pos {
        Some(p) if timeline.contains(p) => DropTarget::Timeline,
        Some(p) if monitor.contains(p) => DropTarget::Monitor,
        Some(p) if moodboard.contains(p) => DropTarget::Moodboard,
        _ => DropTarget::Library,
    }
}

/// Importing files not in the Library yet (`known` = how many it held before) pushed an undo step that also
/// covers placing them. Files that were all there already pushed none, so placing them is its own step.
fn placing_is_a_step(known: usize, now: usize) -> bool {
    now <= known
}

/// `place_assets` for files just dropped and imported, as one undo step with the import.
pub(super) fn place_dropped(app: &mut App, known: usize, ids: &[Id], at: f64, track: Option<usize>, mode: DropMode) {
    let before = placing_is_a_step(known, app.project.assets.len()).then(|| app.project.clone());
    let placed = app.place_assets(ids, at, track, mode);
    if let Some(before) = before.filter(|_| !placed.is_empty()) {
        app.push_undo_labeled(before, "Place media");
    }
}

impl App {
    pub(super) fn handle_drops(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        // forum-crash: a crash in the next few seconds (the drop's first probes and decodes) names the file
        for f in &dropped {
            crate::crashguard::linger(crate::crashguard::Kind::Drag, &f.to_string_lossy(), "", 6.0);
        }
        if dropped.is_empty() || self.export.is_some() {
            return;
        }
        // drop point in window points: OS cursor (physical px) / ppp − client-area origin
        #[cfg(windows)]
        let pos = ctx.input(|i| {
            let mut p = windows::Win32::Foundation::POINT::default();
            if !unsafe { GetCursorPos(&mut p) }.as_bool() {
                return None;
            }
            let inner = i.viewport().inner_rect?;
            Some(egui::pos2(p.x as f32 / i.pixels_per_point, p.y as f32 / i.pixels_per_point) - inner.min.to_vec2())
        });
        // (macOS: the OS cursor is in points already; egui's differ by its own zoom)
        #[cfg(target_os = "macos")]
        let pos = ctx.input(|i| {
            let (x, y) = crate::mac::input::cursor()?;
            let k = i.viewport().native_pixels_per_point.unwrap_or(i.pixels_per_point) / i.pixels_per_point;
            Some(egui::pos2(x as f32 * k, y as f32 * k) - i.viewport().inner_rect?.min.to_vec2())
        });
        // ---- ws:assistant-chat ---- anything dropped on the Assistant goes into its composer
        if pos.is_some_and(|p| self.layout.rects.iter().any(|(pane, r)| *pane == Pane::Assistant && r.contains(p))) {
            super::assistant_ctl::attach_paths(self, &dropped);
            return;
        }
        // a project file: open it
        if dropped.len() == 1
            && dropped[0].extension().map(|e| e.to_string_lossy().eq_ignore_ascii_case(PROJECT_EXT)).unwrap_or(false)
        {
            let dropped0 = dropped[0].clone();
            self.confirm_discard_then(move |app| app.open_project(&dropped0));
            return;
        }
        // ---- ws:my-gallery ---- items, sounds, folders and zips dropped on the Gallery pane join your Gallery
        let over_gallery =
            pos.is_some_and(|p| self.layout.rects.iter().any(|(pane, r)| *pane == Pane::Presets && r.contains(p)));
        let gallery_file = |p: &PathBuf| {
            p.is_dir()
                || crate::engine::gallery::is_audio(p)
                || p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json") || e.eq_ignore_ascii_case("zip"))
        };
        // (ws:animator-templates: a shared template file is never media, wherever it lands)
        let is_template =
            |p: &PathBuf| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(crate::engine::templates::EXT));
        if (over_gallery && dropped.iter().all(|p| gallery_file(p) || is_template(p))) || dropped.iter().all(is_template) {
            gallery_mine::import(self, &dropped);
            if dropped.iter().any(is_template) {
                self.gallery.tab = crate::ui::gallery::GalleryTab::Templates;
                self.gallery.lib = None;
            }
            return;
        }
        // ---- ws:html-layer ---- an .html file becomes an HTML layer linked to the file
        let (pages, dropped): (Vec<PathBuf>, Vec<PathBuf>) =
            dropped.into_iter().partition(|p| super::html_ctl::is_html_file(p));
        for p in &pages {
            super::html_ctl::import_with_undo(self, p, None);
        }
        if dropped.is_empty() {
            return;
        }
        let known = self.project.assets.len();
        let ids = self.open_or_import(&dropped);
        if ids.is_empty() {
            return;
        }
        // one-frame-stale rects, like `lanes_rect` - see `MoodboardState::content_rect`'s doc comment
        match drop_target(pos, self.timeline.lanes_rect, self.preview.canvas_rect, self.moodboard.content_rect) {
            DropTarget::Timeline => {
                let p = pos.unwrap();
                let (on, z) = (self.settings.snap, self.timeline.zoom);
                let t = self.timeline.time_at(p.x).max(0.0);
                let t = crate::ui::timeline::snap_time(t, on, z, &self.project, self.playhead, &[]).max(0.0);
                let track = self.timeline.track_at(p.y, &self.project);
                // ---- ws:source-monitor ----
                // the drop-modifier table: Ctrl = Splice, Alt = Overwrite (replace edit on a clip body),
                // Shift = Place on Top, none = Place
                #[cfg(windows)]
                let mode = DropMode::from_modifiers(ctx.input(|i| i.modifiers));
                #[cfg(target_os = "macos")] // Finder is in front while it drags, so no key reaches this window
                let mode = DropMode::from_modifiers(crate::mac::input::modifiers());
                // Overwrite resolves/falls back for itself by the dropped asset's own kind (see
                // `place()`'s Overwrite branch), so it gets the raw track under the pointer even when
                // it's an audio lane - nulling it here (like Place/Splice, which expect a video-track
                // index and resolve the audio track separately) made an Alt-drop of an audio-only asset
                // always land on the first audio track instead of the one under the pointer.
                let track_arg = if mode == DropMode::Overwrite {
                    track
                } else {
                    track.filter(|&i| self.project.tracks[i].kind == TrackKind::Video)
                };
                place_dropped(self, known, &ids, t, track_arg, mode);
                self.after_edit();
            }
            // ws:canvas-handles-monitor: onto the monitor = "put it here, now" - a free video track at
            // the playhead, through the same place_assets a timeline drop uses (DropMode::Place is
            // insert_at's old plain-drop behavior, its replacement per ws:source-monitor)
            DropTarget::Monitor => {
                place_dropped(self, known, &ids, self.playhead, None, DropMode::Place);
                self.after_edit();
            }
            DropTarget::Moodboard => {
                // snapshot after the import (which already pushed its own undo step if any file was fresh -
                // same two-steps-when-fresh/one-when-not pattern as `replace_container_dialog`) so adding the
                // moodboard entries is still undoable even when every dropped file was already a known asset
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
            DropTarget::Library => {
                self.library.tab = 0;
                self.library.selected = ids.last().copied();
            }
        }
    }
}

// ---- ws:canvas-handles-monitor ----
#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Rect};

    /// A dropped file the Library already has imports without an undo step, so placing it brings its own.
    #[test]
    fn placing_known_files_is_its_own_undo_step() {
        assert!(placing_is_a_step(3, 3), "nothing imported: placing needs a step");
        assert!(!placing_is_a_step(3, 4), "the import's step covers it");
        let scratch = std::env::temp_dir().join(format!("se-drop-step-test-{}", std::process::id()));
        *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(scratch);
        let mut app = App::build(&egui::Context::default(), None, None);
        *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let a: crate::model::Asset = serde_json::from_str(
            r#"{"id":0,"path":"C:/v.mp4","kind":"Video","duration":4.0,"width":64,"height":64,"fps":30.0}"#,
        )
        .unwrap();
        app.set_project(Project::from_media(a), None);
        app.undo.clear();
        let (id, known) = (app.project.assets[0].id, app.project.assets.len());
        let clips = |app: &App| app.project.all_clips().count();
        let n = clips(&app);
        place_dropped(&mut app, known, &[id], 10.0, None, DropMode::Place);
        assert!(clips(&app) > n);
        assert_eq!(app.undo.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(), ["Place media"]);
        app.act(Action::Undo);
        assert_eq!(clips(&app), n, "one undo takes the drop back");
        place_dropped(&mut app, known, &[], 10.0, None, DropMode::Place);
        assert!(app.undo.is_empty(), "nothing placed, no step");
    }

    /// The monitor branch is `drop_target(..) == Monitor` + `place_assets(ids, playhead, None, Place)`: the
    /// target decision and the placement it makes are each checked here (no headless `App` exists to
    /// drive `handle_drops` itself - see the App-construction note in tools_registry_tests.rs).
    #[test]
    fn drop_onto_monitor_places_on_a_free_track_at_playhead() {
        let timeline = Rect::from_min_size(pos2(0.0, 300.0), vec2(800.0, 200.0));
        let monitor = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 300.0));
        let mood = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 500.0)); // stacked under both
        assert_eq!(drop_target(Some(pos2(400.0, 150.0)), timeline, monitor, mood), DropTarget::Monitor);
        assert_eq!(drop_target(Some(pos2(400.0, 350.0)), timeline, monitor, mood), DropTarget::Timeline);
        assert_eq!(drop_target(Some(pos2(400.0, 150.0)), timeline, Rect::NOTHING, mood), DropTarget::Moodboard);
        assert_eq!(drop_target(None, timeline, monitor, mood), DropTarget::Library);
        assert_eq!(drop_target(Some(pos2(900.0, 900.0)), timeline, monitor, mood), DropTarget::Library);
        // what the Monitor arm does: V1 is busy at the playhead, so the clip lands on a free video track
        let mut p = Project::from_media(crate::model::Asset {
            id: 0,
            path: "C:/x.mp4".into(),
            kind: ClipKind::Video,
            duration: 4.0,
            width: 320,
            height: 240,
            fps: 30.0,
            audio_streams: Vec::new(),
            codec: String::new(),
            folder: String::new(),
            tags: Vec::new(),
            label: 0,
            description: String::new(),
            rel_path: None,
            parent: None,
            range: None,
            effects: Vec::new(),
            html: None,
            proxy: None,
        });
        let a = p.assets[0].id;
        let playhead = 1.0;
        let ids = p.insert_asset_clips(a, playhead, None);
        let (ti, c) = p.all_clips().find(|(_, c)| c.id == ids[0]).expect("placed");
        assert_eq!(c.start, playhead, "at the playhead");
        assert_ne!(ti, 0, "V1 already holds a clip at 1.0, so a free video track took it");
        assert_eq!(p.tracks[ti].kind, TrackKind::Video);
    }
}
