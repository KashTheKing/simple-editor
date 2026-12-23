//! Media decoding: a small trait layer over two backends.
//!  * `mf` - Windows Media Foundation (native software decode, no external deps, instant seeks). Primary.
//!  * `ffpipe` - ffmpeg.exe / ffprobe.exe child processes. Universal fallback, images, probing, export.
//! Everything produces top-down RGBA8 frames and interleaved stereo f32 audio at SAMPLE_RATE.

#[cfg(windows)]
pub mod d3d;
#[cfg(target_os = "macos")]
#[path = "iosurface.rs"]
pub mod d3d;
pub mod bg;
pub mod ffpipe;
pub mod footage; // ws:mixed-footage
pub mod io_override; // ws:parity-io: per-file rotation / range overrides
#[cfg(windows)]
pub mod mf;
#[cfg(target_os = "macos")]
#[path = "avf.rs"]
pub mod mf;
pub mod offline; // forum-crash
pub mod playcheck; // ws:forum-preview
pub mod proxy;
pub mod renames;
pub mod thumbs;
pub mod waveform;
pub mod ytdlp;

use crate::model::Asset;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Instant;

pub const SAMPLE_RATE: u32 = 48000;
pub const CHANNELS: usize = 2;

/// Top-down RGBA8 image (straight alpha). `rgba.len() == width*height*4`.
/// One exception, `bgrx`: a Media Foundation video frame handed out by `DecoderPool::frame_arc`
/// keeps MF's B,G,R,X byte order (no per-pixel swizzle on the decode path). `engine::gpu::upload`
/// takes it as it is; every CPU reader goes through `to_rgba` / `make_rgba` (or gets its pixels from
/// `DecoderPool::frame_at` / `VideoSource::frame_at`, which are always RGBA).
/// And one more, `gpu`: a zero-copy video frame (`DecoderPool::set_gpu_frames`) has no pixels in
/// `rgba` at all - they are in a D3D11 texture that `engine::gpu::upload` shares into GL. Such frames
/// only ever reach a `LayerSet` (`DecoderPool::frames_arc`); `to_rgba` / `make_rgba` / `copy_from`
/// read them back for a CPU reader all the same.
/// ws:parity-color-pipeline: and `deep`: `rgba` holds 16-bit RGBA (`rgba64le`, 8 bytes a pixel) from a
/// decoder of a >8-bit source in a float processing mode. Like `gpu`, such frames only reach a `LayerSet`;
/// `to_rgba` / `make_rgba` / `copy_from` narrow them for any CPU reader.
#[derive(Clone, Default)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// Source/timeline time this frame represents (informational).
    pub pts: f64,
    pub rgba: Vec<u8>,
    /// Pixels are B,G,R,X (X undefined, alpha is 255) instead of RGBA. See above.
    pub bgrx: bool,
    /// The pixels are on the GPU (`rgba` is empty). See above.
    pub gpu: Option<Arc<d3d::GpuFrame>>,
    /// `rgba` is 16-bit RGBA, little-endian (ws:parity-color-pipeline). See above.
    pub deep: bool,
}

impl Frame {
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height, pts: 0.0, rgba: vec![0; (width * height * 4) as usize], bgrx: false, gpu: None, deep: false }
    }
    /// Resize (contents undefined/zero when the size changes). The writer is about to fill it as RGBA.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.bgrx = false;
        self.gpu = None;
        if std::mem::take(&mut self.deep) {
            self.width = 0; // a deep buffer is twice the size: always reallocate below
        }
        if self.width != width || self.height != height {
            self.width = width;
            self.height = height;
            self.rgba.clear();
            self.rgba.resize((width * height * 4) as usize, 0);
        }
    }
    /// `resize` for a writer that overwrites every byte: a recycled buffer is not zeroed first, and
    /// a fresh one comes zeroed from the allocator (lazily, page by page) instead of by a memset.
    pub fn resize_for_overwrite(&mut self, width: u32, height: u32) {
        let n = (width * height * 4) as usize;
        (self.width, self.height, self.bgrx, self.gpu, self.deep) = (width, height, false, None, false);
        if self.rgba.capacity() < n {
            self.rgba = vec![0; n];
        } else {
            self.rgba.resize(n, 0); // shrinks, or zeroes only the tail it grows by
        }
    }
    /// Turn a `bgrx` frame into RGBA in place (nothing to do for one that is RGBA already).
    pub fn make_rgba(&mut self) {
        if let Some(g) = self.gpu.take() {
            let pts = self.pts;
            g.read(self);
            self.pts = pts;
        }
        if std::mem::take(&mut self.deep) {
            narrow_rgba16(&mut self.rgba);
        }
        if std::mem::take(&mut self.bgrx) {
            for px in self.rgba.chunks_exact_mut(4) {
                px.swap(0, 2);
                px[3] = 255;
            }
        }
    }
    /// This frame as RGBA: itself, or a converted copy of a `bgrx` one - for CPU readers of a
    /// frame that may have come from `DecoderPool::frame_arc`.
    pub fn to_rgba(&self) -> std::borrow::Cow<'_, Frame> {
        if !self.bgrx && self.gpu.is_none() && !self.deep {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut f = self.clone();
        f.make_rgba();
        std::borrow::Cow::Owned(f)
    }
    pub fn fill(&mut self, rgba: [u8; 4]) {
        for px in self.rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&rgba);
        }
    }
    pub fn stride(&self) -> usize {
        self.width as usize * 4
    }
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }
    /// Memory this frame holds: its buffer's capacity, or a GPU frame's texture.
    pub fn bytes(&self) -> usize {
        self.rgba.capacity() + self.gpu.as_ref().map_or(0, |g| g.size().0 as usize * g.size().1 as usize * 4)
    }
    /// Become a copy of `f`, reusing this buffer.
    pub fn copy_from(&mut self, f: &Frame) {
        if let Some(g) = &f.gpu {
            g.read(self);
            self.pts = f.pts;
            return;
        }
        self.resize_for_overwrite(f.width, f.height);
        if f.deep {
            // ws:parity-color-pipeline: the copy is for a CPU reader - narrowed to RGBA8
            for (d, s) in self.rgba.iter_mut().zip(f.rgba.chunks_exact(2)) {
                *d = narrow16(u16::from_le_bytes([s[0], s[1]]));
            }
        } else {
            self.rgba.copy_from_slice(&f.rgba);
        }
        self.pts = f.pts;
        self.bgrx = f.bgrx;
    }
}

// ---- ws:parity-color-pipeline ----
/// A 16-bit channel value to 8 bits, rounded (`v / 257`).
pub fn narrow16(v: u16) -> u8 {
    ((v as u32 + 128) / 257) as u8
}

/// `rgba64le` → RGBA8 in place (the buffer halves).
pub fn narrow_rgba16(buf: &mut Vec<u8>) {
    let n = buf.len() / 2;
    for i in 0..n {
        buf[i] = narrow16(u16::from_le_bytes([buf[2 * i], buf[2 * i + 1]]));
    }
    buf.truncate(n);
}

pub trait VideoSource: Send {
    /// Native (coded) size.
    fn size(&self) -> (u32, u32);
    /// Decode the frame displayed at source time `t`, scaled (aspect-ignorant, caller picks w/h; the
    /// compositor never asks for more than native size, so upscaling need only be correct) into `out`.
    /// Returns false at/after EOF or on error (then `out` is untouched). Must be cheap for sequential
    /// increasing `t` (playback: keep decoding forward); may seek for other jumps.
    fn frame_at(&mut self, t: f64, w: u32, h: u32, out: &mut Frame) -> bool;
    /// `frame_at` handing out the frame itself, decoded into a buffer from `spare` when it needs
    /// one. A decoder that keeps its current frame anyway (MF) hands out that very frame - no copy -
    /// and may leave it `Frame::bgrx`. Only `DecoderPool::frame_arc` calls this.
    /// Exact one-shot decoding (see `DecoderPool::set_exact`): a decoder that follows the requested
    /// size lazily (MF) switches to it at once while this is on.
    fn set_exact(&mut self, _on: bool) {}
    fn frame_shared(&mut self, t: f64, w: u32, h: u32, spare: &mut Vec<Frame>) -> Option<Arc<Frame>> {
        let mut f = spare.pop().unwrap_or_default();
        if self.frame_at(t, w, h, &mut f) {
            Some(Arc::new(f))
        } else {
            spare.push(f);
            None
        }
    }
    /// The frame at `t` left on the GPU (`Frame::gpu`, any size - the GPU places footage by its
    /// native size), for a pool that asked for that (`DecoderPool::set_gpu_frames`). None: this
    /// source has no zero-copy path (or not right now) - the caller goes on to `frame_shared`.
    fn frame_gpu(&mut self, _t: f64, _w: u32, _h: u32) -> Option<Arc<Frame>> {
        None
    }
    /// A still image: every `t` is the same picture, so callers may cache one frame per size.
    fn is_still(&self) -> bool {
        false
    }
    /// A still that keeps its picture at w x h hands it out as it is: one shared frame, no copy.
    fn still(&mut self, _w: u32, _h: u32) -> Option<Arc<Frame>> {
        None
    }
    /// Decoded pixels this source holds on to (a still); 0 for one that decodes as it goes.
    fn bytes(&self) -> usize {
        0
    }
    /// Source time of the first frame decoded after the last seek: the keyframe it started from
    /// (reverse playback decodes whole runs from there). None: not known.
    fn seek_landed(&self) -> Option<f64> {
        None
    }
}

