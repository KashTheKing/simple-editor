//! ---- ws:auto-render-cache ----
//! Automatic pre-render: nothing for the user to press. While playback is paused, the seconds whose
//! estimated cost is over the frame budget (`1000 / fps` ms; the Performance pane's per-clip estimate,
//! `perf_ctl::clip_cost`, summed over the clips on screen) are queued to the pre-render worker: the
//! seconds near the playhead first, then those around the latest edit, then the rest by distance from
//! the playhead, as many as fit in half the disk cache budget. An edit drops only the seconds it can have
//! changed and they come back on their own; a second whose key did not change (an edit elsewhere in a
//! nested sequence) is ready again without rendering. Playback reads ready seconds from the cache
//! (`Player::set_baked`) instead of decoding them. While anything plays nothing new is handed out, and
//! the second being rendered stops at its next frame.
//!
//! Settings ▸ Performance ▸ "Pre-render automatically" (`Settings::auto_render`, on by default).

use super::*;

/// Seconds around the playhead (and around the latest edit) that go first.
const NEAR: i64 = 10;
/// Wait this long after the last edit before planning (a drag is a stream of edits).
const SETTLE: Duration = Duration::from_millis(300);
/// Look again this often while some heavy seconds wait for an HTML layer to finish rendering.
const RECHECK: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct State {
    on: bool,
    /// The player's project as last seen (pointer identity), and when it last changed.
    seen: Option<Arc<Project>>,
    changed_at: Option<Instant>,
    /// The project `heavy` was worked out for, and when.
    planned: Option<Arc<Project>>,
    planned_at: Option<Instant>,
    /// Seconds over the frame budget, in time order; `blocked`: some were left out until a layer is ready.
    heavy: Vec<i64>,
    blocked: bool,
    /// Where the latest edit was (seconds).
    edit_at: Option<f64>,
    /// (playhead second, edit second, plan) the order handed to the worker was made for.
    ordered: Option<(i64, Option<i64>, usize)>,
    /// `PreRender::rev` last handed to the player.
    rev: Option<u64>,
}

