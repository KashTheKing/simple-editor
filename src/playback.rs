//! Player: owns the render thread (Compositor + DecoderPool → latest Frame) and the audio thread
//! (Mixer + DecoderPool → ring buffer → cpal WASAPI output). The wall clock is the master when playing:
//! time = base_time + elapsed. Video frames are rendered on the project fps grid (t quantized to
//! frame index / fps, exactly like export) and published via `take_frame`; `ctx.request_repaint()`
//! is called whenever a new frame is ready.
//!
//! Finished work is cached in RAM (`Cache`, byte-budgeted LRU - `Settings::cache_mb`, auto-scaled
//! to installed RAM by default): composited frames on the CPU path, decoded layer sets on the GPU
//! path, keyed by frame index. Replays and scrub-backs over recently seen footage are served
//! without touching a decoder. Invalidation is selective where possible: an edit (SetProject)
//! evicts only its dirty spans, a finished proxy (Proxies) only the spans using that source; a
//! canvas resize, backend or GPU-mode switch still clears everything - entries can never go stale.
//! While playing, the pacing gap until the next frame is due is spent pre-rendering upcoming frames
//! into the cache instead of sleeping, so a decode hiccup lands in the prefetch window and not on a
//! visible frame - and the cached frames coming due during such a decode are handed to the UI ahead
//! of time (`Shared::ahead`), to be shown by the clock.
//!
//! Nothing slow is waited for on the way to a preview frame. The timeline's stills are decoded in
//! the background as soon as the project is set (`stills` → `DecoderPool::set_stills`); a source
//! that is still being opened when a frame needs it is left out of that frame, which is shown
//! without the layer and redone when the source arrives (`partial`).
//!
//! Commands (mpsc from the UI thread): SetProject, Seek, Play, Pause, Canvas, Backend, ClearDecoders(ack),
//! Quit. The payload (project, clock, canvas) lives in `Shared`, so draining the queue and reading the
//! latest state gives "latest request wins" for free. While paused, every Seek/SetProject/Canvas
//! re-renders the current time; the render thread blocks on the channel when idle (zero CPU).
//! Audio thread mirrors the clock: when playing it keeps ~120 ms of mixed audio ahead in the ring;
//! seek/pause flush the ring. Reaching the project end pauses (the UI sees is_playing() flip).
//!
//! GPU mode (`set_gpu(true)`, settings.gpu + a working `engine::gpu::GpuRenderer`): the render thread
//! stops compositing and instead publishes the **layers** for the current instant (`take_layers` →
//! `engine::gpu::LayerSet`); the UI thread renders them with the GL context it owns.
//! Everything else (clock, pacing, decoder pool, audio) is identical, so falling back to the CPU
//! compositor is a single `set_gpu(false)`.

use crate::engine::compose::{can_show, covers, layer_size, placement, Compositor};
use crate::engine::gpu::LayerSet;
use crate::engine::mixer::Mixer;
use crate::engine::mixer_fx::METER_FEED;
use crate::engine::shapes::ShapeRasterizer;
use crate::engine::text::TextRasterizer;
use crate::media::{Backend, DecoderPool, Frame, StillUse, SAMPLE_RATE};
use crate::model::{Clip, ClipKind, Project, TrackKind};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Audio mixed per block (frames) and how far ahead of the clock the ring is kept.
const BLOCK: usize = 1024;
const LEAD_SECS: f64 = 0.12;
/// RAM the render thread's finished-work cache may hold until the app pushes the real budget
/// (`Cmd::CacheBudget`, from `Settings::cache_mb` via `cache_budget_bytes`).
const DEFAULT_CACHE_BYTES: usize = 512 << 20;

/// Installed physical RAM, or `None` if the query fails (then the default budget stands).
fn total_ram() -> Option<u64> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok()?;
    Some(m.ullTotalPhys)
}

/// `Settings::cache_mb` → the byte budget the caches run with. `0` = automatic: a quarter of
/// installed RAM, clamped to 512 MB..=4 GB (4K frames are ~33 MB each - a real read-ahead needs
/// gigabytes, but the cache must never crowd out the OS on small machines).
pub fn cache_budget_bytes(cache_mb: u32) -> usize {
    if cache_mb > 0 {
        return (cache_mb as usize) << 20;
    }
    match total_ram() {
        Some(total) => ((total / 4).clamp(512 << 20, 4 << 30)) as usize,
        None => DEFAULT_CACHE_BYTES,
    }
}
/// How far past the playhead the prefetcher keeps frames ready (seconds) - `read_ahead_secs`
/// stretches it up to `MAX_READ_AHEAD_SECS` while frames are expensive to make.
const READ_AHEAD_SECS: f64 = 1.5;
const MAX_READ_AHEAD_SECS: f64 = 4.0;
/// ---- perf:cut-preroll ---- How much further than the read-ahead the timeline is looked at for
/// clips coming up (`upcoming`): the time a pre-rolled decoder has for its seek before the
/// prefetcher asks for its first frame (4 s ahead of the playhead at the default read-ahead).
const PREROLL_LEAD_SECS: f64 = 2.5;
/// Recently shown frames kept eviction-protected behind the playhead (seconds), so a short
/// scrub-back replays from the cache.
const TRAIL_SECS: f64 = 0.5;
/// Clips on screen within this much of the playhead get their source opened in the background
/// (`DecoderPool::warm`) - further out than the read-ahead, so the prefetcher finds it open.
const WARM_SECS: f64 = 3.0;
/// How far the clock may run past the newest published frame before playback is declared
/// buffering (the UI pauses the clock and shows a spinner until the cache refills).
const STALL_BEHIND: f64 = 0.15;
/// How long a paused frame (a seek, a scrub) waits for a source that is still being opened before
/// it is shown without that layer, and shown again when the source is there. Playing never waits.
const PAUSED_WAIT: Duration = Duration::from_millis(100);
/// How long a paused playhead must rest before the frames around it are pre-rendered: a scrub's
/// seeks come faster than this, so they never find a read-ahead decode in their way.
const IDLE_REST: Duration = Duration::from_millis(60);
/// Frames handed to the UI ahead of their time while the render thread decodes (`Shared::ahead`):
/// half a second at 60 fps, more than any one decode should take (a cut's seek is pre-rolled).
const AHEAD: i64 = 30;
/// Recycled frame buffers kept for the CPU compositor (cache evictions feed it).
const FPOOL_KEEP: usize = 4;

/// Byte-budgeted LRU keyed by frame index on the project fps grid. The whole cache is cleared on
/// any change that could affect the picture, so entries never go stale.
struct Cache<T> {
    /// frame index -> (last-use tick, payload bytes, payload)
    map: HashMap<i64, (u64, usize, Arc<T>)>,
    bytes: usize,
    tick: u64,
    /// Inclusive index range evicted last (playhead trail + prefetch horizon).
    protect: (i64, i64),
    /// Byte budget evictions keep `bytes` under (`Settings::cache_mb` → `Cmd::CacheBudget`).
    budget: usize,
}

impl<T> Cache<T> {
    fn new(budget: usize) -> Self {
        Cache { map: HashMap::new(), bytes: 0, tick: 0, protect: (i64::MAX, i64::MIN), budget }
    }
    /// Change the byte budget, evicting down immediately (lowering the setting must return RAM now,
    /// not on the next insert).
    fn set_budget(&mut self, budget: usize) -> Vec<Arc<T>> {
        self.budget = budget;
        self.evict_to_budget()
    }
    /// Mean payload size of the current entries - what one cached index really costs, which for a
    /// GPU `LayerSet` is one bitmap PER VISIBLE CLIP, not one canvas frame. `None` while empty or
    /// when every entry is zero-byte (an empty timeline's LayerSets), so callers can fall back to
    /// the canvas-frame estimate without dividing by zero.
    fn avg_entry_bytes(&self) -> Option<usize> {
        if self.map.is_empty() || self.bytes == 0 {
            return None;
        }
        Some(self.bytes / self.map.len())
    }
    /// Frames in [lo, hi] are evicted only when nothing else is left to evict.
    fn set_protect(&mut self, lo: i64, hi: i64) {
        self.protect = (lo, hi);
    }
    fn get(&mut self, idx: i64) -> Option<Arc<T>> {
        self.tick += 1;
        let (t, _, v) = self.map.get_mut(&idx)?;
        *t = self.tick;
        Some(v.clone())
    }
    fn contains(&self, idx: i64) -> bool {
        self.map.contains_key(&idx)
    }
    /// Insert and evict LRU entries down to the budget; evicted payloads come back for buffer recycling.
    fn insert(&mut self, idx: i64, bytes: usize, v: Arc<T>) -> Vec<Arc<T>> {
        self.tick += 1;
        let mut out = Vec::new();
        if let Some((_, b, old)) = self.map.insert(idx, (self.tick, bytes, v)) {
            self.bytes -= b;
            out.push(old);
        }
        self.bytes += bytes;
        out.extend(self.evict_to_budget());
        out
    }
    /// Evict LRU entries (protected range last) until `bytes <= budget`; shared by `insert` and
    /// `set_budget`.
    fn evict_to_budget(&mut self) -> Vec<Arc<T>> {
        let mut out = Vec::new();
        while self.bytes > self.budget {
            // ponytail: O(n) min scan per eviction; n is a few hundred at most. A heap if it ever shows up.
            let (lo, hi) = self.protect;
            let pick = self
                .map
                .iter()
                .filter(|(i, _)| !(lo..=hi).contains(i))
                .min_by_key(|(_, (t, _, _))| *t)
                .or_else(|| self.map.iter().min_by_key(|(_, (t, _, _))| *t));
            let Some((&i, _)) = pick else { break };
            let (_, b, old) = self.map.remove(&i).expect("key from iter");
            self.bytes -= b;
            out.push(old);
        }
        out
    }
    /// Drop every entry whose index lies in [lo, hi], handing payloads back for recycling.
    fn evict_range(&mut self, lo: i64, hi: i64) -> Vec<Arc<T>> {
        let keys: Vec<i64> = self.map.keys().copied().filter(|i| (lo..=hi).contains(i)).collect();
        let mut out = Vec::new();
        for i in keys {
            let (_, b, v) = self.map.remove(&i).expect("key from keys");
            self.bytes -= b;
            out.push(v);
        }
        out
    }
    /// Empty the cache, handing every payload back for buffer recycling.
    fn drain(&mut self) -> Vec<Arc<T>> {
        self.bytes = 0;
        self.map.drain().map(|(_, (_, _, v))| v).collect()
    }
}

/// Wall clock + canvas shared by the UI and both threads. `now()` flips `playing` off at the end.
struct Clock {
    playing: bool,
    base_t: f64,
    base_at: Instant,
    duration: f64,
    /// Render size in pixels (already clamped to the preview max width); (0,0) = nothing to render.
    canvas: (u32, u32),
    // ---- ws:player-rate-loop ----
    /// Shuttle rate: `now() = base_t + elapsed * rate`. 1.0 = normal forward. `set_rate` rejects 0.0
    /// (use `pause` to stop); `play()` forces this back to 1.0 so Stop/Play always resumes forward.
    rate: f64,
    /// `Some((in, out))` loops playback between those timeline seconds instead of stopping at 0/duration.
    loop_range: Option<(f64, f64)>,
    /// Bumped every time `now()` wraps a loop - the audio thread watches this to flush its ring at the
    /// discontinuity instead of playing a stale block across the seam.
    wraps: u64,
}

impl Clock {
    /// Rate- and loop-aware wall-clock read. While playing: `raw = base_t + elapsed * rate`; inside a
    /// loop range it wraps (rebasing `base_t`/`base_at` and bumping `wraps`) instead of stopping;
    /// otherwise it stops at `duration` going forward (`rate >= 0`) or at `0.0` going backward
    /// (`rate < 0`), mirroring the forward-only stop this replaces.
    fn now(&mut self) -> f64 {
        if !self.playing {
            return self.base_t;
        }
        let raw = self.base_t + self.base_at.elapsed().as_secs_f64() * self.rate;
        if let Some((a, b)) = self.loop_range {
            let len = (b - a).max(1e-6);
            if self.rate >= 0.0 {
                if raw < b {
                    return raw;
                }
                let wrapped = a + (raw - b) % len;
                self.base_t = wrapped;
                self.base_at = Instant::now();
                self.wraps += 1;
                return wrapped;
            } else {
                if raw > a {
                    return raw;
                }
                let wrapped = b - (a - raw) % len;
                self.base_t = wrapped;
                self.base_at = Instant::now();
                self.wraps += 1;
                return wrapped;
            }
        }
        if self.rate >= 0.0 {
            if raw < self.duration {
                return raw;
            }
            self.playing = false;
            self.base_t = self.duration;
            self.duration
        } else {
            if raw > 0.0 {
                return raw;
            }
            self.playing = false;
            self.base_t = 0.0;
            0.0
        }
    }
}

struct Shared {
    clock: Mutex<Clock>,
    /// Newest rendered frame not yet taken by the UI.
    frame: Mutex<Option<Arc<Frame>>>,
    /// GPU mode: newest decoded layer set not yet taken by the UI (no CPU compositing happened).
    layers: Mutex<Option<Arc<LayerSet>>>,
    project: Mutex<Arc<Project>>,
    /// Frames/layer sets served from the RAM cache instead of being rendered (observability + tests).
    cache_hits: AtomicU64,
    /// Playback fell behind decode: the UI should pause the clock and show a spinner until cleared.
    buffering: AtomicBool,
    // ---- ws:player-rate-loop ----
    /// Latest async layer request from `Player::request_layers`: (request id, time, max width).
    req: Mutex<Option<(u64, f64, u32)>>,
    /// The reply to the newest-processed `req`, polled (and consumed) by `Player::take_layers_reply`.
    reply: Mutex<Option<(u64, Arc<LayerSet>)>>,
    /// Cumulative genuinely-dropped frames (direction-normalized; see `dropped_delta`).
    dropped: AtomicU64,
    /// Allocator for `request_layers`' request ids.
    next_req: AtomicU64,
    /// Frames/layer sets published, and the longest wait (µs) between two of them while there was
    /// something to show - `playback.status` reads both (observability + perf measurements).
    published: AtomicU64,
    worst_gap: AtomicU64,
    /// Cached frames coming due while the render thread is busy decoding read-ahead, each with the
    /// timeline time it is due at: the UI takes them by the clock (`Player::due`), so one slow
    /// decode does not hold back frames that were ready all along. Empty outside such a decode.
    ahead: Mutex<VecDeque<Due>>,
    /// The newest published frame lacks a layer whose source was not open in time; the whole
    /// frame follows. Written under the `frame` / `layers` lock it describes.
    partial: AtomicBool,
    // ---- ws:play-gate ----
    /// Buffer before playing: the contiguous run of whole cached frames the render thread last saw
    /// from the paused playhead (`Player::video_report`).
    cov: Mutex<Cov>,
    /// Commands queued for the render thread so far (counted BEFORE each send). A `cov` made after the
    /// render thread had drained all of them (`Cov::gen` = how many it had) is current; any command
    /// still in flight makes the UI answer "not yet" instead of trusting it.
    sent: AtomicU64,
    /// The audio ring holds its first buffers for the paused playhead (device still stopped).
    audio_ready: AtomicBool,
    /// Cumulative `pause()` calls: the play gate cancels when this moves (any Stop/step/Pause).
    pauses: AtomicU64,
    /// Moving average of the time (µs) the render thread took to make one uncached frame; 0 = unknown.
    frame_cost_us: AtomicU64,
    /// µs from the clock starting to the audio ring holding its first block (0 = it was filled first).
    audio_lag_us: AtomicU64,
    // ---- ws:perf-window ---- (`Player::perf_sample`)
    /// `worst_gap`'s twin for the Performance window, so it never steals `playback.status`'s reading.
    win_gap: AtomicU64,
    /// Bytes held by the render thread's frame + layer caches, and their budget.
    cache_bytes: AtomicU64,
    cache_budget: AtomicU64,
    // ---- ws:auto-render-cache ----
    /// Seconds of the pre-render cache that are ready, with the key each was rendered under (`Player::
    /// set_baked`). The render thread reads such a second's frames from the cache instead of decoding,
    /// once it has checked that key against the project it plays (`Baked`).
    baked: Mutex<Arc<HashMap<i64, u64>>>,
}

/// What the render thread has cached from a paused playhead: whole frames `lo..=hi` (grid indices),
/// `cap` the last index it looks at (`read_ahead` past `lo`, or the last frame), made after `gen`
/// commands had been drained.
#[derive(Clone, Copy, Default)]
struct Cov {
    gen: u64,
    fps: f64,
    lo: i64,
    hi: i64,
    cap: i64,
}

// ---- ws:perf-baseline ----
/// Per-frame layer decode timing (`gpu_cached`'s `decode_layers` call), read by the HUD and
/// `playback.status`. ponytail: process-wide statics, so the Source monitor's player and the timeline's
/// add into the same numbers; move into `Shared` if the two ever need telling apart.
pub mod decode_stats {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    static TOTAL_US: AtomicU64 = AtomicU64::new(0);
    static WORST_US: AtomicU64 = AtomicU64::new(0);

    pub fn record(us: u64) {
        COUNT.fetch_add(1, Ordering::Relaxed);
        TOTAL_US.fetch_add(us, Ordering::Relaxed);
        WORST_US.fetch_max(us, Ordering::Relaxed);
    }
    /// (decodes so far, total µs so far, worst single decode µs since the last call - reset on read).
    pub fn take() -> (u64, u64, u64) {
        (COUNT.load(Ordering::Relaxed), TOTAL_US.load(Ordering::Relaxed), WORST_US.swap(0, Ordering::Relaxed))
    }
}

/// A frame due at timeline time `.0`: the layers (GPU mode) or the composited frame.
type Due = (f64, Option<Arc<LayerSet>>, Option<Arc<Frame>>);

/// Poison-tolerant lock: a panicking worker must never take the UI down with it.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone)]
enum Cmd {
    SetProject,
    Seek,
    Play,
    Pause,
    Canvas,
    Backend(Backend),
    /// Publish decoded layers instead of a composited frame (the UI renders them on the GPU).
    Gpu(bool),
    /// Preview decode reads these proxy files instead of the originals (source path -> proxy path).
    Proxies(HashMap<String, String>),
    /// New byte budget for the finished-work caches (and, at a quarter of it, the decoded-source
    /// cache on the preview pool). From `Settings::cache_mb` via `cache_budget_bytes`.
    CacheBudget(usize),
    ClearDecoders(SyncSender<()>),
    /// One-shot render at time t, at most max_w px wide (project aspect), reply on the channel.
    RenderOnce(f64, u32, SyncSender<Arc<Frame>>),
    /// One-shot layer decode at time t (GPU path: the UI thread renders them), reply on the channel.
    LayersOnce(f64, u32, SyncSender<Arc<LayerSet>>),
    // ---- ws:player-rate-loop ----
    /// The shuttle rate changed (render-thread: marks dirty so the next pass republishes at the new
    /// pace). No payload - both threads re-read `Clock::rate` fresh; this is only a wake-up signal for
    /// a thread that was idle-blocked on the channel.
    Rate,
    /// The loop range changed (render/audio threads re-read `Clock::loop_range` fresh each pass); same
    /// wake-up-only shape as `Rate`.
    Loop,
    /// Audio-only: mix one BLOCK at this timeline time into the ring without touching the clock.
    Scrub(f64),
    /// Render-thread only: decode the layers for `Shared::req` and publish the reply, non-blocking.
    LayersAsync,
    /// Render-thread only: the pointer is over the timeline at this time - open what is there.
    Hint(f64),
    // ---- ws:play-gate ----
    /// Buffer before playing: fill this many seconds ahead of the paused playhead (frames into the
    /// cache, audio into the ring) without moving the clock. Ended by `Play` or `Pause`.
    Preroll(f64),
    // ---- ws:addon-bg-removal ----
    /// Render-thread only: new background-removal mattes landed for this source file - re-decode the
    /// frames that use it (they were drawn unkeyed).
    Mattes(String),
    Quit,
}

pub struct Player {
    shared: Arc<Shared>,
    render: Sender<Cmd>,
    audio: Sender<Cmd>,
    ctx: eframe::egui::Context,
    /// The quarter second of timeline last sent as a `hint`.
    hinted: i64,
    /// ws:forum-preview: the settings this player was last given (`applied`).
    applied: Applied,
}

// ---- ws:forum-preview ----
/// The settings a player has been given, as its setters recorded them: `None` = never set. The App
/// compares this with what its settings say every frame (`health_ctl::reconcile`) and pushes only what
/// differs, so a player made later (the Source monitor) or a setting changed by any path (Settings, the
/// menu, MCP, a script) reaches the player without anyone remembering to - the "it plays smoothly once
/// I touch a playback setting" class of bug.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Applied {
    pub backend: Option<Backend>,
    pub gpu: Option<bool>,
    pub cache_bytes: Option<usize>,
}

impl Player {
    pub fn new(ctx: eframe::egui::Context, backend: Backend, text: Arc<Mutex<TextRasterizer>>) -> Self {
        Self::with_pool(ctx, backend, text, DecoderPool::new(backend))
    }
    /// `new` with the render thread's decoder pool handed in (tests inject slow or counting sources).
    fn with_pool(
        ctx: eframe::egui::Context,
        backend: Backend,
        text: Arc<Mutex<TextRasterizer>>,
        pool: DecoderPool,
    ) -> Self {
        let shared = Arc::new(Shared {
            clock: Mutex::new(Clock {
                playing: false,
                base_t: 0.0,
                base_at: Instant::now(),
                duration: 0.0,
                canvas: (0, 0),
                rate: 1.0,
                loop_range: None,
                wraps: 0,
            }),
            frame: Mutex::new(None),
            layers: Mutex::new(None),
            project: Mutex::new(Arc::new(Project::new())),
            cache_hits: AtomicU64::new(0),
            buffering: AtomicBool::new(false),
            req: Mutex::new(None),
            reply: Mutex::new(None),
            dropped: AtomicU64::new(0),
            next_req: AtomicU64::new(0),
            published: AtomicU64::new(0),
            worst_gap: AtomicU64::new(0),
            partial: AtomicBool::new(false),
            ahead: Mutex::new(VecDeque::new()),
            cov: Mutex::new(Cov::default()),
            sent: AtomicU64::new(0),
            audio_ready: AtomicBool::new(false),
            pauses: AtomicU64::new(0),
            frame_cost_us: AtomicU64::new(0),
            audio_lag_us: AtomicU64::new(0),
            win_gap: AtomicU64::new(0),
            cache_bytes: AtomicU64::new(0),
            cache_budget: AtomicU64::new(0),
            baked: Mutex::new(Arc::new(HashMap::new())),
        });
        let (render, rx) = mpsc::channel();
        let (s, c) = (shared.clone(), ctx.clone());
        let _ = std::thread::Builder::new().name("render".into()).spawn(move || render_thread(s, rx, c, pool, text));
        let (audio, rx) = mpsc::channel();
        let s = shared.clone();
        let _ = std::thread::Builder::new().name("audio".into()).spawn(move || audio_thread(s, rx, backend));
        Self { shared, render, audio, ctx, hinted: -1, applied: Applied { backend: Some(backend), ..Default::default() } }
    }
    /// The newest frame of `Shared::ahead` that the clock has reached, layers or composited as
    /// asked. Whatever sat in the plain slots is older and goes; the next one still waiting gets
    /// its own repaint.
    fn due(&self, layers: bool) -> Option<Due> {
        let mut ahead = lock(&self.shared.ahead);
        let (now, rate) = {
            let mut c = lock(&self.shared.clock);
            (c.now() + 1e-6, c.rate)
        };
        let mut out = None;
        while ahead.front().is_some_and(|d| d.0 <= now && d.1.is_some() == layers) {
            out = ahead.pop_front();
        }
        if out.is_some() {
            (*lock(&self.shared.layers), *lock(&self.shared.frame)) = (None, None);
            if let Some(next) = ahead.front() {
                self.ctx.request_repaint_after(Duration::from_secs_f64(((next.0 - now) / rate.max(0.1)).max(0.0)));
            }
        }
        out
    }
    fn both(&self, c: Cmd) {
        let _ = self.audio.send(c.clone());
        let _ = self.send_render(c);
    }
    /// Queue a command for the render thread, counted first (`Shared::sent`) unless it cannot change
    /// what is cached (`touches_cache`: the hover hint and the one-shot renders, which are frequent).
    fn send_render(&self, c: Cmd) -> Result<(), mpsc::SendError<Cmd>> {
        if touches_cache(&c) {
            self.shared.sent.fetch_add(1, Ordering::AcqRel);
        }
        self.render.send(c)
    }
    /// Replace the project (cheap clone; called after every edit). Re-renders the current frame.
    pub fn set_project(&mut self, project: &Project) {
        // browser zooms: the page parts drawn at the scale they are shown at (not project clips)
        // ws:zones-markers: and effect zones as adjustment layers / clip effects (`engine::zones`)
        *lock(&self.shared.project) = Arc::new(crate::engine::zones::drawn(project));
        lock(&self.shared.clock).duration = project.duration();
        self.both(Cmd::SetProject);
    }
    // ---- ws:auto-render-cache ----
    /// The pre-render cache's ready seconds (`PreRender::ready`): playback shows them from the cache.
    pub fn set_baked(&self, ready: HashMap<i64, u64>) {
        *lock(&self.shared.baked) = Arc::new(ready);
    }
    /// The project this player draws (`set_project`'s, with `browser::render_view` applied): what a
    /// compositor of its layers must be given.
    pub fn project(&self) -> Arc<Project> {
        lock(&self.shared.project).clone()
    }
    pub fn set_backend(&mut self, b: Backend) {
        self.applied.backend = Some(b);
        self.both(Cmd::Backend(b));
    }
    /// What this player was last given (ws:forum-preview).
    pub fn applied(&self) -> &Applied {
        &self.applied
    }
    /// Frames published so far, read without consuming anything (`publish_stats` / `perf_sample` reset
    /// their gap measures; the health chip must not steal those).
    pub fn published_frames(&self) -> u64 {
        self.shared.published.load(Ordering::Relaxed)
    }
    /// GPU preview: the render thread publishes decoded layers (`take_layers`) instead of a composited
    /// frame. Switching back to false resumes the CPU compositor on the next render.
    pub fn set_gpu(&mut self, on: bool) {
        self.applied.gpu = Some(on);
        let _ = self.send_render(Cmd::Gpu(on));
    }
    /// Byte budget for the render thread's caches (see `cache_budget_bytes`). Render-only, like
    /// `set_gpu`/`set_proxies` - the audio thread caches nothing.
    pub fn set_cache_bytes(&mut self, bytes: usize) {
        self.applied.cache_bytes = Some(bytes);
        let _ = self.send_render(Cmd::CacheBudget(bytes));
    }
    /// Preview canvas size in pixels (the Player clamps width to `max_width`, keeping aspect).
    pub fn set_canvas(&mut self, w: u32, h: u32, max_width: u32) {
        let (w, h) = if max_width > 0 && w > max_width {
            (max_width, ((h as u64 * max_width as u64) / w as u64).max(1) as u32)
        } else {
            (w, h)
        };
        let mut c = lock(&self.shared.clock);
        if c.canvas != (w, h) {
            c.canvas = (w, h);
            drop(c);
            let _ = self.send_render(Cmd::Canvas);
        }
    }
    pub fn play(&mut self) {
        self.start(true)
    }
    /// `play()` without its restart from 0 at the end: a recording take (voiceover, Draw) is placed at
    /// the playhead, so the timeline rolls from there - at the very end it just stays put.
    pub fn roll(&mut self) {
        self.start(false)
    }
    fn start(&mut self, rewind: bool) {
        {
            let mut c = lock(&self.shared.clock);
            let t = c.now();
            c.base_t = if rewind && t >= c.duration - 1e-6 { 0.0 } else { t };
            c.base_at = Instant::now();
            c.playing = true;
            // ws:player-rate-loop: Play always resumes forward at 1x, regardless of a prior shuttle
            // rate - Stop (pause()) leaves `rate` alone (now() ignores it while !playing), so without
            // this a bare Space after J J J would silently resume playing backward at -4x.
            c.rate = 1.0;
        }
        self.shared.audio_lag_us.store(0, Ordering::Relaxed);
        self.both(Cmd::Play);
    }
    pub fn pause(&mut self) {
        {
            let mut c = lock(&self.shared.clock);
            c.base_t = c.now();
            c.playing = false;
        }
        self.shared.pauses.fetch_add(1, Ordering::Relaxed);
        self.both(Cmd::Pause);
    }
    pub fn toggle(&mut self) {
        if self.is_playing() {
            self.pause()
        } else {
            self.play()
        }
    }
    pub fn is_playing(&self) -> bool {
        let mut c = lock(&self.shared.clock);
        c.now();
        c.playing
    }
    /// Current timeline time (advances while playing).
    pub fn time(&self) -> f64 {
        lock(&self.shared.clock).now()
    }
    /// Clamp to [0, duration] and re-render if paused (keeps playing from `t` if playing).
    pub fn seek(&mut self, t: f64) {
        {
            let mut c = lock(&self.shared.clock);
            c.base_t = t.clamp(0.0, c.duration.max(0.0));
            c.base_at = Instant::now();
        }
        self.both(Cmd::Seek);
    }
    /// Newest rendered frame not yet taken (UI uploads it to a texture).
    pub fn take_frame(&mut self) -> Option<Arc<Frame>> {
        self.due(false).and_then(|d| d.2).or_else(|| lock(&self.shared.frame).take())
    }
    /// The frame last published is missing a layer whose source was still being opened (a cold
    /// seek onto a large still): the complete one is on its way.
    pub fn is_partial(&self) -> bool {
        self.shared.partial.load(Ordering::Relaxed)
    }
    /// `take_frame`, but never a partial one (see `is_partial`).
    #[cfg(test)]
    fn take_whole_frame(&mut self) -> Option<Arc<Frame>> {
        let mut f = lock(&self.shared.frame);
        if self.is_partial() {
            return None;
        }
        f.take()
    }
    /// GPU mode only: the newest decoded layers not yet taken (the UI renders them with `engine::gpu`).
    /// Always None while the CPU compositor is running.
    pub fn take_layers(&mut self) -> Option<Arc<LayerSet>> {
        self.due(true).and_then(|d| d.1).or_else(|| lock(&self.shared.layers).take())
    }
    /// True while the render thread has fallen behind decode and is refilling its read-ahead.
    /// The UI pauses the clock (audio too) and shows a spinner until this clears.
    pub fn is_buffering(&self) -> bool {
        self.shared.buffering.load(Ordering::Relaxed)
    }
    // ---- ws:play-gate ----

