//! A media file replaced on disk while the project shows it: another app exported it again, a sync brought a
//! newer one. macOS lets that happen under an open decoder, which then goes on reading the old file for ever
//! (Windows refuses the replacement), so the files are looked at every two seconds off the UI thread and a
//! changed one is let go and read again.

use super::*;
use crate::model::Asset;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::OnceLock;

/// What tells one state of a file from another.
type Stamp = (u64, u64, u64, i64, i64);

fn stamp(path: &str) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    Some((m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec()))
}

/// The files being watched: as last read, and a state seen once (it may still be growing).
#[derive(Default)]
struct Seen(HashMap<String, (Stamp, Option<Stamp>)>);

impl Seen {
    /// One look at `paths`: the ones that changed and then stood still for a whole look. A file that is gone is
    /// the Library's offline mark, not a change; when it comes back different, it counts.
    fn look(&mut self, paths: &[String], stamp: impl Fn(&str) -> Option<Stamp>) -> Vec<String> {
        self.0.retain(|k, _| paths.contains(k));
        let mut out = Vec::new();
        for p in paths {
            let Some(now) = stamp(p) else { continue };
            match self.0.get_mut(p) {
                None => drop(self.0.insert(p.clone(), (now, None))),
                Some((was, _)) if *was == now => {}
                Some((was, next)) if *next == Some(now) => {
                    (*was, *next) = (now, None);
                    out.push(p.clone());
                }
                Some((_, next)) => *next = Some(now),
            }
        }
        out
    }
}

struct Watch {
    paths: Mutex<Vec<String>>,
    changed: Mutex<Receiver<(String, Option<Asset>)>>,
    next: Mutex<Option<Instant>>,
}

fn watch(ctx: &egui::Context) -> &'static Watch {
    static W: OnceLock<Watch> = OnceLock::new();
    W.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new().name("media-watch".into()).spawn(move || run(ctx, tx));
        Watch { paths: Mutex::new(Vec::new()), changed: Mutex::new(rx), next: Mutex::new(None) }
    })
}

