//! ---- ws:trim-model ----
//! Keyboard-only dispatch for edit-point selection, trim ±1/±10 frames, extend/top/tail, slip, mark
//! clip, go to in/out, splice/overwrite/lift/extract at playhead, join/duplicate/unnest/replace,
//! select forward/backward/at-playhead, prev/next keyframe, and the track-flag toggles.
//! No mouse gestures, no new panes/glyphs - purely `App::act` arms reading existing
//! selection/playhead/`App::edit_point` state and calling the trim-model model ops directly.

use super::*;
use crate::model::ops::tracks::TrackFlag;
use crate::model::ops::trim::{EditPoint, Side};

// deviation (post-review reconciliation with snap-engine's PR #46): edit-point selection now lives on
// `App::timeline.edit_point` (`TimelineState`, snap-engine's), not a separate `App::edit_point` field -
// `crate::ui::timeline::EditPoint`/`Side` are `pub use` re-exports of these same model types, so no
// conversion is needed at the `app.timeline.edit_point` call sites below.

/// Anything `commit` can read as "did the op actually do something" - a refused op (locked track,
/// no room, nothing selected) must push no undo entry.
pub(super) trait Changed {
    fn changed(&self) -> bool;
}
impl Changed for bool {
    fn changed(&self) -> bool {
        *self
    }
}
impl<T> Changed for Vec<T> {
    fn changed(&self) -> bool {
        !self.is_empty()
    }
}
impl<T> Changed for Option<T> {
    fn changed(&self) -> bool {
        self.is_some()
    }
}
impl<T, E> Changed for Result<T, E> {
    fn changed(&self) -> bool {
        self.is_ok()
    }
}

/// Why a key did nothing, as its toast says it.
const NO_ROOM: &str = "No room to move";
const NO_CLIP: &str = "Select a clip first";
const NO_EDIT_POINT: &str = "Select an edit point first";
const LOCKED: &str = "That track is locked";
const OUTSIDE: &str = "The playhead is outside the clip";

/// Snapshot before running `f`, and push one labelled undo entry (+ `after_edit`) iff it changed
/// anything - the shared shape every mutating arm below uses, mirroring `actions.rs`'s own
/// snapshot/push-if-changed idiom (see e.g. its `NudgeLeft | NudgeRight` arm) so History reads e.g.
/// "Ripple trim" instead of the generic "Project edited", and a refused op pushes nothing.
pub(super) fn commit<T: Changed>(app: &mut App, label: &'static str, f: impl FnOnce(&mut Project) -> T) -> T {
    let before = app.project.clone(); // pushed as a Snap: no serialise on the commit path
    let out = f(&mut app.project);
    if out.changed() {
        app.push_undo_labeled(before, label);
        app.after_edit();
    }
    out
}

/// Trim one edge of clip `id` to `to`, together with the linked clips that share that edge when `linked`:
/// the rule of dragging an edge. All or nothing - refused, `p` is untouched. Where the media ends before
/// `to`, every one of them stops at the nearest end, so sound and picture stay the same length. Returns
/// where the edge is now.
fn trim_edge(p: &mut Project, id: Id, start: bool, to: f64, linked: bool) -> Result<f64, &'static str> {
    let clip = p.clip(id).ok_or(NO_CLIP)?;
    // from its far side an edge would close the clip down to nothing: at least half a frame has to stay
    let keep = p.frame_dur() * 0.5;
    if (start && to > clip.end() - keep) || (!start && to < clip.start + keep) {
        return Err(OUTSIDE);
    }
    let edge = |p: &Project, id: Id| p.clip(id).map_or(f64::NAN, |c| if start { c.start } else { c.end() });
    let at = edge(p, id);
    if (at - to).abs() < 1e-6 {
        return Err("The clip's edge is already there");
    }
    let mut ids = vec![id];
    if linked {
        ids.extend(p.linked(id).into_iter().filter(|&o| o != id && (edge(p, o) - at).abs() < 1e-6));
    }
    if ids.iter().any(|&i| p.track_of(i).is_some_and(|ti| p.locked_of(ti))) {
        return Err(LOCKED);
    }
    // a magnetic track ripples a plain trim: that clip goes first, the others then have the room
    let magnetic = |i: Id| p.track_of(i).is_some_and(|ti| p.tracks[ti].magnetic);
    let ripple = ids.iter().any(|&i| magnetic(i));
    ids.sort_by_key(|&i| !magnetic(i));
    let before = p.clone();
    let mut to = to;
    for _ in 0..2 {
        if !p.ripple_trim_linked(&ids, start, to, ripple) {
            break;
        }
        let edges = || ids.iter().map(|&i| edge(p, i));
        let near = edges().min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs())).unwrap_or(at);
        if edges().all(|e| (e - near).abs() < 1e-6) {
            return Ok(near);
        }
        *p = before.clone();
        to = near;
    }
    *p = before;
    Err(NO_ROOM)
}

