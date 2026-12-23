use super::*;
use crate::ui::menu;
use crate::ui::tools::{icon_button, named_button, named_button_w, Glyph};

// The sequence tabs live in the Timeline pane's own tab (ws:pages); view presets and the overview
// strip are in the ruler's right-click ▸ View (ws:timeline-surface).

/// "Name (key)", or just the name while the action is unbound.
fn tip(name: &str, a: Action) -> String {
    match menu::shortcut(a) {
        k if k.is_empty() => name.to_string(),
        k => format!("{name} ({k})"),
    }
}

/// `icon_button` in `named_button`'s place, for a row with no room for names.
fn unnamed_button(
    ui: &mut egui::Ui,
    pal: &crate::theme::Palette,
    id: egui::Id,
    icon: Glyph,
    _name: &str,
    tip: &str,
    on: bool,
) -> egui::Response {
    icon_button(ui, pal, id, icon, tip, on)
}

/// The toolbar's toggles by their names on the buttons, Fit's and the flag's.
const NAMES: [&str; 6] = ["Snapping", "Linked", "Close Gaps", "Follow", "Fit", "Marker"];

/// The time on screen, as the zoom menu's button says it.
fn span_text(view: (f64, f64, f32)) -> String {
    format!("{}–{}", crate::ui::duration_text(view.0), crate::ui::duration_text(view.1))
}

/// What `toolbar` takes with its names on: the toggles, the flag, the warning (`over`) and the time on screen.
fn toolbar_w(ui: &egui::Ui, view: (f64, f64, f32), over: bool) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let span = ui.painter().layout_no_wrap(span_text(view), font, egui::Color32::WHITE).size().x;
    let zoom = span + 2.0 * ui.spacing().button_padding.x + 28.0;
    NAMES.iter().map(|n| named_button_w(ui, n) + 2.0).sum::<f32>() - 2.0 + zoom + if over { 110.0 } else { 0.0 }
}