pub(super) fn tick(app: &mut App, ctx: &egui::Context) {
    let on = app.settings.auto_render && !app.project.audio_only_preview;
    if !on {
        if std::mem::take(&mut app.auto_render.on) {
            app.auto_render = State::default();
            app.prerender.set_auto(Vec::new());
            app.prerender.set_hold(false);
            app.player.set_baked(Default::default());
            crate::media::bg::set_rendering(false);
        }
        return;
    }
    app.auto_render.on = true;
    let playing = app.player.is_playing();
    // movie mode plays from the cache and waits for it, so it keeps rendering while playing
    app.prerender.set_hold(playing && !app.settings.movie_mode);
    let view = app.player.project();
    let st = &mut app.auto_render;
    if !st.seen.as_ref().is_some_and(|p| Arc::ptr_eq(p, &view)) {
        let edited = st.seen.is_some();
        if let Some(old) = st.seen.take() {
            // drop only what the edit can have changed (movie mode's `after_edit` does the same)
            let end = view.duration().max(old.duration());
            match crate::playback::video_dirty_spans(&old, &view) {
                Some(spans) => {
                    for &(a, b) in &spans {
                        app.prerender.invalidate(a, b.min(end));
                    }
                    if let Some(&(a, b)) = spans.first() {
                        st.edit_at = Some(if b.is_finite() { (a + b) / 2.0 } else { a });
                    }
                }
                None => app.prerender.invalidate(0.0, end),
            }
        }
        // (the first project seen is planned at once: nothing to wait out, no repaint asked for)
        (st.seen, st.changed_at) = (Some(view.clone()), edited.then(Instant::now));
    }
    let settled = st.changed_at.is_none_or(|t| t.elapsed() >= SETTLE);
    if !settled {
        ctx.request_repaint_after(SETTLE); // plan once the edits stop, even if nothing else repaints
    }
    let stale = !st.planned.as_ref().is_some_and(|p| Arc::ptr_eq(p, &view))
        || (st.blocked && st.planned_at.is_some_and(|t| t.elapsed() >= RECHECK));
    if settled && stale && !playing {
        let h = app.settings.proxy_height.max(120);
        (st.heavy, st.blocked) = heavy_seconds(&view, h);
        (st.planned, st.planned_at, st.ordered) = (Some(view.clone()), Some(Instant::now()), None);
        if st.blocked {
            ctx.request_repaint_after(RECHECK);
        }
    }
    if st.planned.is_some() && !playing {
        let ph = app.playhead.max(0.0).floor() as i64;
        let at = (ph, st.edit_at.map(|e| e.max(0.0).floor() as i64), st.heavy.len());
        if st.ordered != Some(at) {
            st.ordered = Some(at);
            let disk = crate::engine::cache_lru::budget_bytes(app.settings.cache_disk_gb);
            let budget = auto_budget(disk);
            let per_sec = sec_bytes(&view);
            let fit = (budget / 10 * 9 / per_sec.max(1)) as usize;
            let mut order = order(&st.heavy, at.0, at.1);
            order.truncate(fit);
            app.prerender.set_budget(budget);
            app.prerender.set_auto(order);
        }
    }
    // feed the worker (movie mode's block in `update` does it while that is on)
    let mut busy = false;
    if !app.settings.movie_mode {
        let gpu_tx = app.gpu.is_some().then(|| app.gpu_export.0.clone());
        let prerender = &mut app.prerender;
        busy = guarded(|| prerender.tick(&view, 4.0, gpu_tx)).unwrap_or(false);
        if busy {
            // the worker's GPU frames are served on this thread, once a frame
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }
    crate::media::bg::set_rendering(busy && !playing);
    // playback shows ready seconds from the cache
    let rev = app.prerender.rev();
    if app.auto_render.rev != Some(rev) {
        app.auto_render.rev = Some(rev);
        app.player.set_baked(app.prerender.ready());
    }
}

/// The pre-render folder's share of the disk cache: half of the budget (at least the built-in cap, or
/// the whole budget when that is smaller); the built-in cap when the budget is unlimited.
pub(super) fn auto_budget(disk: Option<u64>) -> u64 {
    let cap = crate::engine::prerender::CACHE_BUDGET;
    match disk {
        Some(d) => (d / 2).max(cap.min(d)),
        None => cap,
    }
}

/// Bytes one pre-rendered second takes on disk (raw RGBA at the project's size and rate).
fn sec_bytes(p: &Project) -> u64 {
    let fps = if p.fps > 1.0 { p.fps } else { 30.0 };
    p.width.max(1) as u64 * p.height.max(1) as u64 * 4 * fps.round().max(1.0) as u64
}

/// Seconds whose estimated cost (the clips on active video tracks in it, `perf_ctl::clip_cost`) is over
/// the frame budget, in time order. A second with an HTML layer still rendering is left out (it would be
/// rendered without its page); the flag says some were.
pub(super) fn heavy_seconds(p: &Project, proxy_h: u32) -> (Vec<i64>, bool) {
    let fps = if p.fps > 1.0 { p.fps } else { 30.0 };
    let budget = 1000.0 / fps as f32;
    // ponytail: capped at 6 h of timeline so a stray far-off clip cannot allocate without end
    let end = (p.duration().max(0.0).ceil() as usize).min(6 * 3600);
    let mut cost = vec![0f32; end];
    let mut wait = vec![false; end];
    let mut nests = std::collections::HashMap::new();
    for (ti, t) in p.tracks.iter().enumerate() {
        if t.kind != TrackKind::Video || !p.active(ti) {
            continue;
        }
        for c in t.clips.iter().filter(|c| c.enabled) {
            let cc = super::perf_ctl::clip_cost(p, c, proxy_h, &mut nests);
            if cc.ms <= 0.0 {
                continue;
            }
            let (a, b) = (c.start.max(0.0).floor() as usize, (c.end().max(0.0).ceil() as usize).min(end));
            for s in a..b {
                cost[s] += cc.ms;
                wait[s] |= cc.html;
            }
        }
    }
    let heavy = (0..end).filter(|&s| cost[s] > budget && !wait[s]).map(|s| s as i64).collect();
    (heavy, (0..end).any(|s| cost[s] > budget && wait[s]))
}

/// `heavy` in the order to render it: within `NEAR` of the playhead first (ahead of it before behind it),
/// then within `NEAR` of the latest edit, then the rest by distance from the playhead.
pub(super) fn order(heavy: &[i64], playhead: i64, edit: Option<i64>) -> Vec<i64> {
    // behind the playhead counts double: Play goes forward
    let dist = |s: i64, from: i64| if s >= from { s - from } else { (from - s) * 2 };
    let mut out = heavy.to_vec();
    out.sort_by_key(|&s| {
        let bucket = if (s - playhead).abs() <= NEAR {
            0
        } else if edit.is_some_and(|e| (s - e).abs() <= NEAR) {
            1
        } else {
            2
        };
        let d = if bucket == 1 { dist(s, edit.unwrap_or(playhead)) } else { dist(s, playhead) };
        (bucket, d, s)
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Clip, Effect, EffectKind};

    fn fx_clip(p: &mut Project, start: f64, dur: f64, n: usize) -> Clip {
        let mut c = Clip::new(p.new_id(), ClipKind::Text, "t", start, dur);
        c.text = Some(crate::model::TextStyle::default());
        for _ in 0..n {
            c.effects.push(Effect::new(EffectKind::Blur));
        }
        c
    }

    /// Only the seconds over the frame budget are planned, and a hidden track plans nothing.
    #[test]
    fn heavy_seconds_are_the_ones_over_budget() {
        let mut p = Project::new();
        p.fps = 30.0; // budget 33.3 ms; an effect is ~1.5 ms
        let v = p.tracks.iter().position(|t| t.kind == TrackKind::Video).unwrap();
        let light = fx_clip(&mut p, 0.0, 3.0, 2);
        let heavy = fx_clip(&mut p, 5.0, 2.5, 30);
        p.tracks[v].clips.extend([light, heavy]);
        let (secs, blocked) = heavy_seconds(&p, 720);
        assert_eq!(secs, vec![5, 6, 7]);
        assert!(!blocked);
        p.tracks[v].muted = true;
        assert!(heavy_seconds(&p, 720).0.is_empty(), "a hidden track costs nothing");
    }

    #[test]
    fn order_puts_the_playhead_then_the_edit_first() {
        let heavy: Vec<i64> = (0..100).collect();
        let o = order(&heavy, 50, Some(80));
        assert_eq!(&o[..3], &[50, 51, 49], "ahead of the playhead before behind it: {o:?}");
        let near_ph = o.iter().take_while(|s| (**s - 50).abs() <= NEAR).count();
        assert_eq!(near_ph, 21, "the playhead's neighbourhood comes first");
        assert!((o[near_ph] - 80).abs() <= NEAR, "then the latest edit's: {}", o[near_ph]);
        assert_eq!(o.len(), 100);
        assert_eq!(order(&[3, 1, 2], 0, None), vec![1, 2, 3]);
    }

    #[test]
    fn budget_is_half_the_disk_cache() {
        let cap = crate::engine::prerender::CACHE_BUDGET;
        assert_eq!(auto_budget(None), cap);
        assert_eq!(auto_budget(Some(30 << 30)), 15 << 30);
        assert_eq!(auto_budget(Some(10 << 30)), cap, "never below the built-in cap while the budget allows it");
        assert_eq!(auto_budget(Some(1 << 30)), 1 << 30, "nor above a small budget");
    }
}
