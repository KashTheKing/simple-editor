//! The Inspector's Timing section: where one clip sits, as numbers to read and type - Start, End, Duration,
//! Source In (`ui::time_field`s) and Track. Each value does what the matching drag on the timeline does: linked
//! clips move together and trim where they share the edge, a magnetic track closes up behind a trim, a locked
//! track takes nothing. A value lands exactly or not at all: what does not fit leaves the project as it was and
//! says why under its row, which a drag cannot.

use crate::model::{Clip, ClipKind, Id, Project, TrackKind};
use crate::ui::inspector::mark;
use crate::ui::{edit_start, prop_field, time_field, timecode};
use eframe::egui::{self, Response};

/// Why a value was refused: the note under its row and the sentence in the note's tooltip.
#[derive(Clone, Debug)]
struct Refused {
    note: &'static str,
    why: String,
}

type Done = Result<(), Refused>;

fn no(note: &'static str, why: impl Into<String>) -> Done {
    Err(Refused { note, why: why.into() })
}

fn no_room() -> Done {
    no("No room", "Another clip is in the way")
}

/// Refuses when the track of any clip in `ids` is locked.
fn unlocked(p: &Project, ids: &[Id]) -> Done {
    match ids.iter().filter_map(|&id| p.track_of(id)).find(|&ti| p.locked_of(ti)) {
        Some(ti) => no("Locked track", format!("{} is locked", p.tracks[ti].name)),
        None => Ok(()),
    }
}

/// The nearest frame of a typed time counts as that time (the fields show whole frames).
fn half_frame(p: &Project) -> f64 {
    0.5 * p.frame_dur() + 1e-6
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-5
}

// The edits. Each may leave `p` half done when it refuses: `commit` runs them on a copy.

/// Move `id`, with all that is linked to it, so that it starts at `t`.
fn set_start(p: &mut Project, id: Id, t: f64, gapless: bool) -> Done {
    let Some(old) = p.clip(id).map(|c| c.start) else { return Ok(()) };
    let ids = p.expand_links(&[id]);
    unlocked(p, &ids)?;
    if gapless {
        return no("Auto Close Gaps is on", "Auto Close Gaps (Timeline menu) decides where clips start");
    }
    let dt = p.snap_frame(t) - old;
    if ids.iter().filter_map(|&i| p.clip(i)).any(|c| c.start + dt < -1e-6) {
        return no("No room", "A linked clip would start before the timeline does");
    }
    if p.move_clips(&ids, dt, 0, None) {
        Ok(())
    } else {
        no_room()
    }
}

/// Trim the right edge of `id`, and of the linked clips that end with it, to `t`.
fn set_end(p: &mut Project, id: Id, t: f64) -> Done {
    let Some(c) = p.clip(id).cloned() else { return Ok(()) };
    let mut ids = vec![id];
    ids.extend(p.linked(id).into_iter().filter(|&i| i != id && p.clip(i).is_some_and(|l| near(l.end(), c.end()))));
    unlocked(p, &ids)?;
    let half = half_frame(p);
    let clips: Vec<&Clip> = ids.iter().filter_map(|&i| p.clip(i)).collect();
    let first = clips.iter().map(|l| l.start).fold(f64::MIN, f64::max);
    if t < first + half {
        return no("Too short", format!("The end must be after {}", timecode(first, p.fps)));
    }
    let last = clips.iter().map(|l| l.start + p.max_clip_duration(l)).fold(f64::MAX, f64::min);
    if t > last + half {
        let long = timecode(last - c.start, p.fps);
        return no("No more media", format!("The source ends there: this clip can be {long} long"));
    }
    let t = t.min(last);
    if near(t, c.end()) {
        return Ok(());
    }
    let ok = if p.track_of(id).is_some_and(|ti| p.tracks[ti].magnetic) {
        // as the drag there: this clip's trim moves what is after it, the linked ones follow into that room
        p.ripple_trim_linked(&ids, false, t, true)
    } else {
        let edges: Vec<(Id, bool)> = ids.iter().map(|&i| (i, false)).collect();
        p.trim_edges(&edges, t - c.end(), false)
    };
    if ok && ids.iter().all(|&i| p.clip(i).is_some_and(|l| near(l.end(), t))) {
        Ok(())
    } else {
        no_room()
    }
}

