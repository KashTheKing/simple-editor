//! Pre-render ("movie mode"): render ranges at full quality into a cache so playback shows exactly what
//! an export would, without re-running the effect chain every frame.
//!
//! Cache: `Settings::cache_dir()/prerender/<hash>.rgba`, one file per second of timeline at project
//! resolution, keyed by a hash of everything affecting the picture in that second. A worker thread
//! renders whole seconds with the CPU compositor; the UI thread only hands out seconds and collects
//! finished ones, so a slow frame lands on the worker and never on a repaint.
//!
//! File layout: `SEPR` + version + width + height + frame count (u32 LE each), then that many
//! `width * height * 4` RGBA frames. `frame()` seeks to the one it needs, so a served frame costs one
//! read and never a whole second of RAM.
//!
//! Rendering decodes on the worker thread and, when the GPU renderer is up, composites by round-tripping
//! layers to the UI thread's GL context through a `GpuFrameRequest` - the same channel `export::GpuScratch`
//! uses, so movie mode gets the identical shaders the preview does. Falls back to the CPU `Compositor`
//! per-second if the GPU stops answering (renderer died, or it was never on).

use crate::engine::compose::Compositor;
use crate::engine::export::GpuFrameRequest;
use crate::engine::shapes::ShapeRasterizer;
use crate::engine::text::TextRasterizer;
use crate::media::{Backend, DecoderPool, Frame};
use crate::model::{ClipKind, Project, TrackKind};
use crate::settings::Settings;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

const MAGIC: &[u8; 4] = b"SEPR";
// 2: video clips apply fade in/out as opacity - old tiles rendered before that are stale
// 3: keys hash only the part of a nested sequence a second shows (old keys never match again)
const VERSION: u32 = 3;
const HEADER: u64 = 4 + 4 * 4;
/// Stop growing the cache past this (raw RGBA is big); the oldest files go first.
pub const CACHE_BUDGET: u64 = 8 << 30;

#[derive(Default)]
pub struct PreRender {
    /// Requested ranges, seconds, merged and clamped to whole seconds.
    ranges: Vec<(f64, f64)>,
    /// Whole seconds still to render, in order. A second stays here while a worker has it.
    queue: Vec<i64>,
    /// Seconds rendered this session with the key they were rendered under.
    done: Vec<(i64, u64)>,
    /// Seconds invalidated since they were rendered (never served, always re-rendered).
    dirty: Vec<i64>,
    /// Seconds handed to the worker, with the key each is rendering under.
    inflight: Vec<(i64, u64)>,
    /// Bumped by every invalidation; a job behind it is dropped mid-second.
    generation: Arc<AtomicU64>,
    /// Spawned on the first queued second, dropped when the queue drains.
    worker: Option<Worker>,
    // ---- ws:auto-render-cache ----
    /// Seconds the automatic planner wants (`set_auto`), most wanted first.
    auto: Vec<i64>,
    /// `auto`'s order by second: a queued second is handed out by it, the rest after, in time order.
    rank: std::collections::HashMap<i64, usize>,
    /// Hand out no new seconds (playback is running and must not compete); results are still collected.
    hold: bool,
    /// Disk budget for the folder (0 = `CACHE_BUDGET`).
    budget: u64,
    /// Bumped whenever the set of ready seconds may have changed (`ready`).
    rev: u64,
}

/// Seconds handed over at once: one rendering plus one waiting, so the worker never idles between
/// frames of the UI but an edit still gets picked up within a second of work.
const DEPTH: usize = 2;

/// The render worker. Dropping it closes the job channel, so the thread finishes its second and exits.
struct Worker {
    jobs: Sender<Job>,
    results: Receiver<(i64, u64, Res)>,
}

/// One second of timeline for one worker, against a snapshot of the project it was queued from.
struct Job {
    project: Arc<Project>,
    sec: i64,
    key: u64,
    w: u32,
    h: u32,
    n: u32,
    fps: f64,
    generation: u64,
    /// GPU compositor to round-trip frames through, when the renderer was on at request time.
    gpu: Option<Sender<GpuFrameRequest>>,
}

/// How a worker's second ended.
enum Res {
    /// Written and published.
    Done,
    /// An edit overtook it: still queued, re-rendered under the new key.
    Stale,
    /// Out of disk / no cache dir: give up on pre-rendering.
    Failed,
}

/// Per-worker scratch: a compositor with its own decoders and font cache.
struct Work {
    comp: Compositor,
    pool: DecoderPool,
    text: TextRasterizer,
    frame: Frame,
    shapes: ShapeRasterizer,
    spare: Vec<Frame>,
}

/// A half-written second; dropping it without `finish()` throws the temp file away.
struct Open {
    tmp: PathBuf,
    path: PathBuf,
    f: Option<std::io::BufWriter<std::fs::File>>,
}

impl Work {
    fn new() -> Self {
        Work {
            comp: Compositor::new(),
            pool: DecoderPool::new(Backend::Auto),
            text: TextRasterizer::new(),
            frame: Frame::default(),
            shapes: ShapeRasterizer::new(),
            spare: Vec::new(),
        }
    }

    /// One frame through the GPU: decode here, composite on the UI thread, exactly like `export::GpuScratch`.
    /// None = the renderer died or stopped answering - caller falls back to the CPU compositor.
    fn gpu_render(&mut self, project: &Project, t: f64, w: u32, h: u32, tx: &Sender<GpuFrameRequest>) -> Option<Frame> {
        let layers = crate::playback::decode_layers(
            project,
            t,
            w,
            h,
            &mut self.pool,
            &mut self.spare,
            &mut self.text,
            &mut self.shapes,
            &mut self.comp,
        );
        let (reply, rx) = std::sync::mpsc::sync_channel(1);
        tx.send(GpuFrameRequest { layers, t, w, h, nv12: false, bg: None, deep: false, buf: Frame::default(), reply }).ok()?;
        rx.recv_timeout(Duration::from_secs(5)).ok().flatten()
    }