/// Move edit point `ep` to `to`: a cut rolls, a single side trims (`trim_edge`). Returns where it is now.
pub(super) fn extend_to(p: &mut Project, ep: &EditPoint, to: f64, linked: bool) -> Result<f64, &'static str> {
    let near = |t: f64| (t - ep.t).abs() < crate::model::ABUT_EPS;
    let clips = p.tracks.get(ep.track).map_or(&[][..], |t| &t.clips);
    let left = clips.iter().find(|c| near(c.end())).cloned();
    let right = clips.iter().find(|c| near(c.start)).cloned();
    match (ep.side, left, right) {
        (Side::Left, Some(l), _) => trim_edge(p, l.id, false, to, linked),
        (Side::Right, _, Some(r)) => trim_edge(p, r.id, true, to, linked),
        (Side::Both, Some(l), Some(r)) => {
            let keep = p.frame_dur() * 0.5;
            if to < l.start + keep || to > r.end() - keep {
                return Err(OUTSIDE);
            }
            if p.locked_of(ep.track) {
                return Err(LOCKED);
            }
            match p.extend_edit(ep, to) {
                true => Ok(p.clip(r.id).map_or(to, |c| c.start)),
                false => Err(NO_ROOM),
            }
        }
        _ => Err(NO_EDIT_POINT), // an edit since took that cut away
    }
}

/// `[` / `]` / `Ctrl+[` / `Ctrl+]` and `E`: move the current edit point to `to(its time, frame length)`, and
/// follow it there, so repeated presses keep moving the same cut. ponytail: with no edit point selected (no
/// `U` yet) this says so rather than guessing which edge of the current selection to trim - press `U` first.
fn move_edit_point(app: &mut App, label: &'static str, outside: &'static str, to: impl Fn(f64, f64) -> f64) {
    let Some(ep) = app.timeline.edit_point else { return app.toast(NO_EDIT_POINT) };
    let to = to(ep.t, app.project.frame_dur()).max(0.0);
    let linked = app.settings.linked_selection;
    match commit(app, label, |p| extend_to(p, &ep, to, linked)) {
        Ok(t) => app.timeline.edit_point = Some(EditPoint { t, ..ep }),
        Err(why) if why == OUTSIDE => app.toast(outside),
        Err(why) => app.toast(why),
    }
}

/// `Q` / `W`: ripple-trim the start/end edge of the clip under the playhead (or first selected) to
/// the playhead, rippling iff its track is magnetic - matches the plain-edge-drag rule everywhere
/// else (only a magnetic track's plain edits ripple by default).
fn trim_to_playhead(app: &mut App, label: &'static str, start_edge: bool) {
    let Some(id) = app.selection.first().copied().or_else(|| app.project.clips_at(app.playhead).first().copied())
    else {
        return app.toast(NO_CLIP);
    };
    let (to, linked) = (app.playhead, app.settings.linked_selection);
    if let Err(why) = commit(app, label, |p| trim_edge(p, id, start_edge, to, linked)) {
        app.toast(why);
    }
}