fn run(ctx: egui::Context, tx: Sender<(String, Option<Asset>)>) {
    let mut seen = Seen::default();
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let paths = lock(&watch(&ctx).paths).clone();
        for p in seen.look(&paths, stamp) {
            if crate::mac::sys::replaced_by_us(Path::new(&p)) {
                continue; // Overwrite, Save Tags
            }
            // (its length and size may be new too)
            let probed = crate::engine::import::guarded_probe(&p, media::Backend::Auto, Duration::from_secs(20)).ok();
            if tx.send((p, probed)).is_err() {
                return;
            }
            ctx.request_repaint();
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Is `a` the file `new` (a subclip keeps its range) with something else said about it?
fn outdated(a: &Asset, new: &Asset) -> bool {
    let is = |a: &Asset| (a.duration, a.width, a.height, a.fps, a.audio_streams.len());
    a.path == new.path && a.range.is_none() && (is(a) != is(new) || a.codec != new.codec)
}

/// Take what the new file is like into every asset of it. True when it differs.
fn refresh(project: &mut Project, new: &Asset) -> bool {
    let mut changed = false;
    for a in project.assets.iter_mut().filter(|a| outdated(a, new)) {
        (a.duration, a.width, a.height, a.fps) = (new.duration, new.width, new.height, new.fps);
        (a.codec, a.audio_streams) = (new.codec.clone(), new.audio_streams.clone());
        changed = true;
    }
    changed
}

/// The replaced files as they were read again, each with the state of the file that was read.
#[derive(Default)]
pub(super) struct Facts(Vec<(Stamp, Asset)>);

/// After an edit: undo, redo and the History bring back a whole project, and with it what its files were like
/// before they were replaced. (The watcher has seen the change already and does not report it again.)
pub(super) fn keep(app: &mut App) {
    let App { replaced, project, .. } = app;
    replaced.0.retain(|(s, new)| {
        if !project.assets.iter().any(|a| outdated(a, new)) {
            return true;
        }
        // (another one by now: imported again, or the watcher is about to say so)
        let same = stamp(&new.path) == Some(*s);
        if same {
            refresh(project, new);
        }
        same
    });
}

/// Per frame: hand the watcher the project's files (every two seconds) and read what changed again.
pub(super) fn tick(app: &mut App, ctx: &egui::Context) {
    if cfg!(test) {
        return; // (hundreds of headless apps in one process: the pieces are tested below)
    }
    let w = watch(ctx);
    let mut next = lock(&w.next);
    if next.is_none_or(|t| Instant::now() >= t) {
        *next = Some(Instant::now() + Duration::from_secs(2));
        let mut v: Vec<String> = app.project.assets.iter().filter(|a| a.html.is_none() && !a.path.is_empty()).map(|a| a.path.clone()).collect();
        v.sort();
        v.dedup();
        *lock(&w.paths) = v;
    }
    drop(next);
    let changed: Vec<(String, Option<Asset>)> = lock(&w.changed).try_iter().collect();
    for (p, probed) in changed {
        reload(app, &p, probed);
    }
}

fn reload(app: &mut App, path: &str, probed: Option<Asset>) {
    if !app.project.assets.iter().any(|a| a.path == path) {
        return;
    }
    if let Some(new) = probed.map(|n| Asset { path: path.into(), ..n }) {
        app.dirty |= refresh(&mut app.project, &new);
        app.replaced.0.retain(|(_, a)| a.path != path);
        app.replaced.0.extend(stamp(path).map(|s| (s, new)));
    }
    app.player.release_files();
    if let Some(s) = app.source.as_mut() {
        s.player.release_files();
    }
    app.thumbs.clear();
    app.waveforms.clear();
    app.proxy_scan_at = None; // (a proxy is named after its source's date: the old one no longer counts)
    app.player.set_project(&app.project);
    app.toast(format!("{} changed on disk: the new version is shown", crate::paths::name(path)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replaced_file_is_reported_once_it_stands_still() {
        let dir = std::env::temp_dir().join(format!("se-replaced-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.mp4");
        std::fs::write(&f, b"one").unwrap();
        let paths = vec![f.to_string_lossy().into_owned()];
        let mut s = Seen::default();
        assert!(s.look(&paths, stamp).is_empty() && s.look(&paths, stamp).is_empty(), "as it was");
        // another app writes beside it and renames over it: the same length, another file
        let held = std::fs::File::open(&f).unwrap();
        std::fs::write(dir.join("new"), b"two").unwrap();
        std::fs::rename(dir.join("new"), &f).unwrap();
        assert!(s.look(&paths, stamp).is_empty(), "first sight: it may still be written");
        assert_eq!(s.look(&paths, stamp), paths);
        assert!(s.look(&paths, stamp).is_empty(), "once");
        assert_eq!(std::io::read_to_string(held).unwrap(), "one", "what an open decoder would go on showing");
        // written in place, growing
        std::fs::write(&f, b"three!").unwrap();
        assert!(s.look(&paths, stamp).is_empty());
        std::fs::write(&f, b"three!!").unwrap();
        assert!(s.look(&paths, stamp).is_empty());
        assert_eq!(s.look(&paths, stamp), paths);
        // gone is not changed; back as it was is not either
        std::fs::rename(&f, dir.join("away")).unwrap();
        assert!(s.look(&paths, stamp).is_empty());
        std::fs::rename(dir.join("away"), &f).unwrap();
        assert!(s.look(&paths, stamp).is_empty() && s.look(&paths, stamp).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_new_length_and_size_reach_the_asset_but_not_its_subclips() {
        let mut p = Project::new();
        let mut a = crate::engine::import::placeholder("/v/a.mp4");
        (a.duration, a.width) = (10.0, 1280);
        let id = p.add_asset(a.clone());
        let sub = p.add_subclip(id, 1.0, 2.0, None).unwrap();
        (a.duration, a.width) = (12.0, 1920);
        assert!(refresh(&mut p, &a) && !refresh(&mut p, &a));
        assert_eq!((p.asset(id).unwrap().duration, p.asset(id).unwrap().width), (12.0, 1920));
        assert_eq!(p.asset(sub).unwrap().range, Some((1.0, 2.0)));
    }

    /// Undo and redo bring the edits back, not what the file was like before it was replaced.
    #[test]
    fn undo_keeps_what_the_replaced_file_is_like() {
        let mut app = super::super::tests::test_app("replaced-undo");
        let f = std::env::temp_dir().join(format!("se-replaced-undo-{}.mp4", std::process::id()));
        std::fs::write(&f, b"one").unwrap();
        let mut a = crate::engine::import::placeholder(&f.to_string_lossy());
        (a.duration, a.width, a.height) = (4.0, 1280, 720);
        let id = app.project.add_asset(a.clone());
        let is = |app: &App| app.project.asset(id).map(|a| (a.duration, a.width, a.height));
        push_undo_json(&mut app.undo, &mut app.redo, app.project.to_json());
        app.project.add_text_clip(0.0, 5.0);
        app.after_edit();
        std::fs::write(&f, b"longer").unwrap();
        let mut new = a.clone();
        (new.duration, new.width, new.height) = (10.0, 640, 360);
        let path = a.path.clone();
        reload(&mut app, &path, Some(new));
        assert_eq!(is(&app), Some((10.0, 640, 360)));
        app.act(Action::Undo);
        assert_eq!((is(&app), app.project.duration()), (Some((10.0, 640, 360)), 0.0), "the edit is undone, the file is not");
        app.act(Action::Redo);
        assert_eq!((is(&app), app.project.duration()), (Some((10.0, 640, 360)), 5.0));
        // replaced once more, which the watcher has not told yet: what was read before is not put back
        std::fs::write(&f, b"another one").unwrap();
        app.project.asset_mut(id).unwrap().duration = 7.0;
        app.after_edit();
        assert_eq!(is(&app), Some((7.0, 640, 360)));
        let _ = std::fs::remove_file(&f);
    }
}