/// Clips whose source window `Project::slip` moves.
fn slips(p: &Project, c: &Clip) -> bool {
    matches!(c.kind, ClipKind::Video | ClipKind::Audio) && c.freeze.is_none() && p.asset(c.asset).is_some()
}

/// `slips`, and its first frame is the start of that window: not on stills, freezes, reversed or remapped clips.
fn has_source_in(p: &Project, c: &Clip) -> bool {
    slips(p, c) && !c.reverse && c.time_map.is_none() && p.asset(c.asset).is_some_and(|a| a.html.is_none())
}

/// Slip `id`, with all that is linked to it, so that it starts at source time `t`.
fn set_source_in(p: &mut Project, id: Id, t: f64) -> Done {
    let Some(old) = p.clip(id).map(|c| c.src_in) else { return Ok(()) };
    let ids: Vec<Id> = p.expand_links(&[id]).into_iter().filter(|&i| p.clip(i).is_some_and(|c| slips(p, c))).collect();
    unlocked(p, &ids)?;
    // every one of them by the same amount, or the sound leaves the picture
    let (mut lo, mut hi) = (f64::MIN, f64::MAX);
    for c in ids.iter().filter_map(|&i| p.clip(i)) {
        let len = p.asset(c.asset).map_or(0.0, |a| a.duration);
        lo = lo.max(-c.src_in);
        hi = hi.min((len - c.src_end()).max(0.0));
    }
    let (d, half) = (t - old, half_frame(p));
    if d < lo - half || d > hi + half {
        let (a, b) = (timecode(old + lo, p.fps), timecode(old + hi, p.fps));
        return no("No more media", format!("At this length the source can start from {a} to {b}"));
    }
    p.slip(&ids, d.min(hi).max(lo));
    Ok(())
}

/// Put `id` alone on track `to` (of its kind), at the time it has.
fn set_track(p: &mut Project, id: Id, to: usize) -> Done {
    let Some(ti) = p.track_of(id).filter(|&ti| ti != to) else { return Ok(()) };
    unlocked(p, &[id])?;
    if p.locked_of(to) {
        return no("Locked track", format!("{} is locked", p.tracks[to].name));
    }
    let kind = p.tracks[ti].kind;
    let list = if kind == TrackKind::Video { p.video_tracks() } else { p.audio_tracks() };
    let at = |x: usize| list.iter().position(|&i| i == x).map(|i| i as i32);
    let Some(d) = at(to).zip(at(ti)).map(|(a, b)| a - b) else { return Ok(()) };
    if p.move_clips(&[id], 0.0, d, Some(kind)) {
        Ok(())
    } else {
        no_room()
    }
}

/// What the section shows of a clip. A note stands while this stays as it was.
type Place = (Id, usize, [f64; 4]);

fn place(p: &Project, id: Id) -> Option<Place> {
    let c = p.clip(id)?;
    Some((id, p.track_of(id)?, [c.start, c.duration, c.src_in, c.speed]))
}

fn note_id() -> egui::Id {
    egui::Id::new("inspector_refused")
}