/// The Timeline toolbar's right part: Snap, Auto Close Gaps, Assistant follows the selection, the marker
/// flag, and the time on screen (`view`: from, to, the lanes' width) on the right (`tools::panel`'s tool groups lead the
/// row). Returns the Actions its buttons ask for; a set length picked from that menu goes into `zoom`.
fn toolbar(
    ui: &mut egui::Ui,
    pal: &crate::theme::Palette,
    snap: (bool, bool, bool, bool),
    zoom: &mut f32,
    view: (f64, f64, f32),
    over: Option<f64>,
) -> Vec<Action> {
    let (snap, linked, gaps, follow) = snap;
    let mut out = Vec::new();
    // (as tall as its buttons from the start, so they are level with the edit tools before them)
    let row = egui::vec2(ui.available_width(), crate::ui::tools::icon_size().y);
    ui.allocate_ui_with_layout(row, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        // (name on the button, name in the tooltip)
        let toggles = [
            ("tl_snap", Glyph::Magnet, NAMES[0], "Snapping", Action::ToggleSnap, snap),
            ("tl_linked", Glyph::Chain, NAMES[1], "Linked Selection", Action::ToggleLinkedSelection, linked),
            ("tl_gaps", Glyph::Spacer, NAMES[2], "Auto Close Gaps", Action::ToggleAutoCloseGaps, gaps),
            // ---- ws:assistant-pane ----
            ("tl_assistant", Glyph::Assistant, NAMES[3], "Assistant follows the selection", Action::ToggleAssistantFollow, follow),
        ];
        // the names (`always_show`) are the first to go when the row has no room for them and the zoom
        let button = if toolbar_w(ui, view, over.is_some()) <= ui.available_width() { named_button } else { unnamed_button };
        for (id, glyph, short, name, action, on) in toggles {
            if button(ui, pal, ui.id().with(id), glyph, short, &tip(name, action), on).clicked() {
                out.push(action);
            }
        }
        // ws:simplicity (change 223): a flag adds a marker at the playhead, the same as M
        ui.add_space(6.0);
        let mtip = tip("Add Marker", Action::AddMarker);
        if button(ui, pal, ui.id().with("tl_marker"), Glyph::Flag, NAMES[5], &mtip, false).clicked() {
            out.push(Action::AddMarker);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(4.0);
            let ztip = tip("Zoom to Fit", Action::ZoomFit);
            if button(ui, pal, ui.id().with("tl_fit"), Glyph::Maximize, NAMES[4], &ztip, false).clicked() {
                out.push(Action::ZoomFit);
            }
            // ---- ws:simplicity (change 6): what you are looking at, in plain time; click for spans.
            // The slider and +/− went: the wheel zooms, Ctrl+= / Ctrl+- still do ----
            let lanes_w = view.2;
            let mr = menu::button(ui, span_text(view), |ui| {
                if menu::row(ui, None, "Fit", &menu::shortcut(Action::ZoomFit)).clicked() {
                    out.push(Action::ZoomFit);
                }
                if menu::row(ui, None, "Selection", &menu::shortcut(Action::ZoomToSelection)).clicked() {
                    out.push(Action::ZoomToSelection);
                }
                ui.separator();
                for (label, secs) in [("5 seconds", 5.0f32), ("30 seconds", 30.0), ("2 minutes", 120.0), ("10 minutes", 600.0)] {
                    if menu::row(ui, None, label, "").clicked() {
                        *zoom = (lanes_w.max(100.0) / secs).clamp(0.5, 2000.0);
                    }
                }
            });
            mr.response.on_hover_text("The time on screen. Click to show a set length; the mouse wheel zooms.");
            // ---- ws:max-duration: the content runs past the Max length ----
            if let Some(o) = over {
                ui.add_space(6.0);
                let text = egui::RichText::new(format!("over by {}", crate::ui::length_text(o)))
                    .small()
                    .color(crate::ui::timeline::LIMIT);
                ui.label(text).on_hover_text("Past the Max length: shaded on the timeline, left out of exports");
            }
        });
    });
    out
}

