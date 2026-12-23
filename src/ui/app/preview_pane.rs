use super::*;
// ---- ws:pro-monitor ----
use super::tools_monitor;

pub(super) fn draw(app: &mut App, ui: &mut egui::Ui) {
    // ws:source-monitor: the library-preview override that used to gate this block (`if
    // app.lib_preview.is_some() { draw_lib_preview } else { .. }`) is gone - Pane::Source owns the
    // source player now. The block itself is left un-dedented so canvas-handles-monitor's concurrent
    // edits to this file merge cleanly. A press on the program monitor hands transport focus
    // (Space/JKL/I/O) back to the timeline, exactly like a press on the timeline itself.
    if source_pane::pressed_in(ui) {
        app.source_focus = false;
        // a Source playing in a hidden tab stops when the Preview is clicked
        if !app.pane_drawn(Pane::Source) {
            if let Some(s) = app.source.as_mut() {
                s.player.pause();
            }
        }
    }
    // ---- ws:viewer-surface ----
    // the rail's options strip holds the Draw tool's Record button (#87's playback path)
    let recording = app.tools.recording;
    {
        let frame = app.pending_frame.take();
        let proxy_busy = app.proxy_job.as_ref().map(|(_, _, p)| p.fraction());
        // ---- ws:pro-monitor ----
        // Computed against the whole `App` before the field-destructure below (which borrows `monitor`/
        // `gpu` disjointly) - both need methods (`monitor::trim_frames`, `GpuRenderer::stats`), not just
        // a field, so they can't live inside that destructure without re-borrowing all of `app`.
        let trim_frames = super::monitor::trim_frames(app);
        let trim_frames = match trim_frames {
            (Some(o), Some(i)) => Some((o, i)),
            _ => None,
        };
        let stats = app.gpu.as_ref().and_then(|g| g.stats());
        let pick_mode = app.monitor.pick_armed.map(|(_, t)| t);
        // ws:animator: the onion skin ghosts the selected layer's own picture (a still's image, a video's frame
        // at the playhead), loaded off the UI thread by the thumbnail cache - nothing renders on the way
        let ghost = (crate::ui::animator::onion() > 0 && !app.player.is_playing())
            .then(|| {
                let c = app.selection.iter().find_map(|&id| {
                    app.project.clip(id).filter(|c| c.is_visual() && c.enabled && c.contains(app.playhead))
                })?;
                let a = app.project.asset(c.asset).filter(|a| a.has_video())?;
                app.thumbs.texture(ui.ctx(), &a.path, c.src_time(app.playhead), 360)
            })
            .flatten();
        crate::ui::animator::set_onion_tex(ghost);
        let tracker = app.tracking.preview_box().filter(|_| app.pane_drawn(Pane::Tracking));
        let resp = {
            let App {
                project,
                selection,
                playhead,
                undo,
                redo,
                preview: pv,
                player,
                play_gate,
                palette,
                fullscreen,
                tools,
                settings,
                prerender,
                gpu_tex,
                // ---- ws:canvas-handles-monitor ----
                alt_render,
                export,
                thumbs,
                ..
            } = app;
            let mut push = |p: &Project| push_undo_json(undo, redo, p.to_json());
            // only while movie mode is on: progress() walks the requested ranges
            let done =
                settings.movie_mode.then(|| guarded(|| prerender.progress()).unwrap_or(1.0)).filter(|&p| p < 1.0);
            preview::show(
                ui,
                pv,
                preview::PreviewCtx {
                    project,
                    selection,
                    playhead: *playhead,
                    playing: player.is_playing() || play_gate.buffering(),
                    fullscreen: *fullscreen,
                    palette,
                    undo: &mut push,
                    frame,
                    gpu_texture: *gpu_tex,
                    tools,
                    rail: !settings.tool_rail_hidden,
                    quality: settings.preview_quality,
                    movie_mode: settings.movie_mode,
                    prerender: done,
                    buffering: player.is_buffering() || play_gate.buffering(),
                    buffer_note: play_gate.note(), // ws:play-gate
                    proxy: proxy_busy,
                    tracker,
                    settings: &*settings,
                    // ---- ws:canvas-handles-monitor ----
                    canvas_snap: settings.canvas_snap,
                    // an export is served on this thread: the monitor keeps the live frame meanwhile
                    // (`monitor::tick` starts nothing either)
                    alt_texture: export.is_none().then(|| alt_render.texture()).flatten(),
                    use_proxies: settings.use_proxies,
                    dropped: player.dropped_frames(),
                    rate: if play_gate.buffering() { play_gate.rate() } else { player.rate() },
                    looping: player.loop_range().is_some(),
                    thumbs: Some(thumbs),
                    // ---- ws:pro-monitor ----
                    trim_frames: trim_frames.clone(),
                    pick_mode,
                    stats,
                },
            )
        };
        // ---- ws:addon-sam2 ---- Object Mask's click mode: the live mask, its points and controls on top
        super::object_mask_ctl::overlay(app, ui);
        // ---- ws:audio-visualizer ---- a stretch with only sound: the "now playing" card over the frame
        // (ws:preview-audio-only: Audio Only paints the mix's visualizer over the whole canvas instead)
        if app.project.audio_only_preview {
            super::audio_only::paint(app, ui);
        } else if let Some(aid) = crate::ui::audio_card::audio_only_at(&app.project, app.playhead) {
            let path = app.project.clip(aid).and_then(|c| app.project.asset(c.asset)).map(|a| a.path.clone());
            if let Some(path) = path {
                let aspect = app.project.width.max(1) as f32 / app.project.height.max(1) as f32;
                let lb = preview::letterbox(app.preview.canvas_rect, aspect, ui.pixels_per_point());
                if lb.is_positive() {
                    let cover = app
                        .thumbs
                        .texture(ui.ctx(), &path, 0.0, (lb.height() * ui.pixels_per_point()) as u32)
                        .or_else(|| crate::ui::audio_card::cover(ui.ctx(), &path));
                    let title = crate::ui::audio_card::title(ui.ctx(), &path);
                    crate::ui::audio_card::paint(ui, lb, cover, &title);
                }
            }
        }
        // ---- ws:pro-monitor ----
        // `pick_armed` is only consumed on an actual click (`resp.picked` is `Some`) - armed once by the
        // Color panel's Eyedropper button, it must survive every frame the user hasn't clicked yet
        // (moving the mouse from the panel to the canvas takes more than one frame). Checking
        // `resp.picked` first, THEN `.take()`-ing, keeps it armed across every frame nothing was clicked.
        if let Some(rgb) = resp.picked {
            if let Some((id, target)) = app.monitor.pick_armed.take() {
                let before = app.project.to_json();
                match tools_monitor::write_picked_color(app, id, target, rgb) {
                    Ok(()) => {
                        app.push_undo_labeled(before, "Eyedropper");
                        app.after_edit();
                    }
                    Err(e) => app.toast(e),
                }
            }
        }
        auto_res(app);
        crate::playback::set_audio_delay_ms(app.settings.audio_delay_ms); // an atomic store: cheap each frame
        let (cw, ch) = preview_canvas(resp.canvas, effective_quality(app));
        app.player.set_canvas(cw, ch, app.settings.preview_max_width);
        // same clamp the player applies, so the GPU renders at the aspect the player decodes at
        app.canvas = clamp_canvas(cw, ch, app.settings.preview_max_width);
        if let Some(t) = resp.seek {
            app.seek(t);
        }
        bar_transport(app, resp.set_rate, resp.reverse, resp.toggle_loop);
        if let Some(m) = resp.mark {
            drag_mark(app, m);
        }
        follow_inout_loop(app);
        app.pending_actions.extend(resp.actions);
        if let Some(q) = resp.set_quality {
            app.settings.preview_quality = q;
            app.settings.save();
        }
        if resp.set_movie_mode.is_some() {
            // the action toggles the setting and starts / clears the pre-render
            app.pending_actions.push(Action::MovieMode);
        }
        if let Some((x, y)) = resp.set_tracker {
            (app.tracking.cx, app.tracking.cy) = (x, y);
        }
        match resp.set_guide {
            Some(crate::ui::social::Set::Open) => super::emulator_ctl::open(app),
            Some(g) => g.apply(&mut app.settings),
            None => {}
        }
        if let Some(s) = resp.set_visualizer_style {
            app.settings.visualizer_style = s;
            app.settings.save();
        }
        // ---- ws:canvas-handles-monitor ----
        if let Some(on) = resp.set_canvas_snap {
            app.settings.canvas_snap = on;
            app.settings.save();
        }
        // ---- ws:parity-preview-tools ----
        if let Some(ov) = resp.set_overlay {
            app.settings.preview_overlay = ov;
            app.settings.save_async();
        }
        if let Some((kind, cx, cy, w, h)) = resp.new_shape {
            let id = app.add_shape(kind, Some((cx, cy, w, h)));
            if !resp.new_points.is_empty() {
                if let Some(s) = app.project.clip_mut(id).and_then(|c| c.shape.as_mut()) {
                    s.points = resp.new_points;
                }
                app.after_edit();
            }
        }
        if let Some((cx, cy, _, _)) = resp.new_text {
            app.add_text(cx, cy);
        }
        if let Some(s) = resp.stroke {
            if !super::animator_ctl::take_stroke(app, &s) {
                app.add_stroke(s);
            }
        }
        if resp.edited {
            app.after_edit();
        }
        // ---- ws:viewer-surface ----
        if let Some(id) = resp.select {
            app.selection = vec![id];
        }
    }
    if app.tools.recording != recording {
        app.toggle_draw_recording(app.tools.recording);
    }
    if app.settings.hud {
        crate::ui::hud::draw(ui, &app.hud, app.player.dropped_frames()); // ws:perf-baseline
    }
    super::health_ctl::chip(app, ui); // ws:forum-preview
    assistant_bubble(app, ui);
}