/// Remember (or drop) why row `row` of clip `id` refused its value.
fn set_note(ui: &egui::Ui, p: &Project, id: Id, row: &'static str, why: Option<Refused>) {
    ui.data_mut(|d| match (why, place(p, id)) {
        (Some(why), Some(at)) => {
            d.insert_temp(note_id(), (at, row, why));
            d.insert_temp(note_id().with("seen"), false);
        }
        _ => d.remove::<(Place, &'static str, Refused)>(note_id()),
    });
}

/// The note under row `row`, if its last value was refused and the clip is where it was then.
fn show_note(ui: &mut egui::Ui, p: &Project, id: Id, row: &'static str) {
    let Some((at, r, why)) = ui.data(|d| d.get_temp::<(Place, &'static str, Refused)>(note_id())) else { return };
    if place(p, id) != Some(at) {
        return set_note(ui, p, id, row, None);
    }
    if r != row {
        return;
    }
    let warn = ui.visuals().warn_fg_color;
    prop_field(ui, "", |ui| {
        let r = ui.add(egui::Label::new(egui::RichText::new(why.note).color(warn)).wrap());
        mark(ui, &format!("refused_{row}"), &r);
        // once, when it appears: the row may be the last one in view
        let seen = note_id().with("seen");
        if ui.data_mut(|d| d.remove_temp::<bool>(seen)).is_some() {
            r.scroll_to_me(None);
        }
        r.on_hover_text(&why.why);
    });
}

/// Speed's own refusal, as the Speed / Retime window says it (`inspector_audio::speed_rows`).
pub(super) fn speed_refused(ui: &egui::Ui, p: &Project, id: Id, refused: bool) {
    let why = Refused { note: crate::ui::retime::NO_ROOM, why: "Move the next clip away first".into() };
    set_note(ui, p, id, "Speed", refused.then_some(why));
}

pub(super) fn show_speed_note(ui: &mut egui::Ui, p: &Project, id: Id) {
    show_note(ui, p, id, "Speed");
}

/// Run `op` for what row `row` was changed to: on a copy, so a refusal changes nothing, and with one undo step
/// per typed value or drag that moved the clip.
fn commit(
    ui: &egui::Ui,
    project: &mut Project,
    id: Id,
    row: &'static str,
    r: &Response,
    undo: &mut dyn FnMut(&Project),
    op: impl FnOnce(&mut Project) -> Done,
) -> bool {
    // a drag has its step from the first move that worked, not from the press
    let stepped = egui::Id::new("inspector_timing_stepped");
    if edit_start(r) {
        ui.data_mut(|d| d.remove::<bool>(stepped));
    }
    if !r.changed() {
        return false;
    }
    let mut next = project.clone();
    let res = op(&mut next);
    let moved = res.is_ok() && place(&next, id) != place(project, id);
    if moved {
        if ui.data(|d| d.get_temp::<bool>(stepped)).is_none() {
            undo(project);
        }
        ui.data_mut(|d| d.insert_temp(stepped, true));
        *project = next;
    }
    set_note(ui, project, id, row, res.err());
    ui.ctx().request_repaint(); // the note, or the other rows, one frame later
    moved
}

/// The rows, for clip `id`. `gapless`: Auto Close Gaps is on. True when the project changed.
pub(super) fn rows(
    ui: &mut egui::Ui,
    project: &mut Project,
    id: Id,
    gapless: bool,
    undo: &mut dyn FnMut(&Project),
) -> bool {
    let fps = project.fps;
    let mut changed = false;
    let mut time = |ui: &mut egui::Ui, project: &mut Project, row: &'static str, v: fn(&Clip) -> f64, tip: &str, op: &dyn Fn(&mut Project, f64) -> Done| {
        let Some(mut t) = project.clip(id).map(v) else { return };
        let r = prop_field(ui, row, |ui| time_field(ui, &mut t, fps, 0.0..=1e6)).on_hover_text(tip);
        mark(ui, &format!("timing_{row}"), &r);
        changed |= commit(ui, project, id, row, &r, undo, |p| op(p, t));
        show_note(ui, project, id, row);
    };
    time(ui, project, "Start", |c| c.start, "Moves the clip and what is linked to it", &|p, t| set_start(p, id, t, gapless));
    time(ui, project, "End", |c| c.end(), "Trims the right edge", &|p, t| set_end(p, id, p.snap_frame(t)));
    time(ui, project, "Duration", |c| c.duration, "Trims the right edge", &|p, t| {
        let start = p.clip(id).map_or(0.0, |c| c.start);
        set_end(p, id, start + p.snap_frame(t))
    });
    if project.clip(id).is_some_and(|c| has_source_in(project, c)) {
        let tip = "The part of the source it shows: the time in the file its first frame comes from";
        time(ui, project, "Source In", |c| c.src_in, tip, &|p, t| set_source_in(p, id, t));
    }
    let Some(ti) = project.track_of(id) else { return changed };
    let mut to = ti;
    let kind = project.tracks[ti].kind;
    // in the timeline's order: the top video track first
    let list = if kind == TrackKind::Video { project.video_tracks().into_iter().rev().collect() } else { project.audio_tracks() };
    let mut r = prop_field(ui, "Track", |ui| {
        let cb = egui::ComboBox::from_id_salt("timing_track").selected_text(&project.tracks[ti].name).width(ui.available_width().min(92.0));
        cb.show_ui(ui, |ui| {
            for i in list {
                ui.selectable_value(&mut to, i, &project.tracks[i].name);
            }
        })
        .response
    });
    mark(ui, "timing_Track", &r);
    if to != ti {
        r.mark_changed();
    }
    changed |= commit(ui, project, id, "Track", &r, undo, |p| set_track(p, id, to));
    show_note(ui, project, id, "Track");
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Asset;

    /// A 10 s video with one sound stream at 30 fps, placed at `at` on V1 / A1: (project, picture, sound).
    fn pair(at: f64) -> (Project, Id, Id) {
        let a: Asset = serde_json::from_str(
            r#"{"id":0,"path":"C:/v.mp4","kind":"Video","duration":10.0,"width":64,"height":64,"fps":30.0,
                "audio_streams":[{"index":0,"channels":2,"sample_rate":48000,"language":"","title":"","codec":"aac"}]}"#,
        )
        .unwrap();
        let mut p = Project::new();
        p.fps = 30.0;
        let a = p.add_asset(a);
        let ids = p.insert_asset_clips(a, at, None);
        assert_eq!(ids.len(), 2, "picture and sound");
        (p, ids[0], ids[1])
    }

    fn at(p: &Project, id: Id) -> (f64, f64, f64) {
        let c = p.clip(id).unwrap();
        (c.start, c.duration, c.src_in)
    }

    fn note(r: Done) -> &'static str {
        r.expect_err("refused").note
    }

    /// The review's DL1: a sound left longer than its picture (an L-cut). Trimming the picture closes V1 and A1 up, and the
    /// next sound would land on the one that still runs.
    #[test]
    fn a_trim_never_closes_up_over_a_longer_linked_clip() {
        let (mut p, v, a) = pair(0.0);
        let asset = p.assets[0].id;
        let next = p.insert_asset_clips(asset, 10.0, None);
        let ti = p.track_of(v).unwrap();
        p.tracks[ti].magnetic = true;
        assert!(p.trim_edges(&[(v, false)], -2.0, false), "the picture ends at 8, the sound at 10");
        let before = p.clone();
        assert_eq!(note(set_end(&mut p.clone(), v, 5.0)), "No room");
        assert!(!p.ripple_trim_linked(&[v], false, 5.0, true));
        assert_eq!(p.to_json(), before.to_json(), "refused: nothing moved");
        // with the sound as long as the picture they go together, and what is after them closes up
        assert!(p.trim_edges(&[(a, false)], -2.0, false));
        assert!(set_end(&mut p, v, 5.0).is_ok());
        assert_eq!((at(&p, v).1, at(&p, a).1), (5.0, 5.0));
        assert_eq!((at(&p, next[0]).0, at(&p, next[1]).0), (7.0, 7.0));
    }

    #[test]
    fn speed_reverse_freeze_and_time_map_keep_their_source() {
        // 2x: 5 s long, Duration 4 plays 8 s of source, 6 would need 12
        let (mut p, v, a) = pair(0.0);
        assert!(p.set_speed(&[v], 2.0, false));
        assert!(set_end(&mut p, v, 4.0).is_ok());
        assert_eq!((at(&p, v), at(&p, a)), ((0.0, 4.0, 0.0), (0.0, 4.0, 0.0)));
        assert_eq!(note(set_end(&mut p, v, 6.0)), "No more media");
        assert!(set_source_in(&mut p, v, 1.5).is_ok(), "the source has 2 s to spare");
        assert_eq!((at(&p, v).2, at(&p, a).2), (1.5, 1.5));
        assert_eq!(note(set_source_in(&mut p, v, 3.0)), "No more media");

        // reversed: the right edge is the earliest source time
        let (mut p, v, a) = pair(0.0);
        assert!(p.set_speed(&[v], 1.0, true));
        assert!(!has_source_in(&p, p.clip(v).unwrap()));
        assert!(set_end(&mut p, v, 7.0).is_ok());
        assert_eq!((at(&p, v), at(&p, a)), ((0.0, 7.0, 3.0), (0.0, 7.0, 3.0)));
        assert!(set_end(&mut p, v, 10.0).is_ok());
        assert_eq!(note(set_end(&mut p, v, 10.5)), "No more media");

        // a freeze holds as long as asked
        let (mut p, v, _) = pair(0.0);
        let held = p.freeze_at(4.0, &[v]);
        let held = *held.iter().find(|&&i| p.track_of(i) == Some(p.video_tracks()[0])).unwrap();
        assert!(!has_source_in(&p, p.clip(held).unwrap()));
        let end = p.clip(held).unwrap().end();
        assert!(set_end(&mut p, held, end - 0.5).is_ok());
        assert!(near(p.clip(held).unwrap().end(), end - 0.5) && p.clip(held).unwrap().freeze.is_some());

        // remapped: the map ends where the clip does
        let (mut p, v, a) = pair(0.0);
        assert!(p.time_remap_enable(v));
        assert!(!has_source_in(&p, p.clip(v).unwrap()));
        assert!(set_end(&mut p, v, 6.0).is_ok());
        assert!(near(p.clip(v).unwrap().duration, 6.0) && near(p.clip(a).unwrap().duration, 6.0));
        assert!(near(p.clip(v).unwrap().time_map.as_ref().unwrap().duration(), 6.0));
        assert!(set_start(&mut p, v, 3.0, false).is_ok());
        assert!(near(p.clip(v).unwrap().start, 3.0) && near(p.clip(v).unwrap().duration, 6.0));
    }

    #[test]
    fn stills_and_sequences_trim_freely() {
        let (mut p, _, _) = pair(0.0);
        let v2 = p.add_track(TrackKind::Video);
        for (id, kind) in [(900, ClipKind::Image), (901, ClipKind::Text), (902, ClipKind::Sequence)] {
            p.tracks[v2].clips = vec![Clip::new(id, kind, "x", 1.0, 2.0)];
            assert!(!has_source_in(&p, p.clip(id).unwrap()), "{kind:?}");
            assert!(set_end(&mut p, id, 61.0).is_ok(), "{kind:?}: no media to run out of");
            assert!(set_start(&mut p, id, 0.0, false).is_ok());
            assert_eq!((at(&p, id).0, at(&p, id).1), (0.0, 60.0), "{kind:?}");
        }
    }

    /// A nested sequence and its audio twin are linked: they move and trim as one.
    #[test]
    fn a_nested_sequence_keeps_its_sound() {
        let (mut p, v, a) = pair(1.0);
        assert!(p.nest_selection(&[v, a], "Nested").is_some());
        let nested = |t: usize| p.tracks[t].clips.iter().find(|c| c.kind == ClipKind::Sequence).map(|c| c.id);
        let s = nested(p.video_tracks()[0]).unwrap();
        let ids = p.linked(s);
        assert_eq!(ids.len(), 2, "with its audio twin");
        assert!(set_start(&mut p, s, 2.0, false).is_ok());
        assert!(set_end(&mut p, s, 8.0).is_ok());
        for id in ids {
            let c = p.clip(id).unwrap();
            assert_eq!((c.start, c.end()), (2.0, 8.0));
        }
    }

    #[test]
    fn linked_edges_part_only_where_they_differ() {
        // an L-cut: the sound runs on by itself, so End trims the picture alone
        let (mut p, v, a) = pair(2.0);
        assert!(p.trim_edges(&[(v, false)], -4.0, false));
        assert!(set_end(&mut p, v, 5.0).is_ok());
        assert_eq!((p.clip(v).unwrap().end(), p.clip(a).unwrap().end()), (5.0, 12.0));
        // a J-cut: the sound starts 1 s earlier, so Start stops where it reaches 0
        let (mut p, v, a) = pair(2.0);
        assert!(p.trim_edges(&[(v, true)], 1.0, false));
        assert_eq!(note(set_start(&mut p, v, 0.5, false)), "No room");
        assert!(set_start(&mut p, v, 1.0, false).is_ok());
        assert_eq!((p.clip(v).unwrap().start, p.clip(a).unwrap().start), (1.0, 0.0));
        // and both end together: no end before the later start
        assert_eq!(note(set_end(&mut p, a, 0.5)), "Too short");
        // the sound of another length refuses for both
        let (mut p, v, a) = pair(0.0);
        assert!(set_end(&mut p, v, 6.0).is_ok());
        p.clip_mut(a).unwrap().src_in = 3.0;
        assert_eq!(note(set_end(&mut p, v, 8.0)), "No more media");
        assert_eq!(note(set_source_in(&mut p, v, 2.0)), "No more media");
        assert!(set_source_in(&mut p, v, 1.0).is_ok());
        assert_eq!((at(&p, v).2, at(&p, a).2), (1.0, 4.0));
    }

    #[test]
    fn neighbours_locks_and_magnetic_tracks() {
        let (mut p, v, a) = pair(0.0);
        assert!(set_end(&mut p, v, 4.0).is_ok());
        let ti = p.track_of(v).unwrap();
        p.tracks[ti].clips.push(Clip::new(900, ClipKind::Text, "next", 6.0, 2.0));
        assert!(set_end(&mut p, v, 6.0).is_ok(), "up to the neighbour");
        assert_eq!(note(set_end(&mut p, v, 6.5)), "No room");
        assert_eq!(note(set_start(&mut p, v, 1.0, false)), "No room");
        assert!(set_start(&mut p, v, 8.0, false).is_ok(), "past it");
        assert_eq!((at(&p, v).0, at(&p, a).0), (8.0, 8.0));
        assert_eq!(note(set_start(&mut p, v, 9.0, true)), "Auto Close Gaps is on");

        // a linked clip on a locked track holds all of it
        let ai = p.track_of(a).unwrap();
        p.tracks[ai].locked = true;
        for r in [set_start(&mut p, v, 9.0, false), set_end(&mut p, v, 9.0), set_source_in(&mut p, v, 1.0)] {
            assert_eq!(note(r), "Locked track");
        }
        p.tracks[ai].locked = false;

        // a magnetic track closes up behind the trim
        let (mut p, v, a) = pair(0.0);
        let ti = p.track_of(v).unwrap();
        p.tracks[ti].clips.push(Clip::new(900, ClipKind::Text, "next", 10.0, 2.0));
        (p.tracks[ti].magnetic, p.tracks[ti].ripple) = (true, Some(true));
        assert!(set_end(&mut p, v, 4.0).is_ok());
        assert_eq!((at(&p, v).1, at(&p, a).1, p.clip(900).unwrap().start), (4.0, 4.0, 4.0));
        assert!(set_end(&mut p, v, 5.0).is_ok());
        assert_eq!((at(&p, v).1, at(&p, a).1, p.clip(900).unwrap().start), (5.0, 5.0, 5.0));
    }

    #[test]
    fn a_track_of_its_kind_takes_the_clip_alone() {
        let (mut p, v, a) = pair(1.0);
        let (v1, v2) = (p.track_of(v).unwrap(), p.add_track(TrackKind::Video));
        assert!(set_track(&mut p, v, v2).is_ok());
        assert_eq!((p.track_of(v), at(&p, v).0, at(&p, a).0), (Some(v2), 1.0, 1.0));
        p.tracks[v1].clips.push(Clip::new(900, ClipKind::Text, "there", 2.0, 2.0));
        assert_eq!(note(set_track(&mut p, v, v1)), "No room");
        p.tracks[v1].clips.clear();
        p.tracks[v1].locked = true;
        assert_eq!(note(set_track(&mut p, v, v1)), "Locked track");
    }

    /// The fields show whole frames, so a source that ends between two still takes the time they show.
    #[test]
    fn a_shown_length_can_be_typed_back() {
        let (mut p, v, a) = pair(0.0);
        let id = p.clip(v).unwrap().asset;
        p.assets.iter_mut().find(|x| x.id == id).unwrap().duration = 9.99;
        for i in [v, a] {
            p.clip_mut(i).unwrap().duration = 5.0;
        }
        assert_eq!(timecode(9.99, 30.0), "00:00:10:00");
        assert!(set_end(&mut p, v, 10.0).is_ok());
        assert_eq!((at(&p, v).1, at(&p, a).1), (9.99, 9.99), "the last frame there is, for both");
        assert_eq!(note(set_end(&mut p, v, 10.1)), "No more media");
    }
}