pub(super) fn draw(app: &mut App, ui: &mut egui::Ui) {
    let _s = crate::perf::span("timeline_draw");
    // ---- ws:timeline-surface: one toolbar row ----
    let mut zoom = app.timeline.zoom;
    // tools-panel: the tool groups lead the row, Premiere-style (right-click / long-press a group)
    let mut acts = Vec::new();
    // (Aero's buttons are outlined: clear of the pane's edge and of the tabs above)
    let margin = if crate::theme::aero() { egui::Margin { left: 6, right: 3, top: 4, bottom: 2 } } else { egui::Margin::ZERO };
    egui::Frame::NONE.inner_margin(margin).show(ui, |ui| ui.horizontal(|ui| {
        let over = app.project.over_by();
        let (va, vb) = app.timeline.visible_span();
        let view = (va, vb, app.timeline.lanes_rect.width());
        let rest = toolbar_w(ui, view, over.is_some()) + 10.0; // (the space between them)
        let (tool, crop) = (&mut app.tools.tool, &mut app.preview.crop_mode);
        if crate::ui::tools::panel(ui, tool, crop, &mut app.settings.hidden_tools, &app.palette, rest) {
            app.settings.save();
        }
        ui.add_space(6.0);
        let s = &app.settings;
        let flags = (s.snap, s.linked_selection, s.auto_close_gaps, s.assistant_follow);
        acts = toolbar(ui, &app.palette, flags, &mut zoom, view, over);
    }));
    app.pending_actions.extend(acts);
    if zoom != app.timeline.zoom {
        // a set length zooms around the playhead while it is on screen, like Ctrl+wheel around the pointer
        let ph = app.timeline.x_at(app.playhead);
        let anchor = app.timeline.lanes_rect.x_range().contains(ph).then_some(ph);
        app.timeline.zoom_by(zoom / app.timeline.zoom, anchor);
    }
    app.timeline.show_kinds = app.settings.track_kinds();
    // ---- ws:simplicity: plain wheel zooms (Settings ▸ General), and the view keeps fitting the whole
    // project as it grows until the user zooms or scrolls by hand ----
    app.timeline.wheel_zoom = app.settings.timeline_wheel_zoom;
    app.timeline.auto_fit_tick(app.project.view_len());
    // ws:forum-ui: Settings ▸ Appearance's playhead width
    app.timeline.playhead_w = if app.settings.playhead_w > 0.0 { app.settings.playhead_w.clamp(1.0, 4.0) } else { 1.5 };
    // a Gallery card on its way over the lanes: measure the clip it would place, once per card (the hover ghost)
    if let Some(p) = egui::DragAndDrop::payload::<DragPayload>(ui.ctx()) {
        let key = format!("{p:?}");
        if key != app.timeline.drag_key {
            app.timeline.drag_len = gallery_drop_ctl::drop_len(app, &p);
            app.timeline.drag_key = key;
        }
    }
    let autocut_shown = app.pane_drawn(Pane::AutoCut);
    let animator_shown = app.pane_drawn(Pane::Animator);
    let resp = {
        let App {
            project,
            selection,
            sel_transitions,
            playhead,
            undo,
            redo,
            waveforms,
            thumbs,
            autocut,
            timeline: tl,
            settings,
            player,
            play_gate,
            palette,
            tools,
            prerender,
            library,
            ..
        } = app;
        let tool = tools.tool;
        let prerender_bar =
            if settings.movie_mode { guarded(|| prerender.segments()).unwrap_or_default() } else { vec![] };
        // ws:pro-timeline: realtime-safety segments for paint_realtime_bar (already merged by
        // export-deliver's segments_with_heavy -- no re-derivation of Clip::has_effects spans here)
        let realtime_bar = if settings.movie_mode {
            guarded(|| prerender.segments_with_heavy(&*project)).unwrap_or_default()
        } else {
            vec![]
        };
        // ws:pro-timeline: resolved active TimelineView (falls back to "everything on" if the user has
        // cleared Settings.timeline_views down to nothing)
        let fallback_view = crate::settings::TimelineView {
            name: String::new(),
            waves: true,
            thumbs: true,
            keys: true,
            clip_text: true,
            row_h: 64.0,
        };
        let view_idx = tl.view_idx.min(settings.timeline_views.len().saturating_sub(1));
        let view = settings.timeline_views.get(view_idx).unwrap_or(&fallback_view);
        // ws:timeline-trim-gestures: exactly one Library asset selected (the anchor alone counts when
        // the multi-select set is empty, e.g. straight after an import)
        let library_selected = match library.sel_ids.as_slice() {
            [one] => Some(*one),
            [] => library.selected,
            _ => None,
        };
        // labelled like `App::push_undo_labeled` (which needs `&mut self` - the fields are split here)
        let mut push = |p: &Project, label: &'static str| {
            push_undo_json(undo, redo, p.clone()); // a Snap: serialised only if read as text
            if !label.is_empty() {
                if let Some(e) = undo.last_mut() {
                    e.label = label.to_string();
                }
            }
        };
        timeline::show(
            ui,
            tl,
            timeline::TimelineCtx {
                project,
                selection,
                sel_transitions,
                playhead,
                undo: &mut push,
                waveforms,
                palette,
                snap: settings.snap,
                snap_markers: settings.snap_markers,
                linked: settings.linked_selection,
                playing: player.is_playing() || play_gate.buffering(),
                thumbs: Some(thumbs),
                // only while the Auto-cut pane is on screen: a stale overlay would keep
                // shading the timeline after the pane is hidden or a new project is opened
                keep_ranges: if autocut_shown { &autocut.overlay } else { &[] },
                prerender: &prerender_bar,
                tool,
                library_selected,
                view,
                overview: settings.overview,
                boring_thr: settings.boring_thr,
                realtime: &realtime_bar,
                views: &settings.timeline_views,
                wave_detailed: settings.timeline_waveform == "detailed",
                animator_shown,
            },
        )
    };
    // ws:source-monitor: any press on the timeline (a clip select as much as a seek) means "the
    // timeline is the transport now" - Space/JKL/I/O come back here from the Source monitor
    // (was: drop the library preview on seek).
    // ws:forum-ui: a resized track-name column is remembered
    if let Some(w) = app.timeline.header_w_done.take() {
        app.settings.timeline_header_w = w;
        app.settings.save_async();
    }
    if resp.seeked || source_pane::pressed_in(ui) {
        app.source_focus = false;
        // a Source tab stacked with the Preview gives way to it (after the draw: the tree is out)
        app.deferred_surface.push(Pane::Preview);
    }
    if resp.seeked {
        app.player.pause();
        app.player.seek(app.playhead);
    }
    // the pointer over the timeline: have the footage under it open before a click or a scrub lands
    if let Some(t) = app.timeline.hover_time {
        app.player.hint(t);
    }
    if resp.edited {
        app.after_edit();
    }
    if resp.no_room {
        app.toast("No room there");
    }
    if !resp.dropped_files.is_empty() {
        for (path, t, track) in resp.dropped_files {
            let known = app.project.assets.len();
            let ids = app.import_files(&[path]);
            let vt = track.filter(|&i| app.project.tracks[i].kind == TrackKind::Video);
            super::drops::place_dropped(app, known, &ids, t, vt, DropMode::Place);
        }
        app.after_edit();
    }
    // ws:preview-audio-only: Ctrl+Shift drops - songs with a linked visualizer, the rest placed as usual
    for (payload, t) in resp.dropped_with_visualizer {
        let ids = match payload {
            DragPayload::Asset(id) => vec![id],
            DragPayload::Assets(ids) => ids,
            DragPayload::Path(p) => super::audio_actions::import_now(app, &[p]),
            DragPayload::Paths(ps) => super::audio_actions::import_now(app, &ps),
            _ => Vec::new(),
        };
        super::audio_actions::add_media_with_visualizer(app, &ids, t);
    }
    let mut aims = resp.dropped_aims.into_iter();
    for (payload, t, track) in resp.dropped_other {
        let aim = aims.next().flatten();
        let vt = track.filter(|&i| app.project.tracks[i].kind == TrackKind::Video);
        // a Gallery card (effects, looks, transitions, templates, titles, library items, keyframe blocks):
        // wherever the timeline resolved it to - see `gallery_drop_ctl`
        if crate::ui::timeline::gallery_drop::drop_kind(&payload).is_some() {
            gallery_drop_ctl::execute(app, payload, aim);
            continue;
        }
        match payload {
            DragPayload::Sequence(id) => {
                let snap = app.project.clone();
                if app.project.insert_sequence_clip(id, t, vt).is_none() {
                    app.toast("A sequence can't contain itself");
                } else {
                    app.push_undo_labeled(snap, "Place sequence");
                    app.after_edit();
                }
            }
            // a library multi-selection: back to back in selection order (files are imported first)
            DragPayload::Assets(ids) => app.add_in_order(ids, &[], t, library::PlaceAt::Playhead, false),
            DragPayload::Paths(ps) => {
                let paths: Vec<PathBuf> = ps.iter().map(PathBuf::from).collect();
                app.add_in_order(Vec::new(), &paths, t, library::PlaceAt::Playhead, false)
            }
            _ => {}
        }
    }
    if let Some(id) = resp.open_sequence {
        app.enter_sequence(id);
    }
    if let Some((cid, pair)) = resp.replace_container {
        app.replace_container_dialog(cid, pair);
    }
    if resp.import_subtitles {
        import_subtitles(app);
    }
    app.pending_actions.extend(resp.actions);
}