/// ---- ws:simplicity (changes 136-139): the assistant bubble ----
/// With clips selected (and not playing), a small glass bubble sits at the bottom of the Preview: a line
/// to type a request about the selection and a few one-tap suggestions. Sending goes to the Assistant
/// with the selection as its context; the reply lands in the Assistant pane, and while that is on screen the bubble
/// is not. Its × folds it to an Ask button in the corner (kept in Settings); Settings > General turns it off.
/// Nothing selected or playing: nothing drawn, nothing repainted.
fn assistant_bubble(app: &mut App, ui: &mut egui::Ui) {
    if !app.settings.assistant_bubble || app.fullscreen || app.selection.is_empty() || app.player.is_playing() || app.pane_drawn(Pane::Assistant) {
        return;
    }
    // over the picture, clear of the transport under it; out of the way of a tool that draws there and of a drag
    let area = ui.max_rect().with_max_y(ui.max_rect().bottom() - crate::ui::media_bar::BAR_H);
    let bubble = egui::Id::new("assistant_bubble");
    let was: Option<egui::Rect> = ui.data(|d| d.get_temp(bubble));
    let on_it = |p: egui::Pos2| was.is_some_and(|r| r.contains(p));
    let dragging = ui.input(|i| i.pointer.primary_down().then(|| i.pointer.press_origin()).flatten()).is_some_and(|p| area.contains(p) && !on_it(p));
    if app.tools.tool != Tool::Select || app.preview.crop_mode || dragging {
        return;
    }
    if area.width() < 260.0 || area.height() < 160.0 {
        return;
    }
    let pal = app.palette;
    if app.settings.assistant_bubble_small {
        let at = egui::Rect::from_min_size(area.right_bottom() - egui::vec2(76.0, 38.0), egui::vec2(66.0, 28.0));
        let mut child = ui.new_child(egui::UiBuilder::new().id_salt(bubble).max_rect(at).layout(egui::Layout::right_to_left(egui::Align::Center)));
        let b = crate::ui::tools::primary_button(&mut child, &pal, crate::ui::tools::Glyph::Assistant, "Ask");
        if b.on_hover_text("Ask the assistant about the selection").clicked() {
            app.settings.assistant_bubble_small = false;
            app.settings.save_async();
        }
        ui.data_mut(|d| d.insert_temp(bubble, child.min_rect()));
        return;
    }
    let n = app.selection.len();
    let what = if n == 1 { "this clip".to_string() } else { format!("these {n} clips") };
    let id = egui::Id::new("assistant_bubble_text");
    let mut text: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let w = (area.width() - 32.0).min(460.0);
    let mut send: Option<String> = None;
    let mut typed = false;
    let mut fold = false;
    let ideas = bubble_ideas(&app.project, &app.selection);
    // (part of the pane, not an area of its own: windows and menus cover it. As high as it was last time)
    let h = was.map_or(80.0, |r| r.height());
    let at = egui::Rect::from_min_size(egui::pos2(area.center().x - w / 2.0, area.bottom() - 10.0 - h), egui::vec2(w, h));
    ui.interact(at, bubble.with("glass"), egui::Sense::CLICK | egui::Sense::DRAG); // nothing reaches the picture through it
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(bubble).max_rect(at).layout(egui::Layout::top_down(egui::Align::Min)));
    {
        let ui = &mut child;
        let fill = if ui.visuals().dark_mode {
            egui::Color32::from_rgba_unmultiplied(20, 30, 46, 225)
        } else {
            egui::Color32::from_rgba_unmultiplied(248, 252, 255, 230)
        };
        egui::Frame::new()
            .fill(fill)
            .stroke(egui::Stroke::new(1.0, pal.border))
            .corner_radius(14u8)
            .inner_margin(egui::Margin::symmetric(10, 8))
            .shadow(egui::epaint::Shadow { offset: [0, 4], blur: 16, spread: 0, color: egui::Color32::from_black_alpha(60) })
            .show(ui, |ui| {
                ui.set_width(w - 20.0);
                ui.horizontal(|ui| {
                    let hint = format!("Ask about {what}…");
                    let te = ui.add(egui::TextEdit::singleline(&mut text).hint_text(hint).desired_width(w - 142.0));
                    let enter = te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let ready = !text.trim().is_empty();
                    let go = ui.add_enabled_ui(ready, |ui| crate::ui::tools::primary_button(ui, &pal, crate::ui::tools::Glyph::Assistant, "Ask")).inner;
                    if (enter || go.clicked()) && ready {
                        (send, typed) = (Some(std::mem::take(&mut text)), true);
                    }
                    let x = crate::ui::tools::icon_button(ui, &pal, bubble.with("fold"), crate::ui::tools::Glyph::Cross, "Fold to a small Ask button (Settings ▸ General turns it off)", false);
                    fold = x.clicked();
                });
                ui.horizontal_wrapped(|ui| {
                    // (one short row where the Preview is wide enough: it is there to be looked at)
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                    ui.spacing_mut().button_padding.x = 7.0;
                    for s in ideas {
                        if ui.small_button(egui::RichText::new(s).size(12.0)).clicked() {
                            send = Some(format!("{s} for {what}"));
                        }
                    }
                });
            });
    }
    let now = child.min_rect();
    if was != Some(now) {
        ui.data_mut(|d| d.insert_temp(bubble, now));
        ui.ctx().request_repaint(); // (only when it changed: in its place next frame)
    }
    if fold {
        app.settings.assistant_bubble_small = true;
        app.settings.save_async();
    }
    if let Some(req) = send {
        if let Err(e) = super::assistant_ctl::ask(app, &req) {
            app.toast(format!("The assistant couldn't take that: {e}"));
            if typed {
                text = req; // (busy with the last one: the words are not lost)
            }
        }
    }
    ui.data_mut(|d| d.insert_temp(id, text));
}