    /// Render one whole second into the cache, streaming frames out as they are made (a second of 1080p
    /// RGBA is 250 MB, far too much to buffer). Decoding stays sequential, so the decoder never re-seeks.
    fn render_sec(&mut self, job: &Job, generation: &AtomicU64) -> Res {
        let Ok(mut o) = open_sec(job.key, job.w, job.h, job.n) else { return Res::Failed };
        let mut gpu = job.gpu.clone();
        for i in 0..job.n {
            if generation.load(Ordering::Relaxed) != job.generation {
                return Res::Stale; // an edit landed: dropping `o` deletes the half-written file
            }
            let t = job.sec as f64 + i as f64 / job.fps;
            let bytes = match gpu.as_ref().and_then(|tx| self.gpu_render(&job.project, t, job.w, job.h, tx)) {
                Some(f) => f.rgba,
                None => {
                    gpu = None; // dead for the rest of this second; the next second gets a fresh Job
                    self.comp.render(&job.project, t, job.w, job.h, &mut self.pool, &mut self.text, &mut self.frame);
                    // clone, not take: `Frame::resize` is a no-op when width/height already match, so an
                    // emptied-out rgba would stay empty on the next same-size render
                    self.frame.rgba.clone()
                }
            };
            if !o.write(&bytes) {
                return Res::Failed;
            }
        }
        if o.finish() {
            Res::Done
        } else {
            Res::Failed
        }
    }
}

impl Worker {
    fn new(generation: Arc<AtomicU64>) -> Worker {
        let (jobs, rx) = channel::<Job>();
        let (tx, results) = channel();
        // ponytail: one thread, measured, not guessed. A pool renders seconds concurrently, which means
        // one decoder per worker seeking into the same file: on 1080p H.264 two Media Foundation readers
        // bought nothing and four were 6x SLOWER than one (they each spawn a core's worth of internal
        // threads). Split by *source file* if a multi-track project ever needs the cores.
        std::thread::spawn(move || {
            crate::media::bg::lower_thread();
            let mut work = Work::new();
            while let Ok(job) = rx.recv() {
                let r = work.render_sec(&job, &generation);
                if tx.send((job.sec, job.key, r)).is_err() {
                    return;
                }
            }
        });
        Worker { jobs, results }
    }
}

impl Open {
    fn write(&mut self, b: &[u8]) -> bool {
        self.f.as_mut().is_some_and(|f| f.write_all(b).is_ok())
    }

    /// Flush the second and publish it (rename over the real name).
    fn finish(mut self) -> bool {
        let Some(f) = self.f.take() else { return false };
        let ok = f.into_inner().map_err(|e| e.into_error()).and_then(|_| std::fs::rename(&self.tmp, &self.path));
        if ok.is_err() {
            let _ = std::fs::remove_file(&self.tmp);
        }
        ok.is_ok()
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        if self.f.take().is_some() {
            let _ = std::fs::remove_file(&self.tmp);
        }
    }
}

/// Create the temp file for one second and write its header.
fn open_sec(key: u64, w: u32, h: u32, n: u32) -> std::io::Result<Open> {
    let path = path_for(key);
    let tmp = path.with_extension("tmp");
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
    f.write_all(MAGIC)?;
    for v in [VERSION, w, h, n] {
        f.write_all(&v.to_le_bytes())?;
    }
    Ok(Open { tmp, path, f: Some(f) })
}

impl PreRender {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mark a range dirty (an edit touched it).
    pub fn invalidate(&mut self, from: f64, to: f64) {
        // unconditional: the app invalidates the whole timeline per edit, so anything in flight is dead
        self.generation.fetch_add(1, Ordering::Relaxed);
        let (a, b) = (from.min(to), from.max(to));
        for s in sec_range(a, b) {
            self.done.retain(|(x, _)| *x != s);
            if !self.dirty.contains(&s) {
                self.dirty.push(s);
            }
            // a dirty second inside a requested range goes back on the queue
            let wanted =
                self.ranges.iter().any(|(x, y)| (s as f64) < *y && (s + 1) as f64 > *x) || self.rank.contains_key(&s);
            if wanted && !self.queue.contains(&s) {
                self.queue.push(s);
            }
        }
        self.queue.sort_unstable();
        self.rev += 1;
    }

    /// Queue [a, b) for rendering.
    pub fn request(&mut self, project: &Project, a: f64, b: f64) {
        let (a, b) = (a.min(b).max(0.0), b.max(a));
        if !(b > a) {
            return;
        }
        // merged, not appended: `after_edit` re-requests the whole timeline on every single edit, and an
        // unmerged list makes `segments()` and `progress()` - both drawn every frame - grow without end
        self.ranges.push((a, b));
        self.ranges.sort_by(|x, y| x.0.total_cmp(&y.0));
        let mut merged: Vec<(f64, f64)> = Vec::with_capacity(self.ranges.len());
        for (x, y) in self.ranges.drain(..) {
            match merged.last_mut() {
                Some(l) if x <= l.1 => l.1 = l.1.max(y),
                _ => merged.push((x, y)),
            }
        }
        self.ranges = merged;
        for s in sec_range(a, b) {
            let key = key_for(project, s);
            if self.done.contains(&(s, key)) || self.queue.contains(&s) {
                continue;
            }
            if path_for(key).exists() {
                self.done.push((s, key));
                self.dirty.retain(|d| *d != s);
                self.rev += 1;
                continue;
            }
            self.queue.push(s);
        }
        self.queue.sort_unstable();
    }