/// Swap clip `id` with the next (`later`) or previous clip on its track; both take their linked clips along.
/// The two keep the space they take up together, gap included, and the transitions on their cuts stay where
/// they are. Refused, `p` is untouched.
fn swap_with_neighbour(p: &mut Project, id: Id, later: bool) -> Result<(), &'static str> {
    const NONE: &str = "Nothing to swap with";
    let (clip, ti) = p.clip(id).cloned().zip(p.track_of(id)).ok_or(NO_CLIP)?;
    let clips = p.tracks[ti].clips.iter();
    let other = if later {
        clips.filter(|c| c.start > clip.start).min_by(|a, b| a.start.total_cmp(&b.start))
    } else {
        clips.filter(|c| c.start < clip.start).max_by(|a, b| a.start.total_cmp(&b.start))
    };
    let other = other.cloned().ok_or(NONE)?;
    let (l, r) = if later { (clip, other) } else { (other, clip) };
    let (left, right) = (p.linked(l.id), p.linked(r.id));
    if left.contains(&r.id) {
        return Err(NONE);
    }
    let moves: Vec<(Id, f64)> =
        left.iter().map(|&i| (i, r.end() - l.end())).chain(right.iter().map(|&i| (i, l.start - r.start))).collect();
    if moves.iter().any(|&(i, _)| p.track_of(i).is_some_and(|t| p.locked_of(t))) {
        return Err(LOCKED);
    }
    let before = p.clone();
    for &(i, dt) in &moves {
        if let Some(c) = p.clip_mut(i) {
            c.start += dt;
        }
    }
    let fits = |&(i, _): &(Id, f64)| p.find(i).is_some_and(|(t, n)| {
        let c = &p.tracks[t].clips[n];
        p.tracks[t].fits(c.start, c.duration, &[i])
    });
    if !moves.iter().all(fits) {
        *p = before;
        return Err(NO_ROOM);
    }
    for t in &mut p.tracks {
        let on = |ids: &[Id]| t.clips.iter().map(|c| c.id).find(|i| ids.contains(i));
        let Some((a, b)) = on(&left).zip(on(&right)) else { continue };
        for x in t.transitions.iter_mut().filter(|x| x.edge == crate::model::TransitionEdge::Cut) {
            x.right = if x.right == a { b } else if x.right == b { a } else { x.right };
        }
    }
    p.tidy();
    Ok(())
}

/// `Alt+,` / `Alt+.`: slip the selection by one frame.
fn do_slip(app: &mut App, label: &'static str, left: bool) {
    let ids = app.project.expand_links(&app.selection);
    if ids.is_empty() {
        return app.toast(NO_CLIP);
    }
    let d = if left { -app.project.frame_dur() } else { app.project.frame_dur() };
    if !commit(app, label, |p| p.slip(&ids, d)) {
        app.toast(NO_ROOM);
    }
}

/// `Alt+←` / `Alt+→`: seek to the previous/next keyframe of the first selected clip (any property).
fn keyframe_nav(app: &mut App, backward: bool) {
    let Some(c) = app.selection.first().and_then(|&id| app.project.clip(id)) else { return app.toast(NO_CLIP) };
    let lt = app.playhead - c.start;
    let start = c.start;
    let times = c.key_times();
    let target = if backward {
        times.iter().rev().find(|&&t| t < lt - 1e-6).copied()
    } else {
        times.iter().find(|&&t| t > lt + 1e-6).copied()
    };
    let Some(t) = target else { return app.toast("No keyframe there") };
    app.seek(start + t);
}

/// The track a track Action targets (ws:timeline-surface): the one under the cursor - the timeline
/// reports it while it is on screen - else the first selected clip's. `hover` may be stale (a track
/// removed since), so it is bounds-checked.
fn track_target(hover: Option<usize>, p: &Project, selection: &[Id]) -> Option<usize> {
    hover.filter(|&ti| ti < p.tracks.len()).or_else(|| selection.first().and_then(|&id| p.track_of(id)))
}

/// `track_target` for the live app (also RenameTrack's, in tools_timeline_pro.rs).
pub(super) fn target_track(app: &App) -> Option<usize> {
    let hover = app.timeline.hover_track.filter(|_| app.pane_drawn(Pane::Timeline));
    track_target(hover, &app.project, &app.selection)
}

/// Lock / Ripple / Magnetic on `target_track`, one labelled undo.
fn toggle_track_flag(app: &mut App, flag: TrackFlag, label: &'static str) -> bool {
    let Some(ti) = target_track(app) else { return false };
    let cur = match flag {
        TrackFlag::Locked => app.project.tracks[ti].locked,
        TrackFlag::Ripple => app.project.tracks[ti].ripple.unwrap_or(false),
        TrackFlag::Magnetic => app.project.tracks[ti].magnetic,
    };
    commit(app, label, |p| p.set_track_flag(ti, flag, !cur))
}