/// The bubble's one-tap requests that make sense for the selection: silences and captions need sound, colours a
/// picture that was filmed.
fn bubble_ideas(p: &Project, sel: &[Id]) -> Vec<&'static str> {
    let has = |f: &dyn Fn(ClipKind) -> bool| sel.iter().filter_map(|&id| p.clip(id)).any(|c| f(c.kind));
    let sound = has(&|k| matches!(k, ClipKind::Audio | ClipKind::Video | ClipKind::Sequence));
    let picture = has(&|k| matches!(k, ClipKind::Video | ClipKind::Image | ClipKind::Sequence));
    let all = [("Cut the silences", sound), ("Match the colours", picture), ("Add captions", sound), ("Make it punchier", true)];
    all.into_iter().filter(|(_, on)| *on).map(|(s, _)| s).collect()
}

/// The bar's speed menu, Reverse and Loop (`ui::media_bar`). A speed plays at it, keeping the direction;
/// Reverse turns playback round (starting it backwards when stopped); Loop loops In to Out when both are
/// marked, else the whole timeline.
fn bar_transport(app: &mut App, speed: Option<f64>, reverse: bool, toggle_loop: bool) {
    let rate = if app.transport_playing() { app.transport_rate() } else { 0.0 };
    if let Some(s) = speed {
        app.play_gated(if rate < 0.0 { -s } else { s });
    }
    if reverse {
        let mag = if rate == 0.0 { 1.0 } else { rate.abs() };
        app.play_gated(if rate < 0.0 { mag } else { -mag });
    }
    if toggle_loop {
        let range = loop_range(app.project.in_point, app.project.out_point, app.project.duration());
        let new = if app.player.loop_range().is_some() { None } else { range };
        app.player.set_loop(new);
        app.inout_loop = new;
    }
}