    // ---- ws:auto-render-cache ----
    /// The automatic planner's seconds, most wanted first. Seconds it no longer wants leave the queue
    /// (unless a requested range holds them); new ones join it without computing a key here - `tick`
    /// keys each one as it is handed out, and one already on disk is ready at no cost.
    pub fn set_auto(&mut self, order: Vec<i64>) {
        if order == self.auto {
            return;
        }
        let ranged = |s: i64, r: &[(f64, f64)]| r.iter().any(|(x, y)| (s as f64) < *y && (s + 1) as f64 > *x);
        self.rank = order.iter().enumerate().map(|(i, s)| (*s, i)).collect();
        let (rank, ranges, inflight) = (&self.rank, &self.ranges, &self.inflight);
        self.queue.retain(|s| rank.contains_key(s) || ranged(*s, ranges) || inflight.iter().any(|(x, _)| x == s));
        for &s in &order {
            let ready = !self.dirty.contains(&s) && self.done.iter().any(|(x, _)| *x == s);
            if s >= 0 && !ready && !self.queue.contains(&s) {
                self.queue.push(s);
            }
        }
        self.queue.sort_unstable();
        self.auto = order;
    }

    /// Hold (true) while playback runs: no new second is handed out, and the one being rendered stops
    /// at its next frame (it stays queued). Released, rendering carries on where it was.
    pub fn set_hold(&mut self, on: bool) {
        if on && !self.hold {
            self.generation.fetch_add(1, Ordering::Relaxed);
        }
        self.hold = on;
    }

    /// Keep the folder under `bytes` (0 = the built-in cap); never above the built-in cap.
    pub fn set_budget(&mut self, bytes: u64) {
        self.budget = if bytes == 0 { CACHE_BUDGET } else { bytes.min(CACHE_BUDGET) };
    }

    pub fn budget(&self) -> u64 {
        if self.budget == 0 {
            CACHE_BUDGET
        } else {
            self.budget
        }
    }

    /// Changes whenever `ready` may answer differently.
    pub fn rev(&self) -> u64 {
        self.rev
    }

    /// Seconds rendered and not invalidated since, with the key each was rendered under. Playback serves
    /// a second from it only after checking that key against its own project (`read_sec`).
    pub fn ready(&self) -> std::collections::HashMap<i64, u64> {
        self.done.iter().filter(|(s, _)| !self.dirty.contains(s)).copied().collect()
    }

    /// Collect finished seconds and keep the worker fed (call once per frame). Returns true while work
    /// is outstanding. The budget is ignored: rendering left the UI thread, so there is nothing to slice.
    /// `gpu`: the GPU renderer's request channel when it is on, so new jobs composite through it (falling
    /// back to the CPU compositor per-second if it stops answering); pass None to force CPU rendering.
    pub fn tick(&mut self, project: &Project, _budget_ms: f32, gpu: Option<Sender<GpuFrameRequest>>) -> bool {
        if self.queue.is_empty() {
            self.worker = None; // idle: closing the job channel lets the thread exit
            self.inflight.clear();
            return false;
        }
        let (w, h) = (project.width.max(1), project.height.max(1));
        let fps = if project.fps > 1.0 { project.fps } else { 30.0 };
        let n = fps.round().max(1.0) as u32;
        let generation = self.generation.clone();
        let worker = self.worker.take().unwrap_or_else(|| Worker::new(generation.clone()));
        let budget = self.budget();
        let PreRender { queue, done, dirty, inflight, rank, hold, rev, .. } = self;
        let mut landed = false;
        while let Ok((sec, key, r)) = worker.results.try_recv() {
            inflight.retain(|(s, _)| *s != sec);
            match r {
                // out of disk / no cache dir: stop trying, playback falls back to live render
                Res::Failed => {
                    queue.clear();
                    inflight.clear();
                    return false;
                }
                Res::Stale => {} // still queued, re-dispatched below under the new key
                Res::Done => {
                    queue.retain(|s| *s != sec);
                    dirty.retain(|d| *d != sec);
                    done.retain(|(s, _)| *s != sec); // one key per second: the newest
                    done.push((sec, key));
                    landed = true;
                    *rev += 1;
                }
            }
        }
        if landed {
            // an evicted second is no longer ready: drop it so the next request re-renders it
            let evicted = prune(&dir(), budget);
            done.retain(|(_, k)| !evicted.contains(k));
        }
        if *hold {
            // ws:auto-render-cache: playback first - keep collecting, hand out nothing
            if inflight.is_empty() {
                self.worker = None;
            } else {
                self.worker = Some(worker);
            }
            return false;
        }
        // keep the worker fed, off a snapshot of the project as it is right now
        let g = generation.load(Ordering::Relaxed);
        let mut snap: Option<Arc<Project>> = None;
        // seconds found already on disk this call: each costs a key, so a long run of them (an undo
        // back to a rendered state) is spread over a few frames instead of one long one
        let mut found = 0;
        while inflight.len() < DEPTH && found < 16 {
            // the planner's order first (`set_auto`), then time order
            let free = queue.iter().copied().filter(|s| !inflight.iter().any(|(x, _)| x == s));
            let Some(sec) = free.min_by_key(|s| (rank.get(s).copied().unwrap_or(usize::MAX), *s)) else { break };
            let key = key_for(project, sec);
            if path_for(key).exists() {
                queue.retain(|s| *s != sec);
                dirty.retain(|d| *d != sec);
                done.retain(|(s, _)| *s != sec);
                done.push((sec, key));
                *rev += 1;
                found += 1;
                continue;
            }
            let p = snap.get_or_insert_with(|| Arc::new(project.clone())).clone();
            let job = Job { project: p, sec, key, w, h, n, fps, generation: g, gpu: gpu.clone() };
            if worker.jobs.send(job).is_err() {
                queue.clear();
                return false;
            }
            inflight.push((sec, key));
        }
        self.worker = Some(worker);
        !self.queue.is_empty()
    }