/// Import Subtitles…: the one import path, for the subtitle lane's right-click and the Subtitles pane's ⋯
/// menu alike - pick an .srt/.vtt/.ass/.ssa, parse it, then replace inline (an empty project has nothing to lose)
/// or ask before replacing (Cancel keeps the existing cues and discards the import).
pub(super) fn import_subtitles(app: &mut App) {
    let exts = crate::engine::subtitles::IMPORT_EXTS;
    let Some(path) = rfd::FileDialog::new().add_filter("Subtitles", exts).pick_file() else { return };
    let cues = crate::engine::subtitles::read_file(&path).map(|t| crate::engine::subtitles::parse(&t)).unwrap_or_default();
    offer_cues(app, cues);
}

/// Imported cues land: replace inline when the project has none, else ask first (Cancel keeps the
/// existing cues). Shared with Import from Media File… (`formats_ctl`).
pub(super) fn offer_cues(app: &mut App, cues: Vec<(f64, f64, String)>) {
    if cues.is_empty() {
        app.toast("No subtitles found in that file");
    } else if app.project.subtitles.is_empty() {
        app.push_undo();
        subtitles_ui::apply_import(&mut app.project, &cues, true);
        app.after_edit();
    } else {
        let n = app.project.subtitles.len();
        confirm::ask(
            "Import subtitles",
            format!("Replace the existing {n} subtitle(s)? (Cancel keeps them and discards this import.)"),
            confirm::ConfirmAction::ReplaceSubtitles(cues),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The toolbar's buttons ask for the same Actions the tool / snap / zoom keys run.
    #[test]
    fn toolbar_buttons_push_their_actions() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts());
        let pal = crate::theme::Palette::new(true, egui::Color32::from_rgb(0, 120, 212));
        let mut zoom = 40.0;
        let t = std::cell::Cell::new(0.0);
        let mut frame = |events: Vec<egui::Event>| -> Vec<Action> {
            t.set(t.get() + 0.05);
            let mut out = Vec::new();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 100.0))),
                time: Some(t.get()),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| out = toolbar(ui, &pal, (true, true, false, true), &mut zoom, (0.0, 20.0, 600.0), None));
            });
            out
        };
        let mut click = |pos: egui::Pos2| -> Vec<Action> {
            let btn = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            t.set(t.get() + 1.0); // clicks well apart, so none merge into a double-click
            frame(vec![egui::Event::PointerMoved(pos)]);
            frame(vec![btn(true)]);
            frame(vec![btn(false)])
        };
        // 24 x 22 icon buttons, 2 pt apart, from the panel's 8 pt margin: the magnet, Linked Selection,
        // then Auto Close Gaps (the tools moved to `tools::panel`, ahead of this part of the row)
        assert_eq!(click(egui::pos2(8.0 + 12.0, 19.0)), vec![Action::ToggleSnap]);
        assert_eq!(click(egui::pos2(8.0 + 26.0 + 12.0, 19.0)), vec![Action::ToggleLinkedSelection]);
        assert_eq!(click(egui::pos2(8.0 + 52.0 + 12.0, 19.0)), vec![Action::ToggleAutoCloseGaps]);
        assert_eq!(click(egui::pos2(8.0 + 78.0 + 12.0, 19.0)), vec![Action::ToggleAssistantFollow]);
        // the marker flag, a small gap after them
        assert_eq!(click(egui::pos2(8.0 + 112.0 + 12.0, 19.0)), vec![Action::AddMarker]);
        // right-aligned from the 792 pt edge, 4 pt in: Zoom to Fit
        assert_eq!(click(egui::pos2(792.0 - 4.0 - 12.0, 19.0)), vec![Action::ZoomFit]);
    }

    /// "Keep controls visible" puts the names on the toolbar's buttons while the row has room for them; the zoom
    /// buttons stay whole on a narrow one. Off, no name is painted.
    #[test]
    fn toolbar_names_go_first_when_narrow() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts());
        let pal = crate::theme::Palette::new(true, egui::Color32::from_rgb(0, 120, 212));
        let texts = |w: f32, on: bool| -> Vec<(String, f32)> {
            crate::ui::set_always_show(on);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, 100.0))),
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    toolbar(ui, &pal, (true, true, false, true), &mut 40.0, (0.0, 20.0, 600.0), Some(1.0));
                });
            });
            crate::ui::set_always_show(false);
            let text = |cs: egui::epaint::ClippedShape| match cs.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.pos.x + t.galley.size().x)),
                _ => None,
            };
            out.shapes.into_iter().filter_map(text).collect()
        };
        let has = |t: &[(String, f32)], s: &str| t.iter().any(|(x, _)| x == s);
        let wide = texts(900.0, true);
        for name in ["Snapping", "Linked", "Close Gaps", "Follow", "Fit"] {
            assert!(has(&wide, name), "{name}: {wide:?}");
            assert!(!has(&texts(400.0, true), name), "{name} on a narrow row");
            assert!(!has(&texts(900.0, false), name), "{name} with the setting off");
        }
        // at every width in between, nothing on the left runs into the zoom on the right
        for w in (380..900).step_by(10) {
            let t = texts(w as f32, true);
            let left = t.iter().filter(|(x, _)| x == "Follow").map(|p| p.1).fold(0.0, f32::max);
            let over = t.iter().find(|(x, _)| x.starts_with("over by")).map(|(x, r)| r - x.len() as f32 * 7.0);
            assert!(over.is_none_or(|x| left < x), "{w} pt: Follow ends at {left}, the warning starts at {over:?}");
        }
    }

    /// The edit tools at the row's start say their names too while "Keep controls visible" is on and there is room
    /// for all of the row's; a narrow row keeps the toggles' names, and nothing ever runs into the zoom.
    #[test]
    fn the_edit_tools_are_named_when_there_is_room() {
        let mut app = super::super::tests::test_app("tool-names");
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts());
        let mut texts = |w: f32, on: bool| -> Vec<(String, egui::Rect)> {
            crate::ui::set_always_show(on);
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, 300.0))), ..Default::default() };
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| draw(&mut app, ui));
            });
            crate::ui::set_always_show(false);
            let text = |cs: egui::epaint::ClippedShape| match cs.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))),
                _ => None,
            };
            out.shapes.into_iter().filter_map(text).filter(|t| t.1.top() < 30.0).collect()
        };
        let at = |t: &[(String, egui::Rect)], s: &str| t.iter().find(|x| x.0 == s).map(|x| x.1);
        const TOOLS: [&str; 3] = ["Selection", "Razor", "Ripple Edit"];
        let t = texts(1264.0, true);
        let (a, b) = (at(&t, "Selection").map(|r| r.center().y), at(&t, "Snapping").map(|r| r.center().y));
        assert_eq!(a, b, "one line of buttons");
        for name in TOOLS {
            assert!(at(&texts(1264.0, true), name).is_some(), "{name}: {:?}", texts(1264.0, true));
            assert!(at(&texts(1264.0, false), name).is_none(), "{name} with the setting off");
            assert!(at(&texts(700.0, true), name).is_none(), "{name} on a narrow row");
        }
        for w in (400..1300).step_by(10) {
            let t = texts(w as f32, true);
            assert!(at(&t, "Snapping").is_some() || at(&t, "Razor").is_none(), "{w} pt: the toggles keep theirs first");
            let Some(zoom) = t.iter().find(|x| x.0.contains('–')).map(|x| x.1) else { panic!("{w} pt: {t:?}") };
            for (name, r) in t.iter().filter(|x| TOOLS.contains(&x.0.as_str()) || x.0 == "Follow") {
                assert!(r.right() < zoom.left(), "{w} pt: {name} runs into the zoom");
            }
        }
    }
}