/// Each frame: a Loop the bar or Loop In/Out turned on follows In / Out when they move (a drag, Mark In,
/// Clear). Another loop (the Animator's) replaced it: leave that alone.
pub(super) fn follow_inout_loop(app: &mut App) {
    let Some(ours) = app.inout_loop else { return };
    if app.player.loop_range() != Some(ours) {
        app.inout_loop = None;
        return;
    }
    let want = loop_range(app.project.in_point, app.project.out_point, app.project.duration());
    if want.is_some() && want != Some(ours) {
        app.player.set_loop(want);
        app.inout_loop = want;
    }
}

/// What the bar's Loop loops: In to Out when both are marked (and in order), else the whole timeline.
pub(super) fn loop_range(a: Option<f64>, b: Option<f64>, dur: f64) -> Option<(f64, f64)> {
    match (a, b) {
        (Some(a), Some(b)) if b > a => Some((a, b)),
        _ => (dur > 0.0).then_some((0.0, dur)),
    }
}

// ---- ws:viewer-surface ----
/// ACT_HANDLERS entry: Show / Hide Tools shows or hides the viewer's tool rail (the Tools pane it used
/// to toggle is gone - its tools live on the rail).
pub(super) fn act(app: &mut App, a: Action) -> bool {
    if a != Action::ToggleTools {
        return false;
    }
    app.settings.tool_rail_hidden = !app.settings.tool_rail_hidden;
    app.settings.save();
    true
}