    /// A pre-rendered frame for time t, when the cache holds a valid one.
    pub fn frame(&self, project: &Project, t: f64) -> Option<Arc<Frame>> {
        if t < 0.0 {
            return None;
        }
        let sec = t.floor() as i64;
        if self.dirty.contains(&sec) {
            return None;
        }
        let key = key_for(project, sec);
        if !self.done.contains(&(sec, key)) {
            return None;
        }
        let fps = if project.fps > 1.0 { project.fps } else { 30.0 };
        let i = ((t - sec as f64) * fps).floor().max(0.0) as u32;
        read_frame(&path_for(key), i, t).map(Arc::new)
    }

    /// Fraction of the requested range that is ready.
    pub fn progress(&self) -> f32 {
        let ranged = self.ranges.iter().map(|(a, b)| sec_range(*a, *b).count() as i64).sum::<i64>();
        let auto =
            self.auto.iter().filter(|s| !self.ranges.iter().any(|(a, b)| (**s as f64) < *b && (**s + 1) as f64 > *a));
        let total = ranged + auto.count() as i64;
        if total <= 0 {
            return 1.0;
        }
        let left = self.queue.len() as f32;
        (1.0 - left / total as f32).clamp(0.0, 1.0)
    }

    /// File stems (`<key>`) of the seconds rendered this session: the pruner keeps them for last.
    pub fn done_stems(&self) -> Vec<String> {
        self.done.iter().map(|(_, k)| format!("{k:016x}")).collect()
    }

    /// Requested ranges as merged runs of whole seconds with their state: `(from, to, ready)`.
    /// Drawn as the pre-render bar at the top of the timeline.
    pub fn segments(&self) -> Vec<(f64, f64, bool)> {
        let mut secs: Vec<(i64, bool)> = Vec::new();
        let auto = self.auto.iter().map(|s| *s..*s + 1); // ws:auto-render-cache
        for r in self.ranges.iter().map(|(a, b)| sec_range(*a, *b)).chain(auto) {
            for s in r {
                let ready = !self.dirty.contains(&s) && self.done.iter().any(|(x, _)| *x == s);
                match secs.iter_mut().find(|(x, _)| *x == s) {
                    Some(e) => e.1 |= ready,
                    None => secs.push((s, ready)),
                }
            }
        }
        secs.sort_by_key(|(s, _)| *s);
        let mut out: Vec<(f64, f64, bool)> = Vec::new();
        for (s, ready) in secs {
            match out.last_mut() {
                Some(l) if l.2 == ready && (l.1 - s as f64).abs() < 1e-9 => l.1 = (s + 1) as f64,
                _ => out.push((s as f64, (s + 1) as f64, ready)),
            }
        }
        out
    }

    // ---- ws:export-deliver ----
    /// `segments()` plus a realtime-safety flag per run: `(from, to, ready, heavy)`, heavy = some
    /// enabled clip on an active video track overlapping that second has effects or a node graph
    /// (the seconds a live preview may drop frames on). Data only - painting it on the ruler is
    /// wave-3 pro-timeline's job.
    #[allow(dead_code)] // unused until ws:pro-timeline (wave 3) paints the realtime-safety tint
    pub fn segments_with_heavy(&self, project: &Project) -> Vec<(f64, f64, bool, bool)> {
        let heavy_at = |s: f64, e: f64| {
            project.tracks.iter().enumerate().any(|(ti, t)| {
                t.kind == TrackKind::Video
                    && project.active(ti)
                    && t.clips
                        .iter()
                        .any(|c| c.enabled && c.start < e && c.end() > s && (c.has_effects() || c.graph.is_some()))
            })
        };
        let mut out: Vec<(f64, f64, bool, bool)> = Vec::new();
        for (from, to, ready) in self.segments() {
            // split each ready-run per second so heavy spans stay exact, then re-merge by both flags
            let mut s = from;
            while s < to {
                let e = (s + 1.0).min(to);
                let heavy = heavy_at(s, e);
                match out.last_mut() {
                    Some(l) if l.2 == ready && l.3 == heavy && (l.1 - s).abs() < 1e-9 => l.1 = e,
                    _ => out.push((s, e, ready, heavy)),
                }
                s = e;
            }
        }
        out
    }

    pub fn clear(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.ranges.clear();
        self.queue.clear();
        self.done.clear();
        self.dirty.clear();
        self.inflight.clear();
        self.worker = None;
        self.auto.clear();
        self.rank.clear();
        self.rev += 1;
    }
}

/// ws:auto-render-cache: the frame at `t` of second `sec`, rendered under `key`, from the cache file -
/// playback's read of a ready second. None when the file is gone or foreign.
pub fn read_sec(key: u64, sec: i64, fps: f64, t: f64) -> Option<Frame> {
    let fps = if fps > 1.0 { fps } else { 30.0 };
    let i = ((t - sec as f64) * fps + 1e-6).floor().max(0.0) as u32;
    read_frame(&path_for(key), i, t)
}

/// Whole seconds covered by [a, b).
fn sec_range(a: f64, b: f64) -> std::ops::Range<i64> {
    if !(b > a) || !a.is_finite() || !b.is_finite() {
        return 0..0;
    }
    a.max(0.0).floor() as i64..b.max(0.0).ceil() as i64
}

fn dir() -> PathBuf {
    Settings::cache_dir().join("prerender")
}

fn path_for(key: u64) -> PathBuf {
    dir().join(format!("{key:016x}.rgba"))
}