pub(super) fn act(app: &mut App, a: Action) -> bool {
    use Action::*;
    match a {
        SelectEditPoint => {
            let track = target_track(app);
            app.timeline.edit_point = app.project.nearest_edit_point(app.playhead, track);
            if app.timeline.edit_point.is_none() {
                app.toast("No edit point there");
            }
            true
        }
        CycleEditSide => {
            if let Some(ep) = &mut app.timeline.edit_point {
                ep.side = match ep.side {
                    Side::Both => Side::Left,
                    Side::Left => Side::Right,
                    Side::Right => Side::Both,
                };
            } else {
                app.toast(NO_EDIT_POINT);
            }
            true
        }
        TrimLeft1 => {
            move_edit_point(app, "Trim edit -1 frame", NO_ROOM, |t, f| t - f);
            true
        }
        TrimRight1 => {
            move_edit_point(app, "Trim edit +1 frame", NO_ROOM, |t, f| t + f);
            true
        }
        TrimLeft10 => {
            move_edit_point(app, "Trim edit -10 frames", NO_ROOM, |t, f| t - 10.0 * f);
            true
        }
        TrimRight10 => {
            move_edit_point(app, "Trim edit +10 frames", NO_ROOM, |t, f| t + 10.0 * f);
            true
        }
        ExtendEdit => {
            let to = app.playhead;
            move_edit_point(app, "Extend edit", OUTSIDE, |_, _| to);
            true
        }
        TrimTop => {
            trim_to_playhead(app, "Trim start", true);
            true
        }
        TrimTail => {
            trim_to_playhead(app, "Trim end", false);
            true
        }
        SlipLeft => {
            do_slip(app, "Slip", true);
            true
        }
        SlipRight => {
            do_slip(app, "Slip", false);
            true
        }
        MarkClip => {
            let clip = app.selection.first().copied();
            let ph = app.playhead;
            commit(app, "Mark clip", |p| p.mark_from_clip(clip, ph));
            true
        }
        GoToIn => {
            if let Some(t) = app.project.in_point {
                app.seek(t);
            } else {
                app.toast("No In point");
            }
            true
        }
        GoToOut => {
            if let Some(t) = app.project.out_point {
                app.seek(t);
            } else {
                app.toast("No Out point");
            }
            true
        }
        JoinThroughEdit => {
            if let Some(id) =
                app.selection.first().copied().or_else(|| app.project.clips_at(app.playhead).first().copied())
            {
                commit(app, "Join through edit", |p| p.join_through(id));
            }
            true
        }
        DuplicateClips => {
            if !app.selection.is_empty() {
                let ids = app.selection.clone();
                let new_ids = commit(app, "Duplicate clips", |p| p.duplicate(&ids));
                if !new_ids.is_empty() {
                    app.selection = new_ids;
                }
            } else {
                app.toast("Select a clip first");
            }
            true
        }
        MoveEarlier | MoveLater => {
            let (label, later) = if a == MoveLater { ("Move later", true) } else { ("Move earlier", false) };
            let id = app.selection.first().copied().unwrap_or_default();
            if let Err(why) = commit(app, label, |p| swap_with_neighbour(p, id, later)) {
                app.toast(why);
            }
            true
        }
        SelectForward => {
            app.selection = app.project.clips_from(app.playhead, None, false);
            true
        }
        SelectBackward => {
            app.selection = app.project.clips_from(app.playhead, None, true);
            true
        }
        SelectAtPlayhead => {
            app.selection = app.project.clips_at(app.playhead);
            true
        }
        PrevKeyframe => {
            keyframe_nav(app, true);
            true
        }
        NextKeyframe => {
            keyframe_nav(app, false);
            true
        }
        SpliceInsert | OverwriteAtPlayhead => {
            // ---- ws:source-monitor ----
            // the upgrade path this arm's original ponytail note named: a clip open in the Source
            // monitor supplies the real three-point (asset, src_in..src_out); with none open, the
            // last-selected library asset (whole file) stands in as before.
            let three_point = app.source.as_ref().and_then(|s| s.three_point(&app.project));
            let Some((asset, range)) = three_point.or_else(|| app.library.selected.map(|id| (id, None))) else {
                app.toast("Open a clip in the Source monitor or select a library asset first");
                return true;
            };
            let at = app.playhead;
            let label = if a == SpliceInsert { "Splice" } else { "Overwrite" };
            let ids = if a == SpliceInsert {
                commit(app, label, |p| p.splice_in(asset, at, None, None, range))
            } else {
                commit(app, label, |p| p.overwrite_asset(asset, at, None, None, range))
            };
            if !ids.is_empty() {
                app.selection = ids;
            }
            true
        }
        // ws:timeline-surface: Ripple Delete In/Out is Extract - one code path (actions.rs's old arm
        // for it is unreachable now; ACT_HANDLERS run first)
        LiftInOut | ExtractInOut | RippleDeleteInOut => {
            let (Some(a0), Some(b0)) = (app.project.in_point, app.project.out_point) else {
                app.toast("Set In/Out first");
                return true;
            };
            if b0 > a0 {
                let label = if a == LiftInOut { "Lift" } else { "Extract" };
                if a == LiftInOut {
                    commit(app, label, |p| p.lift_range(a0, b0, None));
                } else {
                    commit(app, label, |p| p.extract_range(a0, b0, None));
                }
            }
            true
        }
        CloseGapAtPlayhead => {
            // ponytail: no gap-selection gesture exists yet - the last track the pointer pressed on
            // stands in until snap-engine/timeline-trim-gestures' GapSelect state calls
            // `close_gap_at` directly.
            if let Some(ti) = app.timeline.last_track {
                let t = app.playhead;
                commit(app, "Close gap", |p| p.close_gap_at(ti, t));
            }
            true
        }
        UnnestClip => {
            if let Some(&id) = app.selection.first() {
                let ids = commit(app, "Un-nest sequence", |p| p.unnest(id));
                if !ids.is_empty() {
                    app.selection = ids;
                }
            }
            true
        }
        ReplaceWithLibrarySelection => {
            if let (Some(&id), Some(asset)) = (app.selection.first(), app.library.selected) {
                commit(app, "Replace clip", |p| p.replace_clip(id, asset));
            }
            true
        }
        ToggleTrackLock => {
            toggle_track_flag(app, TrackFlag::Locked, "Lock track");
            true
        }
        ToggleTrackRipple => {
            toggle_track_flag(app, TrackFlag::Ripple, "Toggle track ripple");
            true
        }
        ToggleTrackMagnetic => {
            toggle_track_flag(app, TrackFlag::Magnetic, "Toggle track magnetic");
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Simple trims should be nearly instant": an edit's commit (the keyboard `commit` above, and the
    /// timeline's press-time copy pushed on release) and `after_edit` must not serialise the project -
    /// on a real 5 MB project that alone took most of a frame. Undo takes the snapshot back unparsed,
    /// and the snapshot still reads as the project's JSON when something asks for text.
    #[test]
    fn trim_commit_does_not_serialise_the_project() {
        let calls = || crate::model::io::TO_JSON_CALLS.with(|n| n.get());
        let scratch = std::env::temp_dir().join(format!("se-trim-commit-test-{}", std::process::id()));
        *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(scratch);
        let mut app = App::build(&egui::Context::default(), None, None);
        *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let a: crate::model::Asset = serde_json::from_str(
            r#"{"id":0,"path":"C:/v.mp4","kind":"Video","duration":10.0,"width":64,"height":64,"fps":30.0}"#,
        )
        .unwrap();
        app.set_project(Project::from_media(a), None);
        let id = app.project.tracks.iter().flat_map(|t| &t.clips).next().unwrap().id;
        let original = app.project.to_json();
        let n0 = calls();
        // keyboard trim
        assert!(commit(&mut app, "Trim", |p| p.trim_clip(id, None, Some(8.0)).is_ok()));
        // timeline edge drag: the copy taken at press, pushed on release
        let before = app.project.clone();
        app.project.trim_clip(id, None, Some(6.0)).unwrap();
        push_undo_json(&mut app.undo, &mut app.redo, before);
        app.after_edit();
        assert_eq!(calls(), n0, "a trim commit serialised the whole project");
        assert!(app.undo.iter().all(|e| !e.json.is_text()), "undo snapshots stay unserialised until read");
        app.act(Action::Undo);
        app.act(Action::Undo);
        assert_eq!(calls(), n0, "Undo serialised the whole project");
        assert_eq!(app.project.clip(id).unwrap().duration, 10.0, "two undos restore the untrimmed clip");
        assert!(app.redo[0].json.text().contains("\"tracks\""), "read as text, it is the JSON");
        assert_eq!(app.redo[1].json.project().unwrap().clip(id).unwrap().duration, 8.0);
        assert_eq!(app.project.to_json(), original);
    }

    /// V1 and A1 hold a linked pair per (start, duration), all of one 10 s file.
    fn pairs(at: &[(f64, f64)]) -> (Project, Vec<(Id, Id)>) {
        let mut p = Project::new();
        let a: crate::model::Asset = serde_json::from_str(
            r#"{"id":0,"path":"C:/v.mp4","kind":"Video","duration":10.0,"width":64,"height":64,"fps":30.0}"#,
        )
        .unwrap();
        let asset = p.add_asset(a);
        let mut ids = Vec::new();
        for &(start, dur) in at {
            let link = p.new_id();
            let mut add = |ti: usize, kind| {
                let id = p.new_id();
                let mut c = crate::model::Clip::new(id, kind, "c", start, dur);
                (c.link, c.asset) = (link, asset);
                p.tracks[ti].clips.push(c);
                id
            };
            ids.push((add(0, ClipKind::Video), add(1, ClipKind::Audio)));
        }
        (p, ids)
    }
    fn span(p: &Project, id: Id) -> (f64, f64) {
        p.clip(id).map(|c| (c.start, c.end())).unwrap()
    }

    /// Q / W with the playhead on the far side of the clip used to close it down to a millisecond, and
    /// trimmed the picture without its sound.
    #[test]
    fn trim_to_playhead_refuses_the_far_side_and_takes_the_sound_along() {
        let (p0, ids) = pairs(&[(2.0, 6.0)]);
        let (v, a) = ids[0];
        for (start, to) in [(true, 8.0), (true, 9.0), (false, 2.0), (false, 0.5)] {
            let mut p = p0.clone();
            assert_eq!(trim_edge(&mut p, v, start, to, true), Err(OUTSIDE), "start edge {start}, playhead {to}");
            assert_eq!(p.to_json(), p0.to_json(), "nothing changed");
        }
        // inside, and outwards from the clip: both, to the same place
        for (start, to, want) in [(true, 3.0, (3.0, 8.0)), (false, 5.0, (2.0, 5.0)), (false, 9.0, (2.0, 9.0))] {
            let mut p = p0.clone();
            assert_eq!(trim_edge(&mut p, v, start, to, true), Ok(to));
            assert_eq!((span(&p, v), span(&p, a)), (want, want), "start edge {start} to {to}");
        }
        // Linked Selection off: just the one
        let mut p = p0.clone();
        assert!(trim_edge(&mut p, v, false, 5.0, false).is_ok());
        assert_eq!((span(&p, v), span(&p, a)), ((2.0, 5.0), (2.0, 8.0)));
        // the sound's track locked, or something in the way there: neither moves
        let mut p = p0.clone();
        p.tracks[1].locked = true;
        assert_eq!(trim_edge(&mut p, v, true, 3.0, true), Err(LOCKED));
        assert_eq!((span(&p, v), span(&p, a)), ((2.0, 8.0), (2.0, 8.0)));
        let mut p = p0.clone();
        p.tracks[1].clips.push(crate::model::Clip::new(99, ClipKind::Audio, "x", 8.5, 1.0));
        assert_eq!(trim_edge(&mut p, v, false, 9.0, true), Err(NO_ROOM));
        assert_eq!((span(&p, v), span(&p, a)), ((2.0, 8.0), (2.0, 8.0)));
        // the sound's media ends first: the picture stops there with it
        let mut p = p0.clone();
        let short = p.assets[0].clone();
        let short = p.add_asset(crate::model::Asset { id: 0, path: "C:/a.wav".into(), duration: 7.0, ..short });
        p.clip_mut(a).unwrap().asset = short;
        assert_eq!(trim_edge(&mut p, v, false, 11.0, true), Ok(9.0));
        assert_eq!((span(&p, v), span(&p, a)), ((2.0, 9.0), (2.0, 9.0)));
        // a magnetic track closes up behind the trim, once
        let (mut p, ids) = pairs(&[(0.0, 4.0), (4.0, 4.0)]);
        p.tracks[0].magnetic = true;
        assert_eq!(trim_edge(&mut p, ids[0].0, false, 3.0, true), Ok(3.0));
        for (id, want) in [(ids[0].0, (0.0, 3.0)), (ids[0].1, (0.0, 3.0)), (ids[1].0, (3.0, 7.0)), (ids[1].1, (3.0, 7.0))] {
            assert_eq!(span(&p, id), want);
        }
    }

    /// `[` / `]` / E: a one-sided edit point trims like Q / W; a cut rolls, and never past its two clips.
    #[test]
    fn edit_point_trims_take_the_sound_along_and_stop_at_the_clip() {
        let (p0, ids) = pairs(&[(0.0, 4.0), (4.0, 4.0)]);
        let ((v1, a1), (v2, a2)) = (ids[0], ids[1]);
        let ep = |side, t| EditPoint { track: 0, t, side };
        let mut p = p0.clone();
        assert_eq!(extend_to(&mut p, &ep(Side::Left, 4.0), 3.0, true), Ok(3.0));
        assert_eq!((span(&p, v1), span(&p, a1)), ((0.0, 3.0), (0.0, 3.0)));
        assert_eq!(span(&p, v2), (4.0, 8.0));
        let mut p = p0.clone();
        p.clip_mut(v2).unwrap().src_in = 1.0;
        assert_eq!(extend_to(&mut p, &ep(Side::Both, 4.0), 3.5, true), Ok(3.5));
        assert_eq!((span(&p, v1), span(&p, v2), span(&p, a2)), ((0.0, 3.5), (3.5, 8.0), (4.0, 8.0)));
        for (side, to) in [(Side::Left, 0.0), (Side::Right, 8.0), (Side::Both, 0.0), (Side::Both, 9.0)] {
            let mut p = p0.clone();
            assert_eq!(extend_to(&mut p, &ep(side, 4.0), to, true), Err(OUTSIDE), "{side:?} to {to}");
            assert_eq!(p.to_json(), p0.to_json());
        }
        assert_eq!(extend_to(&mut p0.clone(), &ep(Side::Both, 5.0), 3.0, true), Err(NO_EDIT_POINT), "no cut there");
    }

    /// Move Later / Move Earlier: the pair swaps with its neighbour, keeps the gap between and the space
    /// around, and the sound follows.
    #[test]
    fn move_later_and_earlier_swap_neighbours_with_their_sound() {
        const NONE: &str = "Nothing to swap with";
        let (p0, ids) = pairs(&[(0.0, 8.0), (8.0, 6.0), (15.0, 2.0)]);
        let ((va, aa), (vb, ab), (vc, ac)) = (ids[0], ids[1], ids[2]);
        let mut p = p0.clone();
        assert_eq!(swap_with_neighbour(&mut p, va, true), Ok(()));
        for (id, want) in [(vb, (0.0, 6.0)), (ab, (0.0, 6.0)), (va, (6.0, 14.0)), (aa, (6.0, 14.0)), (vc, (15.0, 17.0))] {
            assert_eq!(span(&p, id), want);
        }
        // and back, asked of the other clip's sound
        assert_eq!(swap_with_neighbour(&mut p, ab, true), Ok(()));
        assert_eq!((span(&p, va), span(&p, vb)), ((0.0, 8.0), (8.0, 14.0)));
        // a gap stays a gap of the same length
        assert_eq!(swap_with_neighbour(&mut p, vc, false), Ok(()));
        assert_eq!((span(&p, vc), span(&p, ac), span(&p, vb)), ((8.0, 10.0), (8.0, 10.0), (11.0, 17.0)));
        // a cross fade on the cut is still on the cut
        let mut p = p0.clone();
        let x = p.add_transition(vb, crate::model::TransitionKind::CrossFade, 1.0).unwrap();
        assert_eq!(swap_with_neighbour(&mut p, va, true), Ok(()));
        assert_eq!(p.tracks[0].transitions.iter().map(|t| (t.id, t.right)).collect::<Vec<_>>(), vec![(x, va)]);
        // refused: nothing on that side, a locked track, something else in the sound's way
        for (id, later, lock, why) in [(va, false, false, NONE), (vc, true, false, NONE), (va, true, true, LOCKED)] {
            let mut p = p0.clone();
            p.tracks[1].locked = lock;
            let before = p.to_json();
            assert_eq!(swap_with_neighbour(&mut p, id, later), Err(why));
            assert_eq!(p.to_json(), before);
        }
        let mut p = p0.clone();
        p.tracks[1].clips.retain(|c| c.id != ab);
        p.tracks[1].clips.push(crate::model::Clip::new(99, ClipKind::Audio, "song", 10.0, 30.0));
        let before = p.to_json();
        assert_eq!(swap_with_neighbour(&mut p, va, true), Err(NO_ROOM));
        assert_eq!(p.to_json(), before);
    }

    /// Each refused key says why and pushes no undo step; one that works pushes one, with its name.
    #[test]
    fn refused_trim_keys_say_why() {
        use Action::*;
        let scratch = std::env::temp_dir().join(format!("se-trim-toast-test-{}", std::process::id()));
        *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(scratch);
        let mut app = App::build(&egui::Context::default(), None, None);
        *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = None;
        app.settings.linked_selection = true;
        app.settings.auto_close_gaps = false;
        let (p, ids) = pairs(&[(0.0, 8.0), (8.0, 6.0)]);
        let (v, a) = ids[0];
        app.set_project(p, None);
        app.undo.clear();
        let say = |app: &mut App, a: Action| {
            app.toasts.clear();
            app.act(a);
            app.toasts.last().map(|t| t.msg.clone()).unwrap_or_default()
        };
        for a in [TrimLeft1, TrimRight1, TrimLeft10, TrimRight10, ExtendEdit, CycleEditSide] {
            assert_eq!(say(&mut app, a), NO_EDIT_POINT, "{a:?}");
        }
        assert_eq!(say(&mut app, GoToIn), "No In point");
        assert_eq!(say(&mut app, GoToOut), "No Out point");
        for a in [PrevKeyframe, NextKeyframe, SlipLeft, SlipRight, MoveEarlier, MoveLater] {
            assert_eq!(say(&mut app, a), NO_CLIP, "{a:?}");
        }
        app.selection = vec![v, a];
        assert_eq!(say(&mut app, NextKeyframe), "No keyframe there");
        assert_eq!(say(&mut app, SlipLeft), NO_ROOM, "the media starts there");
        assert_eq!(say(&mut app, MoveEarlier), "Nothing to swap with");
        app.playhead = 9.0;
        assert_eq!(say(&mut app, TrimTop), OUTSIDE);
        app.timeline.edit_point = Some(EditPoint { track: 0, t: 8.0, side: Side::Right });
        app.playhead = 14.0;
        assert_eq!(say(&mut app, ExtendEdit), OUTSIDE);
        assert!(app.undo.is_empty(), "a refused key is no undo step");
        app.playhead = 5.0;
        assert_eq!(say(&mut app, TrimTail), "");
        assert_eq!((span(&app.project, v), span(&app.project, a)), ((0.0, 5.0), (0.0, 5.0)));
        assert_eq!((app.undo.len(), app.undo[0].label.as_str()), (1, "Trim end"));
        assert_eq!(say(&mut app, MoveLater), "");
        assert_eq!((app.undo.len(), app.undo[1].label.as_str()), (2, "Move later"));
        assert_eq!(span(&app.project, a), (9.0, 14.0), "the sound moved along");
    }

    /// `commit`'s undo-push decision reads `Changed`; pin every impl it relies on so a refused op
    /// (false / empty Vec / None) is guaranteed to push nothing, and a real one always does.
    #[test]
    fn changed_trait_matches_every_op_return_shape() {
        assert!(true.changed());
        assert!(!false.changed());
        assert!(!Vec::<u64>::new().changed());
        assert!(vec![1u64].changed());
        assert!(!Option::<u64>::None.changed());
        assert!(Some(1u64).changed());
    }

    /// Track Actions hit the track under the cursor, else the selection's; a stale hover index (the
    /// track was removed since) falls back instead of panicking.
    #[test]
    fn track_actions_target_the_hovered_track_first() {
        let mut p = Project::new();
        p.add_track(crate::model::TrackKind::Video);
        p.tracks[0].clips.push(crate::model::Clip::new(77, crate::model::ClipKind::Video, "c", 0.0, 1.0));
        assert_eq!(track_target(Some(2), &p, &[77]), Some(2), "the hovered track wins");
        assert_eq!(track_target(None, &p, &[77]), Some(0), "no hover: the selected clip's track");
        assert_eq!(track_target(Some(99), &p, &[77]), Some(0), "a stale hover index falls back");
        assert_eq!(track_target(None, &p, &[]), None);
    }

    /// Ripple Delete In/Out and Extract are one arm here (claimed before actions.rs's legacy one).
    #[test]
    fn ripple_delete_in_out_is_extract() {
        let src = include_str!("trim_actions.rs");
        let act = &src[src.find("pub(super) fn act(").unwrap()..src.find("#[cfg(test)]").unwrap()];
        assert!(act.contains("LiftInOut | ExtractInOut | RippleDeleteInOut =>"));
    }

    /// `App::push_undo_labeled`/`after_edit` need a live `App` (see `tools_registry_tests.rs`'s doc
    /// comment on why one isn't buildable in a test), so this pins the structural property instead:
    /// every mutating arm above goes through the shared `commit` helper, never `push_undo_labeled`
    /// directly - the thing that actually makes "snapshot only if changed" hold for all 20+ arms
    /// instead of relying on each one to get its own snapshot/push pair right.
    #[test]
    fn every_mutation_goes_through_commit() {
        let src = include_str!("trim_actions.rs");
        let fn_start = src.find("pub(super) fn act(").expect("act() must exist");
        let commit_fn_start = src.find("fn commit<T: Changed>").expect("commit() must exist");
        // bounded to act()'s own body - the trailing #[cfg(test)] mod below (this very test file,
        // included via include_str!) mentions "push_undo_labeled" in doc comments/assertions, which
        // would otherwise false-positive this scan.
        let test_mod_start = src.find("#[cfg(test)]").expect("this test module must exist");
        let body = &src[fn_start..test_mod_start];
        // commit() itself is defined earlier in the file and legitimately calls push_undo_labeled -
        // only act()'s own arms (this slice) must never call it directly.
        assert!(fn_start > commit_fn_start, "commit() must be defined before act()");
        assert!(
            !body.contains("push_undo_labeled"),
            "act()'s own match arms must call the shared commit() helper, not push_undo_labeled directly"
        );
    }
}