pub trait AudioSource: Send {
    fn duration(&self) -> f64;
    /// Fill `out` (interleaved stereo f32 @ SAMPLE_RATE, frames = out.len()/2) starting at source time `t`.
    /// Zero-fill past the end. Must be cheap for sequential calls (t advancing by exactly the previous block).
    fn read_at(&mut self, t: f64, out: &mut [f32]);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Backend {
    Auto,
    Mf,
    Ffmpeg,
}

impl Backend {
    pub fn parse(s: &str) -> Self {
        match s {
            "mf" => Backend::Mf,
            "ffmpeg" => Backend::Ffmpeg,
            _ => Backend::Auto,
        }
    }
}

/// Lower-case file extension ("" when none).
pub fn ext(path: &str) -> String {
    std::path::Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

pub fn is_image_path(path: &str) -> bool {
    matches!(ext(path).as_str(), "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp" | "tif" | "tiff" | "tga" | "psd" | "avif")
}

/// Probe a media file into an Asset (id = 0). ffprobe gives the richest stream metadata, so it is
/// preferred when present; Media Foundation otherwise.
pub fn probe(path: &str, backend: Backend) -> Result<Asset, String> {
    // forum-crash: a file the app died on stays out until the user brings it back, and a death in
    // here names this file on the next start
    if offline::is_offline(path) {
        return Err(offline::REFUSED.into());
    }
    let _inflight = crate::crashguard::begin(crate::crashguard::Kind::Probe, path, "");
    // ws:parity-formats: a colour-over-alpha file (`proxy::is_stacked`: a made Lottie / generator clip)
    // decodes as one picture of half its coded height (`proxy::StackedAlpha`)
    let stacked = proxy::is_stacked(std::path::Path::new(path));
    probe_coded(path, backend).map(|mut a| {
        if stacked && a.height >= 2 {
            a.height /= 2;
        }
        a
    })
}

fn probe_coded(path: &str, backend: Backend) -> Result<Asset, String> {
    match backend {
        Backend::Ffmpeg => ffpipe::probe(path),
        Backend::Mf => mf::probe(path),
        Backend::Auto => {
            if ffpipe::ffprobe_exe().is_some() {
                ffpipe::probe(path).or_else(|e| mf::probe(path).map_err(|e2| format!("{e}; {e2}")))
            } else {
                mf::probe(path).or_else(|e| ffpipe::probe(path).map_err(|e2| format!("{e}; {e2}")))
            }
        }
    }
}

/// A still the caller knows the use of: (the file's size, the largest size it is ever shown at).
pub type StillUse = ((u32, u32), (u32, u32));

/// `open_video`, with what a preview pool knows about a still (`DecoderPool::set_stills`) and whether
/// it wants GPU frames (`DecoderPool::set_gpu_frames`): then MF opens the source zero-copy, and any
/// failure there (software-only codec, rotated, no D3D11 video) opens it the usual way, logged once.
fn open_known(
    path: &str,
    backend: Backend,
    still: Option<StillUse>,
    gpu: bool,
) -> Result<Box<dyn VideoSource>, String> {
    if offline::is_offline(path) {
        return Err(offline::REFUSED.into()); // forum-crash
    }
    let _inflight = crate::crashguard::begin(crate::crashguard::Kind::Decode, path, "");
    match still {
        Some((size, top)) if is_image_path(path) => ffpipe::open_still(path, size, top),
        _ if gpu
            && backend != Backend::Ffmpeg
            && mf::zero_copy()
            && !is_image_path(path)
            && !proxy::is_stacked(std::path::Path::new(path))
            && !hdr_by_ffmpeg(path)
            && io_override::get(path).is_none() =>
        {
            mf::open_video_gpu(path).or_else(|e| {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| eprintln!("zero-copy decode off for {path}: {e}"));
                open_video(path, backend)
            })
        }
        _ => open_video(path, backend),
    }
}

/// An HDR source that ffmpeg tone-maps on decode (`ffpipe::TONEMAP`). Not so on a Mac whose ffmpeg was built
/// without the filter for it (Homebrew's): AVFoundation brings it down to SDR itself.
fn hdr_by_ffmpeg(path: &str) -> bool {
    #[cfg(target_os = "macos")]
    if !mf::ffmpeg_tonemaps() {
        return false;
    }
    ffpipe::is_hdr(path)
}

pub fn open_video(path: &str, backend: Backend) -> Result<Box<dyn VideoSource>, String> {
    if offline::is_offline(path) {
        return Err(offline::REFUSED.into()); // forum-crash
    }
    let _inflight = crate::crashguard::begin(crate::crashguard::Kind::Decode, path, "");
    if is_image_path(path) {
        return ffpipe::open_video(path);
    }
    let v = match backend {
        // ws:project-color-fps: HDR sources decode through ffmpeg, tone-mapped to SDR (`ffpipe::TONEMAP`)
        _ if hdr_by_ffmpeg(path) => ffpipe::open_video(path),
        // ws:parity-io: a rotation / range override is an ffmpeg filter (MF can do neither)
        _ if io_override::get(path).is_some() => ffpipe::open_video(path),
        Backend::Ffmpeg => ffpipe::open_video(path),
        Backend::Mf => mf::open_video(path),
        Backend::Auto => mf::open_video(path).or_else(|e| ffpipe::open_video(path).map_err(|e2| format!("{e}; {e2}"))),
    }?;
    // an alpha source's proxy is colour stacked over alpha: fold it back into one RGBA frame
    Ok(if proxy::is_stacked(std::path::Path::new(path)) { Box::new(proxy::StackedAlpha::new(v)) } else { v })
}

pub fn open_audio(path: &str, stream: usize, backend: Backend) -> Result<Box<dyn AudioSource>, String> {
    if offline::is_offline(path) {
        return Err(offline::REFUSED.into()); // forum-crash
    }
    let _inflight = crate::crashguard::begin(crate::crashguard::Kind::Decode, path, "");
    match backend {
        Backend::Ffmpeg => ffpipe::open_audio(path, stream),
        Backend::Mf => mf::open_audio(path, stream),
        Backend::Auto => mf::open_audio(path, stream)
            .or_else(|e| ffpipe::open_audio(path, stream).map_err(|e2| format!("{e}; {e2}"))),
    }
}

/// Lazily opened decoders, one per (path) / (path, audio stream). Failed opens are remembered
/// (None) so a missing file doesn't re-spawn work every frame.
pub struct DecoderPool {
    backend: Backend,
    videos: HashMap<String, (u64, Option<Box<dyn VideoSource>>)>,
    /// By (path, stream, voice) - see `audio`.
    audios: HashMap<(String, usize, usize), (u64, Option<Box<dyn AudioSource>>)>,
    /// Use counter for LRU eviction: a long timeline must not accumulate one live MF reader (or
    /// ffmpeg.exe child) per distinct file forever.
    tick: u64,
    /// source path -> proxy file: preview decode opens the proxy instead of the original. Empty for
    /// export / one-shot pools, which must always read the real footage. Video only.
    proxies: std::collections::HashMap<String, String>,
    /// Decoded-source-frame LRU used by `frame_at` - see `SourceCache`. Budget 0 (the default)
    /// disables it entirely, so export / thumbnail / prerender / audio pools stay byte-identical
    /// to a pool without one; only the preview render thread turns it on (`Cmd::CacheBudget`).
    source_cache: SourceCache,
    /// Sources being opened ahead of use on their own threads (`warm`), by resolved path.
    warming: HashMap<String, std::thread::JoinHandle<Option<Box<dyn VideoSource>>>>,
    /// The timeline's stills (`set_stills`), and those of them still waiting for an opening thread.
    stills: HashMap<String, StillUse>,
    queue: VecDeque<String>,
    /// How long `video` waits for a source that is not open yet. None (every pool but the
    /// preview's) = until it is; otherwise up to this instant, and then the frame goes without it
    /// (`take_missed`) - one slow open must not hold up every other layer.
    deadline: Option<Instant>,
    missed: bool,
    /// One-shot renders (Export Frame, a full-size `render.frame`): read the original file, not its
    /// proxy, at exactly the size asked for, and skip the source cache's (preview-sized) frames.
    exact: bool,
    /// A source finished opening and `video` took it in itself: `collect` has yet to say so.
    arrived: bool,
    /// Open video zero-copy and hand out GPU frames from `frames_arc` (`set_gpu_frames`).
    gpu_frames: bool,
    /// Second decoders of open sources, opened and seeked on threads of their own to where a clip
    /// coming up starts (`preroll`): (resolved path, source time, the opening - None once taken in).
    prerolls: Vec<(String, f64, Option<Opening>)>,
    /// The source time each open decoder (by resolved path) was last asked for, and at what size: is
    /// a request a read on or a seek (`take_preroll`), and what size a pre-roll decodes at (`preroll`).
    pos: HashMap<String, (f64, u32, u32)>,
    /// A frame went without a source whose pre-roll was still seeking: `collect` says when it is done.
    prerolling: bool,
}

type Opening = std::thread::JoinHandle<Option<Box<dyn VideoSource>>>;

/// A request this far past a decoder's last frame (source seconds) reads on instead of seeking:
/// less than MF's own forward window (`mf::VIDEO_FWD_HNS`, 1.5 s), so a read on stays cheap.
const READ_ON: f64 = 0.5;
/// Pre-rolled decoders opening at once (each is an open plus a seek into a GOP).
const PREROLLS: usize = 4;

/// Byte-budgeted LRU of decoded source frames, keyed by (SOURCE path, request time in µs, w, h) -
/// a still (`VideoSource::is_still`) by `STILL_T`, since its picture is the same at every time.
/// Callers re-derive the same `f64` time for the same timeline frame (fps grid → src_time → clamp),
/// so keys recur bit-exactly on replays; keying by the source path (pre-proxy-resolution) lets a
/// proxy swap invalidate exactly the entries whose pixels changed. This is what turns a backwards
/// scrub past the composited cache from an ffmpeg respawn / MF GOP re-decode into a memcpy.
/// ponytail: no protect window, plain LRU - the composited caches handle read-ahead protection;
/// this one only needs "recently decoded stays".
#[derive(Default)]
struct SourceCache {
    /// Source path, spelled as the caller spells it (callers pass `Asset::path`, the same string
    /// every time), then (time µs, w, h): a lookup hashes the `&str` it is given - no lower-cased
    /// `String` per call. `evict_path` still matches case-insensitively.
    map: HashMap<String, HashMap<(i64, u32, u32), (u64, Arc<Frame>)>>,
    bytes: usize,
    budget: usize,
    tick: u64,
    /// Buffers of evicted frames nobody else held, for the next decode (`DecoderPool::frame_arc`):
    /// a cold cache under a full budget evicts one frame per decoded frame, and reusing it beats
    /// a fresh multi-MB allocation. ponytail: at most `FREE` kept; outside the budget.
    free: Vec<Frame>,
}

impl SourceCache {
    /// The time key of a still: no real request rounds to it.
    const STILL_T: i64 = i64::MIN;
    const FREE: usize = 8;
    fn us(t: f64) -> i64 {
        (t * 1e6).round() as i64
    }
    /// The entry for `path` at `us` µs - or its still entry, whatever the time.
    fn get(&mut self, path: &str, us: i64, w: u32, h: u32) -> Option<Arc<Frame>> {
        if self.budget == 0 {
            return None;
        }
        self.tick += 1;
        let m = self.map.get_mut(path)?;
        let k = if m.contains_key(&(Self::STILL_T, w, h)) { (Self::STILL_T, w, h) } else { (us, w, h) };
        let e = m.get_mut(&k)?;
        e.0 = self.tick;
        Some(e.1.clone())
    }
    fn insert(&mut self, path: &str, us: i64, w: u32, h: u32, f: Arc<Frame>) {
        if self.budget == 0 {
            return;
        }
        self.tick += 1;
        // capacity: a recycled buffer (`free`, MF's spares) keeps the size of the biggest frame it held
        let bytes = f.rgba.capacity();
        if bytes > self.budget {
            return; // a frame bigger than the whole budget would just evict everything for nothing
        }
        if !self.map.contains_key(path) {
            self.map.insert(path.to_string(), HashMap::new());
        }
        // ponytail: an MF frame shown at two timeline times (60 fps over 30 fps footage) is one
        // buffer under two keys and costed twice - the budget errs on the small side.
        if let Some(m) = self.map.get_mut(path) {
            if let Some((_, old)) = m.insert((us, w, h), (self.tick, f)) {
                self.bytes -= old.rgba.capacity();
            }
        }
        self.bytes += bytes;
        while self.bytes > self.budget && self.evict_lru() {}
    }
    /// Drop the least recently used entry, keeping its buffer in `free` when it was the last
    /// holder. False when there is nothing left to drop.
    /// ponytail: O(n) min scan per eviction, like playback::Cache - n stays small.
    fn evict_lru(&mut self) -> bool {
        let lru = self
            .map
            .iter()
            .flat_map(|(p, m)| m.iter().map(move |(k, (t, _))| (*t, p, *k)))
            .min_by_key(|e| e.0)
            .map(|(_, p, k)| (p.clone(), k));
        let Some((p, k)) = lru else { return false };
        let Some(m) = self.map.get_mut(&p) else { return false };
        if let Some((_, old)) = m.remove(&k) {
            self.bytes -= old.rgba.capacity();
            if let Ok(f) = Arc::try_unwrap(old) {
                if self.free.len() < Self::FREE {
                    self.free.push(f);
                }
            }
        }
        if m.is_empty() {
            self.map.remove(&p);
        }
        true
    }
    /// Drop every entry for one source path (case-insensitive) - a proxy for it appeared/vanished.
    fn evict_path(&mut self, path: &str) {
        self.map.retain(|k, m| {
            let keep = !k.eq_ignore_ascii_case(path);
            if !keep {
                self.bytes -= m.values().map(|(_, f)| f.rgba.capacity()).sum::<usize>();
            }
            keep
        });
    }
    fn clear(&mut self) {
        self.map.clear();
        self.bytes = 0;
    }
}

/// Live decoders kept per pool (LRU past this). Failed opens (None) are cheap and never counted.
const POOL_VIDEOS: usize = 16;
const POOL_AUDIOS: usize = 32;

impl DecoderPool {
    pub fn new(backend: Backend) -> Self {
        Self {
            backend,
            videos: HashMap::new(),
            audios: HashMap::new(),
            tick: 0,
            proxies: HashMap::new(),
            source_cache: SourceCache::default(),
            warming: HashMap::new(),
            stills: HashMap::new(),
            queue: VecDeque::new(),
            deadline: None,
            missed: false,
            exact: false,
            arrived: false,
            gpu_frames: false,
            prerolls: Vec::new(),
            pos: HashMap::new(),
            prerolling: false,
        }
    }
    /// The GPU preview's pool: open video zero-copy (`mf::open_video_gpu`, once `engine::gpu::interop`
    /// said GL can take it) and let `frames_arc` hand out `Frame::gpu` frames. Reopens every source.
    pub fn set_gpu_frames(&mut self, on: bool) {
        if on != self.gpu_frames {
            self.gpu_frames = on;
            self.clear();
        }
    }
    /// Start opening `path` on a thread of its own, unless it is open (or opening) already; `video`
    /// picks the result up, waiting only for whatever is left. Opening is the slow part of a source
    /// - ffprobe.exe plus, for a still, the ffmpeg.exe run that decodes it: ~250 ms per PNG, 1 s
    /// for a 9 MP one - and done on first use it stops every other layer for that long. Playback
    /// calls this for the clips coming up, and for all of one frame's clips at once.
    /// ponytail: at most 8 opening at once (each is a process or two); the rest open on first use.
    /// `first` = the source time the clip coming up starts at: its frame there is decoded on the
    /// opening thread too and thrown away, so the reader's start-up (codec set-up, the seek) is
    /// paid there and the cut itself finds a decoder already rolling.
    pub fn warm(&mut self, path: &str, first: Option<f64>) {
        let path = self.resolved(path);
        if self.videos.contains_key(&path) || self.warming.len() >= 8 || self.warming.contains_key(&path) {
            return;
        }
        self.open_on_thread(path, first);
    }
    fn open_on_thread(&mut self, path: String, first: Option<f64>) {
        let opening = self.spawn_open(&path, first, None);
        self.warming.insert(path, opening);
    }
    /// Open `path` on a thread of its own, decoding (and dropping) its frame at `first`, at `size`
    /// (default: native): MF settles its output size on the first request, and a pre-roll that
    /// settled on another size than the preview asks for would renegotiate - and seek again - at the cut.
    fn spawn_open(&self, path: &str, first: Option<f64>, size: Option<(u32, u32)>) -> Opening {
        mf::init_thread(); // COM must stay up on the thread that will use the reader
        let (b, p, still, gpu) = (self.backend, path.to_string(), self.stills.get(path).copied(), self.gpu_frames);
        let prio = bg::priority();
        std::thread::spawn(move || {
            bg::inherit(prio);
            let mut v = open_known(&p, b, still, gpu).ok()?;
            if let Some(t) = first.filter(|_| !v.is_still()) {
                let (w, h) = size.unwrap_or(v.size());
                // a zero-copy source leaves it on the GPU: no full-size readback just to warm up
                if v.frame_gpu(t, w, h).is_none() {
                    v.frame_at(t, w, h, &mut Frame::default());
                }
            }
            Some(v)
        })
    }
    /// The clips coming up that start with a seek (`playback::upcoming`): `(source path, the source
    /// time the clip starts at)`. Each is made ready to show its first frame before the cut gets
    /// here: a source nobody has open is opened there (`warm`); an open one gets a second decoder,
    /// opened and seeked to it on a thread of its own - a seek deep into a long GOP decodes hundreds
    /// of frames, off the clock here - and the first request there takes it over (`take_preroll`).
    /// Pre-rolls no longer coming up go (their threads finish detached and drop the decoder).
    /// ponytail: the second decoder replaces the first at the cut; two clips of one file on screen
    /// at once (picture in picture) still share one decoder and seek between them, as before.
    pub fn preroll(&mut self, wants: &[(&str, f64)]) {
        let wants: Vec<(String, f64)> = wants.iter().map(|&(p, at)| (self.resolved(p), at)).collect();
        let same = |e: &(String, f64, Option<Opening>), p: &str, at: f64| e.0 == p && (e.1 - at).abs() < 1e-3;
        self.prerolls.retain(|e| wants.iter().any(|w| same(e, &w.0, w.1)));
        for (path, at) in wants {
            if self.prerolls.iter().any(|e| same(e, &path, at)) {
                continue;
            }
            match self.videos.get(&path) {
                None => self.warm(&path, Some(at)),
                Some((_, Some(v))) if !v.is_still() => {
                    let pos = self.pos.get(&path).copied();
                    let there = pos.is_some_and(|p| (0.0..=READ_ON).contains(&(at - p.0)));
                    if !there && self.prerolls.iter().filter(|e| e.2.is_some()).count() < PREROLLS {
                        // at the size the decoder in use is asked for: the same footage, the same preview
                        let opening = self.spawn_open(&path, Some(at), pos.map(|p| (p.1, p.2)));
                        self.prerolls.push((path, at, Some(opening)));
                    }
                }
                _ => {} // a still, a failed open, or a decoder at work in `frames_arc`
            }
        }
    }
    /// A request for `t` from the source at `key` (resolved): if the decoder in use would have to
    /// seek for it and a pre-roll stands at that time, the pre-roll takes over. One still seeking
    /// is waited for as a source still opening is (`deadline`): past it the frame goes without this
    /// source (`take_missed`, false here) and is made again once the pre-roll is done (`collect`) -
    /// the decoder in use seeking there instead would only take longer. Then notes where it is.
    fn take_preroll(&mut self, key: &str, t: f64, w: u32, h: u32) -> bool {
        let open = self.videos.get(key).is_some_and(|e| e.1.is_some());
        let reads_on = open && self.pos.get(key).is_some_and(|p| (0.0..=READ_ON).contains(&(t - p.0)));
        let at = |e: &(String, f64, Option<Opening>)| {
            e.0 == key && e.2.is_some() && (e.1 - 1e-3..=e.1 + READ_ON).contains(&t)
        };
        if let Some(e) = self.prerolls.iter_mut().find(|e| !reads_on && !self.exact && at(e)) {
            while !e.2.as_ref().is_some_and(|h| h.is_finished()) {
                match self.deadline {
                    Some(d) if Instant::now() >= d => {
                        (self.missed, self.prerolling) = (true, true);
                        return false;
                    }
                    Some(_) => std::thread::sleep(std::time::Duration::from_millis(1)),
                    None => break, // no deadline (a one-shot): `join` waits
                }
            }
            if let Some(v) = e.2.take().and_then(|h| h.join().ok()).flatten() {
                self.tick += 1;
                if let Some(old) = self.videos.insert(key.to_string(), (self.tick, Some(v))) {
                    std::thread::spawn(move || drop(old)); // closing a reader is not free either
                }
            }
        }
        self.pos.insert(key.to_string(), (t, w, h));
        true
    }
    /// The stills the timeline shows, most urgent first, each with its `StillUse`: all of them are
    /// decoded now, in the background, as far as the still budget goes (preview pools only: the
    /// source-cache budget, `set_source_cache_bytes`) - so that playing or scrubbing onto one finds
    /// it in RAM. A still that is open at another size than it now needs is decoded again; the old
    /// one stays in use until the new one is there.
    /// ponytail: 4 at a time (each is an ffmpeg.exe); a thread pool if a 500-photo timeline wants more.
    pub fn set_stills(&mut self, stills: Vec<(String, StillUse)>) {
        self.queue.clear();
        let budget = self.source_cache.budget;
        let held: usize = self.videos.values().map(|(_, v)| v.as_ref().map_or(0, |v| v.bytes())).sum();
        let mut room = budget.saturating_sub(held);
        for (path, (_, top)) in &stills {
            let open = self.videos.get(path).map(|(_, v)| v.as_ref().map(|v| v.size()));
            // failed opens stay failed; a decode in flight is taken as it comes
            if open == Some(None) || open == Some(Some(*top)) || self.warming.contains_key(path) || budget == 0 {
                continue;
            }
            let bytes = top.0 as usize * top.1 as usize * 16 / 3; // RGBA plus its halvings
            if bytes <= room {
                room -= bytes;
                self.queue.push_back(path.clone());
            }
        }
        self.stills = stills.into_iter().collect();
        self.collect();
    }
    /// Take in whatever finished opening and start what is queued. True when a source arrived - a
    /// frame that went without it (`take_missed`) can now be had whole.
    pub fn collect(&mut self) -> bool {
        let done: Vec<String> = self.warming.iter().filter(|(_, h)| h.is_finished()).map(|(p, _)| p.clone()).collect();
        for p in &done {
            let v = self.warming.remove(p).and_then(|h| h.join().ok()).flatten();
            self.tick += 1;
            self.videos.insert(p.clone(), (self.tick, v));
        }
        while self.warming.len() < 4 {
            let Some(p) = self.queue.pop_front() else { break };
            if !self.warming.contains_key(&p) {
                self.open_on_thread(p, None);
            }
        }
        // (one done, or none left waiting: never busy for good on a pre-roll that went away)
        let fin = |e: &(String, f64, Option<Opening>), d: bool| e.2.as_ref().is_some_and(|h| h.is_finished() == d);
        let rolled = self.prerolling
            && (self.prerolls.iter().any(|e| fin(e, true)) || !self.prerolls.iter().any(|e| fin(e, false)));
        self.prerolling &= !rolled;
        std::mem::take(&mut self.arrived) || !done.is_empty() || rolled
    }
    /// Something is opening or waiting to: `collect` has work coming.
    pub fn busy(&self) -> bool {
        !self.warming.is_empty() || !self.queue.is_empty() || self.prerolling
    }
    /// See `deadline`. The render thread sets it around each preview frame and clears it again.
    pub fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.deadline = deadline;
    }
    /// Did a frame since the last call go without a source that was not open in time?
    pub fn take_missed(&mut self) -> bool {
        std::mem::take(&mut self.missed)
    }
    /// Swap the proxy map. Returns the SOURCE paths whose mapping actually changed (added, removed
    /// or re-pointed), and drops only THEIR decoders and cached frames - a proxy finishing for one
    /// file must not cost every other file its warm decoder. Audio decoders are untouched: audio
    /// always reads the originals (see `proxies` above).
    pub fn set_proxies(&mut self, map: HashMap<String, String>) -> Vec<String> {
        if map == self.proxies {
            return Vec::new();
        }
        let changed: Vec<String> = self
            .proxies
            .keys()
            .chain(map.keys())
            .filter(|k| self.proxies.get(*k) != map.get(*k))
            .cloned()
            .collect::<std::collections::HashSet<_>>()
            .into_iter()
            .collect();
        for src in &changed {
            // the pool is keyed by RESOLVED path: the source itself, its old proxy, or its new one
            // may each hold a live decoder (ASCII-case-insensitive, like Project::asset_by_path)
            let mut victims: Vec<String> = vec![src.clone()];
            victims.extend(self.proxies.get(src).cloned());
            victims.extend(map.get(src).cloned());
            self.videos.retain(|k, _| !victims.iter().any(|v| v.eq_ignore_ascii_case(k)));
            self.warming.retain(|k, _| !victims.iter().any(|v| v.eq_ignore_ascii_case(k)));
            self.prerolls.retain(|e| !victims.iter().any(|v| v.eq_ignore_ascii_case(&e.0)));
            self.source_cache.evict_path(src);
        }
        self.proxies = map;
        changed
    }
    /// Byte budget for the decoded-source-frame cache (0 = off, the default for every pool except
    /// the preview render thread's).
    pub fn set_source_cache_bytes(&mut self, bytes: usize) {
        self.source_cache.budget = bytes;
        if bytes == 0 {
            self.source_cache.clear();
        } else {
            while self.source_cache.bytes > bytes && self.source_cache.evict_lru() {}
        }
    }
    /// Decode a frame (always RGBA) through the source-frame cache: a hit is one copy instead of
    /// a seek / ffmpeg respawn. Same contract as `VideoSource::frame_at` (`out` untouched on `false`).
    pub fn frame_at(&mut self, path: &str, t: f64, w: u32, h: u32, out: &mut Frame) -> bool {
        if self.source_cache.budget > 0 {
            // the decode is kept by the cache as it is and `out` gets the one copy (made RGBA)
            let Some(f) = self.frame_arc(path, t, w, h, &mut Vec::new()) else { return false };
            out.copy_from(&f);
            out.make_rgba();
            return true;
        }
        if !self.take_preroll(&self.resolved(path), t, w, h) {
            return false;
        }
        let Some(dec) = self.video(path) else { return false };
        if let Some(f) = dec.still(w, h) {
            out.copy_from(&f); // kept by the decoder itself
            return true;
        }
        dec.frame_at(t, w, h, out)
    }
    /// `frame_at` that hands out the frame itself, no copy: a cache hit is the cache's own `Arc`,
    /// a decode goes into a buffer from `spare` (or the cache's recycled ones) and is cached as it
    /// is. A still is the same pixels at the same address on every frame, a replayed video frame
    /// too, so neither costs a copy here or a texture upload in `engine::gpu` (which re-uploads a
    /// layer only when its pointer/pts change). The frame may be `Frame::bgrx` (MF video): a CPU
    /// reader goes through `Frame::to_rgba`.
    pub fn frame_arc(&mut self, path: &str, t: f64, w: u32, h: u32, spare: &mut Vec<Frame>) -> Option<Arc<Frame>> {
        let us = SourceCache::us(t);
        if let Some(f) = self.cached(path, t, w, h) {
            return Some(f);
        }
        if spare.is_empty() {
            spare.extend(self.source_cache.free.pop());
        }
        if !self.take_preroll(&self.resolved(path), t, w, h) {
            return None;
        }
        let dec = self.video(path)?;
        if let Some(f) = dec.still(w, h) {
            return Some(f); // kept by the decoder itself: nothing to cache
        }
        let still = dec.is_still();
        let f = dec.frame_shared(t, w, h, spare)?;
        self.source_cache.insert(path, if still { SourceCache::STILL_T } else { us }, w, h, f.clone());
        Some(f)
    }
    /// The source cache's frame for this request, if it holds one (nothing is decoded or opened).
    pub fn cached(&mut self, path: &str, t: f64, w: u32, h: u32) -> Option<Arc<Frame>> {
        if self.exact {
            return None; // cached frames were decoded for the preview: its size, maybe its proxy
        }
        self.source_cache.get(path, SourceCache::us(t), w, h)
    }
    /// ws:time-remap: the cached frame of `path` at this size nearest to `t`, if one lies within `tol`
    /// seconds - what a remapped clip running backwards shows instead of seeking back through a GOP
    /// (the forward pass just decoded these frames). Never in an exact (export) pool.
    pub fn cached_near(&mut self, path: &str, t: f64, w: u32, h: u32, tol: f64) -> Option<Arc<Frame>> {
        if self.exact || self.source_cache.budget == 0 {
            return None;
        }
        let us = SourceCache::us(t);
        let tol = SourceCache::us(tol);
        let m = self.source_cache.map.get(path)?;
        let (_, f) = m
            .iter()
            .filter(|((k, kw, kh), _)| *kw == w && *kh == h && (*k - us).abs() <= tol)
            .min_by_key(|((k, ..), _)| (*k - us).abs())?;
        Some(f.1.clone())
    }
    /// The file a source is decoded from: its proxy in a preview pool, unless `exact` is on.
    fn resolved(&self, path: &str) -> String {
        match self.proxies.get(path) {
            // ws:parity-io: a proxy was built without the source's rotation / range override
            Some(p) if !self.exact && io_override::get(path).is_none() => p.clone(),
            _ => path.to_string(),
        }
    }
    /// Turn exact one-shot decoding on or off (see the `exact` field). Decoders opened meanwhile
    /// pick the flag up in `video`.
    pub fn set_exact(&mut self, on: bool) {
        self.exact = on;
        for (_, v) in self.videos.values_mut() {
            if let Some(v) = v {
                v.set_exact(on);
            }
        }
    }
    /// `frame_arc` for several `(path, t, w, h)` requests at once, results in the same order. Cache
    /// hits are taken here; the misses decode side by side, one thread per decoder - the requests
    /// of one source run in the order given on its thread, so it reads forward - the first decoder
    /// on the calling thread, and no thread at all when there is only one. Opening (and the
    /// `deadline` / `take_missed` rules) is `video`'s, as for `frame_arc`.
    /// ponytail: a spawn per layer per frame; persistent workers if spawn cost shows in the HUD.
    pub fn frames_arc(&mut self, jobs: &[(&str, f64, u32, u32)], spare: &mut Vec<Frame>) -> Vec<Option<Arc<Frame>>> {
        let mut out: Vec<Option<Arc<Frame>>> =
            jobs.iter().map(|&(p, t, w, h)| self.cached(p, t, w, h)).collect();
        // (resolved path, its decoder - taken out of the pool while it works -, the requests it serves)
        let mut groups: Vec<(String, Box<dyn VideoSource>, Vec<usize>)> = Vec::new();
        for (i, &(p, ..)) in jobs.iter().enumerate() {
            if out[i].is_some() {
                continue;
            }
            let key = self.resolved(p);
            if let Some(g) = groups.iter_mut().find(|g| g.0 == key) {
                g.2.push(i);
                self.pos.insert(key, (jobs[i].1, jobs[i].2, jobs[i].3));
                continue;
            }
            if !self.take_preroll(&key, jobs[i].1, jobs[i].2, jobs[i].3) {
                continue;
            }
            // (`video` never evicts a taken decoder: its slot reads as empty until it is put back)
            if self.video(p).is_none() {
                continue;
            }
            let Some(dec) = self.videos.get_mut(&key).and_then(|e| e.1.take()) else { continue };
            groups.push((key, dec, vec![i]));
        }
        // a buffer per request for every thread, from the caller's spares or the cache's recycled ones
        let mut spares: Vec<Vec<Frame>> = Vec::with_capacity(groups.len());
        for g in &groups {
            let mut s = Vec::new();
            for _ in &g.2 {
                s.extend(spare.pop().or_else(|| self.source_cache.free.pop()));
            }
            spares.push(s);
        }
        // (request, frame, its source-cache time key - None for a still the decoder keeps itself)
        type Done = Vec<(usize, Arc<Frame>, Option<i64>)>;
        let gpu = self.gpu_frames;
        let run = &|dec: &mut Box<dyn VideoSource>, idx: &[usize], spare: &mut Vec<Frame>| -> Done {
            let mut done = Vec::new();
            for &i in idx {
                let (_, t, w, h) = jobs[i];
                if let Some(f) = dec.still(w, h) {
                    done.push((i, f, None));
                    continue;
                }
                // ws:perf-window: per-source decode cost
                let t0 = std::time::Instant::now();
                // a GPU frame stays out of the source cache: its CPU readers would pay a readback
                // ponytail: so a scrub back re-decodes zero-copy sources; cache them (VRAM-budgeted) if that shows
                if let Some(f) = gpu.then(|| dec.frame_gpu(t, w, h)).flatten() {
                    crate::perf::source_decode(jobs[i].0, t0.elapsed().as_micros() as u64, true);
                    done.push((i, f, None));
                    continue;
                }
                let key = if dec.is_still() { SourceCache::STILL_T } else { SourceCache::us(t) };
                if let Some(f) = dec.frame_shared(t, w, h, spare) {
                    crate::perf::source_decode(jobs[i].0, t0.elapsed().as_micros() as u64, false);
                    done.push((i, f, Some(key)));
                }
            }
            done
        };
        let prio = bg::priority(); // the helpers decode at the caller's priority
        let results: Vec<Done> = std::thread::scope(|s| {
            let mut work = groups.iter_mut().zip(spares.iter_mut());
            let first = work.next();
            let handles: Vec<_> = work
                .map(|((_, dec, idx), sp)| {
                    s.spawn(move || {
                        bg::inherit(prio);
                        mf::init_thread(); // MF readers live in the multithreaded apartment
                        run(dec, &idx[..], sp)
                    })
                })
                .collect();
            let mut res: Vec<Done> = Vec::with_capacity(handles.len() + 1);
            if let Some(((_, dec, idx), sp)) = first {
                res.push(run(dec, &idx[..], sp));
            }
            for h in handles {
                // a panicking decoder panics the caller, as it would have decoding there itself
                res.push(h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)));
            }
            res
        });
        for (key, dec, _) in groups {
            if let Some(e) = self.videos.get_mut(&key) {
                e.1 = Some(dec);
            }
        }
        for (i, f, key) in results.into_iter().flatten() {
            if let Some(k) = key {
                let (p, _, w, h) = jobs[i];
                self.source_cache.insert(p, k, w, h, f.clone());
            }
            out[i] = Some(f);
        }
        spare.extend(spares.into_iter().flatten());
        out
    }
    pub fn set_backend(&mut self, b: Backend) {
        if b != self.backend {
            self.backend = b;
            self.clear();
        }
    }
    pub fn video(&mut self, path: &str) -> Option<&mut (dyn VideoSource + 'static)> {
        // preview pools decode the proxy when one exists (export pools carry an empty map)
        let path = self.resolved(path);
        let path = path.as_str();
        if let (Some(deadline), false) = (self.deadline, self.videos.contains_key(path)) {
            // opening is the slow part (a 9 MP still: half a second of ffmpeg.exe): it happens on a
            // thread of its own, and past the deadline the frame is made without this source
            if !self.warming.contains_key(path) && self.warming.len() < 8 {
                self.open_on_thread(path.to_string(), None);
            }
            while !self.warming.get(path).is_some_and(|h| h.is_finished()) {
                if Instant::now() >= deadline {
                    self.missed = true;
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        let (b, gpu) = (self.backend, self.gpu_frames);
        self.tick += 1;
        let tick = self.tick;
        let (warming, stills, arrived) = (&mut self.warming, &self.stills, &mut self.arrived);
        let e = self.videos.entry(path.to_string()).or_insert_with(|| {
            let v = match warming.remove(path) {
                Some(opening) => {
                    *arrived = true;
                    opening.join().ok().flatten()
                }
                None => open_known(path, b, stills.get(path).copied(), gpu).ok(),
            };
            (tick, v)
        });
        e.0 = tick;
        if self.exact {
            if let Some(v) = e.1.as_mut() {
                v.set_exact(true);
            }
        }
        if e.1.is_some() {
            // Stills that keep their pixels are budgeted by those (a preview pool, which has a
            // budget and decodes every still of the timeline ahead of time); everything else by
            // count - a live MF reader or ffmpeg.exe child each.
            let budget = self.source_cache.budget;
            let held = |v: &Option<Box<dyn VideoSource>>| v.as_ref().map_or(0, |v| v.bytes());
            let lru = |videos: &HashMap<String, (u64, Option<Box<dyn VideoSource>>)>, still: bool| {
                videos
                    .iter()
                    .filter(|(p, (_, v))| v.is_some() && p.as_str() != path && (budget > 0 && held(v) > 0) == still)
                    .min_by_key(|(_, (t, _))| *t)
                    .map(|(p, _)| p.clone())
            };
            let counted = self.videos.values().filter(|(_, v)| v.is_some() && (budget == 0 || held(v) == 0)).count();
            if counted > POOL_VIDEOS {
                if let Some(p) = lru(&self.videos, false) {
                    self.videos.remove(&p);
                }
            }
            while budget > 0 && self.videos.values().map(|(_, v)| held(v)).sum::<usize>() > budget {
                let Some(p) = lru(&self.videos, true) else { break };
                self.videos.remove(&p);
            }
        }
        self.videos.get_mut(path).and_then(|(_, v)| v.as_deref_mut())
    }
    /// `voice` tells apart readers of one stream that play at the same moment (the mixer numbers the
    /// clips of a block): each reads on sequentially through a decoder of its own. Sharing one, two
    /// overlapping clips of a file made it seek twice per block.
    pub fn audio(&mut self, path: &str, stream: usize, voice: usize) -> Option<&mut (dyn AudioSource + 'static)> {
        let b = self.backend;
        self.tick += 1;
        let tick = self.tick;
        let key = (path.to_string(), stream, voice);
        let e = self.audios.entry(key.clone()).or_insert_with(|| (tick, open_audio(path, stream, b).ok()));
        e.0 = tick;
        let hit = e.1.is_some();
        if hit && self.audios.values().filter(|(_, v)| v.is_some()).count() > POOL_AUDIOS {
            let evict = self
                .audios
                .iter()
                .filter(|(k, (_, v))| v.is_some() && **k != key)
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| k.clone());
            if let Some(k) = evict {
                self.audios.remove(&k);
            }
        }
        self.audios.get_mut(&key).and_then(|(_, v)| v.as_deref_mut())
    }
    /// Inject a ready-made source (tests / synthetic media).
    #[cfg(test)]
    pub fn insert_video(&mut self, path: &str, v: Box<dyn VideoSource>) {
        self.videos.insert(path.to_string(), (self.tick, Some(v)));
    }
    #[cfg(test)]
    pub fn insert_audio(&mut self, path: &str, stream: usize, a: Box<dyn AudioSource>) {
        self.insert_audio_voice(path, stream, 0, a);
    }
    #[cfg(test)]
    pub fn insert_audio_voice(&mut self, path: &str, stream: usize, voice: usize, a: Box<dyn AudioSource>) {
        self.audios.insert((path.to_string(), stream, voice), (self.tick, Some(a)));
    }
    /// Drop every decoder (releases file handles - required before overwriting a source file). Also
    /// forgets failed opens, so they are retried next time.
    pub fn clear(&mut self) {
        self.videos.clear();
        self.warming.clear(); // detached: each finishes its open and drops the result
        self.prerolls.clear();
        self.pos.clear();
        self.prerolling = false;
        self.queue.clear();
        self.audios.clear();
        self.source_cache.clear(); // a caller may be about to overwrite a source file
    }
    /// Test-only: a source whose opening is under way on `opening`.
    #[cfg(test)]
    pub fn insert_opening(&mut self, path: &str, opening: std::thread::JoinHandle<Option<Box<dyn VideoSource>>>) {
        self.warming.insert(path.to_string(), opening);
    }
    /// Test-only: a second decoder for `path` pre-rolled to `at` on `opening`.
    #[cfg(test)]
    pub fn insert_preroll(&mut self, path: &str, at: f64, opening: Opening) {
        self.prerolls.push((path.to_string(), at, Some(opening)));
    }
    /// Test-only: is a live decoder open for exactly this (resolved) path?
    #[cfg(test)]
    pub fn has_video(&self, path: &str) -> bool {
        self.videos.get(path).is_some_and(|(_, v)| v.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Counts real decodes, so a cache hit is provable as "no new call".
    struct Counting(Arc<AtomicUsize>);
    impl VideoSource for Counting {
        fn size(&self) -> (u32, u32) {
            (32, 32)
        }
        fn frame_at(&mut self, t: f64, w: u32, h: u32, out: &mut Frame) -> bool {
            self.0.fetch_add(1, Ordering::SeqCst);
            out.resize(w, h);
            out.pts = t;
            true
        }
    }
    struct Silence;
    impl AudioSource for Silence {
        fn duration(&self) -> f64 {
            1.0
        }
        fn read_at(&mut self, _t: f64, out: &mut [f32]) {
            out.fill(0.0);
        }
    }
    fn fake(c: &Arc<AtomicUsize>) -> Box<dyn VideoSource> {
        Box::new(Counting(c.clone()))
    }

    /// `set_proxies` reports exactly the changed sources and drops only their decoders - audio and
    /// unrelated video decoders survive a proxy landing for some other file.
    #[test]
    fn set_proxies_returns_changed_and_drops_targeted() {
        let c = Arc::new(AtomicUsize::new(0));
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        pool.insert_video("C:\\a.mp4", fake(&c));
        pool.insert_video("C:\\b.mp4", fake(&c));
        pool.insert_audio("C:\\a.mp4", 0, Box::new(Silence));

        let mut m = HashMap::new();
        m.insert("C:\\a.mp4".to_string(), "C:\\a-proxy.mp4".to_string());
        assert_eq!(pool.set_proxies(m.clone()), vec!["C:\\a.mp4".to_string()]);
        assert!(!pool.has_video("C:\\a.mp4"), "the remapped source's decoder is dropped");
        assert!(pool.has_video("C:\\b.mp4"), "an unrelated decoder survives");
        assert!(pool.audios.contains_key(&("C:\\a.mp4".to_string(), 0, 0)), "audio always reads originals");
        assert!(pool.set_proxies(m).is_empty(), "an identical map changes nothing");

        // re-pointing drops the source, its OLD proxy and its NEW proxy (all possible pool keys)
        pool.insert_video("C:\\a-proxy.mp4", fake(&c));
        pool.insert_video("C:\\a-proxy2.mp4", fake(&c));
        let mut m2 = HashMap::new();
        m2.insert("C:\\a.mp4".to_string(), "C:\\a-proxy2.mp4".to_string());
        assert_eq!(pool.set_proxies(m2), vec!["C:\\a.mp4".to_string()]);
        assert!(!pool.has_video("C:\\a-proxy.mp4") && !pool.has_video("C:\\a-proxy2.mp4"));
        assert!(pool.has_video("C:\\b.mp4"));
    }

    /// The decoded-source-frame cache: identical requests hit (no second decode), budget 0 disables,
    /// LRU eviction works, and a proxy change for the source drops its entries.
    #[test]
    fn source_frame_cache_hits_evicts_and_invalidates() {
        let c = Arc::new(AtomicUsize::new(0));
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        pool.insert_video("C:\\v.mp4", fake(&c));
        let mut out = Frame::default();

        // budget 0 (the default): every request decodes - export/thumb pools stay untouched
        assert!(pool.frame_at("C:\\v.mp4", 1.0, 8, 8, &mut out));
        assert!(pool.frame_at("C:\\v.mp4", 1.0, 8, 8, &mut out));
        assert_eq!(c.load(Ordering::SeqCst), 2, "disabled cache never intercepts");

        pool.set_source_cache_bytes(10 << 20);
        assert!(pool.frame_at("C:\\v.mp4", 1.0, 8, 8, &mut out));
        assert!(pool.frame_at("C:\\v.mp4", 1.0, 8, 8, &mut out));
        assert_eq!(c.load(Ordering::SeqCst), 3, "bit-identical (t, w, h) replay is a hit");
        assert_eq!((out.width, out.height, out.pts), (8, 8, 1.0), "the hit fills out like a decode");
        assert!(pool.frame_at("C:\\v.mp4", 2.0, 8, 8, &mut out));
        assert_eq!(c.load(Ordering::SeqCst), 4, "a new time decodes");

        // an 8x8 RGBA frame is 256 bytes: budget 600 holds two - the third insert evicts the LRU
        pool.set_source_cache_bytes(600);
        for t in [1.0, 2.0, 3.0] {
            pool.frame_at("C:\\v.mp4", t, 8, 8, &mut out);
        }
        let before = c.load(Ordering::SeqCst);
        pool.frame_at("C:\\v.mp4", 1.0, 8, 8, &mut out); // oldest: evicted, decodes again
        assert_eq!(c.load(Ordering::SeqCst), before + 1, "LRU under budget evicted the oldest");
        pool.frame_at("C:\\v.mp4", 3.0, 8, 8, &mut out);

        // a proxy landing for the source invalidates its cached frames (content changed)
        let n = c.load(Ordering::SeqCst);
        let mut m = HashMap::new();
        m.insert("C:\\v.mp4".to_string(), "C:\\v-proxy.mp4".to_string());
        pool.set_proxies(m);
        pool.insert_video("C:\\v-proxy.mp4", fake(&c));
        pool.frame_at("C:\\v.mp4", 3.0, 8, 8, &mut out);
        assert_eq!(c.load(Ordering::SeqCst), n + 1, "no stale pre-proxy pixels served after the swap");
    }

    /// A still is one cache entry per size whatever the time, and `frame_arc` hands that entry out:
    /// the same `Arc` on every frame (no copy, and `engine::gpu` skips the upload). Without a cache
    /// (export pools) nothing is shared and nothing changes.
    #[test]
    fn a_still_is_one_shared_frame_at_every_time() {
        struct Still(Arc<AtomicUsize>);
        impl VideoSource for Still {
            fn size(&self) -> (u32, u32) {
                (32, 32)
            }
            fn is_still(&self) -> bool {
                true
            }
            fn frame_at(&mut self, _t: f64, w: u32, h: u32, out: &mut Frame) -> bool {
                self.0.fetch_add(1, Ordering::SeqCst);
                out.resize(w, h);
                true
            }
        }
        let c = Arc::new(AtomicUsize::new(0));
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        pool.insert_video("C:\\s.png", Box::new(Still(c.clone())));
        let mut spare = Vec::new();
        let a = pool.frame_arc("C:\\s.png", 0.1, 8, 8, &mut spare).unwrap();
        let b = pool.frame_arc("C:\\s.png", 0.2, 8, 8, &mut spare).unwrap();
        assert!(!Arc::ptr_eq(&a, &b), "no cache: every call is its own decode");
        assert_eq!(c.load(Ordering::SeqCst), 2);

        pool.set_source_cache_bytes(1 << 20);
        let first = pool.frame_arc("C:\\s.png", 0.3, 8, 8, &mut spare).unwrap();
        let a = pool.frame_arc("C:\\s.png", 0.4, 8, 8, &mut spare).unwrap();
        let b = pool.frame_arc("C:\\s.png", 9.0, 8, 8, &mut spare).unwrap();
        assert!(Arc::ptr_eq(&a, &b), "one frame for every time");
        assert!(Arc::ptr_eq(&first, &a), "the decode that filled the cache is the frame it hands out: no copy");
        assert_eq!(c.load(Ordering::SeqCst), 3, "decoded once");
        // the CPU compositor's copying path reads the same entry
        let mut out = Frame::default();
        assert!(pool.frame_at("C:\\s.png", 5.0, 8, 8, &mut out));
        assert_eq!(c.load(Ordering::SeqCst), 3);
        // another size is another entry
        let d = pool.frame_arc("C:\\s.png", 0.4, 4, 4, &mut spare).unwrap();
        assert_eq!((d.width, c.load(Ordering::SeqCst)), (4, 4));
    }

    /// `warm` opens in the background and `video` collects the result - no second open.
    #[test]
    fn warm_opens_in_the_background_and_video_picks_it_up() {
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        pool.warm("C:\\no-such-file.mp4", None);
        assert!(pool.warming.contains_key("C:\\no-such-file.mp4"));
        pool.warm("C:\\no-such-file.mp4", None); // already opening: nothing more
        assert_eq!(pool.warming.len(), 1);
        assert!(pool.video("C:\\no-such-file.mp4").is_none(), "a failed open is still a failed open");
        assert!(pool.warming.is_empty() && pool.videos.contains_key("C:\\no-such-file.mp4"));
        pool.warm("C:\\no-such-file.mp4", None); // known (failed) already: not retried behind the pool's back
        assert!(pool.warming.is_empty());
    }

    fn opening_after(ms: u64, c: &Arc<AtomicUsize>) -> std::thread::JoinHandle<Option<Box<dyn VideoSource>>> {
        let c = c.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            Some(fake(&c))
        })
    }

    /// With a deadline (the preview) `video` gives up on a source that is still opening and says
    /// so; `collect` takes it in when it is there. Without one (export) it waits, as it always did.
    #[test]
    fn video_waits_for_an_opening_source_only_until_the_deadline() {
        use std::time::Duration;
        let c = Arc::new(AtomicUsize::new(0));
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        pool.insert_opening("C:\\slow.png", opening_after(300, &c));
        let start = Instant::now();
        pool.set_deadline(Some(start + Duration::from_millis(20)));
        assert!(pool.video("C:\\slow.png").is_none());
        assert!(start.elapsed() < Duration::from_millis(200), "waited {:?}", start.elapsed());
        assert!(pool.take_missed() && !pool.take_missed() && pool.busy());
        while !pool.collect() {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
        pool.set_deadline(Some(Instant::now()));
        assert!(pool.video("C:\\slow.png").is_some() && !pool.take_missed() && !pool.busy());

        pool.set_deadline(None);
        pool.insert_opening("C:\\slow2.png", opening_after(100, &c));
        assert!(pool.video("C:\\slow2.png").is_some(), "no deadline: the open is waited for");
        // taken in by `video` itself, it still counts as arrived: frames that missed it are redone
        assert!(pool.collect() && !pool.collect());
    }

    /// `set_stills` decodes the timeline's stills ahead of use, each at the size it is shown at
    /// and below - and again when that size changes, the old one staying in use meanwhile.
    #[test]
    fn set_stills_decodes_ahead_at_the_size_shown() {
        let png = ffpipe::tests::test_png(); // 64x48
        let settle = |pool: &mut DecoderPool| {
            let start = Instant::now();
            while pool.busy() {
                pool.collect();
                assert!(start.elapsed() < std::time::Duration::from_secs(20));
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        pool.set_stills(vec![(png.clone(), ((64, 48), (32, 24)))]);
        assert!(!pool.busy(), "a pool without a budget (export) decodes nothing ahead");
        pool.set_source_cache_bytes(1000);
        pool.set_stills(vec![(png.clone(), ((64, 48), (32, 24)))]);
        assert!(!pool.busy(), "nor is a still that does not fit the budget");

        pool.set_source_cache_bytes(1 << 20);
        pool.set_stills(vec![(png.clone(), ((64, 48), (32, 24)))]);
        assert!(pool.busy());
        settle(&mut pool);
        pool.set_deadline(Some(Instant::now())); // open already: nothing to wait for
        assert_eq!(pool.video(&png).map(|v| v.size()), Some((32, 24)));
        let mut spare = Vec::new();
        let a = pool.frame_arc(&png, 0.0, 16, 12, &mut spare).unwrap();
        let b = pool.frame_arc(&png, 3.0, 16, 12, &mut spare).unwrap();
        assert!(Arc::ptr_eq(&a, &b) && !pool.take_missed(), "the decoder's own frame, every time");
        assert!(a.rgba[2] > 200 && a.rgba[0] < 60, "blue: {:?}", &a.rgba[..4]);

        pool.set_stills(vec![(png.clone(), ((64, 48), (32, 24)))]);
        assert!(!pool.busy(), "open at the right size: nothing to do");
        pool.set_stills(vec![(png.clone(), ((64, 48), (64, 48)))]);
        assert!(pool.busy() && pool.has_video(&png), "shown larger: decoded again, the old one still in use");
        settle(&mut pool);
        assert_eq!(pool.video(&png).map(|v| v.size()), Some((64, 48)));
    }

    /// Stills that hold their pixels are evicted by the bytes they hold, not by the decoder count
    /// (a timeline has more than 16 photos) - on a pool with a budget; elsewhere by count as before.
    #[test]
    fn stills_are_budgeted_by_bytes_on_a_preview_pool() {
        struct Held(usize);
        impl VideoSource for Held {
            fn size(&self) -> (u32, u32) {
                (1, 1)
            }
            fn frame_at(&mut self, _t: f64, _w: u32, _h: u32, _out: &mut Frame) -> bool {
                true
            }
            fn bytes(&self) -> usize {
                self.0
            }
        }
        let path = |i: usize| format!("C:\\s{i}.png");
        let live = |pool: &DecoderPool, n: usize| (0..n).filter(|i| pool.has_video(&path(*i))).count();
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        for i in 0..20 {
            pool.insert_video(&path(i), Box::new(Held(100)));
        }
        pool.video(&path(0));
        assert_eq!(live(&pool, 20), 19, "no budget: one over the count goes on every use");

        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        pool.set_source_cache_bytes(2000);
        for i in 0..20 {
            pool.insert_video(&path(i), Box::new(Held(100)));
            pool.video(&path(i));
        }
        assert_eq!(live(&pool, 20), 20, "2000 bytes of stills fit, however many they are");
        pool.insert_video(&path(20), Box::new(Held(250)));
        pool.video(&path(20));
        assert_eq!(live(&pool, 21), 18, "250 more bytes: the three least recently used go");
        assert!(!pool.has_video(&path(0)) && !pool.has_video(&path(2)) && pool.has_video(&path(3)));
    }

    /// ws:parity-color-pipeline: a deep (16-bit) frame reads as RGBA8 for every CPU reader.
    #[test]
    fn deep_frames_narrow_for_cpu_readers() {
        let px16 = |v: [u16; 4]| v.iter().flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>();
        let mut rgba = px16([0, 257, 0x8080, 0xffff]);
        rgba.extend(px16([128, 383, 65535 - 129, 1000]));
        let f = Frame { width: 2, height: 1, rgba, deep: true, ..Frame::default() };
        let want = [0u8, 1, 128, 255, 0, 1, 254, 4];
        assert_eq!(f.to_rgba().rgba, want);
        assert!(!f.to_rgba().deep && f.deep);
        let mut c = Frame::default();
        c.copy_from(&f);
        assert_eq!((c.rgba.as_slice(), c.deep), (&want[..], false));
        let mut m = f.clone();
        m.make_rgba();
        assert_eq!((m.rgba.as_slice(), m.deep), (&want[..], false));
        // a recycled deep buffer resized for an 8-bit writer is RGBA8-sized again
        let mut r = f.clone();
        r.resize(2, 1);
        assert_eq!((r.rgba.len(), r.deep), (8, false));
        let mut r = f;
        r.resize_for_overwrite(2, 1);
        assert_eq!((r.rgba.len(), r.deep), (8, false));
    }

    /// A BGRX frame reads as RGBA through `to_rgba` / `make_rgba`; an RGBA one is not copied.
    #[test]
    fn bgrx_frames_convert_to_rgba() {
        let mut f = Frame { width: 2, height: 1, pts: 0.5, rgba: vec![1, 2, 3, 0, 4, 5, 6, 9], bgrx: true, gpu: None, deep: false };
        assert_eq!(f.to_rgba().rgba, [3, 2, 1, 255, 6, 5, 4, 255]);
        assert!(!f.to_rgba().bgrx && f.bgrx, "to_rgba leaves the frame itself alone");
        f.make_rgba();
        assert_eq!((f.rgba.as_slice(), f.bgrx), (&[3u8, 2, 1, 255, 6, 5, 4, 255][..], false));
        f.make_rgba(); // RGBA already: untouched
        assert_eq!(f.rgba[0], 3);
        assert!(matches!(f.to_rgba(), std::borrow::Cow::Borrowed(_)));
        // the copying pool path hands a CPU reader RGBA whatever the decoder kept
        struct Bgrx;
        impl VideoSource for Bgrx {
            fn size(&self) -> (u32, u32) {
                (1, 1)
            }
            fn frame_at(&mut self, _t: f64, _w: u32, _h: u32, _out: &mut Frame) -> bool {
                false
            }
            fn frame_shared(&mut self, _t: f64, _w: u32, _h: u32, _s: &mut Vec<Frame>) -> Option<Arc<Frame>> {
                Some(Arc::new(Frame { width: 1, height: 1, rgba: vec![10, 20, 30, 0], bgrx: true, ..Frame::default() }))
            }
        }
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        pool.set_source_cache_bytes(1 << 20);
        pool.insert_video("C:\\b.mp4", Box::new(Bgrx));
        assert!(pool.frame_arc("C:\\b.mp4", 0.0, 1, 1, &mut Vec::new()).unwrap().bgrx, "the GPU path keeps BGRX");
        let mut out = Frame::default();
        assert!(pool.frame_at("C:\\b.mp4", 0.0, 1, 1, &mut out));
        assert_eq!((out.rgba.as_slice(), out.bgrx), (&[30u8, 20, 10, 255][..], false));
    }

    /// #159: a pre-rolled decoder takes over the request it was seeked for - and only when the one
    /// in use would have to seek; `preroll` keeps one per clip coming up and lets go of the rest.
    #[test]
    fn a_preroll_takes_over_the_seek_it_was_made_for() {
        let (first, second) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        pool.insert_video("C:\\v.mp4", fake(&first));
        let mut spare = Vec::new();
        pool.frame_arc("C:\\v.mp4", 1.0, 8, 8, &mut spare);
        let ready = fake(&second);
        pool.insert_preroll("C:\\v.mp4", 105.0, std::thread::spawn(move || Some(ready)));
        pool.insert_preroll("C:\\v.mp4", 1.2, opening_after(0, &second));
        pool.frame_arc("C:\\v.mp4", 1.2, 8, 8, &mut spare); // reads on: the pre-roll there is not needed
        assert_eq!((first.load(Ordering::SeqCst), second.load(Ordering::SeqCst)), (2, 0));
        pool.frame_arc("C:\\v.mp4", 105.0, 8, 8, &mut spare); // a seek: the pre-roll takes it
        pool.frame_arc("C:\\v.mp4", 105.1, 8, 8, &mut spare);
        assert_eq!((first.load(Ordering::SeqCst), second.load(Ordering::SeqCst)), (2, 2));
        // the parallel path takes it over the same way
        pool.insert_preroll("C:\\v.mp4", 300.0, opening_after(0, &first));
        pool.frames_arc(&[("C:\\v.mp4", 300.0, 8, 8)], &mut spare);
        assert_eq!((first.load(Ordering::SeqCst), second.load(Ordering::SeqCst)), (3, 2));

        // `preroll`: one per clip coming up, none where the decoder in use already is, none for a
        // clip no longer coming up
        pool.prerolls.clear();
        pool.preroll(&[("C:\\v.mp4", 300.2), ("C:\\v.mp4", 50.0)]);
        assert_eq!(pool.prerolls.iter().map(|e| e.1).collect::<Vec<_>>(), [50.0]);
        pool.preroll(&[("C:\\v.mp4", 50.0)]);
        assert_eq!(pool.prerolls.len(), 1, "asked again: the same one");
        pool.preroll(&[]);
        assert!(pool.prerolls.is_empty(), "passed: let go");
    }

    /// A video frame decoded through `frame_arc` is the cached frame itself (no copy), a replay is
    /// that same `Arc`, and an evicted frame's buffer is reused by the next decode.
    #[test]
    fn frame_arc_caches_video_without_a_copy() {
        let c = Arc::new(AtomicUsize::new(0));
        let mut pool = DecoderPool::new(Backend::Ffmpeg);
        pool.insert_video("C:\\v.mp4", fake(&c));
        pool.set_source_cache_bytes(600); // two 8x8 frames
        let mut spare = Vec::new();
        let a = pool.frame_arc("C:\\v.mp4", 1.0, 8, 8, &mut spare).unwrap();
        let again = pool.frame_arc("C:\\v.mp4", 1.0, 8, 8, &mut spare);
        assert!(Arc::ptr_eq(&a, &again.unwrap()), "a replay is the cached frame itself");
        assert_eq!(c.load(Ordering::SeqCst), 1);
        let ptr = a.rgba.as_ptr();
        drop(a);
        pool.frame_arc("C:\\v.mp4", 2.0, 8, 8, &mut spare);
        let third = pool.frame_arc("C:\\v.mp4", 3.0, 8, 8, &mut spare).unwrap(); // evicts t=1
        assert_eq!(c.load(Ordering::SeqCst), 3);
        let fourth = pool.frame_arc("C:\\v.mp4", 4.0, 8, 8, &mut spare).unwrap(); // evicts t=2
        assert!(
            [third.rgba.as_ptr(), fourth.rgba.as_ptr()].contains(&ptr),
            "the evicted frame's buffer was decoded into again"
        );
    }
}