/// Hash of everything that changes the picture during second `sec`: format, and every clip (with its
/// effects, graph, mask and asset) visible in that second on an active video track. A nested sequence
/// counts only for what it shows during that second: the second is mapped through the sequence clip's
/// timing to a range of sequence time, and only the clips, transitions and assets there are hashed
/// (`hash_tracks`), so an edit elsewhere in a long nested sequence leaves this second's render valid.
pub fn key_for(project: &Project, sec: i64) -> u64 {
    let (a, b) = (sec as f64, sec as f64 + 1.0);
    let mut h = DefaultHasher::new();
    VERSION.hash(&mut h);
    project.width.hash(&mut h);
    project.height.hash(&mut h);
    project.fps.to_bits().hash(&mut h);
    project.scaler.hash(&mut h);
    sec.hash(&mut h);
    // (b itself is the next second's first frame)
    hash_tracks(&mut h, project, &project.tracks, a, b - 1e-9, project.fps, 0);
    if project.show_subtitles {
        project.subtitle_margin.to_bits().hash(&mut h);
        hash_json(&mut h, &project.subtitle_style);
        for cue in project.subtitles.iter().filter(|c| c.start < b && c.end > a) {
            hash_json(&mut h, cue);
        }
    }
    h.finish()
}

/// Mute / solo of `tracks[ti]` among its own timeline's tracks (`compose::track_active`'s rule).
fn track_on(tracks: &[crate::model::Track], ti: usize) -> bool {
    let t = &tracks[ti];
    if tracks.iter().any(|o| o.kind == t.kind && o.solo) {
        t.solo
    } else {
        !t.muted
    }
}

/// Hash what a timeline (`tracks`, the main one or a sequence's) shows during `[a, b]`: the enabled clips
/// and transitions there on active video tracks, their assets, and - for a nested sequence clip - the
/// part of that sequence it plays during the overlap, recursively. `fps` samples a clip's timing.
fn hash_tracks(
    h: &mut DefaultHasher,
    project: &Project,
    tracks: &[crate::model::Track],
    a: f64,
    b: f64,
    fps: f64,
    depth: usize,
) {
    for (ti, track) in tracks.iter().enumerate() {
        if track.kind != TrackKind::Video || !track_on(tracks, ti) {
            continue;
        }
        let mut any = false;
        for tr in &track.transitions {
            if let Some((l, r)) = track.transition_clips(tr) {
                if let Some((cut, half)) = tr.cut_half(l, r) {
                    if cut - half <= b && cut + half > a {
                        hash_json(h, tr);
                        any = true;
                    }
                }
            }
        }
        for clip in &track.clips {
            if clip.start > b || clip.end() <= a || !clip.enabled {
                continue;
            }
            any = true;
            hash_json(h, clip);
            if let Some(asset) = project.asset(clip.asset) {
                hash_json(h, asset);
            }
            // assets a node graph samples draw into the clip too
            for n in clip.graph.iter().flat_map(|g| g.nodes.iter()) {
                if let crate::model::NodeKind::Asset(id) = n.kind {
                    project.asset(id).inspect(|x| hash_json(h, *x));
                }
            }
            if clip.kind == ClipKind::Sequence {
                hash_nested(h, project, clip, a.max(clip.start), b.min(clip.end()), fps, depth + 1);
            }
        }
        if any {
            ti.hash(h); // stacking order: the same clips on other tracks composite differently
        }
    }
}

/// The part of nested sequence `clip.sequence` that `clip` plays during outer time `[s, e]`: its format
/// and the clips in the matching range of sequence time. The range comes from `Clip::src_time` sampled
/// across the overlap (once per outer frame, ends included), so speed, reverse, freeze and a time map
/// that turns back on itself all land inside it; it is padded by one sequence frame and clamped the way
/// the renderer clamps it.
fn hash_nested(
    h: &mut DefaultHasher,
    project: &Project,
    clip: &crate::model::Clip,
    s: f64,
    e: f64,
    fps: f64,
    depth: usize,
) {
    if depth > crate::engine::compose::MAX_DEPTH {
        return;
    }
    let id = clip.sequence;
    let (tracks, w, hh, qfps) = if project.editing == Some(id) {
        (project.tracks.as_slice(), project.width, project.height, project.fps)
    } else {
        match project.sequence(id) {
            Some(q) => (q.tracks.as_slice(), q.width, q.height, q.fps),
            None => return,
        }
    };
    (id, w, hh, qfps.to_bits()).hash(h);
    let n = (((e - s).max(0.0) * fps.max(1.0)).ceil() as usize).clamp(1, 480);
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for k in 0..=n {
        let st = clip.src_time(s + (e - s) * k as f64 / n as f64);
        if st.is_finite() {
            (lo, hi) = (lo.min(st), hi.max(st));
        }
    }
    if !(hi >= lo) {
        return;
    }
    let dur = project.sequence_duration(id);
    let pad = 1.0 / if qfps > 1.0 { qfps } else { 30.0 };
    let last = (dur - 1e-6).max(0.0);
    let (lo, hi) = ((lo - pad).clamp(0.0, last), (hi + pad).clamp(0.0, last));
    (lo.to_bits(), hi.to_bits()).hash(h);
    hash_tracks(h, project, tracks, lo, hi, qfps, depth);
}

fn hash_json<T: serde::Serialize>(h: &mut DefaultHasher, v: &T) {
    match serde_json::to_string(v) {
        Ok(s) => s.hash(h),
        // unserialisable => treat as always-changed rather than silently equal
        Err(_) => std::time::SystemTime::now().hash(h),
    }
}

/// Frame `i` of a cache file, or None when the file is missing/short/foreign.
fn read_frame(path: &PathBuf, i: u32, pts: f64) -> Option<Frame> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut head = [0u8; HEADER as usize];
    f.read_exact(&mut head).ok()?;
    if &head[..4] != MAGIC {
        return None;
    }
    let u = |o: usize| u32::from_le_bytes([head[o], head[o + 1], head[o + 2], head[o + 3]]);
    if u(4) != VERSION {
        return None;
    }
    let (w, h, n) = (u(8), u(12), u(16));
    if w == 0 || h == 0 || n == 0 {
        return None;
    }
    let i = i.min(n - 1);
    let len = w as usize * h as usize * 4;
    f.seek(SeekFrom::Start(HEADER + i as u64 * len as u64)).ok()?;
    let mut out = Frame::new(w, h);
    f.read_exact(&mut out.rgba).ok()?;
    out.pts = pts;
    let _ = len;
    Some(out)
}