    /// Buffer before playing: start filling `window` seconds ahead of the paused playhead - frames into
    /// the cache, audio into the ring - without moving the clock. `play()` (or `pause()`) ends it.
    pub fn preroll(&mut self, window: f64) {
        self.shared.audio_ready.store(false, Ordering::Relaxed);
        self.both(Cmd::Preroll(window));
        self.ctx.request_repaint(); // the UI's next frame starts polling it (`playgate::tick`)
    }
    /// Is the cache holding the `window` seconds of whole frames after the paused playhead? (ready,
    /// fraction 0..1). Cheap, never waits on a thread: it reads what the render thread last published,
    /// and anything that could have changed the cache since makes it answer "not yet". Nothing to
    /// render (no preview size yet) is ready.
    pub fn video_report(&self, window: f64) -> (bool, f32) {
        let (t, dur, canvas) = {
            let mut c = lock(&self.shared.clock);
            (c.now(), c.duration, c.canvas)
        };
        if canvas.0 == 0 || canvas.1 == 0 {
            return (true, 1.0);
        }
        let fps = lock(&self.shared.project).fps.max(1.0);
        let idx = (t * fps + 1e-6).floor() as i64;
        let last = (((dur * fps).ceil() as i64) - 1).max(idx);
        let need = ((window * fps).ceil() as i64).min(last - idx).max(0);
        let cov = *lock(&self.shared.cov);
        if cov.gen != self.shared.sent.load(Ordering::Acquire) || cov.fps != fps || idx < cov.lo || idx > cov.hi {
            return (false, 0.0);
        }
        let want = (idx + need).min(cov.cap);
        let have = (cov.hi.min(want) - idx + 1) as f32;
        (cov.hi >= want, (have / (want - idx + 1) as f32).clamp(0.0, 1.0))
    }
    /// The audio ring holds its first buffers for the paused playhead (see `preroll`).
    pub fn audio_ready(&self) -> bool {
        self.shared.audio_ready.load(Ordering::Relaxed)
    }
    /// Cumulative `pause()` calls (the play gate cancels when it moves).
    pub fn pauses(&self) -> u64 {
        self.shared.pauses.load(Ordering::Relaxed)
    }
    /// Seconds the render thread recently took to make one frame that was not cached; None = unknown.
    pub fn frame_cost(&self) -> Option<f64> {
        Some(self.shared.frame_cost_us.load(Ordering::Relaxed)).filter(|&us| us > 0).map(|us| us as f64 / 1e6)
    }
    /// ms from the clock starting to the audio ring holding its first block (0 when it was filled first).
    pub fn audio_start_lag_ms(&self) -> f64 {
        self.shared.audio_lag_us.load(Ordering::Relaxed) as f64 / 1e3
    }
    /// How many frames/layer sets have been served from the RAM cache instead of rendered.
    pub fn cache_hits(&self) -> u64 {
        self.shared.cache_hits.load(Ordering::Relaxed)
    }
    /// Synchronously render the timeline at `t`, at most `max_w` px wide (project aspect kept), on the
    /// render thread (its decoders stay warm). None if the thread is gone or takes longer than 3 s.
    /// Not a hot path (MCP `render.frame` tool): allocates a fresh frame per call.
    pub fn render_once(&self, t: f64, max_w: u32) -> Option<Arc<Frame>> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send_render(Cmd::RenderOnce(t, max_w, tx)).ok()?;
        rx.recv_timeout(Duration::from_secs(3)).ok()
    }
    /// Synchronously decode the layers at `t` (at most `max_w` px wide) on the render thread, for a
    /// one-off GPU render on the UI thread (export-frame, MCP tools). None if it takes longer than 3 s.
    pub fn layers_once(&self, t: f64, max_w: u32) -> Option<Arc<LayerSet>> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.send_render(Cmd::LayersOnce(t, max_w, tx)).ok()?;
        rx.recv_timeout(Duration::from_secs(3)).ok()
    }
    /// Swap the preview proxy map (source path -> proxy file). Video only: the render thread's pool
    /// re-resolves every decode through it; audio always reads the originals.
    pub fn set_proxies(&mut self, map: HashMap<String, String>) {
        let _ = self.send_render(Cmd::Proxies(map));
    }
    /// ---- ws:addon-bg-removal ---- background-removal mattes for `path` landed in the cache: frames
    /// that use it are evicted and redrawn keyed.
    pub fn mattes_landed(&self, path: &str) {
        let _ = self.send_render(Cmd::Mattes(path.to_string()));
    }
    /// Synchronously drop every decoder on both threads (before overwriting a source file).
    pub fn release_files(&mut self) {
        let (tx, rx) = mpsc::sync_channel(2);
        self.both(Cmd::ClearDecoders(tx));
        let deadline = Instant::now() + Duration::from_secs(2);
        for _ in 0..2 {
            // a dead thread drops its sender → Disconnected → we stop waiting early
            if rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_err() {
                break;
            }
        }
    }

    // ---- ws:player-rate-loop ----

    /// Rebase the clock at the current time with a new shuttle rate. Rejects (no-ops) exactly 0.0 -
    /// use `pause` to stop. Negative = reverse; magnitude != 1.0 = fast/slow forward or reverse.
    pub fn set_rate(&mut self, rate: f64) {
        if rate == 0.0 {
            return;
        }
        {
            let mut c = lock(&self.shared.clock);
            let t = c.now();
            c.base_t = t;
            c.base_at = Instant::now();
            c.rate = rate;
        }
        self.both(Cmd::Rate);
    }
    /// Current shuttle rate (1.0 = normal forward).
    pub fn rate(&self) -> f64 {
        lock(&self.shared.clock).rate
    }
    /// Enable (`Some((in, out))`) or disable (`None`) Loop In->Out. If the playhead is currently outside
    /// the new range, seeks to `in` first - otherwise `Clock::now`'s wrap math would land the next tick
    /// at an unpredictable point inside the range (a modulo of however far past `out` playback had
    /// drifted) instead of a clean loop start.
    pub fn set_loop(&mut self, range: Option<(f64, f64)>) {
        if let Some((a, b)) = range {
            let t = self.time();
            if t < a || t >= b {
                self.seek(a);
            }
        }
        {
            lock(&self.shared.clock).loop_range = range;
        }
        self.both(Cmd::Loop);
    }
    /// The current loop range, if looping.
    pub fn loop_range(&self) -> Option<(f64, f64)> {
        lock(&self.shared.clock).loop_range
    }
    /// Frame-accurate relative seek: pauses, then moves by `frames` (negative = back) at `fps`.
    pub fn step(&mut self, frames: i64, fps: f64) {
        self.pause();
        let t = self.time() + frames as f64 / fps.max(1.0);
        self.seek(t);
    }
    /// Mix exactly one BLOCK (~21 ms @ 48 kHz/1024) of audio at `t` into the ring without moving the
    /// clock - audio-only, for a paused playhead scrub. Audio-thread command only (not `both`).
    pub fn scrub(&mut self, t: f64) {
        let _ = self.audio.send(Cmd::Scrub(t));
    }
    /// Cumulative genuinely-dropped frames (direction-normalized: intentional rate-driven index
    /// skipping never counts), for the wave-2 rate/dropped-frame badge.
    pub fn dropped_frames(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }
    /// The pointer is over the timeline at `t`: the sources of the clips there are opened in the
    /// background, so a click or a scrub onto them finds decoders ready. Cheap to call every frame.
    pub fn hint(&mut self, t: f64) {
        let q = (t * 4.0).floor() as i64;
        if q != std::mem::replace(&mut self.hinted, q) {
            let _ = self.send_render(Cmd::Hint(t));
        }
    }
    /// (frames published so far, longest wait in ms between two publishes since the last call).
    /// A wait is only counted while there was something to show: it restarts when the render thread
    /// wakes from idle.
    pub fn publish_stats(&self) -> (u64, f64) {
        (self.shared.published.load(Ordering::Relaxed), self.shared.worst_gap.swap(0, Ordering::Relaxed) as f64 / 1e3)
    }
    // ---- ws:perf-window ----
    /// The Performance window's sample: (frames published, dropped, longest wait between two frames in ms
    /// since its last sample, RAM cache bytes, RAM cache budget, frames queued ahead of the clock).
    pub fn perf_sample(&self) -> (u64, u64, f64, u64, u64, usize) {
        let s = &self.shared;
        (
            s.published.load(Ordering::Relaxed),
            s.dropped.load(Ordering::Relaxed),
            s.win_gap.swap(0, Ordering::Relaxed) as f64 / 1e3,
            s.cache_bytes.load(Ordering::Relaxed),
            s.cache_budget.load(Ordering::Relaxed),
            lock(&s.ahead).len(),
        )
    }
    /// Queue a non-blocking one-shot layer decode at `t` (at most `max_w` px wide); returns a request
    /// id. Newest request always wins - an in-flight older request's reply is never surfaced once a
    /// newer one has been queued. Never blocks the caller (unlike `layers_once`).
    pub fn request_layers(&self, t: f64, max_w: u32) -> u64 {
        let id = self.shared.next_req.fetch_add(1, Ordering::Relaxed) + 1;
        *lock(&self.shared.req) = Some((id, t, max_w));
        let _ = self.send_render(Cmd::LayersAsync);
        id
    }
    /// Poll for `request_layers`' async reply (consumes it). `None` until ready, or forever for a
    /// request superseded by a newer one before it was decoded.
    pub fn take_layers_reply(&self) -> Option<(u64, Arc<LayerSet>)> {
        lock(&self.shared.reply).take()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.both(Cmd::Quit);
    }
}

/// Run one decode+compose/mix under `catch_unwind`: a panicking decoder must not kill the render or audio
/// thread for the rest of the session (the UI would freeze on the last frame with no error). On a panic the
/// decoders are dropped so the next call starts clean. False = the call panicked and its output is garbage.
fn guarded(pool: &mut DecoderPool, f: impl FnOnce(&mut DecoderPool)) -> bool {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(pool))).is_ok() {
        return true;
    }
    pool.clear();
    false
}

/// What playback draws of `p`: `p` itself, or in Audio Only (`Project::audio_only_preview`) `p` with every
/// picture track emptied - nothing to decode or composite, the sound plays from the audio thread's own copy.
pub(crate) fn played_view(p: &Arc<Project>) -> Arc<Project> {
    if !p.audio_only_preview {
        return p.clone();
    }
    let mut v = (**p).clone();
    for t in v.tracks.iter_mut().filter(|t| t.kind != TrackKind::Audio) {
        t.clips.clear();
        t.transitions.clear();
    }
    v.show_subtitles = false;
    Arc::new(v)
}