/// The playback bar's In / Out flag dragged: one undo step per drag, snapped to frames, In never past Out.
fn drag_mark(app: &mut App, m: crate::ui::media_bar::MarkDrag) {
    if m.start {
        app.push_undo();
    }
    let t = app.project.snap_frame(m.t.max(0.0));
    if m.out {
        app.project.out_point = Some(t.max(app.project.in_point.unwrap_or(0.0)));
    } else {
        app.project.in_point = Some(app.project.out_point.map_or(t, |o| t.min(o)));
    }
    if m.end {
        app.after_edit();
    }
}

/// Auto playback resolution (`Settings.preview_quality == 0`): the level a play runs at, and that play's
/// dropped-frame watch.
#[derive(Default)]
pub(crate) struct AutoRes {
    /// The resolution plays start at (100 until frames drop).
    level: u32,
    /// The current play: when the 1.5 s window began, the dropped count then, and whether it dropped.
    window: Option<(Instant, u64)>,
    dropped: bool,
    playing: bool,
}

/// The render scale in use now: the setting, or with Auto the play's level while playing, full while paused.
pub(super) fn effective_quality(app: &App) -> u32 {
    match app.settings.preview_quality {
        0 if app.player.is_playing() => app.auto_res.level.max(25),
        0 => 100,
        q => q,
    }
}

/// Each frame: with Auto on, a play that keeps dropping frames (3+ in 1.5 s) steps one resolution down
/// and stays there; a play that ends with none dropped lets the next one start a step higher. Changing
/// the size only while it drops (or between plays) keeps a smooth play from ever being disturbed.
pub(super) fn auto_res(app: &mut App) {
    let a = &mut app.auto_res;
    if a.level == 0 {
        a.level = 100;
    }
    let playing = app.player.is_playing();
    if app.settings.preview_quality != 0 || !playing {
        if a.playing && !a.dropped && a.level < 100 {
            a.level = step(a.level, true);
        }
        (a.playing, a.window, a.dropped) = (false, None, false);
        return;
    }
    a.playing = true;
    let (now, d) = (Instant::now(), app.player.dropped_frames());
    match a.window {
        None => a.window = Some((now, d)),
        Some((t0, d0)) if now.duration_since(t0).as_secs_f32() >= 1.5 => {
            if d.saturating_sub(d0) >= 3 {
                a.dropped = true;
                a.level = step(a.level, false);
            }
            a.window = Some((now, d));
        }
        _ => {}
    }
}

/// The next playback resolution up or down (`QUALITIES` is 100, 75, 50, 25).
fn step(q: u32, up: bool) -> u32 {
    let qs = crate::ui::preview::QUALITIES;
    let i = qs.iter().position(|&x| x == q).unwrap_or(0);
    if up { qs[i.saturating_sub(1)] } else { qs[(i + 1).min(qs.len() - 1)] }
}

#[cfg(test)]
mod auto_res_tests {
    #[test]
    fn steps_through_the_resolutions_and_stops_at_the_ends() {
        assert_eq!(super::step(100, false), 75);
        assert_eq!(super::step(25, false), 25);
        assert_eq!(super::step(50, true), 75);
        assert_eq!(super::step(100, true), 100);
    }
}