/// The cache key a file name encodes (`path_for`'s inverse); None for anything else in the folder.
fn key_of(p: &Path) -> Option<u64> {
    u64::from_str_radix(p.file_name()?.to_str()?.strip_suffix(".rgba")?, 16).ok()
}

/// Keep the cache under `budget` bytes, oldest files first. Returns the keys it deleted so the caller
/// can forget the seconds they held.
fn prune(d: &Path, budget: u64) -> Vec<u64> {
    let mut evicted = Vec::new();
    let Ok(rd) = std::fs::read_dir(d) else { return evicted };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file().then(|| (m.modified().unwrap_or(std::time::UNIX_EPOCH), m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, l, _)| *l).sum();
    if total <= budget {
        return evicted;
    }
    files.sort_by_key(|(t, _, _)| *t);
    for (_, len, p) in files {
        if total <= budget {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total = total.saturating_sub(len);
            evicted.extend(key_of(&p));
        }
    }
    evicted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Clip, EffectKind, Project, Track};

    /// The timeline bar: rendered seconds merge into ready runs, everything else stays pending.
    #[test]
    fn segments_merge_by_state() {
        let mut pr = PreRender::new();
        pr.ranges = vec![(0.0, 5.0)];
        pr.done = vec![(0, 1), (1, 1), (3, 1)];
        pr.dirty = vec![1];
        // 0 ready, 1 dirty, 2 pending, 3 ready, 4 pending
        assert_eq!(pr.segments(), vec![(0.0, 1.0, true), (1.0, 3.0, false), (3.0, 4.0, true), (4.0, 5.0, false)]);
        assert!(PreRender::new().segments().is_empty());
    }

    // ---- ws:export-deliver ----
    /// A clip with an effect makes the seconds it covers heavy; a plain cut stays light.
    #[test]
    fn segments_with_heavy_flags_effect_spans() {
        let mut p = Project::new();
        p.tracks[0].clips.push(Clip::new(1, ClipKind::Video, "plain", 0.0, 2.0));
        let mut fx = Clip::new(2, ClipKind::Video, "blurred", 2.0, 2.0);
        fx.effects.push(crate::model::Effect::new(EffectKind::Blur));
        p.tracks[0].clips.push(fx);
        let mut pr = PreRender::new();
        pr.ranges = vec![(0.0, 5.0)];
        pr.done = vec![(0, 1), (1, 1), (2, 1), (3, 1), (4, 1)];
        let segs = pr.segments_with_heavy(&p);
        assert_eq!(segs, vec![(0.0, 2.0, true, false), (2.0, 4.0, true, true), (4.0, 5.0, true, false)]);
        // a disabled effect clip is not heavy; a node graph is
        p.tracks[0].clips[1].enabled = false;
        assert!(pr.segments_with_heavy(&p).iter().all(|s| !s.3));
        p.tracks[0].clips[1].enabled = true;
        p.tracks[0].clips[1].effects.clear();
        let mut next = 100u64;
        p.tracks[0].clips[1].graph = Some(crate::model::NodeGraph::from_effects(&[], &mut || {
            next += 1;
            next
        }));
        assert!(pr.segments_with_heavy(&p).iter().any(|s| s.3));
        assert!(PreRender::new().segments_with_heavy(&p).is_empty());
    }

    /// Write a whole cache file at once (the renderer streams it; the tests do not need to).
    fn write_file(path: &PathBuf, data: &[u8]) -> std::io::Result<()> {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::fs::File::create(path)?.write_all(data)
    }

    fn project_with_clip() -> Project {
        let mut p = Project::new();
        p.width = 32;
        p.height = 16;
        p.fps = 10.0;
        if p.tracks.is_empty() {
            let id = p.new_id();
            let mut t = Track::new(id, TrackKind::Video, "V1");
            t.ripple = Track::default_ripple(TrackKind::Video, 0);
            p.tracks.push(t);
        }
        let id = p.new_id();
        let mut c = Clip::new(id, ClipKind::Text, "t", 0.0, 4.0);
        c.text = Some(crate::model::TextStyle::default());
        let v = p.tracks.iter().position(|t| t.kind == TrackKind::Video).unwrap();
        p.tracks[v].clips.push(c);
        p
    }

    /// ws:cache-budget: editing one nested sequence invalidates only the spans that place it.
    #[test]
    fn key_hashes_per_sequence() {
        use crate::model::Sequence;
        let mut p = project_with_clip();
        let mk = |p: &mut Project| {
            let id = p.new_id();
            Sequence { id, name: "s".into(), width: 32, height: 16, fps: 10.0, tracks: Vec::new(), max_duration: None }
        };
        let (a, b) = (mk(&mut p), mk(&mut p));
        let (ia, ib) = (a.id, b.id);
        p.sequences = vec![a, b];
        let v = p.tracks.iter().position(|t| t.kind == TrackKind::Video).unwrap();
        for (start, seq) in [(10.0, ia), (20.0, ib)] {
            let id = p.new_id();
            let mut c = Clip::new(id, ClipKind::Sequence, "n", start, 2.0);
            c.sequence = seq;
            p.tracks[v].clips.push(c);
        }
        let (ka, kb) = (key_for(&p, 10), key_for(&p, 20));
        let plain = key_for(&p, 0);
        p.sequences[1].width = 64; // its format changes the picture its clips make
        assert_eq!(ka, key_for(&p, 10), "the other sequence's span is untouched");
        assert_eq!(plain, key_for(&p, 0), "a span without sequences is untouched");
        assert_ne!(kb, key_for(&p, 20), "the edited sequence's span is invalidated");
    }

    /// A second that shows a nested sequence keys on what that second shows of it, not on all of it:
    /// an edit far away inside the sequence keeps the render, one at the shown time drops it.
    #[test]
    fn key_hashes_only_the_shown_part_of_a_nested_sequence() {
        use crate::model::Sequence;
        let mut p = project_with_clip();
        let sid = p.new_id();
        let mut v1 = Track::new(p.new_id(), TrackKind::Video, "V1");
        for (start, name) in [(4.0, "early"), (100.0, "late")] {
            let mut c = Clip::new(p.new_id(), ClipKind::Text, name, start, 3.0);
            c.text = Some(crate::model::TextStyle::default());
            v1.clips.push(c);
        }
        p.sequences = vec![Sequence {
            id: sid,
            name: "s".into(),
            width: 32,
            height: 16,
            fps: 10.0,
            tracks: vec![v1],
            max_duration: None,
        }];
        let v = p.tracks.iter().position(|t| t.kind == TrackKind::Video).unwrap();
        // outer 50..60 s plays the sequence from inner 0 s: outer second 55 shows inner 5..6 s
        let mut nest = Clip::new(p.new_id(), ClipKind::Sequence, "n", 50.0, 10.0);
        nest.sequence = sid;
        p.tracks[v].clips.push(nest);
        let k = key_for(&p, 55);
        fn at(p: &mut Project, i: usize) -> &mut Clip {
            &mut p.sequences[0].tracks[0].clips[i]
        }
        at(&mut p, 1).x = crate::model::Animated::new(7.0); // inner 100 s
        assert_eq!(k, key_for(&p, 55), "an edit at inner 100 s keeps the second that shows inner 5 s");
        at(&mut p, 0).x = crate::model::Animated::new(7.0); // inner 4..7 s
        assert_ne!(k, key_for(&p, 55), "an edit at inner 5 s drops it");
        // retimed: at 2x the same outer second shows inner 10..12 s, past the early clip
        let k = key_for(&p, 55);
        let nest = p.tracks[v].clips.iter_mut().find(|c| c.kind == ClipKind::Sequence).unwrap();
        nest.speed = 2.0;
        let k2 = key_for(&p, 55);
        assert_ne!(k, k2, "the sequence clip's own timing is part of the key");
        at(&mut p, 0).y = crate::model::Animated::new(3.0);
        assert_eq!(k2, key_for(&p, 55), "inner 4..7 s is no longer on screen at 2x");
        // a hidden inner track takes its clips out of the picture
        p.sequences[0].tracks[0].muted = true;
        assert_ne!(k2, key_for(&p, 55));
    }

    #[test]
    fn key_tracks_the_picture_only() {
        let mut p = project_with_clip();
        let k0 = key_for(&p, 0);
        assert_eq!(k0, key_for(&p, 0), "stable");
        assert_ne!(k0, key_for(&p, 1), "different second, different key");

        // irrelevant edits keep the key
        p.name = "renamed".into();
        p.add_note("hello");
        assert_eq!(k0, key_for(&p, 0));

        // a clip move changes it
        let v = p.tracks.iter().position(|t| t.kind == TrackKind::Video).unwrap();
        p.tracks[v].clips[0].x = crate::model::Animated::new(5.0);
        let k1 = key_for(&p, 0);
        assert_ne!(k0, k1);

        // so does adding an effect, and changing one of its parameters
        p.tracks[v].clips[0].effects.push(crate::model::Effect::new(EffectKind::Blur));
        let k2 = key_for(&p, 0);
        assert_ne!(k1, k2);
        p.tracks[v].clips[0].effects[0].params[0] = crate::model::Animated::new(3.0);
        assert_ne!(k2, key_for(&p, 0));

        // a clip outside the second does not
        let before = key_for(&p, 0);
        let id = p.new_id();
        p.tracks[v].clips.push(Clip::new(id, ClipKind::Text, "later", 10.0, 1.0));
        assert_eq!(before, key_for(&p, 0));
        assert_ne!(before, key_for(&p, 10));
    }

    #[test]
    fn frame_is_none_for_dirty_and_unrendered_ranges() {
        let p = project_with_clip();
        let mut pr = PreRender::new();
        assert!(pr.frame(&p, 0.0).is_none(), "nothing rendered yet");
        // pretend second 0 is in the cache
        pr.done.push((0, key_for(&p, 0)));
        pr.dirty.push(0);
        assert!(pr.frame(&p, 0.5).is_none(), "dirty range must never serve a frame");
        pr.dirty.clear();
        // the file is not there, so it still declines (but for the other reason)
        assert!(pr.frame(&p, 0.5).is_none());
        assert!(pr.frame(&p, -1.0).is_none());
    }

    #[test]
    fn invalidate_requeues_only_requested_seconds() {
        let p = project_with_clip();
        let mut pr = PreRender::new();
        pr.ranges.push((0.0, 2.0));
        pr.done.push((0, key_for(&p, 0)));
        pr.done.push((5, key_for(&p, 5)));
        pr.invalidate(0.2, 0.8);
        assert!(pr.dirty.contains(&0));
        assert!(pr.queue.contains(&0), "inside the requested range -> re-render");
        pr.invalidate(5.0, 5.5);
        assert!(pr.dirty.contains(&5));
        assert!(!pr.queue.contains(&5), "outside every request -> just dropped");
        assert!(pr.done.iter().all(|(s, _)| *s != 0 && *s != 5), "invalidated seconds are not ready");
    }

    /// ws:auto-render-cache: the planner's seconds queue in its order, leave when it drops them, and
    /// come back by themselves after an edit; held (playing), nothing is handed out.
    #[test]
    fn auto_seconds_queue_in_order_and_hold_while_playing() {
        let mut p = project_with_clip();
        (p.width, p.height) = (35, 19); // a cache key of its own (see `tick_hands_seconds_to_the_worker`)
        let mut pr = PreRender::new();
        pr.set_auto(vec![3, 1, 2]);
        assert_eq!(pr.queue, vec![1, 2, 3]);
        assert_eq!((pr.rank[&3], pr.rank[&1]), (0, 1), "handed out in the planner's order");
        assert!(pr.segments().iter().all(|s| !s.2) && pr.segments().len() == 1, "drawn on the bar");
        pr.set_auto(vec![3]);
        assert_eq!(pr.queue, vec![3], "seconds no longer wanted leave the queue");
        pr.set_hold(true);
        assert!(!pr.tick(&p, 4.0, None), "held: nothing is handed out");
        assert!(pr.inflight.is_empty());
        // a ready second is served to playback until an edit drops it, then queued again
        pr.queue.clear();
        pr.done.push((3, key_for(&p, 3)));
        assert_eq!(pr.ready().get(&3), Some(&key_for(&p, 3)));
        let rev = pr.rev();
        pr.invalidate(3.0, 3.5);
        assert!(pr.ready().is_empty() && pr.rev() != rev);
        assert_eq!(pr.queue, vec![3], "an invalidated auto second re-queues by itself");
        pr.set_auto(Vec::new());
        assert!(pr.queue.is_empty() && pr.segments().is_empty());
    }

    #[test]
    fn progress_counts_the_queue() {
        let mut pr = PreRender::new();
        assert_eq!(pr.progress(), 1.0, "nothing requested is nothing to wait for");
        pr.ranges.push((0.0, 4.0));
        pr.queue = vec![0, 1, 2, 3];
        assert_eq!(pr.progress(), 0.0);
        pr.queue = vec![3];
        assert!((pr.progress() - 0.75).abs() < 1e-6);
        pr.queue.clear();
        assert_eq!(pr.progress(), 1.0);
    }

    /// Every edit re-requests the whole timeline. Unmerged, `ranges` grows with the edit count and
    /// takes `segments()` and `progress()` - drawn every frame - with it, until the UI stalls.
    #[test]
    fn repeated_requests_merge_into_one_range() {
        let p = project_with_clip();
        let mut pr = PreRender::new();
        for _ in 0..50 {
            pr.request(&p, 0.0, 4.0);
        }
        assert_eq!(pr.ranges, vec![(0.0, 4.0)], "re-requesting the same range must not grow it");
        pr.request(&p, 10.0, 12.0);
        assert_eq!(pr.ranges, vec![(0.0, 4.0), (10.0, 12.0)], "a disjoint request stays its own run");
        pr.request(&p, 3.0, 11.0);
        assert_eq!(pr.ranges, vec![(0.0, 12.0)], "one that bridges them merges all three");
    }

    #[test]
    fn seconds_cover_the_range() {
        assert_eq!(sec_range(0.0, 1.0).collect::<Vec<_>>(), vec![0]);
        assert_eq!(sec_range(0.5, 2.1).collect::<Vec<_>>(), vec![0, 1, 2]);
        assert_eq!(sec_range(2.0, 2.0).count(), 0);
        assert_eq!(sec_range(f64::NAN, 1.0).count(), 0);
    }

    #[test]
    fn tick_hands_seconds_to_the_worker() {
        let mut p = project_with_clip(); // 33×17 @ 10 fps, one text clip: no decoder needed
                                         // an odd size gives this test a cache key of its own, so the tests that assert "no file
                                         // for this second" never race with the one this writes
        p.width = 33;
        p.height = 17;
        let paths: Vec<PathBuf> = (0..3).map(|s| path_for(key_for(&p, s))).collect();
        for path in &paths {
            let _ = std::fs::remove_file(path);
        }
        let mut pr = PreRender::new();
        pr.request(&p, 0.0, 3.0);
        assert_eq!(pr.queue, vec![0, 1, 2]);
        let start = std::time::Instant::now();
        while pr.tick(&p, 4.0, None) {
            assert!(pr.inflight.len() <= DEPTH, "{} seconds in flight at once", pr.inflight.len());
            assert!(start.elapsed() < std::time::Duration::from_secs(30), "not converging");
        }
        assert!(paths.iter().all(|path| path.exists()), "every finished second is published");
        assert!(pr.frame(&p, 2.05).is_some(), "and served from the cache");
        for path in &paths {
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn prune_reports_the_keys_it_deleted() {
        let d = std::env::temp_dir().join(format!("se-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let keys = [0x11u64, 0x22, 0x33];
        for k in keys {
            write_file(&d.join(format!("{k:016x}.rgba")), &[0u8; 64]).unwrap();
        }
        assert!(prune(&d, 1 << 20).is_empty(), "inside the budget nothing is touched");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 3);
        let mut got = prune(&d, 0);
        got.sort_unstable();
        assert_eq!(got, keys, "every deleted second must be reported");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        // a stray file is still pruned, it just has no key to forget
        write_file(&d.join("half.tmp"), b"x").unwrap();
        assert!(prune(&d, 0).is_empty());
        assert_eq!(key_of(&path_for(0xdead_beef)), Some(0xdead_beef));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cache_file_round_trip() {
        let dir = std::env::temp_dir().join(format!("se-prerender-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("x.rgba");
        let (w, h, n) = (2u32, 2u32, 3u32);
        let mut buf = Vec::new();
        buf.extend_from_slice(MAGIC);
        for v in [VERSION, w, h, n] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        for i in 0..n {
            buf.extend(std::iter::repeat(i as u8 + 1).take((w * h * 4) as usize));
        }
        write_file(&path, &buf).unwrap();
        let f = read_frame(&path, 1, 1.25).unwrap();
        assert_eq!((f.width, f.height), (2, 2));
        assert!(f.rgba.iter().all(|b| *b == 2), "frame 1 must be the second block");
        assert!((f.pts - 1.25).abs() < 1e-9);
        // past the end clamps to the last frame, a foreign file is refused
        assert!(read_frame(&path, 99, 0.0).unwrap().rgba.iter().all(|b| *b == 3));
        write_file(&path, b"nope").unwrap();
        assert!(read_frame(&path, 0, 0.0).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