fn render_thread(
    shared: Arc<Shared>,
    rx: Receiver<Cmd>,
    ctx: eframe::egui::Context,
    mut pool: DecoderPool,
    text: Arc<Mutex<TextRasterizer>>,
) {
    crate::media::bg::raise_thread();
    let mut comp = Compositor::new();
    let mut shapes = ShapeRasterizer::new();
    // ws:preview-audio-only: `full` is the project as edited (one-shot renders: render.frame, Export
    // Frame, scopes); `project` is what playback draws - its picture tracks emptied in Audio Only
    let mut full = lock(&shared.project).clone();
    let mut project = played_view(&full);
    // ws:nested-gpu: nested sequences as projects of their own, made once per project
    let mut nest = Nest::default();
    // ws:auto-render-cache: which ready pre-rendered seconds hold this project's picture
    let mut baked = Baked::default();
    let mut dirty = false;
    let mut pending: Option<Cmd> = None;
    // GPU mode state + recycled layer buffers
    let mut gpu = false;
    let mut spare_layers: Vec<Frame> = Vec::new();
    // finished-work caches, keyed by frame index on the fps grid (see module docs), plus a small pool
    // of recycled Frame buffers for the CPU compositor (fed by cache evictions)
    let mut budget = DEFAULT_CACHE_BYTES; // replaced by Cmd::CacheBudget right after startup
    let mut fcache: Cache<Frame> = Cache::new(budget);
    let mut lcache: Cache<LayerSet> = Cache::new(budget);
    let mut fpool: Vec<Frame> = Vec::new();
    let mut last_pub: i64 = -1;
    // buffering: the clock outran decode; free-run the prefetcher (even while the UI pauses the
    // clock) until the read-ahead is back, instead of live-rendering straight into every stall
    let mut stall = false;
    // when the last frame was published, or the thread last woke from idle (`Shared::worst_gap`)
    let mut mark = Instant::now();
    // cached indices that went without a layer (its source was not open in time): redone when one arrives
    let mut partial: Vec<i64> = Vec::new();
    // the project (or the budget its stills are held under) changed: queue its stills for decoding
    let mut preload = false;
    // paused: frames around the playhead may still be uncached (anything may have changed that)
    let mut idle = false;
    // the last paused playhead, and how far the one before it was: where a scrub is heading
    let (mut rested_at, mut heading) = (-1i64, 0i64);
    // the canvas size the cached frames were made at (`step_canvas`)
    let mut made_at = (0u32, 0u32);
    // ---- ws:play-gate ----
    // commands drained so far (`Shared::sent` counts the ones queued)
    let mut seen = 0u64;
    // buffer before playing: seconds ahead of the paused playhead being filled, and whether the
    // window is complete (the thread then waits for a command instead of looking again)
    let mut pre: Option<f64> = None;
    let mut pre_done = false;
    // `Clock::wraps` last seen: a loop wrap onto a cold cache is a stall
    let mut last_wraps = 0u64;
    // clear both caches, recycling their buffers (`drain` so a per-edit clear does not thrash the allocator)
    macro_rules! clear_caches {
        () => {
            for old in fcache.drain() {
                reclaim(old, &mut fpool);
            }
            for old in lcache.drain() {
                recycle(Some(old), &mut spare_layers);
            }
            partial.clear();
            last_pub = -1;
        };
    }
    // evict only the frame indices covering the given `(start, end)` second spans (±1 frame slack,
    // matching the span math's float fuzz), recycling the buffers - the selective alternative to
    // clear_caches! for edits (SetProject) and proxy swaps (Proxies)
    macro_rules! evict_spans {
        ($spans:expr, $fps:expr) => {
            for (a, b) in $spans {
                // ponytail: an open-ended span (b = INFINITY) saturates to i64::MAX; plain +1 overflowed (debug panic, release wrap)
                let (lo, hi) = (((a * $fps).floor() as i64).saturating_sub(1), ((b * $fps).ceil() as i64).saturating_add(1));
                for old in fcache.evict_range(lo, hi) {
                    reclaim(old, &mut fpool);
                }
                for old in lcache.evict_range(lo, hi) {
                    recycle(Some(old), &mut spare_layers);
                }
            }
            last_pub = -1; // the current frame may sit in an evicted span: republish
        };
    }
    loop {
        let _s = crate::perf::span("render_frame");
        // ws:perf-window: what the caches hold, for the Performance window (two relaxed stores)
        shared.cache_bytes.store((fcache.bytes + lcache.bytes) as u64, Ordering::Relaxed);
        shared.cache_budget.store(budget as u64, Ordering::Relaxed);
        let playing = {
            let mut c = lock(&shared.clock);
            c.now();
            c.playing
        };
        let pre_busy = pre.is_some() && !pre_done;
        // a source finished opening: the frames that went without it are redone, this one first
        if pool.collect() && !partial.is_empty() {
            for i in partial.drain(..) {
                for old in fcache.evict_range(i, i) {
                    reclaim(old, &mut fpool);
                }
                for old in lcache.evict_range(i, i) {
                    recycle(Some(old), &mut spare_layers);
                }
            }
            dirty = true;
        }
        if pending.is_none() && !dirty && !playing && !stall && !idle && !pre_busy {
            // idle: block, zero CPU - looking in now and then only while sources are still opening
            pending = if pool.busy() {
                match rx.recv_timeout(Duration::from_millis(10)) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            } else {
                let Ok(c) = rx.recv() else { return };
                Some(c)
            };
            mark = Instant::now();
        }
        // drain everything queued; the shared state already holds the latest values
        loop {
            let c = match pending.take() {
                Some(c) => c,
                None => match rx.try_recv() {
                    Ok(c) => c,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                },
            };
            idle = true;
            seen += touches_cache(&c) as u64;
            pre_done = false;
            match c {
                Cmd::SetProject => {
                    full = lock(&shared.project).clone();
                    let new = played_view(&full);
                    (dirty, preload) = (true, true);
                    // evict only the frames the edit can have changed; None = anything could differ
                    let flipped = new.audio_only_preview != project.audio_only_preview;
                    match video_dirty_spans(&project, &new).filter(|_| !flipped) {
                        Some(spans) => {
                            evict_spans!(spans, new.fps.max(1.0));
                        }
                        None => {
                            clear_caches!();
                        }
                    }
                    project = new;
                    nest.views.clear(); // (cached sets still hold the views they were made with)
                    baked.checked.clear(); // keys are checked against the new project again
                }
                Cmd::Seek => {
                    dirty = true;
                    // a seek can jump the timeline index by any amount, including while still playing
                    // (Player::seek keeps playing from `t`) - without this, dropped_delta(last_pub, idx,
                    // rate) reads the whole jump as decode falling behind, not an intentional skip.
                    last_pub = -1;
                }
                Cmd::Play | Cmd::Pause => {
                    dirty = true;
                    // the clock (or the user) takes over from the buffering; time spent buffering is
                    // not a wait between two frames (`Shared::worst_gap`)
                    if pre.take().is_some() {
                        mark = Instant::now();
                    }
                }
                // ---- ws:play-gate ----
                Cmd::Preroll(w) => pre = (w > 0.0).then_some(w),
                // (the caches are cleared below, once the size frames are made at really changes)
                Cmd::Canvas => dirty = true,
                Cmd::Backend(b) => {
                    pool.set_backend(b);
                    dirty = true;
                    clear_caches!();
                }
                Cmd::Gpu(on) => {
                    if gpu != on {
                        gpu = on;
                        pool.set_gpu_frames(on); // #158: zero-copy decode for the GPU preview
                        *lock(&shared.layers) = None;
                        dirty = true;
                        clear_caches!();
                    }
                }
                Cmd::Proxies(map) => {
                    // only the sources whose mapping actually changed re-decode - a proxy finishing
                    // for clip B must not throw away clip A's read-ahead. Ordering is safe: Proxies
                    // and SetProject share this FIFO, so a map built against a newer project than
                    // `project` is healed by the SetProject queued right behind it (whose dirty
                    // spans / full clear cover whatever moved).
                    let changed = pool.set_proxies(map);
                    if !changed.is_empty() {
                        let fps = project.fps.max(1.0);
                        let spans: Vec<(f64, f64)> =
                            changed.iter().flat_map(|src| spans_using_source(&project, src)).collect();
                        evict_spans!(spans, fps);
                        dirty = true;
                    }
                }
                Cmd::Mattes(path) => {
                    let fps = project.fps.max(1.0);
                    let spans = spans_using_source(&project, &path);
                    if !spans.is_empty() {
                        evict_spans!(spans, fps);
                        dirty = true;
                    }
                }
                Cmd::CacheBudget(n) => {
                    budget = n;
                    for old in fcache.set_budget(n) {
                        reclaim(old, &mut fpool);
                    }
                    for old in lcache.set_budget(n) {
                        recycle(Some(old), &mut spare_layers);
                    }
                    // a quarter of the finished-work budget for decoded source frames (fix for
                    // "reloading the footage" on scrubs - see DecoderPool::frame_at)
                    pool.set_source_cache_bytes(n / 4);
                    preload = true;
                }
                Cmd::ClearDecoders(ack) => {
                    pool.clear();
                    clear_caches!(); // the caller is about to overwrite a source file
                    let _ = ack.send(());
                }
                Cmd::LayersOnce(t, max_w, reply) => {
                    let (pw, ph) = (full.width.max(1), full.height.max(1));
                    let w = pw.min(max_w.max(16));
                    let h = ((ph as u64 * w as u64) / pw as u64).max(1) as u32;
                    let mut set = LayerSet::default();
                    let text = &mut TextRef::Shared(&text);
                    // a one-shot bigger than the preview (Export Frame) must not be an upscale of the
                    // preview's decode size or of a proxy: read the originals at exactly this size
                    let exact = w > lock(&shared.clock).canvas.0;
                    pool.set_exact(exact);
                    guarded(&mut pool, |pool| {
                        set = layers_with(
                            &full,
                            t,
                            w,
                            h,
                            pool,
                            &mut spare_layers,
                            text,
                            &mut shapes,
                            &mut comp,
                            &mut nest,
                        )
                    });
                    pool.set_exact(false);
                    let _ = reply.send(Arc::new(set));
                }
                Cmd::RenderOnce(t, max_w, reply) => {
                    let (pw, ph) = (full.width.max(1), full.height.max(1));
                    let w = pw.min(max_w.max(16));
                    let h = ((ph as u64 * w as u64) / pw as u64).max(1) as u32;
                    let mut f = Frame::default();
                    guarded(&mut pool, |pool| comp.render(&full, t, w, h, pool, &mut lock(&text), &mut f));
                    let _ = reply.send(Arc::new(f));
                }
                // ---- ws:player-rate-loop ----
                Cmd::Rate => dirty = true,
                Cmd::Loop => {} // loop_range is read fresh from Clock each pass
                Cmd::Hint(t) => warm_clips(&project, &mut pool, t, t),
                Cmd::LayersAsync => {
                    // non-blocking mirror of LayersOnce: decode the latest request and publish the reply
                    if let Some((id, t, max_w)) = *lock(&shared.req) {
                        let (pw, ph) = (full.width.max(1), full.height.max(1));
                        let w = pw.min(max_w.max(16));
                        let h = ((ph as u64 * w as u64) / pw as u64).max(1) as u32;
                        let mut set = LayerSet::default();
                        let text = &mut TextRef::Shared(&text);
                        guarded(&mut pool, |pool| {
                            set = layers_with(
                                &full,
                                t,
                                w,
                                h,
                                pool,
                                &mut spare_layers,
                                text,
                                &mut shapes,
                                &mut comp,
                                &mut nest,
                            )
                        });
                        *lock(&shared.reply) = Some((id, Arc::new(set)));
                    }
                }
                Cmd::Scrub(_) => {} // audio-thread only
                Cmd::Quit => return,
            }
        }
        let (playing, t, (w, h), duration, rate, wraps) = {
            let mut c = lock(&shared.clock);
            let t = c.now();
            (c.playing, t, c.canvas, c.duration, c.rate, c.wraps)
        };
        // the CPU frame is drawn scaled into the pane anyway, so it is made at a step of the
        // project's size: dragging a pane divider keeps the caches (and the decoders' output size).
        // Not in GPU mode: the GPU lays text/shape bitmaps out by their pixel size against its own
        // canvas (`app.canvas`), which has to match this one.
        let (w, h) = if gpu { (w, h) } else { step_canvas((project.width, project.height), (w, h)) };
        if (w, h) != made_at {
            made_at = (w, h);
            clear_caches!(); // cached entries are the old canvas size
        }
        if std::mem::take(&mut preload) {
            pool.set_stills(stills(&project, t));
        }
        if !playing && !dirty && !stall && !idle && !pre_busy {
            continue;
        }
        let force = std::mem::take(&mut dirty);
        let fps = project.fps.max(1.0);
        if w == 0 || h == 0 {
            (stall, idle, pre_done) = (false, false, true);
            shared.buffering.store(false, Ordering::Relaxed);
            if playing {
                std::thread::sleep(Duration::from_secs_f64(1.0 / fps)); // nothing to render, keep pace
            }
            continue;
        }
        // quantize to the fps grid (same formula as ffpipe): one render per frame index, cache-keyable
        let idx = (t * fps + 1e-6).floor() as i64;
        // prefetch horizon: READ_AHEAD_SECS of frames, capped so the window can't blow the cache
        // budget on its own. One index is costed at the ACTIVE cache's measured average - a GPU
        // LayerSet is one bitmap per visible clip, so the old one-canvas-frame estimate oversized
        // the window on multi-layer timelines and the inserts then evicted inside their own
        // protected range (churn). Canvas size is the fallback while the cache is empty.
        let frame_bytes = (w as usize * h as usize * 4).max(1);
        let avg = if gpu { lcache.avg_entry_bytes() } else { fcache.avg_entry_bytes() };
        let per_idx = avg.unwrap_or(frame_bytes).max(1);
        let cost = shared.frame_cost_us.load(Ordering::Relaxed) as f64 / 1e6;
        let read_ahead =
            ((fps * read_ahead_secs(cost, fps)).ceil() as i64).clamp(8, (budget / 2 / per_idx).max(8) as i64);
        let last_idx = (((duration * fps).ceil() as i64) - 1).max(idx);
        // keep the trail + horizon around the playhead eviction-protected: a scrub-back replays free
        // (direction-aware: reverse shuttling protects what's already been shown behind idx instead)
        let trail = (fps * TRAIL_SECS).ceil() as i64;
        let (protect_lo, protect_hi) = protect_bounds(idx, trail, read_ahead, rate);
        fcache.set_protect(protect_lo, protect_hi);
        lcache.set_protect(protect_lo, protect_hi);
        macro_rules! cached {
            ($i:expr) => {
                if gpu {
                    lcache.contains($i)
                } else {
                    fcache.contains($i)
                }
            };
        }
        // Grid index `$i` out of the active cache, or rendered into it: (layers, frame, ok) - one
        // of the first two, by mode; `ok` false = the decode panicked and the pool was cleared.
        // A source that is not open within `$wait` is left out (`DecoderPool::deadline`) and the
        // index noted in `partial`.
        macro_rules! render_idx {
            ($i:expr, $wait:expr) => {{
                let hits = shared.cache_hits.load(Ordering::Relaxed);
                let began_at = Instant::now();
                pool.set_deadline(Some(began_at + $wait));
                let hit = if gpu { lcache.contains($i) } else { fcache.contains($i) };
                let pre = if hit {
                    None
                } else {
                    baked.frame(&shared, &project, $i, fps, if gpu { None } else { Some(&mut fcache) })
                };
                let out = if let Some(f) = pre {
                    // ws:auto-render-cache: a pre-rendered second - read, not decoded
                    match f {
                        Ok(f) => (None, Some(f), true),
                        Err(f) => {
                            let set = Arc::new(LayerSet {
                                t: Some($i as f64 / fps),
                                baked: Some(f.clone()),
                                ..Default::default()
                            });
                            for old in lcache.insert($i, f.bytes(), set.clone()) {
                                recycle(Some(old), &mut spare_layers);
                            }
                            (Some(set), None, true)
                        }
                    }
                } else if gpu {
                    let (set, ok) = gpu_cached(
                        &mut lcache,
                        &mut spare_layers,
                        &project,
                        $i,
                        fps,
                        w,
                        h,
                        &mut pool,
                        &text,
                        &mut shapes,
                        &mut comp,
                        &mut nest,
                        &shared.cache_hits,
                    );
                    (Some(set), None, ok)
                } else {
                    let (frame, ok) = cpu_cached(
                        &mut fcache,
                        &mut fpool,
                        &project,
                        $i,
                        fps,
                        w,
                        h,
                        &mut pool,
                        &text,
                        &mut comp,
                        &shared.cache_hits,
                    );
                    (None, Some(frame), ok)
                };
                pool.set_deadline(None);
                let missed = pool.take_missed();
                if shared.cache_hits.load(Ordering::Relaxed) == hits {
                    partial.retain(|p| *p != $i); // rendered just now: whole, unless...
                    if missed {
                        partial.push($i);
                    }
                    // ---- ws:play-gate ---- what a frame costs here: it sizes the buffering window
                    let us = began_at.elapsed().as_micros() as u64;
                    let old = shared.frame_cost_us.load(Ordering::Relaxed);
                    let new = if old == 0 { us.max(1) } else { (old * 7 + us) / 8 };
                    shared.frame_cost_us.store(new, Ordering::Relaxed);
                }
                out
            }};
        }
        // ---- ws:play-gate ----
        // the whole-frame run from the playhead, published for `Player::video_report`
        macro_rules! publish_cov {
            () => {{
                let cap = (idx + read_ahead).min(last_idx);
                let mut hi = idx - 1;
                while hi < cap && cached!(hi + 1) && !partial.contains(&(hi + 1)) {
                    hi += 1;
                }
                *lock(&shared.cov) = Cov { gen: seen, fps, lo: idx, hi, cap };
            }};
        }
        // a loop wrap onto frames that are not cached is a stall before it is a late frame: hold the
        // clock and refill (the same exit test as a stall, so it cannot flap)
        if wraps != std::mem::replace(&mut last_wraps, wraps)
            && playing
            && !stall
            && lands_cold(idx, read_ahead, last_idx, rate, |i| cached!(i))
        {
            stall = true;
            shared.buffering.store(true, Ordering::Relaxed);
            ctx.request_repaint();
        }
        // buffering: the clock ran STALL_BEHIND past the newest published frame and the due frame
        // still isn't cached - declare a stall instead of grinding out one late frame at a time.
        // The UI polls is_buffering(), pauses the clock (audio flushes with it) and shows a spinner.
        if playing && !stall && last_pub >= 0 && idx > last_pub {
            let behind = t - (last_pub + 1) as f64 / fps;
            if behind > STALL_BEHIND && !cached!(idx) {
                stall = true;
                shared.buffering.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            }
        }
        if stall {
            // free-run the prefetcher: one frame per loop pass so commands stay responsive
            // (direction-aware: nearest-to-idx first, stride-sampled at high |rate|)
            let (rlo, rhi) = read_ahead_window(idx, read_ahead, last_idx, rate);
            if let Some(i) = prefetch_order(rlo, rhi, rate).into_iter().find(|i| !cached!(*i)) {
                let ok = render_idx!(i, Duration::ZERO).2;
                if !ok {
                    stall = false; // a decode panicked and the pool was cleared: give up on this stall
                    shared.buffering.store(false, Ordering::Relaxed);
                    ctx.request_repaint();
                }
            }
            // enough contiguous frames ready (hysteresis: a third of the horizon) -> resume
            if stall && !lands_cold(idx, read_ahead, last_idx, rate, |i| cached!(i)) {
                stall = false;
                shared.buffering.store(false, Ordering::Relaxed);
                dirty = true; // republish the (now cached) due frame on the next pass
                ctx.request_repaint();
            }
            continue; // re-drain commands between decodes; never live-render while buffering
        }
        if force || idx != last_pub {
            // paused, the frame waits a moment for a source that is still opening (a seek onto a
            // clip nothing has shown yet); playing, never - it goes without, and is redone
            let wait = if playing { Duration::ZERO } else { PAUSED_WAIT };
            let began = Instant::now();
            let (set, frame, _) = render_idx!(idx, wait);
            let cheap = began.elapsed() < Duration::from_millis(8);
            let whole = !partial.contains(&idx);
            if let Some(set) = set {
                // the UI thread owns the GL context: decode/rasterise here, render there
                let mut slot = lock(&shared.layers);
                shared.partial.store(!whole, Ordering::Relaxed);
                *slot = Some(set);
            }
            if let Some(frame) = frame {
                let mut slot = lock(&shared.frame);
                shared.partial.store(!whole, Ordering::Relaxed);
                *slot = Some(frame); // replaces an untaken (stale) frame: latest wins
            }
            if playing && last_pub >= 0 {
                shared.dropped.fetch_add(dropped_delta(last_pub, idx, rate), Ordering::Relaxed);
            }
            // (no guessing where a scrub goes next over frames that are slow to make: the guess
            // would be in the way of the seek it is meant to serve)
            heading = if playing || rested_at < 0 || !cheap { 0 } else { idx - rested_at };
            rested_at = if playing { -1 } else { idx };
            last_pub = idx;
            shared.published.fetch_add(1, Ordering::Relaxed);
            shared.worst_gap.fetch_max(mark.elapsed().as_micros() as u64, Ordering::Relaxed);
            shared.win_gap.fetch_max(mark.elapsed().as_micros() as u64, Ordering::Relaxed); // ws:perf-window
            mark = Instant::now();
            ctx.request_repaint();
        }
        if playing {
            // open what the next few seconds bring in, off this thread - and seek what starts there
            warm_clips(&project, &mut pool, t, t + WARM_SECS);
            pool.preroll(&upcoming(&project, t, read_ahead as f64 / fps + PREROLL_LEAD_SECS, rate));
            // Pacing window until frame idx+1 is due on the grid: pre-render upcoming frames into the
            // cache, then sleep out whatever is left. A slow prefetch can overrun the window by one
            // render - the same stall the live path would have hit at that frame's due time, just earlier.
            // If we are behind, remain <= 0 and we render the current clock frame next (never queue up).
            // ponytail: thread::sleep uses Windows' high-resolution waitable timer; recv_timeout rounds to
            // the 15.6 ms scheduler tick (30 fps -> ~21 fps). timeBeginPeriod(1) would also work but costs power.
            loop {
                // next frame due in the direction of travel; dividing by the signed rate keeps this
                // identical to the old `(idx+1)/fps - now()` at rate=1.0 while flipping sign for reverse
                let target_idx = if rate >= 0.0 { idx + 1 } else { idx - 1 };
                let denom = if rate >= 0.0 { rate.max(1e-6) } else { rate.min(-1e-6) };
                let remain = (target_idx as f64 / fps - lock(&shared.clock).now()) / denom;
                if remain <= 0.0 {
                    break;
                }
                // a command outranks read-ahead: after Pause the clock stands still, `remain` never
                // runs out, and the whole window would be decoded before a Seek/Play got a look in
                if let Ok(c) = rx.try_recv() {
                    pending = Some(c);
                    break;
                }
                let (rlo, rhi) = read_ahead_window(idx, read_ahead, last_idx, rate);
                let missing = prefetch_order(rlo, rhi, rate)
                    .into_iter()
                    .skip(1) // idx itself is already rendered this pass
                    .find(|i| if gpu { !lcache.contains(*i) } else { !fcache.contains(*i) });
                let Some(i) = missing else {
                    std::thread::sleep(Duration::from_secs_f64(remain));
                    break;
                };
                // This decode can outlast the window (a clip's first frame, a busy machine), and
                // the frames due meanwhile are in the cache: hand them over with their times, and
                // the UI shows each when the clock gets there (`Player::due`) - a slow decode then
                // costs read-ahead, not frames. Whatever it took counts as published.
                // ponytail: plain forward play only; a shuttle still waits for this thread.
                let mut handed = 0;
                if rate == 1.0 {
                    let mut ahead = lock(&shared.ahead);
                    for j in idx + 1..=idx + AHEAD {
                        let due = if gpu { (lcache.get(j), None) } else { (None, fcache.get(j)) };
                        if due.0.is_none() && due.1.is_none() {
                            break;
                        }
                        ahead.push_back((j as f64 / fps, due.0, due.1));
                    }
                    handed = ahead.len();
                    drop(ahead);
                    ctx.request_repaint_after(Duration::from_secs_f64(remain));
                }
                let ok = render_idx!(i, Duration::ZERO).2;
                let shown = handed - std::mem::take(&mut *lock(&shared.ahead)).len();
                if shown > 0 {
                    last_pub = idx + shown as i64;
                    shared.published.fetch_add(shown as u64, Ordering::Relaxed);
                    mark = Instant::now();
                }
                if !ok {
                    break; // a decode panicked and the pool was cleared: stop prefetching this window
                }
            }
        } else if let (Some(win), false) = (pre, stall) {
            // ---- ws:play-gate ---- Buffer before playing: the window ahead of the paused playhead,
            // nearest frame first, one frame per pass so a seek or Pause is never behind more than one
            // decode. Frames made while a source was still opening are redone when it arrives
            // (`pool.collect`, top of the loop); until then this waits on the channel, not in a spin.
            idle = false;
            pool.preroll(&upcoming(&project, t, read_ahead as f64 / fps + PREROLL_LEAD_SECS, 1.0)); // Play is next
            let hi = (idx + ((fps * win).ceil() as i64).min(read_ahead)).min(last_idx);
            match (idx..=hi).find(|i| !cached!(*i)) {
                Some(i) => match rx.try_recv() {
                    Ok(c) => pending = Some(c),
                    Err(TryRecvError::Disconnected) => return,
                    Err(TryRecvError::Empty) => {
                        mark = Instant::now();
                        if !render_idx!(i, Duration::ZERO).2 {
                            pre_done = true; // a decode panicked and the pool was cleared: say what is cached
                        }
                    }
                },
                None if (idx..=hi).any(|i| partial.contains(&i)) => match rx.recv_timeout(Duration::from_millis(5)) {
                    Ok(c) => pending = Some(c),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => pre_done = true,
            }
            publish_cov!();
            if pre_done {
                ctx.request_repaint(); // the UI starts the clock now, not at its next poll
            }
        } else if !stall {
            // Paused: pre-render what will be asked for next (`idle_order`) into the cache, so that
            // Play, a step or the scrub under way finds its frame there. It is the lowest work this
            // thread has: it only starts once the playhead has rested (the guess at a scrub's next
            // frame apart), stops at the first command - one decode away at most - and stays inside
            // the read-ahead window, which the cache budget sizes.
            idle = false;
            let mut rested = false;
            for (n, i) in idle_order(idx, heading, read_ahead, trail, last_idx).into_iter().enumerate() {
                if cached!(i) {
                    continue;
                }
                if rested || (n == 0 && heading != 0) {
                    if let Ok(c) = rx.try_recv() {
                        pending = Some(c);
                        break;
                    }
                } else {
                    match rx.recv_timeout(IDLE_REST) {
                        Ok(c) => {
                            (pending, mark) = (Some(c), Instant::now());
                            break;
                        }
                        Err(RecvTimeoutError::Timeout) => rested = true,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                mark = Instant::now(); // a command that comes during this decode waits from here
                if !render_idx!(i, Duration::ZERO).2 {
                    break;
                }
                publish_cov!(); // ws:play-gate
            }
            publish_cov!(); // ws:play-gate
        }
    }
}

/// The size the CPU preview is made at for a pane `canvas` pixels big: the largest eighth of the
/// project's size that fits inside it, so a divider drag or a DPI change mostly lands on the size
/// already made - same caches, same decode sizes - and never more than `preview_quality` /
/// `preview_max_width` asked for. The pane shows it scaled to fit. A pane larger than the project,
/// or smaller than an eighth of it, keeps its own size.
pub fn step_canvas(project: (u32, u32), canvas: (u32, u32)) -> (u32, u32) {
    let empty = canvas.0 == 0 || canvas.1 == 0 || project.0 == 0 || project.1 == 0;
    if empty || canvas.0 > project.0 || canvas.1 > project.1 {
        return canvas;
    }
    let fits = |k: u32| project.0 * k / 8 <= canvas.0 && project.1 * k / 8 <= canvas.1;
    match (1..=8).rev().find(|&k| fits(k)) {
        Some(k) => ((project.0 * k / 8).max(1), (project.1 * k / 8).max(1)),
        None => canvas,
    }
}

/// The frames to pre-render around a paused playhead at `idx`, most wanted first: where a scrub
/// that just moved `heading` frames lands next (a guess: the same step again), then `ahead` frames
/// in that direction (forward when it stands still - what Play shows), then `behind` the other way.
fn idle_order(idx: i64, heading: i64, ahead: i64, behind: i64, last_idx: i64) -> Vec<i64> {
    let dir = if heading < 0 { -1 } else { 1 };
    let guess = (heading != 0 && heading.abs() <= ahead).then_some(idx + heading);
    let mut out: Vec<i64> = guess
        .into_iter()
        .chain((1..=ahead).map(|k| idx + k * dir))
        .chain((1..=behind).map(|k| idx - k * dir))
        .filter(|i| (0..=last_idx).contains(i))
        .collect();
    let first = out.first().copied();
    let mut seen_first = false;
    out.retain(|i| Some(*i) != first || !std::mem::replace(&mut seen_first, true));
    out
}

// ---- ws:player-rate-loop ----

/// Cache eviction-protect window around `idx`, direction-aware: forward keeps `trail` frames behind
/// and `read_ahead` ahead (unchanged from the old forward-only formula); reverse swaps which side is
/// "ahead" - `read_ahead` frames toward 0 and `trail` frames back toward where playback came from.
fn protect_bounds(idx: i64, trail: i64, read_ahead: i64, rate: f64) -> (i64, i64) {
    if rate >= 0.0 {
        (idx - trail, idx + read_ahead)
    } else {
        (idx - read_ahead, idx + trail)
    }
}

/// Prefetch bounds, direction-aware: `read_ahead` frames beyond `idx` in the direction of travel,
/// clamped to `[0, last_idx]`. One of the two returned bounds always equals `idx`.
fn read_ahead_window(idx: i64, read_ahead: i64, last_idx: i64, rate: f64) -> (i64, i64) {
    if rate >= 0.0 {
        (idx, (idx + read_ahead).min(last_idx))
    } else {
        ((idx - read_ahead).max(0), idx)
    }
}

/// ---- ws:play-gate ---- How long the playhead rests before the audio ring is filled for a Play from it.
const PRE_REST: Duration = Duration::from_millis(150);

/// ---- ws:play-gate ---- Can this command change what the render thread has cached (so a `Cov` made
/// before it is stale)? The hover hint and the one-shot renders cannot.
fn touches_cache(c: &Cmd) -> bool {
    !matches!(c, Cmd::Hint(_) | Cmd::LayersAsync | Cmd::RenderOnce(..) | Cmd::LayersOnce(..))
}

/// ---- ws:play-gate ---- Is the playhead on a cold cache: the first third of the read-ahead (the
/// window a stall waits for before it resumes) is not all cached. A loop wrap that lands cold is a
/// stall before it is a late frame; using the stall's own exit test means a wrap cannot enter a stall
/// that it would leave on the very next pass.
fn lands_cold(idx: i64, read_ahead: i64, last_idx: i64, rate: f64, cached: impl Fn(i64) -> bool) -> bool {
    let (lo, hi) = read_ahead_window(idx, (read_ahead / 3).max(2), last_idx, rate);
    !(lo..=hi).all(cached)
}

/// Nearest-first, stride-sampled frame indices covering `[lo, hi]` - the order the prefetcher fills
/// them in. Stride is `|rate|` rounded (minimum 1, so |rate| <= 1 samples every frame); forward scans
/// from `lo` upward, reverse (`rate < 0`) scans from `hi` downward (nearest to the playhead first, since
/// `read_ahead_window` puts `idx` at `hi` for a reverse window).
fn prefetch_order(lo: i64, hi: i64, rate: f64) -> Vec<i64> {
    let stride = rate.abs().round().max(1.0) as i64;
    let mut out = Vec::new();
    if rate >= 0.0 {
        let mut i = lo;
        while i <= hi {
            out.push(i);
            i += stride;
        }
    } else {
        let mut i = hi;
        while i >= lo {
            out.push(i);
            i -= stride;
        }
    }
    out
}

/// Genuinely-dropped frames between two published indices, direction-normalized so a reverse-shuttle
/// stall is counted instead of silently zeroed by a raw negative jump: `jump` is the published-index
/// delta rotated into "frames of intended travel" (multiplying by `rate`'s sign), `stride` is how many
/// frames one publish is expected to advance at this rate (intentional skipping, never a drop). Only
/// the excess over `stride` counts as dropped.
fn dropped_delta(prev_idx: i64, idx: i64, rate: f64) -> u64 {
    if prev_idx < 0 {
        return 0; // no prior publish to measure a jump from
    }
    let sign = if rate == 0.0 { 1.0 } else { rate.signum() };
    let jump = (idx - prev_idx) as f64 * sign;
    let stride = rate.abs().round().max(1.0);
    (jump.round() as i64 - stride as i64).max(0) as u64
}

/// Timeline spans (seconds) whose cached frames the edit `old` -> `new` can have changed.
/// None = the change can affect any frame (or is too entangled to bound): clear everything.
/// Edits that cannot change pixels (markers, in/out points, audio tracks, buses, planner, notes,
/// labels, folders) produce no spans at all - the whole cache survives them.
pub(crate) fn video_dirty_spans(old: &Project, new: &Project) -> Option<Vec<(f64, f64)>> {
    // serde_json string equality instead of a PartialEq derive cascade across the whole model
    fn json<T: serde::Serialize>(v: &T) -> String {
        serde_json::to_string(v).unwrap_or_default()
    }
    // trivially frame-global state: any difference clears everything
    if old.width != new.width
        || old.height != new.height
        || old.fps != new.fps
        || old.editing != new.editing
        || json(&old.scaler) != json(&new.scaler)
        || old.show_subtitles != new.show_subtitles
        || old.tracks.len() != new.tracks.len()
        || old.assets != new.assets // (field compare: serialising megabytes of HTML sources took ms per edit)
        || json(&old.sequences) != json(&new.sequences)
    {
        return None;
    }
    let mut spans: Vec<(f64, f64)> = Vec::new();
    let clip_span = |c: &Clip| (c.start, c.start + c.duration.max(0.0));
    // subtitle style/margin or cue edits dirty every cue window from both sides (cues are few)
    if json(&old.subtitle_style) != json(&new.subtitle_style)
        || old.subtitle_margin != new.subtitle_margin
        || json(&old.subtitles) != json(&new.subtitles)
    {
        for c in old.subtitles.iter().chain(&new.subtitles) {
            spans.push((c.start, c.end));
        }
    }
    // ---- ws:zones-markers ---- a zone edit repaints the zone's old and new window. The player diffs the
    // drawn view (zones already folded into tracks / clip effects), but Movie Mode diffs the project itself.
    if json(&old.zones) != json(&new.zones) {
        let span = |z: &crate::model::EffectZone| (z.t, z.end());
        let olds: HashMap<crate::model::Id, &crate::model::EffectZone> = old.zones.iter().map(|z| (z.id, z)).collect();
        for z in &new.zones {
            match olds.get(&z.id) {
                Some(o) if json(*o) == json(z) => {}
                Some(o) => spans.extend([span(o), span(z)]),
                None => spans.push(span(z)),
            }
        }
        for z in old.zones.iter().filter(|o| !new.zones.iter().any(|z| z.id == o.id)) {
            spans.push(span(z));
        }
    }
    for (ot, nt) in old.tracks.iter().zip(&new.tracks) {
        // ws:player-rate-loop: a reorder (same ids, different index) can flip z-order between two
        // video tracks - bound spans computed against the OLD index assignment would be wrong for the
        // new one, so treat any id mismatch at an index as unbounded (pro-timeline, wave 3, will allow
        // track reordering and depends on this invariant already existing).
        if ot.id != nt.id {
            return None;
        }
        if ot.kind != nt.kind {
            return None;
        }
        if ot.kind != TrackKind::Video {
            continue; // audio-only edits never touch a rendered frame
        }
        // mute/solo flips change visibility rules across tracks: not worth bounding
        if ot.muted != nt.muted || ot.solo != nt.solo {
            return None;
        }
        // a transition edit repaints its window; the exact window needs the clip pair, so take the
        // track's whole span (transition edits are rare; clip edits below stay tightly bounded)
        if json(&ot.transitions) != json(&nt.transitions) {
            spans.push((0.0, ot.end().max(nt.end())));
            continue;
        }
        let olds: HashMap<crate::model::Id, &Clip> = ot.clips.iter().map(|c| (c.id, c)).collect();
        let news: HashMap<crate::model::Id, &Clip> = nt.clips.iter().map(|c| (c.id, c)).collect();
        for c in &ot.clips {
            match news.get(&c.id) {
                None => spans.push(clip_span(c)), // removed
                Some(n) => {
                    if json(*n) != json(c) {
                        spans.push(clip_span(c));
                        spans.push(clip_span(n));
                    }
                }
            }
        }
        for c in nt.clips.iter().filter(|c| !olds.contains_key(&c.id)) {
            spans.push(clip_span(c)); // added
        }
    }
    Some(spans)
}

/// Timeline spans (seconds) whose rendered pixels can involve the source file at `path` - the
/// eviction set for a proxy swap (`Cmd::Proxies`): clips using a matching asset directly, clips
/// whose node graph samples it (`NodeKind::Asset`, mirrored from `layer_for`), and any sequence
/// clip whose nested content uses it - that clip's WHOLE span, since inverting the nested retime
/// buys nothing over a slightly wider evict. Every span is widened by the longest transition in
/// the project (a transition draws both neighbours past their own bounds). Path match is
/// ASCII-case-insensitive, like `Project::asset_by_path`.
fn spans_using_source(project: &Project, path: &str) -> Vec<(f64, f64)> {
    use crate::model::{Id, NodeKind};
    let ids: Vec<Id> = project.assets.iter().filter(|a| a.path.eq_ignore_ascii_case(path)).map(|a| a.id).collect();
    if ids.is_empty() {
        return Vec::new();
    }
    let uses = |c: &Clip| {
        (c.uses_asset() && ids.contains(&c.asset))
            || c.graph
                .iter()
                .flat_map(|g| g.nodes.iter())
                .any(|n| matches!(n.kind, NodeKind::Asset(a) if ids.contains(&a)))
    };
    // does this sequence, recursively, contain a clip that uses the asset? (shape + depth guard
    // mirror Project::sequence_contains; sequence_tracks honours the open-for-editing swap)
    fn seq_uses(project: &Project, seq: Id, uses: &dyn Fn(&Clip) -> bool, depth: usize) -> bool {
        if depth > 32 {
            return false;
        }
        let Some(tracks) = project.sequence_tracks(seq) else { return false };
        tracks
            .iter()
            .flat_map(|t| t.clips.iter())
            .any(|c| uses(c) || (c.kind == ClipKind::Sequence && seq_uses(project, c.sequence, uses, depth + 1)))
    }
    let widen = project.tracks.iter().flat_map(|t| t.transitions.iter()).map(|tr| tr.duration).fold(0.0f64, f64::max);
    let mut spans = Vec::new();
    for (_, c) in project.all_clips() {
        if uses(c) || (c.kind == ClipKind::Sequence && seq_uses(project, c.sequence, &uses, 0)) {
            spans.push(((c.start - widen).max(0.0), c.end() + widen));
        }
    }
    spans
}

/// Take a frame buffer nobody uses any more back into the compositor's pool.
fn reclaim(old: Arc<Frame>, fpool: &mut Vec<Frame>) {
    if fpool.len() < FPOOL_KEEP {
        if let Ok(f) = Arc::try_unwrap(old) {
            fpool.push(f);
        }
    }
}

// ---- ws:auto-render-cache ----
/// The render thread's view of the pre-render cache's ready seconds: `Shared::baked` as last seen, and
/// for each second looked at since, whether its key matches the project being played (checked once per
/// second per project - the key hashes only what that second shows, so this is cheap next to a decode).
#[derive(Default)]
struct Baked {
    from: Option<Arc<HashMap<i64, u64>>>,
    checked: HashMap<i64, Option<u64>>,
}

impl Baked {
    /// Grid index `idx` from a ready pre-rendered second, when there is one: `Ok` = a frame for the CPU
    /// path (put in `fcache`), `Err` = the same frame for the GPU path (the caller wraps it in a set).
    /// None = not pre-rendered (or its file is gone): decode as usual. A cached index is left alone.
    fn frame(
        &mut self,
        shared: &Shared,
        project: &Project,
        idx: i64,
        fps: f64,
        fcache: Option<&mut Cache<Frame>>,
    ) -> Option<Result<Arc<Frame>, Arc<Frame>>> {
        let ready = lock(&shared.baked).clone();
        if ready.is_empty() {
            return None;
        }
        if !self.from.as_ref().is_some_and(|f| Arc::ptr_eq(f, &ready)) {
            (self.from, self.checked) = (Some(ready.clone()), HashMap::new());
        }
        let t = idx as f64 / fps;
        let sec = (t + 1e-9).floor() as i64;
        let key = *self.checked.entry(sec).or_insert_with(|| {
            let k = *ready.get(&sec)?;
            (crate::engine::prerender::key_for(project, sec) == k).then_some(k)
        });
        let key = key?;
        let Some(mut f) = crate::engine::prerender::read_sec(key, sec, project.fps, t) else {
            self.checked.insert(sec, None); // pruned since: decode this second
            return None;
        };
        f.pts = t;
        let f = Arc::new(f);
        Some(match fcache {
            Some(c) => {
                let _ = c.insert(idx, f.rgba.capacity(), f.clone()); // (evicted buffers: just dropped)
                Ok(f)
            }
            None => Err(f),
        })
    }
}

/// Composited frame for grid index `idx` - from the cache when possible, else rendered and cached.
/// `false` = the render panicked (nothing was cached; the returned frame is stale/blank).
#[allow(clippy::too_many_arguments)]
fn cpu_cached(
    cache: &mut Cache<Frame>,
    fpool: &mut Vec<Frame>,
    project: &Project,
    idx: i64,
    fps: f64,
    w: u32,
    h: u32,
    pool: &mut DecoderPool,
    text: &Mutex<TextRasterizer>,
    comp: &mut Compositor,
    hits: &AtomicU64,
) -> (Arc<Frame>, bool) {
    if let Some(f) = cache.get(idx) {
        hits.fetch_add(1, Ordering::Relaxed);
        return (f, true);
    }
    let t = idx as f64 / fps;
    let mut frame = fpool.pop().unwrap_or_default();
    let ok = guarded(pool, |pool| comp.render(project, t, w, h, pool, &mut lock(text), &mut frame));
    let frame = Arc::new(frame);
    if ok {
        for old in cache.insert(idx, frame.rgba.capacity(), frame.clone()) {
            reclaim(old, fpool);
        }
    }
    (frame, ok)
}

/// Decoded layer set for grid index `idx` - from the cache when possible, else decoded and cached.
#[allow(clippy::too_many_arguments)]
fn gpu_cached(
    cache: &mut Cache<LayerSet>,
    spare: &mut Vec<Frame>,
    project: &Project,
    idx: i64,
    fps: f64,
    w: u32,
    h: u32,
    pool: &mut DecoderPool,
    text: &Mutex<TextRasterizer>,
    shapes: &mut ShapeRasterizer,
    comp: &mut Compositor,
    nest: &mut Nest,
    hits: &AtomicU64,
) -> (Arc<LayerSet>, bool) {
    if let Some(s) = cache.get(idx) {
        hits.fetch_add(1, Ordering::Relaxed);
        return (s, true);
    }
    let t = idx as f64 / fps;
    let mut set = LayerSet::default();
    let ok = {
        let _s = crate::perf::span("layer_decode"); // ws:perf-window: the player's decode, too
        let perf_t0 = Instant::now(); // ws:perf-baseline
        let ok = guarded(pool, |pool| {
            set = layers_with(project, t, w, h, pool, spare, &mut TextRef::Shared(text), shapes, comp, nest)
        });
        decode_stats::record(perf_t0.elapsed().as_micros() as u64); // ws:perf-baseline
        ok
    };
    let set = Arc::new(set);
    if ok {
        // a shared STILL (kept by its decoder, see `DecoderPool::frame_arc`) is paid for there:
        // counting it once per index would size the read-ahead as if every frame of a ten-still
        // stack held ten bitmaps of its own. A video frame is shared with the source cache too now,
        // but that cache drops it long before this one does - it is counted here, or the read-ahead
        // pins every frame it ever played at 0 bytes. Capacity, not length: a recycled buffer that
        // once held a full frame still holds that much when a small layer is decoded into it
        let still = |id| project.clip(id).is_some_and(|c| c.kind == ClipKind::Image);
        let own = |id, f: &Arc<Frame>| if Arc::strong_count(f) == 1 || !still(id) { f.bytes() } else { 0 };
        // ws:nested-gpu: a nested sequence's layers count as much as the top level's
        fn bytes(set: &LayerSet, own: &dyn Fn(crate::model::Id, &Arc<Frame>) -> usize) -> usize {
            set.layers.iter().map(|(id, f)| own(*id, f)).sum::<usize>()
                + set.motion.iter().map(|(id, _, f)| own(*id, f)).sum::<usize>()
                + set.nested.iter().map(|n| bytes(&n.set, own)).sum::<usize>()
                + set.mattes.iter().map(|(_, f)| f.bytes()).sum::<usize>() // ws:addon-bg-removal
                + set.baked.as_ref().map_or(0, |f| f.bytes()) // ws:auto-render-cache
        }
        let bytes = bytes(&set, &own);
        for old in cache.insert(idx, bytes, set.clone()) {
            recycle(Some(old), spare);
        }
    }
    (set, ok)
}

/// Everything `engine::gpu` needs for one timeline instant (its `LayerSet` contract): one bitmap per
/// visual clip on screen at `t` - **both** clips of a transition, which the renderer draws virtually
/// extended past their own bounds - plus the subtitle bitmap under `LayerSet::SUBTITLES`. Media is
/// decoded at the size the compositor would have used (placement, capped at the source's native size);
/// text/shape clips are rasterised, all at (w, h) - which is already the quality-scaled render size, so
/// `gpu::render_size` must not be applied again - and a nested sequence is a `NestedSet` of its own.
/// Adjustment layers need no bitmap (they re-process the canvas). Effects that `needs_motion()` also get
/// neighbours.
#[allow(clippy::too_many_arguments)]
pub(crate) fn decode_layers(
    project: &Project,
    t: f64,
    w: u32,
    h: u32,
    pool: &mut DecoderPool,
    spare: &mut Vec<Frame>,
    text: &mut TextRasterizer,
    shapes: &mut ShapeRasterizer,
    comp: &mut Compositor,
) -> LayerSet {
    let _s = crate::perf::span("layer_decode");
    // ponytail: export and prerender may hand a changed project to the same caller state, so their
    // sequence views are made per frame (one clone per nested sequence on screen, as before). Only the
    // player keeps them across frames (`Nest` there is cleared on every SetProject).
    layers_with(project, t, w, h, pool, spare, &mut TextRef::Own(text), shapes, comp, &mut Nest::default())
}

/// ws:nested-gpu: what `layers_with` carries down into nested sequences: how deep it is, and each
/// sequence as a project of its own (`NestedSet::view`), kept until the project changes.
#[derive(Default)]
struct Nest {
    /// (sequence, made from the open-for-editing project) -> the view
    views: HashMap<(crate::model::Id, bool), Arc<Project>>,
    depth: usize,
}

impl Nest {
    /// The sequence `seq` as a project: its tracks at its size `qw`x`qh`, no subtitles (they belong to
    /// the outer canvas). `editing`: it is the one open for editing, so `project` holds it already.
    fn view(&mut self, project: &Project, seq: crate::model::Id, editing: bool, q: (u32, u32)) -> Option<Arc<Project>> {
        if let Some(v) = self.views.get(&(seq, editing)) {
            return Some(v.clone());
        }
        let tracks = if editing { None } else { Some(&project.sequence(seq)?.tracks) };
        let mut sub = project.clone();
        if let Some(tracks) = tracks {
            sub.tracks.clone_from(tracks);
            (sub.width, sub.height) = q;
            sub.editing = Some(seq);
        }
        sub.show_subtitles = false;
        // nothing draws these with subtitles off, and a transcript can be the biggest part of a project
        (sub.subtitles, sub.transcripts) = (Vec::new(), Vec::new());
        let v = Arc::new(sub);
        self.views.insert((seq, editing), v.clone());
        Some(v)
    }
}

/// The text rasteriser `decode_layers` draws with: the caller's own, or the shared one - locked
/// only while a text layer is made, not across the video decodes (the UI thread's renderer
/// rasterises with it too).
enum TextRef<'a> {
    Own(&'a mut TextRasterizer),
    Shared(&'a Mutex<TextRasterizer>),
}

impl TextRef<'_> {
    fn with<R>(&mut self, f: impl FnOnce(&mut TextRasterizer) -> R) -> R {
        match self {
            TextRef::Own(t) => f(&mut **t),
            TextRef::Shared(m) => f(&mut *lock(*m)),
        }
    }
}

/// The video decodes `decode_layers` saves for last, to run side by side (`DecoderPool::frames_arc`).
/// Each has a `hole` standing in for its frame in the set until it is there, so the set comes out
/// in the same order as when every layer was decoded on the spot.
struct Deferred<'p> {
    /// (path, source time, w, h, clip id, None = the layer / Some(offset) = a motion sample)
    jobs: Vec<(&'p str, f64, u32, u32, crate::model::Id, Option<f64>)>,
    hole: Arc<Frame>,
}

impl Deferred<'_> {
    /// Decode every job, put each frame in its hole and drop the holes left (a failed decode is
    /// missing from the set, as it was when decoded on the spot).
    fn finish(self, pool: &mut DecoderPool, spare: &mut Vec<Frame>, set: &mut LayerSet) {
        if self.jobs.is_empty() {
            return;
        }
        let reqs: Vec<(&str, f64, u32, u32)> = self.jobs.iter().map(|j| (j.0, j.1, j.2, j.3)).collect();
        let frames = pool.frames_arc(&reqs, spare);
        let hole = |f: &Arc<Frame>| Arc::ptr_eq(f, &self.hole);
        for (j, f) in self.jobs.iter().zip(frames) {
            let Some(f) = f else { continue };
            let slot = match j.5 {
                None => set.layers.iter_mut().find(|e| e.0 == j.4 && hole(&e.1)).map(|e| &mut e.1),
                Some(dt) => set.motion.iter_mut().find(|e| e.0 == j.4 && e.1 == dt && hole(&e.2)).map(|e| &mut e.2),
            };
            if let Some(slot) = slot {
                *slot = f;
            }
        }
        set.layers.retain(|e| !hole(&e.1));
        set.motion.retain(|e| !hole(&e.2));
    }
}

#[allow(clippy::too_many_arguments)]
fn layers_with(
    project: &Project,
    t: f64,
    w: u32,
    h: u32,
    pool: &mut DecoderPool,
    spare: &mut Vec<Frame>,
    text: &mut TextRef,
    shapes: &mut ShapeRasterizer,
    comp: &mut Compositor,
    nest: &mut Nest,
) -> LayerSet {
    // drawn at this very instant (`LayerSet::t`), whatever time the preview's clock says
    let mut set = LayerSet { t: Some(t), ..Default::default() };
    // a clip's layer is a bitmap, or a nested sequence's own set
    let has = |set: &LayerSet, id| set.get(id).is_some() || set.nested.iter().any(|n| n.id == id);
    let mut later = Deferred { jobs: Vec::new(), hole: Arc::new(Frame::default()) };
    // a cold frame (a scrub onto a stack of stills nothing has shown yet) opens its sources side by
    // side, not one after the other
    warm_clips(project, pool, t, t);
    let tracks =
        || project.tracks.iter().enumerate().filter(|(ti, tr)| tr.kind == TrackKind::Video && project.active(*ti));
    fn on_screen(tr: &crate::model::Track, t: f64) -> impl Iterator<Item = &Clip> {
        tr.clips.iter().filter(move |c| c.enabled && c.contains(t))
    }
    // Layers nobody can see are not decoded: one whose opacity is 0 or that lies off the canvas
    // (`can_show`), and every track under the topmost layer that repaints the whole canvas
    // (`covers`) - once that layer's frame is really here, since a file that fails to decode
    // covers nothing. An adjustment layer above it still gets the canvas it needs: the cover.
    // (Each is checked two frames either side of `t` as well - from when the preview drew a set at
    // its clock's time instead of the set's own (`LayerSet::t`). Kept as a margin: a cover that is
    // about to end costs one frame's culling, no more.)
    // ponytail: a node graph on screen turns all of this off for the frame - its Clip and Asset
    // nodes may sample layers that are hidden themselves. Follow the references if graph-heavy
    // timelines need the culling.
    // (ws:browser-layer: so does a browser - it scrolls the layers below it, on or off the canvas)
    let cull = !tracks().flat_map(|(_, tr)| on_screen(tr, t)).any(|c| c.graph.is_some() || c.kind == ClipKind::Browser);
    let near = [t - 2.0 * project.frame_dur(), t, t + 2.0 * project.frame_dur()];
    let covering = |c: &Clip| near.iter().all(|&t| c.contains(t) && covers(project, c, t, w, h));
    let unseen = |c: &Clip| near.iter().all(|&t| !can_show(project, project.width, c, t, w, h));
    if cull {
        for (ti, track) in tracks().collect::<Vec<_>>().into_iter().rev() {
            if track.transition_at(t).is_some() {
                continue; // both sides are drawn with a mask or an offset: no cover
            }
            let Some(clip) = on_screen(track, t).find(|c| covering(c)) else { continue };
            // decoded on the spot: whether the tracks below are needed hangs on this frame
            layer_for(project, clip, t, w, h, pool, spare, text, shapes, comp, &mut set, nest, None);
            if has(&set, clip.id) {
                set.base = ti;
                break;
            }
        }
    }
    for (ti, track) in tracks() {
        if ti < set.base {
            continue;
        }
        // mirrors gpu::render_canvas / compose::render_tracks: inside a transition window both clips are
        // drawn past their own bounds, so filtering by `contains(t)` here would hard-cut every transition
        if let Some((_, left, right)) = track.transition_at(t) {
            for clip in [left, right].into_iter().flatten() {
                layer_for(project, clip, t, w, h, pool, spare, text, shapes, comp, &mut set, nest, Some(&mut later));
            }
            continue;
        }
        for clip in on_screen(track, t) {
            // (a cover candidate is in the set already, whether or not it ended up covering)
            if !has(&set, clip.id) && !(cull && unseen(clip)) {
                layer_for(project, clip, t, w, h, pool, spare, text, shapes, comp, &mut set, nest, Some(&mut later));
            }
        }
    }
    later.finish(pool, spare, &mut set);
    if let Some((cue_text, base_style)) = crate::engine::subtitles::cue_layer_at(project, t) {
        // ws:transcript-captions: `cue_layer_at` returns Cows (owned only on the karaoke path)
        let mut style = base_style.into_owned();
        style.text = cue_text.into_owned();
        // ---- ws:text-titles ----: `t` here is decode_layers' own timeline time (subtitles have no
        // clip-local time of their own - see compose.rs's identical call for the same reasoning).
        let img = text.with(|tx| tx.render_in(&style, w as f32 / project.width.max(1) as f32, t, w as f32));
        if img.width > 1 || img.height > 1 {
            set.layers.push((LayerSet::SUBTITLES, img));
        }
    }
    set
}

/// ws:time-remap: Some(how far off a frame may be, source seconds) when `clip`'s time map runs backwards at
/// timeline time `t` - two source frames.
fn backwards(clip: &Clip, t: f64, fps: f64) -> Option<f64> {
    let m = clip.time_map.as_ref()?;
    (m.speed(clip.local(t)) < -crate::model::STILL).then(|| 2.0 / if fps > 0.0 { fps } else { 30.0 })
}

/// Start opening, in the background (`DecoderPool::warm`), the footage of every clip on screen
/// anywhere in `lo..=hi` seconds.
/// ponytail: top-level clips and forward play only - a clip inside a nested sequence, or one a
/// reverse shuttle is about to reach, still opens on first use.
fn warm_clips(project: &Project, pool: &mut DecoderPool, lo: f64, hi: f64) {
    for (ti, track) in project.tracks.iter().enumerate() {
        if track.kind != TrackKind::Video || !project.active(ti) {
            continue;
        }
        for c in track.clips.iter().filter(|c| c.enabled && c.start <= hi && c.end() > lo) {
            if let Some(a) = project.asset(c.asset).filter(|_| matches!(c.kind, ClipKind::Video | ClipKind::Image)) {
                // the first frame this window shows of it is decoded along with the open
                pool.warm(&a.path, Some(c.src_time(c.start.max(lo)).max(0.0)));
            }
        }
    }
}

// ---- perf:cut-preroll ----

/// Seconds of read-ahead for frames that cost `cost` seconds each to make (0 = not known yet):
/// `READ_AHEAD_SECS` while a frame takes under half its own duration, stretching to
/// `MAX_READ_AHEAD_SECS` when it takes all of it - expensive frames get a deeper buffer to ride out a slow
/// one with. The cache budget still caps the frames this comes to (the caller's clamp), which is
/// what keeps it inside RAM. Half-second steps, so the window does not wobble with every frame.
fn read_ahead_secs(cost: f64, fps: f64) -> f64 {
    let load = ((cost * fps - 0.5) / 0.5).clamp(0.0, 1.0);
    ((READ_AHEAD_SECS + (MAX_READ_AHEAD_SECS - READ_AHEAD_SECS) * load) * 2.0).round() / 2.0
}

/// The video clips that come on screen within `secs` of timeline time `t`, in the direction of
/// play, and start with a seek: `(source path, the source time of their first frame)` for
/// `DecoderPool::preroll`. Clips inside nested sequences count too, at the time their sequence
/// clip shows them. A clip that carries on the source of the clip right before it on its track
/// (a plain split) reads on through the cut and is left out.
/// ponytail: the first frame is where the clip itself starts; a transition shows it earlier, and
/// its first frames then still seek.
fn upcoming(project: &Project, t: f64, secs: f64, rate: f64) -> Vec<(&str, f64)> {
    let fwd = rate >= 0.0;
    let (lo, hi) = if fwd { (t, t + secs) } else { (t - secs, t) };
    let tracks = project.tracks.iter().enumerate().filter(|(ti, _)| project.active(*ti)).map(|(_, tr)| tr);
    let mut out = Vec::new();
    upcoming_in(project, tracks, (lo, hi), fwd, false, 0, &mut out);
    out
}

/// `upcoming` over `tracks` (a timeline's, or a nested sequence's in its own time) for the window
/// `(lo, hi)`; `entering`: the window starts where these tracks come on screen, so what they show
/// right there comes on too.
fn upcoming_in<'p>(
    project: &'p Project,
    tracks: impl Iterator<Item = &'p crate::model::Track>,
    (lo, hi): (f64, f64),
    fwd: bool,
    entering: bool,
    depth: usize,
    out: &mut Vec<(&'p str, f64)>,
) {
    let fd = project.frame_dur();
    for track in tracks.filter(|tr| tr.kind == TrackKind::Video) {
        for c in track.clips.iter().filter(|c| c.enabled && c.start < hi && c.end() > lo) {
            // where it comes on screen in the direction of play, and its first frame there
            let (edge, first) = if fwd { (c.start, c.start.max(lo)) } else { (c.end(), c.end().min(hi) - fd) };
            let comes = if fwd { edge > lo && edge <= hi } else { edge >= lo && edge < hi };
            let comes = comes || (entering && c.contains(if fwd { lo } else { hi - 1e-6 }));
            match c.kind {
                ClipKind::Video if comes => {
                    let Some(a) = project.asset(c.asset) else { continue };
                    let at = c.src_time(first).max(0.0);
                    let split = |p: &&Clip| {
                        p.enabled
                            && p.kind == ClipKind::Video
                            && p.asset == c.asset
                            && !p.reverse
                            && !c.reverse
                            && (p.end() - c.start).abs() < 1e-3
                            && (0.0..=0.5).contains(&(at - p.src_end()))
                    };
                    if !(fwd && track.clips.iter().any(|p| split(&p))) {
                        out.push((a.path.as_str(), at));
                    }
                }
                ClipKind::Sequence if depth < 8 => {
                    let Some(sq) = project.sequence(c.sequence) else { continue };
                    let (a, b) = (c.src_time(c.start.max(lo)), c.src_time(c.end().min(hi)));
                    upcoming_in(project, sq.tracks.iter(), (a.min(b), a.max(b)), fwd, comes, depth + 1, out);
                }
                _ => {}
            }
        }
    }
}

/// Every still the timeline shows, with its `StillUse` - the file's size and the largest size it
/// is ever shown at, as the halving of it the layers are decoded from (`layer_size`) - the one the
/// playhead at `t` reaches first in front, then the rest in timeline order, then what lies behind.
/// `DecoderPool::set_stills` decodes them in that order and keeps no more of each than this.
fn stills(project: &Project, t: f64) -> Vec<(String, StillUse)> {
    use crate::model::NodeKind;
    // placed by rules of their own, so kept whole: stills inside a nested sequence (its size, then
    // the sequence clip's), and stills a node graph samples
    let nested = project.sequences.iter().flat_map(|s| s.tracks.iter()).flat_map(|t| t.clips.iter());
    let sampled = nested.clone().chain(project.all_clips().map(|(_, c)| c)).flat_map(|c| {
        c.graph.iter().flat_map(|g| g.nodes.iter()).filter_map(|n| match n.kind {
            NodeKind::Asset(a) => Some(a),
            _ => None,
        })
    });
    let whole: Vec<crate::model::Id> = nested.clone().map(|c| c.asset).chain(sampled).collect();
    let mut out: Vec<(f64, &str, StillUse)> = Vec::new();
    for (ti, track) in project.tracks.iter().enumerate() {
        if track.kind != TrackKind::Video || !project.active(ti) {
            continue;
        }
        for c in track.clips.iter().filter(|c| c.enabled && c.kind == ClipKind::Image) {
            let Some(a) = project.asset(c.asset).filter(|a| a.width > 0 && a.height > 0) else { continue };
            let size = (a.width, a.height);
            let need = if whole.contains(&a.id) { size } else { still_need(project, c, size) };
            let away = if c.end() <= t { project.duration() + t - c.end() } else { (c.start - t).max(0.0) };
            match out.iter_mut().find(|o| o.1 == a.path) {
                Some(o) => (o.0, o.2 .1) = (o.0.min(away), (o.2 .1 .0.max(need.0), o.2 .1 .1.max(need.1))),
                None => out.push((away, &a.path, (size, need))),
            }
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.into_iter().map(|(_, p, (size, need))| (p.to_string(), (size, layer_size(size, need, true)))).collect()
}

/// The largest size, in project pixels and at most `size`, that `clip` ever shows its still at.
/// All of `size` when the keys cannot tell: a scale driven by a link, a layer moved by an effect.
fn still_need(project: &Project, clip: &Clip, size: (u32, u32)) -> (u32, u32) {
    let scales = [&clip.scale, &clip.scale_x, &clip.scale_y];
    let moved = crate::engine::effects::effects_for(project, clip).iter().any(|e| e.kind.is_geometric());
    if moved || scales.iter().any(|a| !a.link.is_none()) {
        return size;
    }
    // every key, and a spread of times between them: an overshooting ease peaks off its keys
    let keys = scales.iter().flat_map(|a| a.keys.iter().map(|k| k.t));
    let (mut w, mut h) = (1.0f32, 1.0f32);
    for lt in (0..=32).map(|i| clip.duration * i as f64 / 32.0).chain(keys) {
        let p = placement(project, clip, clip.start + lt, size, project.width, project.height, true);
        (w, h) = (w.max(p.w), h.max(p.h));
    }
    if !(w.is_finite() && h.is_finite()) {
        return size;
    }
    // ws:browser-layer: a browser above zooms the still in: that much more of it is kept
    let z = crate::engine::browser::max_zoom_over(&project.tracks, clip.start, clip.end());
    (((w * z).ceil() as u32).min(size.0), ((h * z).ceil() as u32).min(size.1))
}

/// One clip's layer: video/images decode, text/shapes rasterise, a nested sequence becomes a
/// `NestedSet` (its own layers, made by `layers_with`). Kinds the renderer draws without a bitmap (Adjustment) or not at all (Audio) push nothing.
/// `later`: video frames that are not in the source cache are left to it (a hole in their place)
/// instead of decoded here.
#[allow(clippy::too_many_arguments)]
fn layer_for<'p>(
    project: &'p Project,
    clip: &Clip,
    t: f64,
    w: u32,
    h: u32,
    pool: &mut DecoderPool,
    spare: &mut Vec<Frame>,
    text: &mut TextRef,
    shapes: &mut ShapeRasterizer,
    comp: &mut Compositor,
    set: &mut LayerSet,
    nest: &mut Nest,
    mut later: Option<&mut Deferred<'p>>,
) {
    // Asset nodes sample footage that need not be on the timeline, so nothing else decodes it: one
    // frame per asset, keyed by the asset id (`gpu::eval_graph_on` looks it up there). Before the
    // `draws()` gate, since an adjustment layer can hold them too.
    // ponytail: sampled at the clip's own local time, at canvas size - no per-node time offset yet.
    for aid in clip.graph.iter().flat_map(|g| g.nodes.iter()).filter_map(|n| match n.kind {
        crate::model::NodeKind::Asset(a) => Some(a),
        _ => None,
    }) {
        let Some(asset) = project.asset(aid).filter(|a| a.width > 0 && a.height > 0) else { continue };
        if set.get(aid).is_some() {
            continue;
        }
        let (dw, dh) = (w.min(asset.width), h.min(asset.height));
        if let Some(f) = decode_one(pool, &asset.path, clip.local(t), asset.duration, dw, dh, spare) {
            set.layers.push((aid, f));
        }
    }
    if !clip.draws() {
        return;
    }
    let s = w as f32 / project.width.max(1) as f32;
    // ws:browser-layer: text and shapes under a zoomed browser are drawn that much bigger (gpu::draw_clip
    // places them at their own size again)
    let sv = s * crate::engine::browser::draw_boost(&project.tracks, t, project.width, project.height);
    match clip.kind {
        ClipKind::Video | ClipKind::Image => {
            if clip.is_empty_container() {
                let label_text = if !clip.container_label.is_empty() {
                    format!("Container Slot\n[{}]", clip.container_label)
                } else {
                    "Container Slot\n(Empty)".to_string()
                };
                let style = crate::model::TextStyle {
                    text: label_text,
                    size: crate::model::Animated::new(32.0),
                    color: [220, 220, 220, 255],
                    box_color: [40, 40, 40, 96],
                    box_padding: 16.0,
                    align: 1,
                    ..Default::default()
                };
                let img = text.with(|tx| tx.render(&style, s, clip.local(t)));
                if img.width > 1 || img.height > 1 {
                    set.layers.push((clip.id, img));
                }
                return;
            }
            let Some(asset) = project.asset(clip.asset) else { return };
            let native = (asset.width, asset.height);
            if native.0 == 0 || native.1 == 0 {
                return;
            }
            let p = placement(project, clip, t, native, w, h, true);
            if !(p.w.is_finite() && p.h.is_finite()) {
                return;
            }
            // ws:browser-layer: under a zoomed browser the layer is shown that much bigger
            let z = crate::engine::browser::zoom_on_screen(&project.tracks, t, project.width, project.height);
            let dw = ((p.w * z).round().max(1.0) as u32).clamp(1, native.0);
            let dh = ((p.h * z).round().max(1.0) as u32).clamp(1, native.1);
            // what the decoder really has: the proxy's size when one stands in for the footage
            let Some((src, still)) = pool.video(&asset.path).map(|d| (d.size(), d.is_still())) else { return };
            let (dw, dh) = layer_size(src, (dw, dh), still);
            // ponytail: two extra samples half a frame apart feed shutter-based effects; a shutter-angle
            // driven sample count is the upgrade if motion blur ever needs to be exact.
            // ws:shader-library: a `// @needs previous <n>` shader widens the gap to n frames (the
            // widest effect on the clip wins; the built-in kinds then also see that earlier frame).
            let motion = clip.effects.iter().filter(|e| e.enabled).map(|e| e.motion_gap()).max().unwrap_or(0);
            let fd = project.frame_dur();
            // earliest first: one decoder serves all three, and in time order it only ever reads
            // forward instead of seeking back for the samples after the frame itself
            for k in motion_samples(motion) {
                let st = clip_src(clip.src_time(t + k.unwrap_or(0.0) * fd), asset.duration);
                let dt = k.map(|k| k * fd);
                let f = match later.as_deref_mut() {
                    Some(d) if !still => match pool.cached(&asset.path, st, dw, dh) {
                        Some(f) => f,
                        None => {
                            d.jobs.push((asset.path.as_str(), st, dw, dh, clip.id, dt));
                            d.hole.clone()
                        }
                    },
                    // ws:time-remap: a stretch running backwards shows the nearest frame the forward pass left
                    // in the cache (within 2 source frames) rather than seeking back
                    _ => match backwards(clip, t, asset.fps)
                        .and_then(|tol| pool.cached(&asset.path, st, dw, dh).or_else(|| pool.cached_near(&asset.path, st, dw, dh, tol)))
                        .or_else(|| pool.frame_arc(&asset.path, st, dw, dh, spare))
                    {
                        Some(f) => f,
                        None => continue,
                    },
                };
                match dt {
                    None => set.layers.push((clip.id, f)),
                    Some(dt) => set.motion.push((clip.id, dt, f)),
                }
            }
            // ---- ws:addon-bg-removal ---- the cached matte only (never computed here): none yet = unkeyed
            if let Some(bg) = &clip.bg_removal {
                let st = clip_src(clip.src_time(t), asset.duration);
                let fps = if asset.fps > 0.0 { asset.fps } else { project.fps };
                if let Some(m) = crate::engine::bgremove::matte_frame(&asset.path, bg.quality, fps, st, still, bg.edge) {
                    set.mattes.push((clip.id, m));
                }
            }
        }
        ClipKind::Text => {
            let Some(style) = &clip.text else { return };
            let lt = clip.local(t);
            // a caption bar spans the frame at the drawn (boosted) size: `sv / s` canvases wide
            let fw = crate::engine::compose::text_frame_w(clip, lt, w as f32 * sv / s.max(1e-6));
            let img = text.with(|tx| tx.render_in(style, sv, lt, fw));
            if img.width > 1 || img.height > 1 {
                set.layers.push((clip.id, img));
            }
        }
        ClipKind::Shape => {
            let Some(style) = &clip.shape else { return };
            let img = shapes.render(style, sv, clip.local(t));
            if !img.is_empty() {
                set.layers.push((clip.id, img));
            }
        }
        ClipKind::Sequence => {
            if nest.depth >= crate::engine::compose::MAX_DEPTH {
                return;
            }
            let editing = project.editing == Some(clip.sequence);
            let (qw, qh) = if editing {
                (project.width, project.height) // its live size is swapped into the project
            } else {
                match project.sequence(clip.sequence) {
                    Some(sq) => (sq.width, sq.height),
                    None => return,
                }
            };
            if qw == 0 || qh == 0 {
                return;
            }
            let p = placement(project, clip, t, (qw, qh), w, h, true);
            if !(p.w.is_finite() && p.h.is_finite() && p.w > 0.0 && p.h > 0.0) {
                return;
            }
            let dw = (p.w.round() as u32).clamp(1, qw);
            let dh = (p.h.round() as u32).clamp(1, qh);
            let dur = project.sequence_duration(clip.sequence);
            let st = clip.src_time(t).clamp(0.0, (dur - 1e-6).max(0.0));
            // ws:nested-gpu: the sequence's own layer tree, made by this same builder (parallel decode
            // and all) against the sequence as a project of its own; gpu.rs draws it into a canvas
            let Some(view) = nest.view(project, clip.sequence, editing, (qw, qh)) else { return };
            nest.depth += 1;
            let inner = layers_with(&view, st, dw, dh, pool, spare, text, shapes, comp, nest);
            nest.depth -= 1;
            set.nested.push(crate::engine::gpu::NestedSet { id: clip.id, view, t: st, w: dw, h: dh, set: inner });
        }
        // ---- ws:browser-layer ---- the window art, cursor sprite and overlays, under slot keys
        ClipKind::Browser => {
            use crate::engine::browser as br;
            let Some(b) = &clip.browser else { return };
            let rs = br::raster_scale(clip, s, clip.local(t));
            let mut load = |p: &str, w: u32, h: u32| pool.frame_arc(p, 0.0, w, h, &mut Vec::new());
            let l = text.with(|tx| comp.browser.layers(b, clip.local(t), s, rs, tx, &mut load));
            for (slot, f) in [(br::BG, l.bg), (br::WINDOW, l.window), (br::CURSOR, l.cursor)] {
                set.layers.extend(f.map(|f| (br::key(clip.id, slot), f)));
            }
            if let Some((f, a)) = l.keys {
                let mut one = Frame::new(1, 1);
                one.rgba[3] = (a * 255.0) as u8;
                set.layers.push((br::key(clip.id, br::KEYS), f));
                set.layers.push((br::key(clip.id, br::KEYS_ALPHA), Arc::new(one)));
            }
        }
        ClipKind::Audio | ClipKind::Adjustment => {}
    }
}

/// One decode into a recycled buffer. None when the decoder or the frame is unavailable.
fn decode_one(
    pool: &mut DecoderPool,
    path: &str,
    src_t: f64,
    src_duration: f64,
    dw: u32,
    dh: u32,
    spare: &mut Vec<Frame>,
) -> Option<Arc<Frame>> {
    // through the pool's source-frame cache: a replay/scrub-back is a memcpy, not a decoder seek,
    // and a still is the very same frame every time
    pool.frame_arc(path, clip_src(src_t, src_duration), dw, dh, spare)
}

/// A source time kept inside the source (`src_duration` 0 = unknown: only kept off negatives).
fn clip_src(src_t: f64, src_duration: f64) -> f64 {
    if src_duration > 0.0 {
        // a 60th of a second before the end: a time inside the last 0.1 ms came back with no frame at
        // all (the outgoing clip of every transition went black after the cut when it used its file
        // to the last frame). ponytail: the last frame's own time, once the decoders report it.
        src_t.clamp(0.0, (src_duration - 1.0 / 60.0).max(0.0))
    } else {
        src_t.max(0.0)
    }
}

/// The samples a video layer decodes, in decode order: the motion-blur neighbours (offsets in
/// frames: `gap` back and halfway there; 0 = none) before the frame itself (None) - all forward
/// reads for the one decoder.
fn motion_samples(gap: u32) -> Vec<Option<f64>> {
    if gap > 0 {
        let g = gap as f64;
        vec![Some(-g), Some(-g / 2.0), None]
    } else {
        vec![None]
    }
}

/// Take the buffers of a layer set nobody uses any more back into the spare pool.
fn recycle(old: Option<Arc<LayerSet>>, spare: &mut Vec<Frame>) {
    // Few buffers come back here now: a video frame stays shared with the pool's source cache
    // (`Arc::try_unwrap` fails) and returns through its `free` list instead. What does is ffmpeg
    // video, a nested sequence or a cache-off pool's decodes - and a parallel decode wants one per
    // layer at once, so room for a busy frame's worth.
    // ponytail: a count, not bytes; a byte cap if 4K stacks make 16 spares show in RAM.
    const KEEP: usize = 16;
    let Some(Ok(set)) = old.map(Arc::try_unwrap) else { return };
    // ws:nested-gpu: a nested sequence's own sets give theirs back too
    let mut frames = Vec::new();
    let mut sets = vec![set];
    while let Some(set) = sets.pop() {
        frames.extend(set.layers.into_iter().map(|(_, f)| f).chain(set.motion.into_iter().map(|(_, _, f)| f)));
        sets.extend(set.nested.into_iter().map(|n| n.set));
    }
    for f in frames {
        if spare.len() >= KEEP {
            return;
        }
        // a GPU frame has no buffer to lend (and would hold its texture while it waited)
        if let Some(f) = Arc::try_unwrap(f).ok().filter(|f| f.gpu.is_none()) {
            spare.push(f);
        }
    }
}

/// Settings ▸ General ▸ Headphone delay, in microseconds: how late the output device plays what it is
/// given (Bluetooth headphones). The audio thread mixes this far ahead of the clock, so the sound reaches
/// the ears in time with the picture.
static AUDIO_DELAY_US: AtomicU64 = AtomicU64::new(0);

pub fn set_audio_delay_ms(ms: u32) {
    AUDIO_DELAY_US.store(ms.min(2000) as u64 * 1000, Ordering::Relaxed);
}

/// Seconds the audio is mixed ahead of the clock (`set_audio_delay_ms`).
fn audio_lead() -> f64 {
    AUDIO_DELAY_US.load(Ordering::Relaxed) as f64 / 1e6
}

fn audio_thread(shared: Arc<Shared>, rx: Receiver<Cmd>, backend: Backend) {
    use cpal::traits::StreamTrait;
    crate::media::bg::raise_thread();
    let mut pool = DecoderPool::new(backend);
    let mut mixer = Mixer::new();
    let ring: Arc<Mutex<VecDeque<f32>>> = Arc::new(Mutex::new(VecDeque::new()));
    let dead = Arc::new(AtomicBool::new(false)); // set by the stream's error callback (device gone/changed)
    let mut stream: Option<cpal::Stream> = None; // opened on the first Play, re-opened once `dead`
    let mut running = false; // device stream started (kept stopped while idle: no wakeups, no audiodg load)
    let mut project = lock(&shared.project).clone();
    let mut block = vec![0f32; BLOCK * 2];
    let mut mixed_until = 0.0;
    // true from a Play/Seek reset until the ring has been pre-filled to LEAD_SECS once: suppresses the
    // underrun catch-up below so a slow first block (cold device/decoder open) cannot skip mixed_until
    // past a fade-in sitting at the new start time - it only ever plays audio mixed from that exact time.
    let mut filling = false;
    let mut pending: Option<Cmd> = None;
    // ws:player-rate-loop: a shuttle rate other than 1 plays the timeline mix through the pitch-keeping
    // stretch (`engine::stretch`, as Keep Pitch clips), which asks for the timeline in order, once, as at 1x;
    // `sh` = (anchor time, rate, output frame) of the running shuttle. last_wraps detects a loop seam.
    let mut sh_grains = crate::engine::stretch::Grains::default();
    let mut sh: Option<(f64, f64, i64)> = None;
    let mut last_wraps: u64 = 0;
    // ---- ws:play-gate ----
    // buffer before playing: the ring is being filled from the paused clock time `pre_at` with the
    // device stopped; `Play` from that same time keeps it, so audio starts with the first frame
    let mut pre = false;
    let mut pre_at = 0.0;
    // the playhead is paused somewhere new (a seek, an edit, a stop): once it has rested `PRE_REST`, fill
    // the ring there as for a buffering Play, so the first Play of a cold project starts with its sound
    let mut want_pre = false;
    // after a Play that found the ring empty: the clock's start, until the first block is in the ring
    let mut lag_from: Option<Instant> = None;
    let is_playing = || {
        let mut c = lock(&shared.clock);
        c.now();
        c.playing
    };
    loop {
        if pending.is_none() && !running && !pre && !(stream.is_some() && is_playing()) {
            if want_pre && !is_playing() {
                match rx.recv_timeout(PRE_REST) {
                    Ok(c) => pending = Some(c),
                    Err(RecvTimeoutError::Timeout) => {
                        want_pre = false;
                        (pre, pre_at) = (true, lock(&shared.clock).now());
                        lock(&ring).clear();
                        mixed_until = pre_at + audio_lead();
                        shared.audio_ready.store(false, Ordering::Relaxed);
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            } else {
                let Ok(c) = rx.recv() else { return }; // idle (or no device): block, zero CPU
                pending = Some(c);
            }
        }
        loop {
            let c = match pending.take() {
                Some(c) => c,
                None => match rx.try_recv() {
                    Ok(c) => c,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                },
            };
            match c {
                Cmd::SetProject => {
                    project = lock(&shared.project).clone();
                    want_pre = true;
                    if pre {
                        // the buffered audio may be from the old project: fill again from the same time
                        lock(&ring).clear();
                        mixed_until = pre_at + audio_lead();
                        shared.audio_ready.store(false, Ordering::Relaxed);
                    }
                }
                Cmd::Play | Cmd::Seek => {
                    let (t, base) = {
                        let mut c = lock(&shared.clock);
                        (c.now(), c.base_t)
                    };
                    // Play from exactly where the buffering filled the ring: keep it (ws:play-gate)
                    let kept = matches!(c, Cmd::Play) && pre && (base - pre_at).abs() < 1e-6 && !lock(&ring).is_empty();
                    if kept {
                        lag_from = None;
                        shared.audio_lag_us.store(0, Ordering::Relaxed);
                    } else {
                        lock(&ring).clear();
                        mixed_until = t + audio_lead();
                        filling = true;
                        if matches!(c, Cmd::Play) {
                            lag_from = Some(lock(&shared.clock).base_at);
                        }
                        if pre {
                            // a seek while buffering: fill again from there
                            pre_at = t;
                            shared.audio_ready.store(false, Ordering::Relaxed);
                        }
                    }
                    want_pre = matches!(c, Cmd::Seek);
                    if matches!(c, Cmd::Play) {
                        pre = false;
                    }
                }
                Cmd::Pause => {
                    lock(&ring).clear();
                    (pre, want_pre) = (false, true);
                }
                Cmd::Preroll(_) => {
                    // ---- ws:play-gate ---- (a ring already filled from this very time is kept)
                    let t = lock(&shared.clock).now();
                    want_pre = false;
                    if !(pre && (t - pre_at).abs() < 1e-6) {
                        (pre, pre_at) = (true, t);
                        lock(&ring).clear();
                        mixed_until = t + audio_lead();
                    }
                    shared.audio_ready.store(false, Ordering::Relaxed); // true again once the ring is full
                }
                Cmd::Canvas => {}
                Cmd::Backend(b) => pool.set_backend(b),
                Cmd::Gpu(_) | Cmd::Proxies(_) | Cmd::CacheBudget(_) | Cmd::Mattes(_) => {} // render-thread only
                Cmd::ClearDecoders(ack) => {
                    pool.clear();
                    let _ = ack.send(());
                }
                Cmd::RenderOnce(..) | Cmd::LayersOnce(..) => {} // render-thread only
                // ---- ws:player-rate-loop ----
                Cmd::Rate | Cmd::Loop | Cmd::LayersAsync | Cmd::Hint(_) => {} // render-thread only
                Cmd::Scrub(t) => {
                    // mixes exactly one BLOCK at `t` into the ring without touching mixed_until - a
                    // paused playhead scrub. Generalizes the lazy open/play path above so a scrub can
                    // start the device even while !playing; the existing `!playing && running &&
                    // ring.is_empty()` pause condition (below, after this drain loop) tears the stream
                    // back down once this one block has drained, regardless of why it started.
                    if stream.is_none() || dead.swap(false, Ordering::Relaxed) {
                        stream = open_output(ring.clone(), dead.clone());
                    }
                    if let Some(s) = &stream {
                        if !running {
                            running = s.play().is_ok();
                        }
                        if running && guarded(&mut pool, |pool| mixer.mix(&project, t, pool, &mut block)) {
                            lock(&ring).extend(block.iter().copied());
                            mixer.graph().publish(&METER_FEED); // ws:audio-dsp-automation
                        }
                    }
                }
                Cmd::Quit => return,
            }
        }
        let playing = is_playing();
        if pre && !playing {
            // ---- ws:play-gate ---- buffer before playing: the first LEAD_SECS of audio from the paused
            // playhead goes into the ring, a block per pass, device stopped; then wait for a command
            let queued = lock(&ring).len() as f64 / (2 * SAMPLE_RATE) as f64;
            if queued < LEAD_SECS {
                if guarded(&mut pool, |pool| mixer.mix(&project, mixed_until, pool, &mut block)) {
                    lock(&ring).extend(block.iter().copied());
                } else {
                    shared.audio_ready.store(true, Ordering::Relaxed); // a failing mixer must not hold the start
                }
                mixed_until += BLOCK as f64 / SAMPLE_RATE as f64;
            } else {
                shared.audio_ready.store(true, Ordering::Relaxed);
                let Ok(c) = rx.recv() else { return };
                pending = Some(c);
            }
            continue;
        }
        if playing && (stream.is_none() || dead.swap(false, Ordering::Relaxed)) {
            // lazy/late open: no device at startup, or it went away / the default changed mid-session.
            // If it fails we fall back to the idle recv above (retried on the next command).
            stream = open_output(ring.clone(), dead.clone());
            running = false;
        }
        let Some(stream) = &stream else { continue };
        if playing && !running {
            running = stream.play().is_ok();
        } else if !playing && running && lock(&ring).is_empty() {
            // let the tail play out after the clock auto-stops at the end, then stop the device
            let _ = stream.pause();
            running = false;
        }
        let mut queued = lock(&ring).len() as f64 / (2 * SAMPLE_RATE) as f64;
        if playing && queued < LEAD_SECS {
            // ws:player-rate-loop: a loop wrap is a clock discontinuity the ring hasn't seen - flush it
            // and refill from scratch, same as a fresh Play/Seek (whose own Cmd arm above already
            // flushes; this only fires for an in-progress loop wrap between commands).
            let cur_wraps = lock(&shared.clock).wraps;
            if cur_wraps != last_wraps {
                last_wraps = cur_wraps;
                lock(&ring).clear();
                mixed_until = lock(&shared.clock).now() + audio_lead(); // mix from the post-wrap time, not the stale one
                filling = true;
                queued = 0.0;
            }
            // ponytail: wall clock is the master; the ring is refilled only as the device drains it, so it
            // can't grow past LEAD + one block. The ring head plays at timeline time `mixed_until - queued`;
            // if that is already >50 ms in the past (decoder respawn, mid-playback underrun) snap the next
            // block to land on time instead of carrying the lag forever. Not while still `filling`, though:
            // a cold device/decoder open makes this same block "late" on every fresh Play/Seek, and snapping
            // then would skip mixed_until straight past a fade-in sitting at the new start time. Resample if
            // drift ever matters.
            // (at a shuttle rate the ring's `queued` output seconds hold `queued * rate` of timeline)
            let rate = lock(&shared.clock).rate;
            let now = lock(&shared.clock).now();
            // (the ring runs `audio_lead` ahead of the clock: the headphone delay)
            let lead = audio_lead();
            if !filling && now + lead - (mixed_until - queued * rate.max(0.0)) > 0.05 {
                mixed_until = now + lead + queued * rate.max(0.0);
            }
            if (rate - 1.0).abs() < 1e-9 {
                // unchanged fast path: byte-identical to the pre-rate-loop code at the default rate
                if guarded(&mut pool, |pool| mixer.mix(&project, mixed_until, pool, &mut block)) {
                    lock(&ring).extend(block.iter().copied()); // a panicked block: underrun instead
                    if let Some(from) = lag_from.take() {
                        shared.audio_lag_us.store(from.elapsed().as_micros() as u64, Ordering::Relaxed);
                    }
                                                               // ---- ws:audio-dsp-automation ----
                                                               // hand the post-fader bus blocks to the UI thread's meters/LUFS (App::sync_buses)
                    mixer.graph().publish(&METER_FEED);
                    crate::engine::audio_tools::SCOPE_FEED.push(&block); // ws:parity-audio: Audio Scopes
                }
                mixed_until += BLOCK as f64 / SAMPLE_RATE as f64;
            } else if rate > 0.0 && rate <= crate::engine::stretch::MAX_RATE {
                // time-stretched, pitch kept: BLOCK output frames cover BLOCK * rate frames of timeline
                let sr = SAMPLE_RATE as f64;
                let (anchor, j) = match sh {
                    Some((a, r, j)) if r == rate && (a + j as f64 * r / sr - mixed_until).abs() < 1e-6 => (a, j),
                    _ => (mixed_until, 0), // a new start: rate change, seek, wrap or catch-up
                };
                let sig = rate.to_bits() ^ anchor.to_bits();
                let hop = crate::engine::stretch::HOP;
                let nominal = |k: i64| ((anchor + (k * hop) as f64 * rate / sr) * sr).round() as i64;
                let ok = guarded(&mut pool, |pool| {
                    sh_grains.render(sig, j, &mut block, 1, nominal, |f0, buf| mixer.mix(&project, f0 as f64 / sr, pool, buf))
                });
                if ok {
                    lock(&ring).extend(block.iter().copied());
                    mixer.graph().publish(&METER_FEED); // ws:audio-dsp-automation
                    crate::engine::audio_tools::SCOPE_FEED.push(&block); // ws:parity-audio
                }
                let j = j + BLOCK as i64;
                sh = Some((anchor, rate, j));
                mixed_until = anchor + j as f64 * rate / sr;
            } else {
                // reverse or above 4x: muted outright (still extends the ring
                // so pacing/underrun logic sees normal progress; no drift tracking needed while muted).
                block.fill(0.0);
                lock(&ring).extend(block.iter().copied());
                mixed_until = lock(&shared.clock).now() + audio_lead();
            }
        } else {
            filling = false; // ring reached LEAD_SECS (or we're paused): back to normal underrun detection
            match rx.recv_timeout(Duration::from_millis(4)) {
                Ok(c) => pending = Some(c),
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

/// Mono copy of the newest `SCOPE_LEN` samples handed to the output device (what is audible now), for the
/// Source monitor's audio visualizer. Written by the audio callback, read by the UI.
pub static SCOPE: Mutex<VecDeque<f32>> = Mutex::new(VecDeque::new());
pub const SCOPE_LEN: usize = 1024;

/// Default output device as 48 kHz stereo f32; None = no audio (playback still runs off the wall clock).
fn open_output(ring: Arc<Mutex<VecDeque<f32>>>, dead: Arc<AtomicBool>) -> Option<cpal::Stream> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let device = cpal::default_host().default_output_device()?;
    // ponytail: WASAPI shared mode converts any PCM rate/channel count for output (cpal sets
    // AUTOCONVERTPCM), so we ask for exactly what the mixer produces. Add a resampler if a device refuses.
    let config = cpal::StreamConfig { channels: 2, sample_rate: SAMPLE_RATE, buffer_size: cpal::BufferSize::Default };
    let stream = device
        .build_output_stream(
            config,
            move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
                let mut r = lock(&ring);
                for s in out.iter_mut() {
                    *s = r.pop_front().unwrap_or(0.0); // zero-fill on underrun
                }
                drop(r);
                let mut scope = lock(&SCOPE);
                scope.extend(out.chunks_exact(2).map(|c| (c[0] + c[1]) * 0.5));
                let over = scope.len().saturating_sub(SCOPE_LEN);
                scope.drain(..over);
            },
            move |e| {
                eprintln!("audio: {e}");
                // cpal keeps the stream on the old endpoint after a default-device change and only reports
                // it; any non-xrun error means "rebuild the stream" (done lazily by audio_thread).
                if e.kind() != cpal::ErrorKind::Xrun {
                    dead.store(true, Ordering::Relaxed);
                }
            },
            None,
        )
        .map_err(|e| eprintln!("audio: no output stream ({e}); playing silently"))
        .ok()?;
    Some(stream)
}

// ---- ws:play-render-thread ----
#[cfg(test)]
mod render_thread_tests {
    use super::*;

    /// A 1920x1080 source that logs every source time it decodes.
    struct Logged {
        log: Arc<Mutex<Vec<f64>>>,
        still: bool,
    }
    impl crate::media::VideoSource for Logged {
        fn size(&self) -> (u32, u32) {
            (1920, 1080)
        }
        fn is_still(&self) -> bool {
            self.still
        }
        fn frame_at(&mut self, t: f64, w: u32, h: u32, out: &mut Frame) -> bool {
            lock(&self.log).push(t);
            out.resize(w, h);
            out.pts = t;
            true
        }
    }

    /// Picture-in-picture clips (so none covers another), one per track, bottom to top, on logging
    /// sources: (project, pool, clip ids, the log of each distinct path in first-use order).
    #[allow(clippy::type_complexity)]
    fn stack(clips: &[(&str, &str)]) -> (Project, DecoderPool, Vec<crate::model::Id>, Vec<Arc<Mutex<Vec<f64>>>>) {
        let mut project = Project::new();
        (project.width, project.height, project.fps) = (1920, 1080, 60.0);
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        let (mut ids, mut logs) = (Vec::new(), Vec::new());
        for (i, (kind, path)) in clips.iter().enumerate() {
            let v = serde_json::json!({"id": 0, "path": path, "kind": kind, "duration": 10.0, "width": 1920, "height": 1080, "fps": 60.0});
            let mut a: crate::model::Asset = serde_json::from_value(v).expect("asset");
            a.codec = "h264".into();
            let aid = project.add_asset(a);
            let ti = if i == 0 { 0 } else { project.add_track(TrackKind::Video) };
            let id = project.insert_asset_clips(aid, 0.0, Some(ti))[0];
            project.clip_mut(id).unwrap().scale = crate::model::Animated::new(0.5);
            ids.push(id);
            if !pool.has_video(path) {
                let log = Arc::new(Mutex::new(Vec::new()));
                pool.insert_video(path, Box::new(Logged { log: log.clone(), still: *kind == "Image" }));
                logs.push(log);
            }
        }
        (project, pool, ids, logs)
    }

    /// What a set holds, in order: (id, frame pts, frame width) per layer, (id, offset) per sample.
    #[allow(clippy::type_complexity)]
    fn shape(set: &LayerSet) -> (Vec<(crate::model::Id, f64, u32)>, Vec<(crate::model::Id, f64)>) {
        (
            set.layers.iter().map(|(id, f)| (*id, f.pts, f.width)).collect(),
            set.motion.iter().map(|(id, dt, _)| (*id, *dt)).collect(),
        )
    }

    /// The deferred, side-by-side decode gives the very set an on-the-spot decode of every clip
    /// in track order does: same layers, same order, same frames - with two clips of one file
    /// (one decoder, in order on one thread), a second file (a thread of its own) and a still
    /// (decoded on the spot) between them.
    #[test]
    fn parallel_decode_keeps_the_sequential_layer_order() {
        let (project, mut pool, ids, _) =
            stack(&[("Video", "C:\\a.mp4"), ("Image", "C:\\b.png"), ("Video", "C:\\c.mp4"), ("Video", "C:\\a.mp4")]);
        let (mut text, mut shapes, mut comp) = (TextRasterizer::new(), ShapeRasterizer::new(), Compositor::new());
        let t = 1.0;
        let parallel = decode_layers(&project, t, 1280, 720, &mut pool, &mut Vec::new(), &mut text, &mut shapes, &mut comp);
        let mut sequential = LayerSet::default();
        for (ti, tr) in project.tracks.iter().enumerate() {
            if tr.kind != TrackKind::Video || !project.active(ti) {
                continue;
            }
            for c in tr.clips.iter().filter(|c| c.enabled && c.contains(t)) {
                let text = &mut TextRef::Own(&mut text);
                let spare = &mut Vec::new();
                layer_for(
                    &project,
                    c,
                    t,
                    1280,
                    720,
                    &mut pool,
                    spare,
                    text,
                    &mut shapes,
                    &mut comp,
                    &mut sequential,
                    &mut Nest::default(),
                    None,
                );
            }
        }
        assert_eq!(parallel.layers.iter().map(|l| l.0).collect::<Vec<_>>(), ids, "every clip, bottom to top");
        assert_eq!(shape(&parallel), shape(&sequential));
    }

    /// Motion-blur samples are decoded earliest first - the frame itself last - so the decoder
    /// reads forward; the set still lists them as before (the layer, then -1 and -1/2 frame).
    #[test]
    fn motion_samples_decode_in_time_order() {
        use crate::model::{Effect, EffectKind};
        assert_eq!(motion_samples(0), vec![None]);
        assert_eq!(motion_samples(1), vec![Some(-1.0), Some(-0.5), None]);
        assert_eq!(motion_samples(4), vec![Some(-4.0), Some(-2.0), None]);
        let (mut project, mut pool, ids, logs) = stack(&[("Video", "C:\\a.mp4")]);
        project.clip_mut(ids[0]).unwrap().effects.push(Effect::new(EffectKind::MotionBlur));
        let (mut text, mut shapes, mut comp) = (TextRasterizer::new(), ShapeRasterizer::new(), Compositor::new());
        let set = decode_layers(&project, 1.0, 1280, 720, &mut pool, &mut Vec::new(), &mut text, &mut shapes, &mut comp);
        let log = lock(&logs[0]).clone();
        assert_eq!(log.len(), 3, "the frame and two samples: {log:?}");
        assert!(log.windows(2).all(|w| w[0] < w[1]), "decoded in time order: {log:?}");
        let fd = project.frame_dur();
        assert_eq!(shape(&set).1, vec![(ids[0], -fd), (ids[0], -0.5 * fd)]);
        assert_eq!(set.get(ids[0]).map(|f| f.pts), Some(*log.last().unwrap()), "the layer is the latest one");
    }

    /// The CPU preview is made at eighths of the project's size, rounded down so it never exceeds
    /// the requested size: a divider drag that stays within one step keeps the size (and the
    /// caches); a pane bigger than the project keeps its own.
    #[test]
    fn canvas_steps_by_eighths_of_the_project() {
        let p = (1920, 1080);
        assert_eq!(step_canvas(p, (1000, 563)), (960, 540));
        assert_eq!(step_canvas(p, (1100, 619)), (960, 540), "a small drag: the same size");
        assert_eq!(step_canvas(p, (1201, 676)), (1200, 675));
        assert_eq!(step_canvas(p, (1920, 1080)), (1920, 1080));
        assert_eq!(step_canvas(p, (2560, 1440)), (2560, 1440), "bigger than the project: as it is");
        assert_eq!(step_canvas(p, (0, 0)), (0, 0), "no pane yet: nothing to make");
        assert_eq!(step_canvas((320, 240), (100, 75)), (80, 60));
        assert_eq!(step_canvas(p, (200, 112)), (200, 112), "under an eighth: as it is");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media;
    use std::thread::sleep;

    /// Newest frame rendered for exactly `t` at `size` (earlier renders may still be in flight).
    fn wait_frame(p: &mut Player, t: f64, size: (u32, u32)) -> Arc<Frame> {
        for _ in 0..300 {
            // (whole: a frame published while its source was still opening is not the picture)
            if let Some(f) = p.take_whole_frame() {
                if (f.pts - t).abs() < 1e-6 && (f.width, f.height) == size {
                    return f;
                }
            }
            sleep(Duration::from_millis(10));
        }
        panic!("no {size:?} frame for t={t} within 3 s");
    }
    fn centre(f: &Frame) -> [u8; 4] {
        let i = ((f.height / 2 * f.width + f.width / 2) * 4) as usize;
        [f.rgba[i], f.rgba[i + 1], f.rgba[i + 2], f.rgba[i + 3]]
    }

    #[test]
    fn player_seek_play_pause_release() {
        use cpal::traits::HostTrait;
        if cpal::default_host().default_output_device().is_none() {
            println!("playback test: no audio device, running silently");
        }
        let path = media::ffpipe::tests::test_mp4(); // red 0–2 s, lime 2–4 s, 320x240, sine audio
        let asset = media::probe(&path, Backend::Auto).unwrap();
        let project = Project::from_media(asset);
        let mut p =
            Player::new(eframe::egui::Context::default(), Backend::Auto, Arc::new(Mutex::new(TextRasterizer::new())));
        p.set_project(&project);
        p.set_canvas(320, 240, 1280);
        let dur = project.duration();
        assert!((dur - 4.0).abs() < 0.2, "duration {dur}");

        p.seek(0.5);
        let c = centre(&wait_frame(&mut p, 0.5, (320, 240)));
        assert!(c[0] > 200 && c[1] < 70 && c[2] < 70, "expected red at 0.5 s, got {c:?}");

        p.seek(2.5);
        let c = centre(&wait_frame(&mut p, 2.5, (320, 240)));
        assert!(c[0] < 70 && c[1] > 200 && c[2] < 70, "expected green at 2.5 s, got {c:?}");

        p.play();
        assert!(p.is_playing());
        // frames arrive while playing, paced at the project fps (the old recv_timeout pacing rounded up to
        // the 15.6 ms scheduler tick: every gap ~47 ms at 30 fps)
        let (start, mut pts) = (Instant::now(), Vec::new());
        while start.elapsed() < Duration::from_millis(600) {
            if let Some(f) = p.take_frame() {
                let now = p.time();
                // pts are on the fps grid now: the first frame after play() from 2.5 is exactly 2.5
                assert!(f.pts >= 2.5 && f.pts <= now, "pts {} vs time {now}", f.pts);
                pts.push(f.pts);
            }
            sleep(Duration::from_millis(1));
        }
        let t = p.time();
        assert!((3.05..3.45).contains(&t), "time after 600 ms of play: {t}");
        let mut gaps: Vec<f64> = pts.windows(2).map(|w| w[1] - w[0]).collect();
        gaps.sort_by(f64::total_cmp);
        assert!(gaps.len() >= 8, "only {} frames in 600 ms", pts.len());
        let q1 = gaps[gaps.len() / 4]; // lower quartile: robust to a loaded test machine inflating some gaps
        assert!(q1 < 1.25 / project.fps, "frame gap {q1:.4} s at {} fps", project.fps);

        p.pause();
        let t1 = p.time();
        sleep(Duration::from_millis(100));
        assert_eq!(p.time(), t1);
        assert!(!p.is_playing());

        // play from the end rewinds
        p.seek(dur);
        p.play();
        let t = p.time();
        assert!(t < 0.2, "rewound: {t}");
        p.pause();
        // ...but a recording's roll() never does: its take is placed at the playhead
        p.seek(dur);
        p.roll();
        assert!((p.time() - dur).abs() < 1e-6 && !p.is_playing(), "roll at the end stays put: {}", p.time());
        p.seek(1.0);
        p.roll();
        assert!(p.is_playing() && p.time() >= 1.0, "roll mid-timeline plays from the playhead: {}", p.time());
        p.pause();

        let start = Instant::now();
        p.release_files();
        assert!(start.elapsed() < Duration::from_secs(2), "release_files took {:?}", start.elapsed());
        p.seek(1.0); // published pts sit on the fps grid, so ask for a grid time
        p.set_canvas(160, 120, 100); // clamp keeps aspect, and the preview re-renders after release
        // (100x75 is made at the next eighth of the 320x240 project down: `step_canvas`)
        wait_frame(&mut p, 1.0, (80, 60));

        // render_once: synchronous frame for tools (MCP render.frame), independent of the preview canvas
        let f = p.render_once(2.5, 160).expect("render_once");
        assert_eq!((f.width, f.height), (160, 120));
        let c = centre(&f);
        assert!(c[0] < 70 && c[1] > 200, "expected green from render_once at 2.5 s, got {c:?}");
    }

    /// Replays and scrub-backs are served from the RAM cache: no re-decode, identical frames.
    #[test]
    fn replay_serves_cached_frames() {
        let path = media::ffpipe::tests::test_mp4(); // red 0–2 s, 30 fps
        let asset = media::probe(&path, Backend::Auto).unwrap();
        let project = Project::from_media(asset);
        let mut p =
            Player::new(eframe::egui::Context::default(), Backend::Auto, Arc::new(Mutex::new(TextRasterizer::new())));
        p.set_project(&project);
        p.set_canvas(320, 240, 1280);
        p.seek(0.5);
        wait_frame(&mut p, 0.5, (320, 240));
        let h0 = p.cache_hits();
        p.seek(0.5); // same frame index -> must come from the cache
        wait_frame(&mut p, 0.5, (320, 240));
        assert!(p.cache_hits() > h0, "re-seek to the same frame must hit the cache");

        // play a stretch, then jump back into it: the replayed frame must be a cache hit too
        p.play();
        sleep(Duration::from_millis(400));
        p.pause();
        let h1 = p.cache_hits();
        p.seek(0.6); // 3 frames past 0.5: rendered (or prefetched) during the stretch above
        let f = wait_frame(&mut p, 0.6, (320, 240));
        assert!(p.cache_hits() > h1, "replay after playback must be served from cache");
        let c = centre(&f);
        assert!(c[0] > 200 && c[1] < 70, "cached frame content must be right: {c:?}");

        // a no-op edit (identical project) keeps the cache: selective invalidation finds no dirty span
        let h2 = p.cache_hits();
        p.set_project(&project);
        p.seek(0.6);
        wait_frame(&mut p, 0.6, (320, 240));
        assert!(p.cache_hits() > h2, "an identical project must keep the cache");

        // an edit that touches the clip evicts its span: the same seek renders fresh
        let mut edited = project.clone();
        let (_, clip) = edited.all_clips().next().expect("one clip");
        let id = clip.id;
        edited.clip_mut(id).unwrap().speed = 2.0;
        let h3 = p.cache_hits();
        p.set_project(&edited);
        p.seek(0.6);
        wait_frame(&mut p, 0.6, (320, 240));
        assert_eq!(p.cache_hits(), h3, "an edit inside the clip's span must evict its frames");
    }

    /// `spans_using_source`: direct users (case-insensitive), transition widening, nested
    /// sequences, and graph-sampled assets all resolve to spans; unrelated paths to none.
    #[test]
    fn spans_using_source_covers_every_user_kind() {
        use crate::model::{Node, NodeGraph, NodeKind, ShapeKind, Transition, TransitionKind};
        let path = media::ffpipe::tests::test_mp4();
        let asset = media::probe(&path, Backend::Auto).unwrap();
        let project = Project::from_media(asset.clone());

        assert!(spans_using_source(&project, "Z:\\other.mp4").is_empty(), "unrelated path: no spans");
        let spans = spans_using_source(&project, &path.to_ascii_uppercase());
        assert!(!spans.is_empty(), "case-insensitive path match");
        let dur = project.duration();
        let end = spans.iter().fold(f64::MIN, |m, &(_, b)| m.max(b));
        assert!(end >= dur - 1e-6, "the using clip's span is covered: {end} vs {dur}");

        // a transition on the track widens every span by its duration (it draws neighbours past
        // their own bounds)
        let mut tp = project.clone();
        let vt = tp.tracks.iter().position(|t| !t.clips.is_empty()).unwrap();
        let cid = tp.tracks[vt].clips[0].id;
        tp.tracks[vt].transitions.push(Transition {
            id: 9999,
            right: cid,
            kind: TransitionKind::ALL[0],
            duration: 1.5,
            color: [0, 0, 0, 255],
            direction: 0,
            ease: Default::default(),
            edge: Default::default(),
            shader: String::new(),
            params: Vec::new(),
            curve: Default::default(),
        });
        let wend = spans_using_source(&tp, &path).iter().fold(f64::MIN, |m, &(_, b)| m.max(b));
        assert!((wend - end - 1.5).abs() < 1e-6, "widened by the longest transition: {wend} vs {end}");

        // nesting the clips into a sequence: the outer Sequence clip is found recursively
        let mut np = project.clone();
        let ids: Vec<crate::model::Id> = np.all_clips().map(|(_, c)| c.id).collect();
        np.nest_selection(&ids, "seq").expect("nested");
        assert!(!spans_using_source(&np, &path).is_empty(), "found through the nested sequence clip");

        // a clip that only SAMPLES the asset through its node graph counts too
        let mut gp = Project::new();
        let aid = gp.add_asset(asset);
        let sid = gp.add_shape_clip(ShapeKind::Rect, 0.0, 2.0);
        let mut n = 100;
        let mut next = move || {
            n += 1;
            n
        };
        let mut g = NodeGraph::new(&mut next);
        g.nodes.push(Node { id: 999, kind: NodeKind::Asset(aid), x: 0.0, y: 0.0, enabled: true });
        gp.clip_mut(sid).unwrap().graph = Some(g);
        let gspans = spans_using_source(&gp, &path);
        assert!(gspans.iter().any(|&(a, b)| a <= 0.0 && b >= 2.0), "graph-sampled asset: {gspans:?}");
    }

    /// The cache budget is enforced on insert AND on set_budget (lowering the setting returns RAM
    /// immediately), and `avg_entry_bytes` refuses to divide by nothing.
    #[test]
    fn cache_budget_evicts_down_and_avg_guards() {
        let mut c: Cache<u8> = Cache::new(100);
        assert!(c.avg_entry_bytes().is_none(), "empty cache: no average");
        c.insert(0, 0, Arc::new(0u8));
        assert!(c.avg_entry_bytes().is_none(), "zero-byte entries must not produce a 0 average");
        c.insert(1, 60, Arc::new(1u8));
        c.insert(2, 60, Arc::new(2u8));
        assert!(c.bytes <= 100, "insert evicts to budget, had {}", c.bytes);
        assert_eq!(c.avg_entry_bytes(), Some(c.bytes / c.map.len()));
        let out = c.set_budget(50);
        assert!(!out.is_empty() && c.bytes <= 50, "set_budget evicts immediately ({} bytes left)", c.bytes);
    }

    #[test]
    fn cache_budget_bytes_auto_and_explicit() {
        assert_eq!(cache_budget_bytes(1024), 1024usize << 20, "explicit MB passes through");
        let auto = cache_budget_bytes(0);
        assert!((512usize << 20..=4usize << 30).contains(&auto), "auto in [512 MB, 4 GB]: {auto}");
    }

    /// A finished proxy evicts only the spans using that source - an unrelated mapping keeps the
    /// whole cache (this used to clear everything, restarting the read-ahead on every proxy).
    #[test]
    fn proxy_swap_evicts_only_that_source() {
        let path = media::ffpipe::tests::test_mp4();
        let asset = media::probe(&path, Backend::Auto).unwrap();
        let project = Project::from_media(asset);
        let mut p =
            Player::new(eframe::egui::Context::default(), Backend::Auto, Arc::new(Mutex::new(TextRasterizer::new())));
        p.set_project(&project);
        p.set_canvas(320, 240, 1280);
        p.seek(0.5);
        wait_frame(&mut p, 0.5, (320, 240));

        let h0 = p.cache_hits();
        let mut unrelated = HashMap::new();
        unrelated.insert("Z:\\other.mp4".to_string(), "Z:\\other-proxy.mp4".to_string());
        p.set_proxies(unrelated);
        p.seek(0.5);
        wait_frame(&mut p, 0.5, (320, 240));
        assert!(p.cache_hits() > h0, "a proxy for another source must keep this source's cache");

        let mut real = HashMap::new();
        real.insert(path.clone(), "Z:\\nope\\proxy.mp4".to_string());
        let h1 = p.cache_hits();
        p.set_proxies(real);
        p.seek(0.5);
        wait_frame(&mut p, 0.5, (320, 240));
        assert_eq!(p.cache_hits(), h1, "mapping THIS source must evict its span (fresh render)");
    }

    /// Frame-level invalidation: only the spans an edit can change are evicted.
    #[test]
    fn dirty_spans_bound_the_edit() {
        let path = media::ffpipe::tests::test_mp4();
        let asset = media::probe(&path, Backend::Auto).unwrap();
        let project = Project::from_media(asset);
        // identical projects: nothing dirty
        assert_eq!(video_dirty_spans(&project, &project.clone()), Some(vec![]));
        // marker/in-out edits: still nothing dirty
        let mut m = project.clone();
        m.in_point = Some(1.0);
        assert_eq!(video_dirty_spans(&project, &m), Some(vec![]));
        // clip edit: exactly that clip's span (old + new)
        let mut e = project.clone();
        let id = e.all_clips().next().unwrap().1.id;
        e.clip_mut(id).unwrap().speed = 2.0;
        let spans = video_dirty_spans(&project, &e).expect("bounded");
        assert!(!spans.is_empty());
        // canvas-size change: unbounded
        let mut g = project.clone();
        g.width += 2;
        assert_eq!(video_dirty_spans(&project, &g), None);
    }

    /// ws:registries-schema-hooks - the new Track flags/fields never widen to a full clear: nothing
    /// reads them yet (mixer volume-sampling and the trim primitives land in later waves), so a diff
    /// on them alone must still return a bounded (possibly empty) span list, never `None`.
    #[test]
    fn flags_do_not_dirty_video() {
        let path = media::ffpipe::tests::test_mp4();
        let asset = media::probe(&path, Backend::Auto).unwrap();
        let project = Project::from_media(asset);
        let mut f = project.clone();
        let vt = f.tracks.iter_mut().find(|t| t.kind == TrackKind::Video).unwrap();
        vt.locked = true;
        vt.ripple = Some(false);
        vt.magnetic = true;
        vt.color = Some([200, 60, 60]);
        vt.volume = crate::model::Animated::new(0.5);
        assert!(video_dirty_spans(&project, &f).is_some(), "track flags/volume must not force a full clear");
    }

    /// ws:player-rate-loop - a track REORDER (same ids, swapped index) can flip which video draws on
    /// top; a bounded diff computed against the old index assignment would be wrong for the new one, so
    /// it must force a full clear (needed before pro-timeline, wave 3, allows track reordering).
    #[test]
    fn track_id_reorder_full_clears() {
        let path = media::ffpipe::tests::test_mp4();
        let asset = media::probe(&path, Backend::Auto).unwrap();
        let mut project = Project::from_media(asset);
        project.add_track(TrackKind::Video);
        let mut reordered = project.clone();
        let (id0, id1) = (reordered.tracks[0].id, reordered.tracks[1].id);
        reordered.tracks[0].id = id1;
        reordered.tracks[1].id = id0;
        assert_eq!(
            video_dirty_spans(&project, &reordered),
            None,
            "a Track.id reorder (same index, different id) must force a full clear"
        );
    }

    /// ws:pro-timeline - consumer-side pin: `Project::move_track`'s real same-index-different-id swap
    /// (not a hand-rolled one) hits the same guard `track_id_reorder_full_clears` (above) pins; this
    /// does not re-test `move_track`'s own swap logic, that lives with trim-model.
    #[test]
    fn move_track_forces_full_clear() {
        let path = media::ffpipe::tests::test_mp4();
        let asset = media::probe(&path, Backend::Auto).unwrap();
        let mut project = Project::from_media(asset);
        project.add_track(TrackKind::Video);
        let mut reordered = project.clone();
        assert!(reordered.move_track(0, false), "adjacent swap must succeed with two video tracks");
        assert_eq!(video_dirty_spans(&project, &reordered), None, "Project::move_track's swap must force a full clear");
    }

    /// ws:pro-monitor review gap - `multicam_switch` (model/ops/multicam.rs) mutates the nested
    /// sequence's tracks via `Project.sequences`, never via `Project.tracks` directly. `video_dirty_spans`
    /// already treats any `old.sequences != new.sequences` diff as unbounded (`None`, full clear) -
    /// checked up front, before the per-track bounded-span logic even runs - so an angle switch already
    /// forces a full cache clear today. Pinned here (extending this file's existing `video_dirty_spans`
    /// tests) so that behavior doesn't silently regress if the sequences check above is ever narrowed.
    #[test]
    fn multicam_switch_forces_full_cache_clear() {
        use crate::model::Asset;

        fn asset(id: crate::model::Id, dur: f64) -> Asset {
            Asset {
                id,
                path: format!("C:/cam{id}.mp4"),
                kind: ClipKind::Video,
                duration: dur,
                width: 1920,
                height: 1080,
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
            }
        }

        let mut p = Project::new();
        let ids: Vec<crate::model::Id> = (0..2)
            .map(|i| {
                let aid = p.add_asset(asset(200 + i, 20.0));
                let cid = p.new_id();
                let mut c = Clip::new(cid, ClipKind::Video, format!("cam{i}"), 0.0, 10.0);
                c.asset = aid;
                let ti = if i == 0 { 0 } else { p.add_track(TrackKind::Video) };
                p.tracks[ti].clips.push(c);
                cid
            })
            .collect();
        let seq_id = p.multicam_make(&ids, &[0.0, 0.0], "Multicam").unwrap();
        let clip_id = p.insert_sequence_clip(seq_id, 0.0, None).unwrap();

        let before = p.clone();
        assert!(p.multicam_switch(clip_id, 5.0, 1), "the switch itself must succeed");
        assert_ne!(
            serde_json::to_string(&before.sequences).unwrap(),
            serde_json::to_string(&p.sequences).unwrap(),
            "sanity: the switch actually changed the nested sequence"
        );
        assert_eq!(
            video_dirty_spans(&before, &p),
            None,
            "an angle switch changes Project.sequences, which video_dirty_spans already treats as unbounded"
        );
    }

    /// ws:zones-markers: Movie Mode diffs the project itself, so a zone edit must dirty the zone's window.
    #[test]
    fn zone_edits_dirty_their_window() {
        let mut p = Project::new();
        let before = p.clone();
        let z = p.add_zone(10.0, 5.0, None, vec![crate::model::Effect::new(crate::model::EffectKind::Grayscale)]);
        assert_eq!(video_dirty_spans(&before, &p), Some(vec![(10.0, 15.0)]), "added");
        let before = p.clone();
        p.set_zone_range(z, 20.0, 2.0);
        assert_eq!(video_dirty_spans(&before, &p), Some(vec![(10.0, 15.0), (20.0, 22.0)]), "moved: old and new");
        let before = p.clone();
        p.remove_zone(z);
        assert_eq!(video_dirty_spans(&before, &p), Some(vec![(20.0, 22.0)]), "removed");
        assert_eq!(video_dirty_spans(&p, &p.clone()), Some(vec![]), "unchanged");
    }

    #[test]
    fn clock_rate_and_loop_wrap() {
        // rate=2.0, no loop: advances at ~2x wall-clock
        let mut c = Clock {
            playing: true,
            base_t: 0.0,
            base_at: Instant::now(),
            duration: 100.0,
            canvas: (0, 0),
            rate: 2.0,
            loop_range: None,
            wraps: 0,
        };
        sleep(Duration::from_millis(100));
        let t = c.now();
        assert!((0.12..0.40).contains(&t), "rate=2 should advance ~2x wall clock, got {t}");

        // loop_range=(1.0,3.0), rate=1.0: wraps back near 1.0, never past 3.0, and counts the wrap
        let mut c = Clock {
            playing: true,
            base_t: 2.9,
            base_at: Instant::now(),
            duration: 100.0,
            canvas: (0, 0),
            rate: 1.0,
            loop_range: Some((1.0, 3.0)),
            wraps: 0,
        };
        sleep(Duration::from_millis(200)); // 2.9 + ~0.2 = ~3.1, past b=3.0
        let t = c.now();
        assert!((1.0..2.0).contains(&t), "must wrap back inside [1,3), got {t}");
        assert_eq!(c.wraps, 1);

        // rate=-1.0 with the same loop range: wraps at the low end, symmetrically
        let mut c = Clock {
            playing: true,
            base_t: 1.1,
            base_at: Instant::now(),
            duration: 100.0,
            canvas: (0, 0),
            rate: -1.0,
            loop_range: Some((1.0, 3.0)),
            wraps: 0,
        };
        sleep(Duration::from_millis(200)); // 1.1 - ~0.2 = ~0.9, past a=1.0 going backward
        let t = c.now();
        assert!((2.0..3.0).contains(&t), "reverse must wrap back inside [1,3), got {t}");
        assert_eq!(c.wraps, 1);
    }

    #[test]
    fn reverse_stops_at_zero() {
        let mut c = Clock {
            playing: true,
            base_t: 0.3,
            base_at: Instant::now(),
            duration: 100.0,
            canvas: (0, 0),
            rate: -2.0,
            loop_range: None,
            wraps: 0,
        };
        sleep(Duration::from_millis(250)); // 0.3 - 2*0.25 = -0.2 -> clamps to 0, mirrors the duration-stop
        let t = c.now();
        assert_eq!(t, 0.0);
        assert!(!c.playing, "reverse must stop playback at 0.0, mirroring the forward stop at duration");
    }

    /// A shuttle rate never survives past the next Play - Stop leaves `rate` alone (irrelevant while
    /// paused), but `play()` always forces it back to 1.0 first, so Space after J J J resumes forward.
    #[test]
    fn play_forces_rate_1() {
        let path = media::ffpipe::tests::test_mp4();
        let asset = media::probe(&path, Backend::Auto).unwrap();
        let project = Project::from_media(asset);
        let mut p =
            Player::new(eframe::egui::Context::default(), Backend::Auto, Arc::new(Mutex::new(TextRasterizer::new())));
        p.set_project(&project);
        p.set_rate(-4.0);
        p.pause();
        p.play();
        assert_eq!(p.rate(), 1.0, "play() must force rate back to 1.0 regardless of the last shuttle rate");
    }

    /// `protect_bounds`/`read_ahead_window` swap which side of `idx` is "ahead" for a reverse shuttle.
    #[test]
    fn protect_and_prefetch_flip_for_reverse() {
        for (idx, rate) in [(50i64, 1.0), (50, 4.0), (50, -1.0), (50, -4.0)] {
            let (plo, phi) = protect_bounds(idx, 10, 20, rate);
            let (rlo, rhi) = read_ahead_window(idx, 20, 1000, rate);
            if rate >= 0.0 {
                assert_eq!((plo, phi), (idx - 10, idx + 20), "forward protect: rate {rate}");
                assert_eq!((rlo, rhi), (idx, idx + 20), "forward read-ahead: rate {rate}");
            } else {
                assert_eq!((plo, phi), (idx - 20, idx + 10), "reverse protect: rate {rate}");
                assert_eq!((rlo, rhi), (idx - 20, idx), "reverse read-ahead: rate {rate}");
            }
        }
    }

    #[test]
    fn prefetch_order_strides_and_orders_nearest_first() {
        assert_eq!(prefetch_order(2, 10, 4.0), vec![2, 6, 10]);
        // reverse, |rate|<=1: dense hi,hi-1,...,lo - nearest-to-idx (hi) first, no stride skip
        assert_eq!(prefetch_order(5, 9, -1.0), vec![9, 8, 7, 6, 5]);
    }

    #[test]
    fn dropped_delta_ignores_intentional_stride() {
        assert_eq!(dropped_delta(10, 11, 1.0), 0, "exact stride at rate=1");
        // note: the plan's own prose example used 15 here, inconsistent with its own formula (15-10=5 !=
        // stride 4); 14 is the value actually consistent with `stride = rate.abs().round()` at rate=4.
        assert_eq!(dropped_delta(10, 14, 4.0), 0, "exact stride at rate=4");
        assert!(dropped_delta(10, 20, 1.0) > 0, "real stall at rate=1");
        assert_eq!(dropped_delta(-1, 5, 1.0), 0, "no prior publish");
        assert_eq!(dropped_delta(10, 9, -1.0), 0, "exact reverse stride");
        assert!(dropped_delta(10, 3, -1.0) > 0, "real reverse stall");
    }

    /// A scrub-while-playing (a `seek()` call arriving mid-playback, same as dragging the playhead
    /// without pausing) must not be miscounted as dropped frames: `Cmd::Seek` has to reset `last_pub`
    /// just like `clear_caches!`/`evict_spans!` do, or the huge intentional index jump reads as a
    /// decode stall.
    #[test]
    fn seek_while_playing_does_not_inflate_dropped_frames() {
        let path = media::ffpipe::tests::test_mp4();
        let asset = media::probe(&path, Backend::Auto).unwrap();
        let project = Project::from_media(asset);
        let mut p =
            Player::new(eframe::egui::Context::default(), Backend::Auto, Arc::new(Mutex::new(TextRasterizer::new())));
        p.set_project(&project);
        p.set_canvas(320, 240, 1280);
        p.seek(0.0);
        p.play();
        sleep(Duration::from_millis(150)); // let a few frames publish near t=0 so last_pub advances
        p.seek(3.5); // big forward jump while still playing - an intentional scrub, not a stall
        sleep(Duration::from_millis(300)); // let post-seek frames publish
        eprintln!("DEBUG dropped_frames={} time={} playing={}", p.dropped_frames(), p.time(), p.is_playing());
        assert!(
            p.dropped_frames() < 5,
            "seek-while-playing must not inflate dropped_frames, got {}",
            p.dropped_frames()
        );
    }

    /// Arming Loop In->Out while the playhead sits outside the range must seek to `a` first - otherwise
    /// `Clock::now`'s wrap math lands the next tick at an unpredictable point inside the range instead of
    /// a clean loop start. Already being inside the range must leave the playhead alone.
    #[test]
    fn set_loop_seeks_into_range_only_when_outside() {
        let path = media::ffpipe::tests::test_mp4();
        let asset = media::probe(&path, Backend::Auto).unwrap();
        let project = Project::from_media(asset);
        let mut p =
            Player::new(eframe::egui::Context::default(), Backend::Auto, Arc::new(Mutex::new(TextRasterizer::new())));
        p.set_project(&project);

        p.seek(3.9); // outside [0.5, 1.5)
        p.set_loop(Some((0.5, 1.5)));
        assert_eq!(p.time(), 0.5, "arming a loop while outside its range must seek to `in`");

        p.set_loop(None);
        p.seek(1.0); // inside [0.5, 1.5)
        p.set_loop(Some((0.5, 1.5)));
        assert_eq!(p.time(), 1.0, "arming a loop while already inside its range must not move the playhead");
    }

    /// While paused, `scrub` mixes audio without ever moving the clock.
    #[test]
    fn scrub_mixes_without_moving_clock() {
        let path = media::ffpipe::tests::test_mp4();
        let asset = media::probe(&path, Backend::Auto).unwrap();
        let project = Project::from_media(asset);
        let mut p =
            Player::new(eframe::egui::Context::default(), Backend::Auto, Arc::new(Mutex::new(TextRasterizer::new())));
        p.set_project(&project);
        p.set_canvas(320, 240, 1280);
        p.seek(1.0);
        let t0 = p.time();
        p.scrub(1.0);
        sleep(Duration::from_millis(150)); // let the one-BLOCK mix settle (no audio device on CI: harmless)
        assert_eq!(p.time(), t0, "scrub must never move the clock");
        assert!(!p.is_playing());
    }

    /// Two `request_layers` calls in quick succession before either resolves: `take_layers_reply`
    /// eventually surfaces only the second call's id, never the first's stale one.
    #[test]
    fn request_layers_newest_wins() {
        let path = media::ffpipe::tests::test_mp4();
        let asset = media::probe(&path, Backend::Auto).unwrap();
        let project = Project::from_media(asset);
        let mut p =
            Player::new(eframe::egui::Context::default(), Backend::Auto, Arc::new(Mutex::new(TextRasterizer::new())));
        p.set_project(&project);
        let _id1 = p.request_layers(0.5, 160);
        let id2 = p.request_layers(1.5, 160);
        let mut last = None;
        for _ in 0..300 {
            if let Some((rid, _set)) = p.take_layers_reply() {
                last = Some(rid);
            }
            sleep(Duration::from_millis(10));
        }
        assert_eq!(last, Some(id2), "only the newest request's id must ever surface");
    }

    /// After a scrub settles and nothing is outstanding, the render/audio threads have gone back to
    /// their zero-CPU idle block: no further cache/dropped-frame activity or stray frame happens on its
    /// own. (No hook into egui's own repaint-request count exists from a bare `Context::default()`, so
    /// this checks the observable proxies the selftest idle step ultimately cares about: nothing keeps
    /// working once nothing changed.)
    #[test]
    fn idle_no_repaint_while_paused_with_pending_scrub_state() {
        let path = media::ffpipe::tests::test_mp4();
        let asset = media::probe(&path, Backend::Auto).unwrap();
        let project = Project::from_media(asset);
        let mut p =
            Player::new(eframe::egui::Context::default(), Backend::Auto, Arc::new(Mutex::new(TextRasterizer::new())));
        p.set_project(&project);
        p.set_canvas(320, 240, 1280);
        p.seek(0.5);
        wait_frame(&mut p, 0.5, (320, 240));
        p.scrub(0.5);
        sleep(Duration::from_millis(150));
        let (h0, d0) = (p.cache_hits(), p.dropped_frames());
        sleep(Duration::from_millis(200)); // idle window: paused, nothing requested
        assert_eq!(p.cache_hits(), h0, "no further cache activity once idle");
        assert_eq!(p.dropped_frames(), d0, "no further dropped-frame accounting once idle");
        assert!(p.take_frame().is_none(), "no stray frame published while idle");
    }

    /// GPU mode: the render thread publishes decoded layers instead of a composited frame, and going
    /// back to the CPU path resumes composited frames. No GL context is involved.
    #[test]
    fn gpu_mode_publishes_layers() {
        let path = media::ffpipe::tests::test_mp4();
        let asset = media::probe(&path, Backend::Auto).unwrap();
        let project = Project::from_media(asset);
        let mut p =
            Player::new(eframe::egui::Context::default(), Backend::Auto, Arc::new(Mutex::new(TextRasterizer::new())));
        p.set_project(&project);
        p.set_canvas(320, 240, 1280);
        p.set_gpu(true);
        p.seek(0.5);
        let mut set = None;
        for _ in 0..300 {
            if let Some(s) = p.take_layers() {
                if s.layers.first().map(|(_, f)| (f.pts - 0.5).abs() < 0.2).unwrap_or(false) {
                    set = Some(s);
                    break;
                }
            }
            sleep(Duration::from_millis(10));
        }
        let set = set.expect("no layers within 3 s");
        assert_eq!(set.layers.len(), 1, "one video clip → one layer");
        let (id, frame) = &set.layers[0];
        assert_eq!(*id, project.all_clips().find(|(_, c)| c.is_visual()).unwrap().1.id);
        assert!(set.get(*id).is_some());
        // a Media Foundation layer is handed to the GPU as BGRX (`Frame::bgrx`); read it as RGBA here
        let c = centre(&frame.to_rgba());
        assert!(c[0] > 200 && c[1] < 70, "expected red at 0.5 s, got {c:?}");
        assert!(set.motion.is_empty(), "no motion-blur effect → no extra samples");

        // switching back to the CPU compositor resumes composited frames and stops layer publishing
        p.set_gpu(false);
        p.seek(2.5);
        let f = wait_frame(&mut p, 2.5, (320, 240));
        let c = centre(&f);
        assert!(c[1] > 200 && c[0] < 70, "expected green from the CPU path, got {c:?}");
        assert!(p.take_layers().is_none(), "layers must stop when the GPU path is off");
    }

    // ---- ws:preview-audio-only ----
    /// Audio Only: playback's view has no picture (no clips on video tracks, no subtitles) and keeps every
    /// audio clip; off, it is the project itself (no copy).
    #[test]
    fn audio_only_view_drops_the_picture_and_keeps_the_sound() {
        let path = media::ffpipe::tests::test_mp4();
        let mut p = Project::from_media(media::probe(&path, Backend::Auto).unwrap());
        p.show_subtitles = true;
        let full = Arc::new(p.clone());
        assert!(Arc::ptr_eq(&played_view(&full), &full), "off: the same project");
        p.audio_only_preview = true;
        let v = played_view(&Arc::new(p.clone()));
        let count = |q: &Project, k: TrackKind| {
            q.tracks.iter().filter(|t| t.kind == k).map(|t| t.clips.len()).sum::<usize>()
        };
        assert_eq!(count(&v, TrackKind::Video), 0);
        assert!(!v.show_subtitles);
        assert_eq!(count(&v, TrackKind::Audio), count(&p, TrackKind::Audio));
        assert!(count(&p, TrackKind::Audio) > 0, "the test clip has sound");
        assert_eq!(v.duration(), p.duration(), "the timeline is as long as before");
    }

    /// Audio Only: the render thread publishes no video layers while playing, the one-shot renders (render.frame,
    /// Export Frame, scopes) still draw the picture, and the clock (the audio) runs.
    #[test]
    fn audio_only_publishes_no_video_layers() {
        let path = media::ffpipe::tests::test_mp4();
        let mut project = Project::from_media(media::probe(&path, Backend::Auto).unwrap());
        project.audio_only_preview = true;
        let mut p =
            Player::new(eframe::egui::Context::default(), Backend::Auto, Arc::new(Mutex::new(TextRasterizer::new())));
        p.set_project(&project);
        p.set_canvas(320, 240, 1280);
        p.set_gpu(true);
        p.seek(0.5);
        p.play();
        for _ in 0..60 {
            if let Some(s) = p.take_layers() {
                assert!(s.layers.is_empty(), "no picture layer in Audio Only");
            }
            sleep(Duration::from_millis(10));
        }
        assert!(p.time() > 0.5, "the clock (audio) plays on");
        p.pause();
        let one = p.layers_once(0.5, 320).expect("a one-shot render");
        assert_eq!(one.layers.len(), 1, "a one-shot still draws the picture");
        // off again: the picture comes back
        project.audio_only_preview = false;
        p.set_project(&project);
        p.seek(0.5);
        let mut back = false;
        for _ in 0..300 {
            if p.take_layers().is_some_and(|s| !s.layers.is_empty()) {
                back = true;
                break;
            }
            sleep(Duration::from_millis(10));
        }
        assert!(back, "layers again once Audio Only is off");
    }

    /// Two clips that touch at a cut off the frame grid (red footage, then lime): wherever the clock
    /// stands around the cut - paused, or playing through it - the player publishes the grid frame's
    /// layers stamped with that frame's instant (`LayerSet::t`, which the GPU draws them at), holding
    /// the clip on screen there; and the CPU path's frame is that clip's picture. The GPU half of the
    /// black-seam bug (drawing such a set at the clock's time) is `engine::gpu::seam_tests`.
    #[test]
    fn an_off_grid_cut_publishes_the_clip_on_screen_at_the_frame() {
        let path = media::ffpipe::tests::test_mp4(); // red 0-2 s, lime 2-4 s, 320x240
        let asset = media::probe(&path, Backend::Auto).unwrap();
        let mut project = Project::from_media(asset);
        let fps = project.fps;
        let cut = 1.0 + 0.3 / fps; // a third of a frame past frame `fps`
        let a = project.tracks[0].clips[0].id;
        let mut incoming = project.tracks[0].clips[0].clone();
        project.clip_mut(a).unwrap().duration = cut;
        let b = project.new_id();
        (incoming.id, incoming.start, incoming.duration, incoming.src_in) = (b, cut, 1.0, 2.5);
        incoming.link = 0; // not linked to the outgoing clip's audio
        project.tracks[0].clips.push(incoming);
        project.show_subtitles = false;
        let on_screen = |tg: f64| if project.clip(b).unwrap().contains(tg) { b } else { a };

        let mut p =
            Player::new(eframe::egui::Context::default(), Backend::Auto, Arc::new(Mutex::new(TextRasterizer::new())));
        p.set_project(&project);
        p.set_canvas(320, 240, 1280);
        // CPU, paused: between the cut and the next grid frame the frame is still the outgoing clip's
        for (clock, red) in [(cut - 1.0 / fps, true), (cut, true), (cut + 0.1 / fps, true), (1.0 + 1.0 / fps, false)] {
            let tg = (clock * fps + 1e-6).floor() / fps;
            p.seek(clock);
            let c = centre(&wait_frame(&mut p, tg, (320, 240)));
            let ok = if red { c[0] > 200 && c[1] < 70 } else { c[1] > 200 && c[0] < 70 };
            assert!(ok, "CPU at clock {clock:.5} (frame at {tg:.5}): {c:?}, want {}", if red { "red" } else { "lime" });
        }
        // GPU layers, paused
        p.set_gpu(true);
        for clock in [cut - 1.0 / fps, cut - 1e-9, cut, cut + 0.1 / fps, (1.0 + 1.0 / fps) - 1e-7, 1.0 + 1.0 / fps] {
            let tg = (clock * fps + 1e-6).floor() / fps;
            p.seek(clock);
            let mut got = None;
            for _ in 0..300 {
                if let Some(s) = p.take_layers().filter(|s| s.t.is_some_and(|t| (t - tg).abs() < 1e-9)) {
                    if !p.is_partial() {
                        got = Some(s);
                        break;
                    }
                }
                sleep(Duration::from_millis(10));
            }
            let set = got.unwrap_or_else(|| panic!("no layers stamped {tg} for clock {clock} within 3 s"));
            assert!(set.get(on_screen(tg)).is_some(), "clock {clock:.6}: frame at {tg:.6} lacks the clip on screen");
        }
        // GPU layers, playing through the cut
        p.seek(cut - 6.0 / fps);
        p.play();
        let started = Instant::now();
        let mut seen = 0;
        while started.elapsed() < Duration::from_millis(900) && p.time() < cut + 6.0 / fps {
            if let Some(s) = p.take_layers() {
                let tg = s.t.expect("a player set says its instant");
                assert!(((tg * fps).round() - tg * fps).abs() < 1e-6, "{tg} is on the grid");
                if !p.is_partial() {
                    assert!(set_has(&s, on_screen(tg)), "playing: frame at {tg:.6} lacks the clip on screen");
                    seen += 1;
                }
            }
            sleep(Duration::from_millis(1));
        }
        p.pause();
        assert!(seen > 0, "no whole layer set published while playing through the cut");
        fn set_has(s: &LayerSet, id: crate::model::Id) -> bool {
            s.get(id).is_some()
        }
    }

    /// `decode_layers` owes the GPU renderer a bitmap for every visual clip, not just decoded media:
    /// text, shapes, nested sequences and the subtitle overlay used to silently vanish on the GPU path.
    #[test]
    fn layers_cover_text_shape_sequence_and_subtitles() {
        use crate::model::{ShapeKind, ShapeStyle};
        let mut project = Project::new();
        (project.width, project.height) = (320, 240);
        let txt = project.add_text_clip(0.0, 4.0);
        let shp = project.add_shape_clip(ShapeKind::Star, 0.0, 4.0);
        let sid = project.new_sequence("seq", 320, 240, 30.0);
        let mut inner = Clip::new(project.new_id(), ClipKind::Shape, "inner", 0.0, 4.0);
        inner.shape = Some(ShapeStyle::new(ShapeKind::Rect)); // an empty sequence lasts 0 s
        project.sequence_mut(sid).unwrap().tracks[0].clips.push(inner);
        let seq = project.insert_sequence_clip(sid, 0.0, None).expect("sequence clip");
        project.add_cue(0.0, 2.0, "HELLO");
        assert!(project.show_subtitles);

        let (mut pool, mut spare) = (DecoderPool::new(Backend::Ffmpeg), Vec::new());
        let (mut text, mut shapes, mut comp) = (TextRasterizer::new(), ShapeRasterizer::new(), Compositor::new());
        let set = decode_layers(&project, 1.0, 320, 240, &mut pool, &mut spare, &mut text, &mut shapes, &mut comp);
        assert!(set.get(shp).is_some(), "shape clip has no layer");
        // ws:nested-gpu: a layer tree of its own, not a bitmap the CPU compositor made
        assert!(set.get(seq).is_none(), "a nested sequence is no longer composited on the CPU");
        let n = set.nested.iter().find(|n| n.id == seq).expect("nested sequence has no layer tree");
        assert_eq!((n.w, n.h, n.set.layers.len()), (320, 240, 1), "its shape, at its own size");
        if text.families().is_empty() {
            eprintln!("no system fonts - skipping the text assertions");
            return;
        }
        assert!(set.get(txt).is_some(), "text clip has no layer");
        assert!(set.get(LayerSet::SUBTITLES).is_some(), "no subtitle layer");
        // ...and none after the cue ends / with subtitles off
        let set = decode_layers(&project, 3.0, 320, 240, &mut pool, &mut spare, &mut text, &mut shapes, &mut comp);
        assert!(set.get(LayerSet::SUBTITLES).is_none(), "subtitle layer outside the cue");
    }

    /// Inside a transition window both clips are drawn extended past their own bounds, so both need a
    /// layer - filtering by `contains(t)` made every GPU transition a hard cut.
    #[test]
    fn transition_window_yields_both_clips() {
        use crate::model::{Ease, ShapeKind, Transition, TransitionKind};
        let mut project = Project::new();
        (project.width, project.height) = (320, 240);
        let a = project.add_shape_clip(ShapeKind::Rect, 0.0, 2.0);
        let b = project.add_shape_clip(ShapeKind::Ellipse, 2.0, 2.0);
        let vt = project.video_tracks()[0];
        assert!(project.tracks[vt].clips.len() == 2, "the two clips must abut on one track");
        let id = project.new_id();
        project.tracks[vt].transitions.push(Transition {
            id,
            right: b,
            kind: TransitionKind::CrossFade,
            duration: 1.0,
            color: [0, 0, 0, 255],
            direction: 0,
            ease: Ease::Linear,
            edge: Default::default(),
            shader: String::new(),
            params: Vec::new(),
            curve: Default::default(),
        });
        let (mut pool, mut spare) = (DecoderPool::new(Backend::Ffmpeg), Vec::new());
        let (mut text, mut shapes, mut comp) = (TextRasterizer::new(), ShapeRasterizer::new(), Compositor::new());
        // 1.7 s = 20% through the 1.5–2.5 s window: only `a` contains(t), yet both must be handed over
        for t in [1.7, 2.3] {
            let set = decode_layers(&project, t, 320, 240, &mut pool, &mut spare, &mut text, &mut shapes, &mut comp);
            assert!(set.get(a).is_some(), "outgoing clip missing at t={t}");
            assert!(set.get(b).is_some(), "incoming clip missing at t={t}");
        }
        // outside the window only the clip under the playhead
        let set = decode_layers(&project, 0.5, 320, 240, &mut pool, &mut spare, &mut text, &mut shapes, &mut comp);
        assert!(set.get(a).is_some() && set.get(b).is_none());
    }

    /// A panicking decoder is contained: the caller lives on and the next call still runs.
    #[test]
    fn guarded_contains_a_panicking_decode() {
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {})); // the panic below is expected: keep the log clean
        assert!(!guarded(&mut pool, |_| panic!("decoder exploded")));
        std::panic::set_hook(hook);
        let mut ran = false;
        assert!(guarded(&mut pool, |_| ran = true));
        assert!(ran);
    }

    #[test]
    fn layer_size_steps_instead_of_following_the_placement() {
        // stills: native halved while it still covers the need
        assert_eq!(layer_size((1920, 1080), (1200, 675), true), (1920, 1080));
        assert_eq!(layer_size((1920, 1080), (960, 540), true), (960, 540));
        assert_eq!(layer_size((1920, 1080), (600, 300), true), (960, 540));
        assert_eq!(layer_size((128, 128), (1, 1), true), (1, 1), "a pop-in from scale 0");
        assert_eq!(layer_size((3600, 2632), (3139, 2295), true), (3600, 2632));
        // video: eighths of what the decoder has, never more than all of it (a zoom past a proxy)
        assert_eq!(layer_size((1280, 720), (1200, 675), false), (1280, 720));
        assert_eq!(layer_size((1280, 720), (1290, 726), false), (1280, 720));
        assert_eq!(layer_size((3840, 2160), (1200, 675), false), (1440, 810));
        assert_eq!(layer_size((1920, 1080), (1, 1), false), (240, 135));
        // a whole keyframed move is a handful of sizes, not one per frame
        let sizes: std::collections::HashSet<_> =
            (1..=600).map(|w| layer_size((1920, 1080), (w, w * 9 / 16), true)).collect();
        assert!(sizes.len() <= 11, "{} sizes for one pop-in", sizes.len());
    }

    /// Counts its decodes; `still` = one picture at every time, like `ffpipe::ImageSource`.
    struct Fake {
        n: Arc<std::sync::atomic::AtomicUsize>,
        size: (u32, u32),
        still: bool,
    }
    impl media::VideoSource for Fake {
        fn size(&self) -> (u32, u32) {
            self.size
        }
        fn is_still(&self) -> bool {
            self.still
        }
        fn frame_at(&mut self, t: f64, w: u32, h: u32, out: &mut Frame) -> bool {
            self.n.fetch_add(1, Ordering::SeqCst);
            out.resize(w, h);
            out.pts = if self.still { 0.0 } else { t };
            true
        }
    }

    fn fake_asset(kind: &str, path: &str, duration: f64) -> crate::model::Asset {
        let v = serde_json::json!({"id": 0, "path": path, "kind": kind, "duration": duration, "width": 1920, "height": 1080, "fps": 60.0});
        serde_json::from_value(v).expect("asset")
    }

    /// The trailer this was reported on: ten stills popping in on a keyframed scale, over a video
    /// that zooms, at 60 fps. The stills used to be re-fetched at a new size on every frame (an
    /// ffmpeg.exe run each) and re-copied and re-uploaded on every frame after that; the video was
    /// resampled on the CPU for every frame of its zoom.
    #[test]
    fn a_stack_of_stills_is_decoded_once_not_once_per_frame() {
        use crate::model::Keyframe;
        use std::sync::atomic::AtomicUsize;
        let key = |t: f64, v: f64| Keyframe { t, v, ease: Default::default() };
        let mut project = Project::new();
        (project.width, project.height, project.fps) = (1920, 1080, 60.0);
        let (stills, video) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        pool.set_source_cache_bytes(1 << 30);

        let aid = project.add_asset(fake_asset("Video", "C:\\zoom.mp4", 10.0));
        let vid = project.insert_asset_clips(aid, 0.0, None)[0];
        project.clip_mut(vid).unwrap().scale.keys = vec![key(0.0, 1.0), key(2.0, 1.2)];
        // 1280x720: a proxy standing in for the 1080p asset
        pool.insert_video("C:\\zoom.mp4", Box::new(Fake { n: video.clone(), size: (1280, 720), still: false }));
        for i in 0..10 {
            let path = format!("C:\\still{i}.png");
            let aid = project.add_asset(fake_asset("Image", &path, 0.0));
            let id = project.insert_asset_clips(aid, 0.0, None)[0];
            project.clip_mut(id).unwrap().scale.keys = vec![key(0.0, 0.0), key(0.25, 0.5)];
            pool.insert_video(&path, Box::new(Fake { n: stills.clone(), size: (1920, 1080), still: true }));
        }

        let mut spare = Vec::new();
        let (mut text, mut shapes, mut comp) = (TextRasterizer::new(), ShapeRasterizer::new(), Compositor::new());
        let mut prev: Option<LayerSet> = None;
        for f in 0..120 {
            let t = f as f64 / 60.0;
            let set = decode_layers(&project, t, 1200, 675, &mut pool, &mut spare, &mut text, &mut shapes, &mut comp);
            assert_eq!(set.layers.len(), 11, "frame {f}");
            let v = set.get(vid).unwrap();
            assert_eq!((v.width, v.height), (1280, 720), "frame {f}: the zoom must not change the decode size");
            if f == 30 {
                // the pop-in is over (0.25 s = 15 frames); it cost a few sizes each, not 15
                let n = stills.load(Ordering::SeqCst);
                assert!(n <= 10 * 11, "{n} still decodes for ten pop-ins");
            }
            if let Some(prev) = prev.as_ref().filter(|_| f > 30) {
                for (id, cur) in set.layers.iter().filter(|(id, _)| *id != vid) {
                    // the same Arc = no copy here, and no texture upload in engine::gpu
                    assert!(Arc::ptr_eq(prev.get(*id).unwrap(), cur), "frame {f}: a still was copied again");
                }
            }
            prev = Some(set);
        }
        let n = stills.load(Ordering::SeqCst);
        assert!(n <= 10 * 11, "{n} still decodes over 120 frames (one per still per frame = 1200)");
        assert_eq!(video.load(Ordering::SeqCst), 120, "one video decode per frame");
    }

    /// Frame time of a layered timeline on real decoders: a 720p60 H.264 clip (what a proxy is)
    /// zooming under three 1080p stills that pop in, into an odd-height canvas.
    /// `cargo test --release bench_multilayer_preview -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_multilayer_preview() {
        use crate::model::Keyframe;
        let dir = std::env::temp_dir().join("se-bench");
        let _ = std::fs::create_dir_all(&dir);
        let ffmpeg = |args: &[&str], out: &std::path::Path| {
            out.exists()
                || std::process::Command::new("ffmpeg")
                    .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i"])
                    .args(args)
                    .arg(out)
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
        };
        let mp4 = dir.join("720p60.mp4");
        let mut ok = ffmpeg(
            &["testsrc2=size=1280x720:rate=60", "-t", "4", "-c:v", "libx264", "-g", "1", "-pix_fmt", "yuv420p"],
            &mp4,
        );
        let pngs: Vec<_> = (0..3).map(|i| dir.join(format!("still{i}.png"))).collect();
        for p in &pngs {
            ok &= ffmpeg(&["testsrc2=size=1920x1080", "-frames:v", "1"], p);
        }
        if !ok {
            eprintln!("ffmpeg missing; skipped");
            return;
        }
        let key = |t: f64, v: f64| Keyframe { t, v, ease: Default::default() };
        let mut project = Project::new();
        (project.width, project.height, project.fps) = (1920, 1080, 60.0);
        let asset = media::probe(&mp4.to_string_lossy(), Backend::Auto).expect("probe mp4");
        let aid = project.add_asset(asset);
        let vid = project.insert_asset_clips(aid, 0.0, None)[0];
        project.clip_mut(vid).unwrap().scale.keys = vec![key(0.0, 1.0), key(4.0, 1.5)];
        for p in &pngs {
            let aid = project.add_asset(media::probe(&p.to_string_lossy(), Backend::Auto).expect("probe png"));
            let id = project.insert_asset_clips(aid, 0.0, None)[0];
            project.clip_mut(id).unwrap().scale.keys = vec![key(0.5, 0.0), key(1.0, 0.4)];
        }
        let mut pool = DecoderPool::new(Backend::Auto);
        pool.set_source_cache_bytes(1 << 30);
        let mut spare = Vec::new();
        let (mut text, mut shapes, mut comp) = (TextRasterizer::new(), ShapeRasterizer::new(), Compositor::new());
        let mut go = |t: f64| {
            let t0 = Instant::now();
            let set = decode_layers(&project, t, 1200, 675, &mut pool, &mut spare, &mut text, &mut shapes, &mut comp);
            assert_eq!(set.layers.len(), 4);
            let ms = t0.elapsed().as_secs_f64() * 1e3;
            recycle(Some(Arc::new(set)), &mut spare);
            ms
        };
        eprintln!("first frame (opens 4 sources): {:.0} ms", go(0.0));
        let mut ms: Vec<f64> = (1..180).map(|f| go(f as f64 / 60.0)).collect();
        ms.sort_by(|a, b| a.total_cmp(b));
        let (avg, p95) = (ms.iter().sum::<f64>() / ms.len() as f64, ms[ms.len() * 95 / 100]);
        eprintln!("4 layers @1200x675: avg {avg:.2} ms, p95 {p95:.2} ms, max {:.2} ms per frame", ms[ms.len() - 1]);
        // 16.7 ms is one frame at 60 fps, and decoding is only part of it
        if !cfg!(debug_assertions) {
            assert!(avg < 8.0, "avg {avg:.2} ms per frame");
        }
    }

    /// Fills its frame with one colour, after `wait` (a cold clip, a busy machine).
    struct Flat([u8; 4], Duration);
    impl media::VideoSource for Flat {
        fn size(&self) -> (u32, u32) {
            (64, 36)
        }
        fn frame_at(&mut self, t: f64, w: u32, h: u32, out: &mut Frame) -> bool {
            sleep(self.1);
            out.resize(w, h);
            out.fill(self.0);
            out.pts = t;
            true
        }
    }
    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    /// A 64x36 timeline of one clip per (kind, path), and a player over `pool`.
    fn tiny_player(fps: f64, clips: &[(&str, &str)], pool: DecoderPool) -> Player {
        let mut project = Project::new();
        (project.width, project.height, project.fps) = (64, 36, fps);
        for (kind, path) in clips {
            let aid = project.add_asset(fake_asset(kind, path, 20.0));
            project.insert_asset_clips(aid, 0.0, None);
        }
        let text = Arc::new(Mutex::new(TextRasterizer::new()));
        let mut p = Player::with_pool(eframe::egui::Context::default(), Backend::Ffmpeg, text, pool);
        p.set_project(&project);
        p.set_canvas(64, 36, 1280);
        p
    }

    /// Cause 5 of the stacked-layers slowdown: after Pause the clock stands still, the pacing
    /// window never runs out, and the render thread used to decode its whole read-ahead (here ten
    /// frames and more of 50 ms) before it looked at the Seek queued behind the Pause.
    #[test]
    fn a_seek_is_not_kept_waiting_by_read_ahead() {
        /// Counts its decodes; 2 ms each until `.0` is set, 50 ms from then on.
        struct Gated(Arc<AtomicBool>, Arc<AtomicU64>);
        impl media::VideoSource for Gated {
            fn size(&self) -> (u32, u32) {
                (64, 36)
            }
            fn frame_at(&mut self, t: f64, w: u32, h: u32, out: &mut Frame) -> bool {
                self.1.fetch_add(1, Ordering::SeqCst);
                sleep(Duration::from_millis(if self.0.load(Ordering::SeqCst) { 50 } else { 2 }));
                out.resize(w, h);
                out.pts = t;
                true
            }
        }
        let (slow, decodes) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        pool.insert_video("C:\\slow.mp4", Box::new(Gated(slow.clone(), decodes.clone())));
        // 10 fps: a 100 ms window per frame and 15 frames of read-ahead
        let mut p = tiny_player(10.0, &[("Video", "C:\\slow.mp4")], pool);
        p.seek(1.0);
        wait_frame(&mut p, 1.0, (64, 36));
        p.play();
        // the read-ahead is under way, early in a frame's window and far from done: pause right there
        while decodes.load(Ordering::SeqCst) < 4 {
            sleep(Duration::from_millis(1));
        }
        slow.store(true, Ordering::SeqCst);
        let start = Instant::now();
        p.pause();
        p.seek(0.5); // back: a seek forward moves the clock past the window, which ends it anyway
        wait_frame(&mut p, 0.5, (64, 36));
        // the decode in flight and the frame asked for - not the ten and more still to read ahead
        assert!(start.elapsed() < Duration::from_millis(300), "the seek waited {:?}", start.elapsed());
    }

    /// A layer whose source is still being opened (a 9 MP still: half a second of ffmpeg.exe)
    /// does not hold up the frame: the other layers are shown at once, and the whole picture
    /// follows when the source is there.
    #[test]
    fn a_source_still_opening_does_not_hold_up_the_frame() {
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        pool.insert_video("C:\\bg.mp4", Box::new(Flat(RED, Duration::ZERO)));
        let opening = std::thread::spawn(|| {
            sleep(Duration::from_millis(700));
            Some(Box::new(Flat(BLUE, Duration::ZERO)) as Box<dyn media::VideoSource>)
        });
        pool.insert_opening("C:\\big.png", opening);
        let mut p = tiny_player(30.0, &[("Video", "C:\\bg.mp4"), ("Image", "C:\\big.png")], pool);
        let start = Instant::now();
        p.seek(1.0);
        let first = loop {
            if let Some(f) = p.take_frame().filter(|f| (f.pts - 1.0).abs() < 1e-6) {
                break f;
            }
            assert!(start.elapsed() < Duration::from_millis(500), "nothing shown while one source opens");
            sleep(Duration::from_millis(2));
        };
        assert_eq!(centre(&first), RED, "the layer that is ready, without the one that is not");
        assert!(p.is_partial());
        let whole = wait_frame(&mut p, 1.0, (64, 36));
        assert_eq!(centre(&whole), BLUE, "the whole frame once the source is open");
        assert!(!p.is_partial() && start.elapsed() >= Duration::from_millis(600));
        // and it is the whole frame that stays cached
        let hits = p.cache_hits();
        p.seek(1.0);
        assert_eq!(centre(&wait_frame(&mut p, 1.0, (64, 36))), BLUE);
        assert!(p.cache_hits() > hits);
    }

    /// Three full-frame clips on three tracks at 1920x1080, bottom to top, each on a counting
    /// decoder: (project, pool, [clip ids], [decode counts]).
    #[allow(clippy::type_complexity)]
    fn three_layers() -> (Project, DecoderPool, [crate::model::Id; 3], [Arc<std::sync::atomic::AtomicUsize>; 3]) {
        let mut project = Project::new();
        (project.width, project.height, project.fps) = (1920, 1080, 60.0);
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        let counts: [Arc<std::sync::atomic::AtomicUsize>; 3] = Default::default();
        let mut ids = [0; 3];
        for (i, name) in ["below", "cover", "above"].iter().enumerate() {
            let path = format!("C:\\{name}.mp4");
            let mut a = fake_asset("Video", &path, 10.0);
            a.codec = "h264".into();
            let aid = project.add_asset(a);
            let ti = if i == 0 { 0 } else { project.add_track(TrackKind::Video) };
            ids[i] = project.insert_asset_clips(aid, 0.0, Some(ti))[0];
            pool.insert_video(&path, Box::new(Fake { n: counts[i].clone(), size: (1920, 1080), still: false }));
        }
        let track = |id| project.all_clips().find(|(_, c)| c.id == id).unwrap().0;
        assert!(track(ids[0]) < track(ids[1]) && track(ids[1]) < track(ids[2]), "bottom to top");
        // the top one is a picture-in-picture: it covers nothing
        project.clip_mut(ids[2]).unwrap().scale = crate::model::Animated::new(0.5);
        (project, pool, ids, counts)
    }

    fn layers_at(project: &Project, pool: &mut DecoderPool, t: f64) -> LayerSet {
        let (mut text, mut shapes, mut comp) = (TextRasterizer::new(), ShapeRasterizer::new(), Compositor::new());
        decode_layers(project, t, 1280, 720, pool, &mut Vec::new(), &mut text, &mut shapes, &mut comp)
    }

    /// Hidden work: a track under a layer that repaints the whole canvas is neither decoded nor
    /// drawn (`LayerSet::base`) - but only while that is certain. Everything that can let the
    /// canvas through keeps the layers below.
    #[test]
    fn layers_under_an_opaque_full_frame_layer_are_not_decoded() {
        use crate::model::{Animated, BlendMode, Effect, EffectKind, Mask, MaskShape, NodeGraph, TransitionKind};
        let (project, mut pool, [lo, mid, hi], [below, cover, above]) = three_layers();
        let track = |p: &Project, id| p.all_clips().find(|(_, c)| c.id == id).unwrap().0;
        let set = layers_at(&project, &mut pool, 1.0);
        assert_eq!(set.base, track(&project, mid), "the tracks under the cover are not drawn");
        assert!(set.get(lo).is_none() && set.get(mid).is_some() && set.get(hi).is_some());
        let n = |c: &Arc<std::sync::atomic::AtomicUsize>| c.load(Ordering::SeqCst);
        assert_eq!((n(&below), n(&cover), n(&above)), (0, 1, 1), "decodes: the covered layer costs nothing");

        // an adjustment layer above the cover re-processes the canvas: the cover is all of it
        let mut adj = project.clone();
        let ti = adj.add_track(TrackKind::Video);
        adj.tracks[ti].clips.push(Clip::new(9001, ClipKind::Adjustment, "Adjustment", 0.0, 5.0));
        assert_eq!(layers_at(&adj, &mut pool, 1.0).base, track(&project, mid));

        // whatever lets the canvas show through the "cover": everything below is decoded again
        let cases: Vec<(&str, Box<dyn Fn(&mut Project)>)> = vec![
            ("blend mode", Box::new(|p| p.clip_mut(mid).unwrap().blend = BlendMode::Screen)),
            ("opacity", Box::new(|p| p.clip_mut(mid).unwrap().opacity = Animated::new(0.99))),
            ("fade in", Box::new(|p| p.clip_mut(mid).unwrap().fade_in = 4.0)),
            ("mask", Box::new(|p| p.clip_mut(mid).unwrap().mask = Some(Mask::new(MaskShape::Ellipse)))),
            ("effect", Box::new(|p| p.clip_mut(mid).unwrap().effects.push(Effect::new(EffectKind::Blur)))),
            ("rotation", Box::new(|p| p.clip_mut(mid).unwrap().rotation = Animated::new(3.0))),
            ("scaled down", Box::new(|p| p.clip_mut(mid).unwrap().scale = Animated::new(0.98))),
            ("moved", Box::new(|p| p.clip_mut(mid).unwrap().x = Animated::new(4.0))),
            ("disabled", Box::new(|p| p.clip_mut(mid).unwrap().enabled = false)),
            (
                "track hidden",
                Box::new(|p| {
                    let ti = p.all_clips().find(|(_, c)| c.id == mid).unwrap().0;
                    p.tracks[ti].muted = true;
                }),
            ),
            (
                "alpha source",
                Box::new(|p| {
                    let a = p.clip(mid).unwrap().asset;
                    p.assets.iter_mut().find(|x| x.id == a).unwrap().codec = "png".into();
                    // an alpha .mov
                }),
            ),
            ("a still", Box::new(|p| p.clip_mut(mid).unwrap().kind = ClipKind::Image)),
            (
                "transition",
                Box::new(|p| {
                    p.add_edge_transition(mid, TransitionKind::CrossFade, 4.0, false).expect("edge transition");
                }),
            ),
            ("node graph on screen", Box::new(|p| p.clip_mut(hi).unwrap().graph = Some(NodeGraph::default()))),
        ];
        for (what, edit) in cases {
            let mut p = project.clone();
            edit(&mut p);
            let before = n(&below);
            let set = layers_at(&p, &mut pool, 1.0);
            assert_eq!(set.base, 0, "{what}: nothing may be skipped");
            assert!(set.get(lo).is_some() && n(&below) == before + 1, "{what}: the layer below must be decoded");
        }
        // a cover about to end: the preview may draw this set a frame late, with the cover gone
        let mut ending = project.clone();
        ending.clip_mut(mid).unwrap().duration = 1.0 + 1.5 / 60.0;
        let set = layers_at(&ending, &mut pool, 1.0);
        assert!(set.base == 0 && set.get(lo).is_some(), "ending within two frames: the layers below are kept");
        // a cover whose frame does not decode (file gone) covers nothing
        let mut gone = DecoderPool::new(Backend::Ffmpeg);
        gone.insert_video("C:\\below.mp4", Box::new(Fake { n: below.clone(), size: (1920, 1080), still: false }));
        let set = layers_at(&project, &mut gone, 1.0);
        assert!(set.base == 0 && set.get(lo).is_some() && set.get(mid).is_none());
    }

    /// Hidden work: a clip at opacity 0, or wholly off the canvas, is not decoded - unless an
    /// effect can move it back in.
    #[test]
    fn clips_that_cannot_be_seen_are_not_decoded() {
        use crate::model::{Animated, Effect, EffectKind};
        let (project, mut pool, [_, _, hi], [_, _, above]) = three_layers();
        let n = || above.load(Ordering::SeqCst);
        let mut run = |what: &str, shown: bool, edit: &dyn Fn(&mut Clip)| {
            let mut p = project.clone();
            edit(p.clip_mut(hi).unwrap());
            let before = n();
            let set = layers_at(&p, &mut pool, 1.0);
            assert_eq!((set.get(hi).is_some(), n() - before), (shown, shown as usize), "{what}");
        };
        run("as it is", true, &|_| {});
        run("opacity 0", false, &|c| c.opacity = Animated::new(0.0));
        run("opacity 0 now, keyed up within two frames", true, &|c| {
            let key = |t: f64, v: f64| crate::model::Keyframe { t, v, ease: Default::default() };
            c.opacity.keys = vec![key(1.0, 0.0), key(1.5, 1.0)];
        });
        run("off the right edge", false, &|c| c.x = Animated::new(1500.0));
        run("off the top", false, &|c| c.y = Animated::new(-900.0));
        run("one corner still on", true, &|c| (c.x, c.y) = (Animated::new(1400.0), Animated::new(-800.0)));
        run("off the canvas, rotated back over a corner", true, &|c| {
            (c.x, c.rotation, c.scale) = (Animated::new(1300.0), Animated::new(45.0), Animated::new(1.0))
        });
        run("off the canvas, but an effect moves it", true, &|c| {
            c.x = Animated::new(1500.0);
            c.effects.push(Effect::new(EffectKind::Wobble));
        });
    }

    /// `stills`: every still of the timeline once, the one the playhead reaches next in front,
    /// each at the halving of its file that covers the largest size it is ever shown at.
    #[test]
    fn stills_are_listed_nearest_first_at_the_size_they_are_shown() {
        use crate::model::Keyframe;
        let mut project = Project::new();
        (project.width, project.height, project.fps) = (1920, 1080, 60.0);
        let add = |project: &mut Project, name: &str, size: (u32, u32), at: f64| {
            let mut a = fake_asset("Image", &format!("C:\\{name}.png"), 0.0);
            (a.width, a.height) = size;
            let aid = project.add_asset(a);
            let id = project.insert_asset_clips(aid, at, None)[0];
            project.clip_mut(id).unwrap().duration = 2.0;
            id
        };
        let big = add(&mut project, "big", (3600, 2632), 20.0);
        add(&mut project, "small", (640, 560), 5.0);
        let zoom = add(&mut project, "zoom", (3840, 2160), 0.0);
        add(&mut project, "big", (3600, 2632), 9.0); // the same file again, sooner
        project.clip_mut(zoom).unwrap().scale.keys = vec![
            Keyframe { t: 0.0, v: 1.0, ease: Default::default() },
            Keyframe { t: 2.0, v: 1.5, ease: Default::default() },
        ];

        let list = stills(&project, 4.0);
        let names: Vec<&str> = list.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(names, ["C:\\small.png", "C:\\big.png", "C:\\zoom.png"], "upcoming first, what is behind last");
        // fitted into 1920x1080 a 3600x2632 still is 1477x1080: half of the file covers that
        assert_eq!(list[1].1, ((3600, 2632), (1800, 1316)));
        assert_eq!(list[0].1, ((640, 560), (640, 560)), "never more than the file has");
        assert_eq!(list[2].1, ((3840, 2160), (3840, 2160)), "a zoom to 150 % needs 2880 px: more than half");

        // shown larger somewhere, the whole file is kept
        project.clip_mut(big).unwrap().scale = crate::model::Animated::new(2.0);
        assert_eq!(stills(&project, 4.0)[1].1 .1, (3600, 2632));
    }

    /// What a paused playhead reads ahead, in order: a scrub's next landing place first, then on
    /// in its direction (forward when it rests), then a little the other way - inside the timeline.
    #[test]
    fn idle_order_follows_the_scrub_then_reads_ahead_then_behind() {
        assert_eq!(idle_order(10, 0, 4, 2, 100), [11, 12, 13, 14, 9, 8], "at rest: what Play shows, then a step back");
        assert_eq!(idle_order(10, 3, 4, 2, 100), [13, 11, 12, 14, 9, 8], "scrubbing forward 3 a seek: 13 first");
        assert_eq!(idle_order(10, -2, 4, 2, 100), [8, 9, 7, 6, 11, 12], "scrubbing back: behind is ahead");
        assert_eq!(idle_order(10, 50, 4, 2, 100), [11, 12, 13, 14, 9, 8], "a jump is no scrub: no guess");
        assert_eq!(idle_order(1, -1, 4, 2, 3), [0, 2, 3], "clamped to the timeline");
        assert_eq!(idle_order(99, 0, 4, 2, 100), [100, 98, 97]);
    }

    /// Counts its decodes, `.1` ms each.
    struct Timed(Arc<AtomicU64>, u64);
    impl media::VideoSource for Timed {
        fn size(&self) -> (u32, u32) {
            (64, 36)
        }
        fn frame_at(&mut self, t: f64, w: u32, h: u32, out: &mut Frame) -> bool {
            self.0.fetch_add(1, Ordering::SeqCst);
            sleep(Duration::from_millis(self.1));
            out.resize(w, h);
            out.pts = t;
            true
        }
    }

    /// A paused playhead that has rested gets the frames around it pre-rendered: a step, and the
    /// first frames of Play, are then cache hits - no decode between the key and the picture.
    #[test]
    fn a_resting_playhead_is_read_ahead() {
        let decodes = Arc::new(AtomicU64::new(0));
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        pool.insert_video("C:\\v.mp4", Box::new(Timed(decodes.clone(), 1)));
        let mut p = tiny_player(30.0, &[("Video", "C:\\v.mp4")], pool);
        p.seek(1.0);
        wait_frame(&mut p, 1.0, (64, 36));
        assert!(decodes.load(Ordering::SeqCst) <= 2, "nothing is read ahead before the playhead has rested");
        let start = Instant::now();
        while decodes.load(Ordering::SeqCst) < 1 + 45 + 15 {
            assert!(start.elapsed() < Duration::from_secs(5), "{} decodes", decodes.load(Ordering::SeqCst));
            sleep(Duration::from_millis(5));
        }
        sleep(Duration::from_millis(100));
        let (n, hits) = (decodes.load(Ordering::SeqCst), p.cache_hits());
        assert_eq!(n, 1 + 45 + 15, "1.5 s ahead and 0.5 s behind, once, then idle");
        for t in [31.0 / 30.0, 29.0 / 30.0, 40.0 / 30.0] {
            p.seek(t);
            wait_frame(&mut p, t, (64, 36));
        }
        assert!(p.cache_hits() >= hits + 3, "a step forward, a step back and a short jump are all cached");
        assert_eq!(decodes.load(Ordering::SeqCst), n, "none of them decoded anything by the time it was shown");
    }

    /// The read-ahead of a paused playhead gives way to any command at once: a seek waits for the
    /// one decode in flight, not for the window.
    #[test]
    fn idle_read_ahead_is_cancelled_by_a_command() {
        let decodes = Arc::new(AtomicU64::new(0));
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        pool.insert_video("C:\\v.mp4", Box::new(Timed(decodes.clone(), 40)));
        let mut p = tiny_player(30.0, &[("Video", "C:\\v.mp4")], pool);
        p.seek(1.0);
        wait_frame(&mut p, 1.0, (64, 36));
        while decodes.load(Ordering::SeqCst) < 3 {
            sleep(Duration::from_millis(2)); // rested, and reading ahead
        }
        let start = Instant::now();
        p.seek(10.0);
        wait_frame(&mut p, 10.0, (64, 36));
        assert!(start.elapsed() < Duration::from_millis(250), "the seek waited {:?}", start.elapsed());
        assert!(decodes.load(Ordering::SeqCst) <= 6, "the window around the old playhead was dropped");
    }

    // ---- ws:perf-baseline ----
    /// A 1080p60 H.264 file played for 5 s through a `Player` set up like the Source monitor's
    /// (`source_pane::source_open_now`: `Player::new` + `Project::from_media` + `play`), polled like the
    /// UI does. Prints frames shown vs due and the dropped count. Limit: this is a default CPU-mode
    /// `Player`, not the Source player as the app configures it (GPU layer mode, cache share, proxies) -
    /// GPU layer mode needs a GL context, so it cannot run headless. Timing-only, so not a regular test:
    /// `cargo test --release bench_source_monitor -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_source_monitor() {
        let dir = std::env::temp_dir().join("se-bench");
        let _ = std::fs::create_dir_all(&dir);
        let mp4 = dir.join("1080p60.mp4");
        let ok = mp4.exists()
            || std::process::Command::new("ffmpeg")
                .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=60", "-t", "10"])
                .args(["-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p"])
                .arg(&mp4)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
        if !ok {
            eprintln!("ffmpeg missing; skipped");
            return;
        }
        let asset = media::probe(&mp4.to_string_lossy(), Backend::Auto).expect("probe 1080p60");
        let mut p =
            Player::new(eframe::egui::Context::default(), Backend::Auto, Arc::new(Mutex::new(TextRasterizer::new())));
        p.set_project(&Project::from_media(asset));
        p.set_canvas(1920, 1080, 0);
        p.seek(0.0);
        wait_frame(&mut p, 0.0, (1920, 1080)); // source opened: time playback, not the first open
        let (published0, _) = p.publish_stats();
        let dropped0 = p.dropped_frames();
        let start = Instant::now();
        p.play();
        let mut taken = 0u64;
        while start.elapsed() < Duration::from_secs(5) {
            if p.take_frame().is_some() {
                taken += 1;
            }
            sleep(Duration::from_millis(2));
        }
        p.pause();
        let secs = start.elapsed().as_secs_f64();
        let (published, worst_gap_ms) = p.publish_stats();
        let due = (secs * 60.0).round() as u64;
        eprintln!(
            "source monitor 1080p60: {} published / {taken} taken / {due} due in {secs:.2} s, dropped {}, worst gap {worst_gap_ms:.1} ms",
            published - published0,
            p.dropped_frames() - dropped0,
        );
    }

    // ---- ws:play-gate ----

    /// Poll `ready` for up to 5 s.
    fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
        for _ in 0..500 {
            if ready() {
                return;
            }
            sleep(Duration::from_millis(10));
        }
        panic!("{what} within 5 s");
    }

    fn flat_player(fps: f64, cost: Duration) -> Player {
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        pool.insert_video("C:\\a.mp4", Box::new(Flat(RED, cost)));
        tiny_player(fps, &[("Video", "C:\\a.mp4")], pool)
    }

    /// Buffer before playing, video side: a cold window is not ready, `preroll` fills it with the
    /// clock still, the report climbs to ready, and anything that may have changed the cache makes the
    /// answer "not yet" until the render thread has looked again.
    #[test]
    fn preroll_fills_the_window_and_the_clock_stays_put() {
        let mut p = flat_player(10.0, Duration::from_millis(15));
        let (ready, frac) = p.video_report(1.0);
        assert!(!ready && frac == 0.0, "nothing is cached yet");
        p.preroll(1.0);
        let mut best = 0.0f32;
        wait_until("the window fills", || {
            let (ready, frac) = p.video_report(1.0);
            assert!(frac >= 0.0 && frac <= 1.0);
            best = best.max(frac);
            ready
        });
        assert!(!p.is_playing() && p.time() == 0.0, "buffering does not move the clock");
        assert_eq!(p.video_report(1.0), (true, 1.0));
        // a bigger window than the cache looks ahead is capped by it, never unreachable
        assert!(p.video_report(60.0).0 || p.video_report(60.0).1 > 0.5);
        // an edit in flight: not ready until the render thread has drained it and looked again
        let project = lock(&p.shared.project).clone();
        let sent0 = p.shared.sent.load(Ordering::Acquire);
        p.set_project(&project);
        let sent = p.shared.sent.load(Ordering::Acquire);
        assert!(sent > sent0, "the edit is counted as in flight");
        // ponytail: the render thread (multimedia priority since the busy-PC fix) may drain the edit
        // before the next line runs, so "not ready" can't be observed reliably; the rule itself is that
        // a ready report only ever comes from coverage that has seen every command sent so far.
        if p.video_report(1.0).0 {
            assert!(lock(&p.shared.cov).gen >= sent, "ready only after the render thread saw the edit");
        }
        wait_until("ready again after the edit", || p.video_report(1.0).0);
        // a seek moves the window with it
        p.seek(5.0);
        assert!(!p.video_report(1.0).0, "the new window is not cached");
        wait_until("the window at the seek fills", || p.video_report(1.0).0);
        p.pause();
    }

    /// At the press: a playhead that has rested has its read-ahead cached (the paused prefetch), so the
    /// check is a yes without ever asking for buffering. This is the "starts instantly" half.
    #[test]
    fn a_rested_playhead_is_ready_without_buffering() {
        let mut p = flat_player(10.0, Duration::from_millis(2));
        p.seek(1.0);
        wait_until("the paused read-ahead covers the window", || p.video_report(1.0).0);
        // and the answer costs no thread hop: it is a lock and a few comparisons
        let t = Instant::now();
        for _ in 0..1000 {
            assert!(p.video_report(1.0).0);
        }
        assert!(t.elapsed() < Duration::from_millis(50), "{:?} for 1000 checks", t.elapsed());
    }

    /// The window never asks past the end of the timeline.
    #[test]
    fn the_window_stops_at_the_last_frame() {
        let mut p = flat_player(10.0, Duration::from_millis(1));
        p.seek(19.8); // 20 s timeline: two frames to go
        p.preroll(1.5);
        wait_until("the tail fills", || p.video_report(1.5).0);
    }

    /// Audio side: the ring is filled for the paused playhead with the device stopped, and a Play from
    /// that same time keeps it (the lag counter says 0: the audio did not have to be mixed after the start).
    #[test]
    fn preroll_fills_the_audio_ring_and_play_keeps_it() {
        let mut p = flat_player(10.0, Duration::from_millis(1));
        p.preroll(1.0);
        wait_until("the audio ring fills", || p.audio_ready());
        p.play();
        sleep(Duration::from_millis(100));
        assert_eq!(p.audio_start_lag_ms(), 0.0, "the ring was full before the clock started");
        p.pause();
        assert!(p.pauses() >= 1);
    }

    /// A playhead that has rested has its audio ring filled too (no `preroll`, no request): the first
    /// Play of a cold project then starts with the sound, not 150-500 ms behind the picture.
    #[test]
    fn a_rested_playhead_has_its_audio_ready() {
        let mut p = flat_player(10.0, Duration::from_millis(1));
        p.seek(1.0);
        wait_until("the rested playhead's audio is filled", || p.audio_ready());
        p.play();
        sleep(Duration::from_millis(100));
        assert_eq!(p.audio_start_lag_ms(), 0.0, "the ring was full before the clock started");
        p.pause();
        // a seek moves it: not ready until the playhead has rested there again
        p.seek(2.0);
        wait_until("filled again at the new place", || p.audio_ready());
    }

    /// A loop wrap onto frames that are not cached is a stall; onto cached ones it is not. The test is
    /// the stall's own exit test.
    #[test]
    fn a_loop_lands_cold_only_when_the_cache_is_cold() {
        let hot = |_: i64| true;
        let cold = |i: i64| i > 100;
        assert!(!lands_cold(10, 45, 600, 1.0, hot));
        assert!(lands_cold(10, 45, 600, 1.0, cold));
        // a third of the read-ahead is enough to call it warm
        assert!(!lands_cold(10, 45, 600, 1.0, |i| i <= 25));
        assert!(lands_cold(10, 45, 600, 1.0, |i| i <= 24));
        // never past the end
        assert!(!lands_cold(598, 45, 599, 1.0, |i| i >= 598));
        // reverse looks behind
        assert!(!lands_cold(100, 45, 600, -1.0, |i| (85..=100).contains(&i)));
        assert!(lands_cold(100, 45, 600, -1.0, |i| (90..=100).contains(&i)));
    }

    // ---- perf:cut-preroll (#159) ----

    /// A 120 s 1080p60 H.264 file with a keyframe every 10 s (GOP 600), made once per machine.
    fn long_gop_mp4() -> Option<String> {
        let dir = std::env::temp_dir().join("se-bench");
        let _ = std::fs::create_dir_all(&dir);
        let mp4 = dir.join("gop600-120s-1080p60.mp4");
        if !mp4.exists() {
            let part = dir.join(format!("gop600-{}.part.mp4", std::process::id()));
            let ok = std::process::Command::new(media::ffpipe::ffmpeg_exe()?)
                .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=60", "-t", "120"])
                .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "600", "-keyint_min", "600"])
                .args(["-sc_threshold", "0", "-pix_fmt", "yuv420p"])
                .arg(&part)
                .status()
                .is_ok_and(|s| s.success());
            if !ok || std::fs::rename(&part, &mp4).is_err() && !mp4.exists() {
                return None;
            }
        }
        Some(mp4.to_string_lossy().into_owned())
    }

    /// Which clips the look-ahead pre-rolls: those starting in the window in the direction of play,
    /// with the source time of their first frame - not a plain split (it reads on), not one past the
    /// window, and inside a nested sequence at the time its sequence clip shows them.
    #[test]
    fn the_look_ahead_prerolls_the_clips_that_start_with_a_seek() {
        let mut project = Project::new();
        project.fps = 30.0;
        let x = project.add_asset(fake_asset("Video", "C:\\x.mp4", 600.0));
        let y = project.add_asset(fake_asset("Video", "C:\\y.mp4", 600.0));
        let z = project.add_asset(fake_asset("Video", "C:\\z.mp4", 600.0));
        let clip = |p: &mut Project, asset, start, src_in, dur| {
            let mut c = Clip::new(p.new_id(), ClipKind::Video, "c", start, dur);
            (c.asset, c.src_in) = (asset, src_in);
            c
        };
        let a = clip(&mut project, x, 0.0, 1.0, 3.0);
        let b = clip(&mut project, x, 3.0, 105.0, 3.0); // a jump deep into the same file
        let split = clip(&mut project, x, 6.0, 108.0, 2.0); // carries on where b ends
        let other = clip(&mut project, y, 8.0, 40.0, 2.0);
        project.tracks[0].clips.extend([a, b, split, other]);
        let got = |p: &Project, t, secs, rate| -> Vec<(String, f64)> {
            upcoming(p, t, secs, rate).into_iter().map(|(s, at)| (s.to_string(), (at * 1e3).round() / 1e3)).collect()
        };
        assert_eq!(got(&project, 0.0, 4.0, 1.0), [("C:\\x.mp4".to_string(), 105.0)]);
        assert!(got(&project, 0.0, 2.0, 1.0).is_empty(), "the cut is past the window");
        assert!(got(&project, 3.0, 2.0, 1.0).is_empty(), "on screen already: nothing comes on");
        assert!(got(&project, 4.0, 3.0, 1.0).is_empty(), "a plain split reads on");
        assert_eq!(got(&project, 5.0, 4.0, 1.0), [("C:\\y.mp4".to_string(), 40.0)]);
        // playing backwards, a clip comes on at its end: its last frame
        assert_eq!(got(&project, 4.0, 2.0, -1.0), [("C:\\x.mp4".to_string(), 3.967)]);

        // a nested sequence at 12 s: what it shows from its first frame, and a clip inside that starts later
        let sid = project.new_sequence("seq", 1920, 1080, 30.0);
        let first = clip(&mut project, z, 0.0, 7.0, 5.0);
        let later = clip(&mut project, z, 2.0, 50.0, 3.0);
        project.sequence_mut(sid).unwrap().tracks[0].clips.extend([first, later]);
        project.insert_sequence_clip(sid, 12.0, None).expect("sequence clip");
        let z = |at: f64| ("C:\\z.mp4".to_string(), at);
        assert_eq!(got(&project, 10.0, 3.0, 1.0), [z(7.0)], "the sequence comes on: its first frame");
        assert_eq!(got(&project, 10.0, 5.0, 1.0), [z(7.0), z(50.0)]);
        assert_eq!(got(&project, 13.0, 2.0, 1.0), [z(50.0)], "inside it, at the sequence's own time");
    }

    /// #159: a cut from one clip of a long recording to another clip of it 105 s in - half a GOP
    /// past a keyframe, 300 frames to decode before the first one shows - plays straight through:
    /// the decoder for the second clip is opened and seeked ahead of the cut, off the clock.
    /// Timing on real media, so not a regular test (a full parallel `cargo test` starves it):
    /// `cargo test a_cut_deep_into -- --ignored --nocapture` (before #159: a 1.9 s+ freeze at the cut).
    #[test]
    #[ignore]
    fn a_cut_deep_into_a_long_gop_file_plays_without_a_gap() {
        let Some(path) = long_gop_mp4() else {
            eprintln!("ffmpeg missing; skipped");
            return;
        };
        let asset = media::probe(&path, Backend::Mf).expect("probe");
        let mut project = Project::from_media(asset);
        let cut = 3.0;
        let a = &mut project.tracks[0].clips[0];
        (a.src_in, a.duration) = (1.0, cut);
        let mut b = a.clone();
        (b.start, b.src_in) = (cut, 105.0);
        b.id = project.new_id();
        project.tracks[0].clips.push(b);
        let fd = 1.0 / project.fps;
        let mut p =
            Player::new(eframe::egui::Context::default(), Backend::Mf, Arc::new(Mutex::new(TextRasterizer::new())));
        p.set_project(&project);
        p.set_canvas(480, 270, 1280);
        p.seek(0.0);
        let opened = Instant::now(); // (the first open can be slow on a busy machine: not what this times)
        while p.take_whole_frame().is_none_or(|f| f.width != 480) {
            assert!(opened.elapsed() < Duration::from_secs(20), "no first frame");
            sleep(Duration::from_millis(10));
        }
        // Play as the app does: through the play gate (`ui::app::playgate`), a second buffered first
        p.preroll(1.0);
        while !p.video_report(1.0).0 {
            assert!(opened.elapsed() < Duration::from_secs(30), "the play gate never filled");
            sleep(Duration::from_millis(10));
        }
        p.play();
        // when each new frame reached the UI, polled the way the UI does
        let mut shown: Vec<(Instant, f64)> = Vec::new();
        let (mut buffered, mut partial) = (false, 0);
        let start = Instant::now();
        while p.time() < cut + 0.25 && start.elapsed() < Duration::from_secs(15) {
            if let Some(f) = p.take_frame() {
                shown.push((Instant::now(), f.pts));
                partial += p.is_partial() as usize; // shown without the clip: its decoder was not ready
            }
            // (a machine too busy to play at all buffers anywhere: only the cut is this test's business)
            buffered |= p.is_buffering() && (cut - 0.25..cut + 0.25).contains(&p.time());
            sleep(Duration::from_millis(1));
        }
        let end = Instant::now();
        p.pause();
        // the frames a seek at the cut would hold back, from just before it to a quarter second in (a
        // freeze that outlasts the run counts up to its end: the frames that never came)
        let span = cut - 2.0 * fd..cut + 0.25;
        let near: Vec<(Instant, f64)> =
            shown.into_iter().filter(|s| span.contains(&s.1)).chain([(end, span.end)]).collect();
        let gap = near.windows(2).map(|w| (w[1].0 - w[0].0).as_secs_f64()).fold(0.0, f64::max);
        let frames = near.len() - 1;
        eprintln!(
            "cut-preroll: {frames} frames across the cut, worst gap {:.1} ms, buffered {buffered}, partial {partial}",
            gap * 1e3
        );
        assert!(frames as f64 >= 0.8 * (span.end - span.start) / fd, "only {frames} frames across the cut");
        assert!(
            !buffered && partial == 0 && gap <= 2.0 * fd,
            "worst gap {:.1} ms at the cut (buffered: {buffered})",
            gap * 1e3
        );
    }
}
