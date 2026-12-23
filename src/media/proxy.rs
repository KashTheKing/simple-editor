//! Proxy media: background all-intra low-res transcodes of imported video, played instead of the
//! originals in the preview. Every proxy frame is a keyframe (`-g 1`), so seeks, reverse scrubs and
//! clip-boundary cold opens decode without reference chains - the reason big NLEs feel instant.
//! Proxies live in the cache dir, named by a hash of (source path, mtime, height): a re-exported
//! source gets a fresh proxy automatically and stale files are just never referenced again.
//! Export and full-quality one-shot renders never see proxies (their DecoderPools carry no map).
//!
//! A source with an alpha channel (a PNG/qtrle/ProRes 4444 `.mov` used as a wipe or overlay) gets a
//! STACKED proxy, named `<hash>-a.mp4`: H.264 has no alpha, so the frame is twice as tall - colour
//! (premultiplied) on top, the alpha plane as grey below - and `StackedAlpha` folds the two halves
//! back into one straight-alpha frame at decode. It stays an all-intra H.264 file Media Foundation
//! reads, so it seeks and plays like any other proxy (decoding the source itself, PNG frames through
//! an ffmpeg pipe, is ~36 ms a 1080p frame).
//! ponytail: a stacked proxy is twice the proxy height - past a 1080 setting that is taller than
//! Media Foundation's H.264 decoder takes, and the proxy plays through the ffmpeg pipe instead
//! (correct, slow). Cap the height of stacked proxies if anyone previews alpha footage that big.

use crate::engine::export::{self, Progress};
use crate::media::{ffpipe, Frame, VideoSource};
use std::collections::BTreeMap;
use std::io::BufRead;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The proxy build currently running: (source path, fraction 0..1). Owned entirely by the build job
/// (set on entry, fraction updated from ffmpeg progress, cleared by a drop guard so an error or
/// panic can never leave a stuck "building" badge). Read from UI leaf code - library rows, the
/// inspector's Asset block, the preview badge - which has no channel to `App` state; same shape as
/// `engine::import::is_probing`.
static BUILDING: Mutex<Option<(String, f32)>> = Mutex::new(None);
/// Source paths (lowercased) whose proxy is built and in use, as last pushed by `App::sync_proxies`
/// - pushed in the same breath as the player's proxy map, so badges and playback agree.
static READY: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Sources (lowercased path, modified time) whose build failed this session: not tried again until the file
/// changes or somebody asks (`retry`).
static FAILED: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());
/// There is no ffmpeg to build with, so nothing is waiting its turn (`App::sync_proxies`).
static NO_FFMPEG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// What the proxy pipeline is doing for one asset - drives the per-asset badges.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ProxyStatus {
    /// Not video, already at/below proxy height, zero-length, or proxies are off.
    NotNeeded,
    /// Eligible, waiting its turn (builds run one at a time).
    Queued,
    /// The transcode running right now (fraction 0..1).
    Building(f32),
    Ready,
    /// The build failed this session: the original plays.
    Failed,
}

pub fn failed(src: &str) -> bool {
    let failed = lock(&FAILED);
    !failed.is_empty() && failed.contains(&(src.to_ascii_lowercase(), mtime_secs(src)))
}

pub fn set_failed(src: &str) {
    let key = (src.to_ascii_lowercase(), mtime_secs(src));
    let mut failed = lock(&FAILED);
    if !failed.contains(&key) {
        failed.push(key);
    }
}

/// Asked for by hand (Regenerate proxy, a Proxy: choice): try `src` once more.
pub fn retry(src: &str) {
    lock(&FAILED).retain(|(s, _)| !s.eq_ignore_ascii_case(src));
}

pub fn no_ffmpeg() -> bool {
    NO_FFMPEG.load(std::sync::atomic::Ordering::Relaxed)
}

/// Returns true when it was not known yet.
pub fn set_no_ffmpeg(missing: bool) -> bool {
    !NO_FFMPEG.swap(missing, std::sync::atomic::Ordering::Relaxed) && missing
}

/// The build in flight, if any: (source path, fraction 0..1).
pub fn building() -> Option<(String, f32)> {
    lock(&BUILDING).clone()
}

/// `App::sync_proxies` publishes which sources currently play from a proxy (call sites: the normal
/// scan push and the regenerate path - both, or badges lie for up to one 2 s scan).
pub fn set_ready(sources: Vec<String>) {
    *lock(&READY) = sources.into_iter().map(|s| s.to_ascii_lowercase()).collect();
}

/// Per-asset proxy state. The eligibility gate mirrors `App::sync_proxies` verbatim so the badge
/// and the builder can't drift.
pub fn status(a: &crate::model::Asset, use_proxies: bool, _proxy_height: u32) -> ProxyStatus {
    if !use_proxies || a.kind != crate::model::ClipKind::Video || a.duration <= 0.0 || a.proxy == Some(false) {
        return ProxyStatus::NotNeeded;
    }
    // an existing proxy stays in use whatever the classification says; otherwise only a source that
    // is too expensive to decode (or has alpha, or was switched on by hand) gets one
    let ready = lock(&READY).iter().any(|r| r == &a.path.to_ascii_lowercase());
    if !ready && !wants(a) {
        return ProxyStatus::NotNeeded;
    }
    if let Some((p, f)) = lock(&BUILDING).as_ref() {
        if p.eq_ignore_ascii_case(&a.path) {
            return ProxyStatus::Building(*f);
        }
    }
    if ready {
        return ProxyStatus::Ready;
    }
    if failed(&a.path) {
        return ProxyStatus::Failed;
    }
    if no_ffmpeg() {
        return ProxyStatus::NotNeeded; // nothing builds it: not "queued"
    }
    ProxyStatus::Queued
}

/// Clears the BUILDING badge when the job ends, however it ends (ok / ffmpeg error / panic).
struct BuildingGuard(String);
impl BuildingGuard {
    fn set(src: &str) -> Self {
        *lock(&BUILDING) = Some((src.to_string(), 0.0));
        BuildingGuard(src.to_string())
    }
}
impl Drop for BuildingGuard {
    fn drop(&mut self) {
        let mut b = lock(&BUILDING);
        if b.as_ref().is_some_and(|(p, _)| *p == self.0) {
            *b = None;
        }
    }
}

fn set_building_fraction(src: &str, f: f32) {
    if let Some((p, frac)) = lock(&BUILDING).as_mut() {
        if p == src {
            *frac = f;
        }
    }
}

pub fn dir() -> PathBuf {
    crate::settings::Settings::cache_dir().join("proxies")
}

/// The source's modified time (seconds), remembered for 2 s per path: the proxy scan asks it three or
/// four times per video asset per pass and the library once per row per frame - a stat each was most of
/// the UI thread on a 200-asset project. A file rewritten in place is seen within 2 s; a missing one
/// (0) is not remembered, so a file that has just been written (an HTML render) is seen at once.
fn mtime_secs(src: &str) -> u64 {
    static SEEN: Mutex<BTreeMap<String, (std::time::Instant, u64)>> = Mutex::new(BTreeMap::new());
    if let Some(&(at, m)) = lock(&SEEN).get(src) {
        if at.elapsed() < std::time::Duration::from_secs(2) {
            return m;
        }
    }
    let m = mtime_now(src);
    if m == 0 {
        return 0;
    }
    let mut seen = lock(&SEEN);
    if seen.len() > 4096 {
        seen.clear(); // ponytail: a project's worth of paths; an LRU if libraries ever get that big
    }
    seen.insert(src.to_string(), (std::time::Instant::now(), m));
    m
}

fn mtime_now(src: &str) -> u64 {
    std::fs::metadata(src)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Pixel formats that carry alpha. `pal8` counts: a palette may hold transparent entries (GIF,
/// qtrle), and guessing wrong only costs a taller proxy.
fn pix_fmt_has_alpha(pix_fmt: &str) -> bool {
    let p = pix_fmt.trim();
    p.starts_with("yuva")
        || p.starts_with("gbrap")
        || p.starts_with("ya")
        || p == "pal8"
        || ["rgba", "bgra", "argb", "abgr"].iter().any(|f| p.starts_with(f))
}

/// One ffprobe run: does the first video stream of `src` have an alpha channel?
fn probe_alpha(src: &str) -> bool {
    let Some(exe) = ffpipe::ffprobe_exe() else { return false };
    let args = ["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=pix_fmt", "-of", "csv=p=0"];
    let out = ffpipe::command(&exe).args(args).arg(src).stdin(Stdio::null()).output();
    out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).lines().any(pix_fmt_has_alpha))
}

/// Does `src` have an alpha channel? Probed once per (path, mtime) on a thread of its own - this is
/// asked from the UI thread's proxy scan, and an ffprobe run is ~50 ms a file: `None` until the
/// answer is in (the scan skips the asset and asks again 2 s later).
pub fn has_alpha(src: &str) -> Option<bool> {
    // containers that only hold codecs without alpha: no probe
    let ext = crate::media::ext(src);
    if matches!(ext.as_str(), "mp4" | "m4v" | "ts" | "mts" | "m2ts" | "mpg" | "mpeg" | "wmv" | "flv" | "3gp") {
        return Some(false);
    }
    static KNOWN: Mutex<BTreeMap<(String, u64), Option<bool>>> = Mutex::new(BTreeMap::new());
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let key = (src.to_ascii_lowercase(), mtime_secs(src));
    let mut known = lock(&KNOWN);
    if let Some(known) = known.get(&key) {
        return *known;
    }
    known.insert(key.clone(), None);
    drop(known);
    let src = src.to_string();
    std::thread::spawn(move || {
        let _one = lock(&ONE_AT_A_TIME); // a library of 200 clips must not be 200 ffprobe.exe at once
        let alpha = probe_alpha(&src);
        lock(&KNOWN).insert(key, Some(alpha));
    });
    None
}

// ---- ws:html-layer ----
/// Does `a` get a proxy at proxy height `h`? Video that out-sizes it, or video with alpha at ANY size:
/// decoding PNG frames through the ffmpeg pipe costs ~36 ms a 1080p frame and every backwards seek
/// restarts the pipe, so a small overlay (an HTML layer) needs its stacked proxy just as much. Not
/// yet a file still being probed for alpha (`None`): the next scan asks again.
pub fn eligible(a: &crate::model::Asset, _h: u32) -> bool {
    // ws:forum-preview: not before the frame-rate probe has answered - a VFR source's proxy is a
    // constant-rate one under its own name, and building the plain one first would be wasted work
    usable(a) && wants(a) && crate::media::playcheck::traits(&a.path).is_some()
}

/// Video that may play from a proxy: not a throw-away draft, not switched off, alpha probe answered.
/// An existing proxy of such a source is used even when `wants` no longer asks for a new one.
/// Never an HTML render's interim (draft / window) or a stacked render: those are already H.264, and a
/// plain proxy of a stacked file would show its alpha half as picture.
pub fn usable(a: &crate::model::Asset) -> bool {
    !crate::engine::html::is_interim(std::path::Path::new(&a.path))
        && !is_stacked(std::path::Path::new(&a.path))
        && a.kind == crate::model::ClipKind::Video
        && a.duration > 0.0
        && a.proxy != Some(false)
        && has_alpha(&a.path).is_some()
}

/// Should a proxy be BUILT for `a`: switched on by hand, alpha, too expensive to decode in real time, or
/// variable frame rate (ws:forum-preview: phone and screen recordings get a constant-rate proxy, so steps
/// and scrubs land on even frames).
fn wants(a: &crate::model::Asset) -> bool {
    a.proxy == Some(true) || has_alpha(&a.path) == Some(true) || needs_proxy(a) || crate::media::playcheck::is_vfr(&a.path)
}

/// Codecs Media Foundation decodes (in hardware where the GPU can); anything else goes through an
/// ffmpeg pipe, which cannot hold real time on big frames.
const MF_CODECS: [&str; 9] = ["h264", "hevc", "mpeg2video", "mpeg4", "vc1", "wmv3", "wmv2", "wmv1", "msmpeg4v3"];
/// Intra-only codecs: every frame is big, so decode cost tracks the file size, not the picture.
const INTRA_CODECS: [&str; 9] = ["png", "qtrle", "rawvideo", "prores", "dnxhd", "cfhd", "ffv1", "huffyuv", "utvideo"];
const MAX_PIXELS: u64 = 1920 * 1088;
const MAX_BITS_PER_SEC: f64 = 50e6;

/// Is decoding this too expensive for real time? Over 1080p, over ~50 Mbit/s, an intra-heavy codec, or a
/// codec Media Foundation cannot decode. A 1080p 10 Mbit OBS recording is none of these: no proxy.
pub fn decode_heavy(codec: &str, w: u32, h: u32, bits_per_sec: f64) -> bool {
    let codec = codec.to_ascii_lowercase();
    w as u64 * h as u64 > MAX_PIXELS
        || bits_per_sec > MAX_BITS_PER_SEC
        || INTRA_CODECS.contains(&codec.as_str())
        || (!codec.is_empty() && codec != "gif" && !MF_CODECS.contains(&codec.as_str()))
}

/// `decode_heavy` for a library asset (bit rate from file size over duration).
pub fn needs_proxy(a: &crate::model::Asset) -> bool {
    let bytes = file_len(&a.path);
    let bps = if a.duration > 0.0 { bytes as f64 * 8.0 / a.duration } else { 0.0 };
    decode_heavy(&a.codec, a.width, a.height, bps)
}

// ---- ws:page-switch-freeze ----
/// A source's size in bytes for `needs_proxy`'s bit rate, never read on the caller's thread: the
/// Inspector, the Library rows and the media sync ask every frame, and one `metadata` call on a busy or
/// sleeping disk took 30-90 ms (seconds on a spun-down drive) - the first frame of a page showing the
/// Inspector. Unknown (0, so only size and codec count) until one worker thread has stat'ed it; refreshed
/// in the background when older than 30 s.
fn file_len(path: &str) -> u64 {
    use std::sync::mpsc::{channel, Sender};
    use std::time::{Duration, Instant};
    static SIZES: Mutex<BTreeMap<String, (Instant, u64)>> = Mutex::new(BTreeMap::new());
    static WORKER: std::sync::OnceLock<Mutex<Sender<String>>> = std::sync::OnceLock::new();
    let ask = |p: &str| {
        let tx = WORKER.get_or_init(|| {
            let (tx, rx) = channel::<String>();
            let _ = std::thread::Builder::new().name("proxy-stat".into()).spawn(move || {
                for p in rx {
                    let len = std::fs::metadata(&p).map_or(0, |m| m.len());
                    lock(&SIZES).insert(p, (Instant::now(), len));
                }
            });
            Mutex::new(tx)
        });
        let _ = lock(tx).send(p.to_string());
    };
    let mut sizes = lock(&SIZES);
    match sizes.get_mut(path) {
        Some((at, len)) => {
            if at.elapsed() > Duration::from_secs(30) {
                *at = Instant::now(); // one refresh in flight, not one per frame
                ask(path);
            }
            *len
        }
        None => {
            sizes.insert(path.to_string(), (Instant::now(), 0));
            drop(sizes);
            ask(path);
            0
        }
    }
}

/// The height `a`'s proxy is built at: the proxy height, or the source's own (even) height when that
/// is lower - an alpha source is never scaled up.
pub fn height_for(a: &crate::model::Asset, h: u32) -> u32 {
    let h = h.min(1080); // never bigger than 1080p: the proxy exists to be cheap
    if a.height > 0 && a.height < h {
        a.height.max(2) & !1
    } else {
        h
    }
}

/// Is `path` a stacked colour-over-alpha proxy (see the module docs)? By name and folder, so a
/// user's own `take-a.mp4` is never mistaken for one.
/// An HTML render with transparency (`engine::html`) is stacked too: `<name>.stacked.mp4`, wherever it is
/// (Render in Place copies it beside the project under that suffix).
pub fn is_stacked(path: &std::path::Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    name.ends_with(".stacked.mp4")
        || (name.ends_with("-a.mp4") && path.parent().and_then(|d| d.file_name()).is_some_and(|d| d == "proxies"))
}

/// Where the proxy for `src` at `height` lives (whether or not it has been built yet). A source
/// with alpha gets the `-a` (stacked) name, so a plain proxy built for it before proxies kept alpha
/// is simply never referenced again - `run` deletes it when the stacked one is built.
pub fn proxy_path(src: &str, height: u32) -> PathBuf {
    stacked_or_plain(src, height, has_alpha(src) == Some(true))
}

pub fn stacked_or_plain(src: &str, height: u32, stacked: bool) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (src.to_ascii_lowercase(), mtime_secs(src), height).hash(&mut h);
    // ws:forum-preview: a VFR source's proxy is constant-rate (`cfr_rate`): its own name, so a plain
    // proxy built before is never mistaken for it. Every other source keeps the name it always had.
    if cfr_rate(src).is_some() {
        "cfr".hash(&mut h);
    }
    dir().join(format!("{:016x}{}.mp4", h.finish(), if stacked { "-a" } else { "" }))
}

/// 255 * 65536 / a, rounded: un-premultiplying is a multiply and a shift per channel.
const RECIP: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut a = 1;
    while a < 256 {
        t[a] = (255 * 65536 + a as u32 / 2) / a as u32;
        a += 1;
    }
    t
};

/// Decodes a stacked proxy (premultiplied colour over grey alpha, see the module docs) as the
/// straight-alpha frame the compositors expect.
pub struct StackedAlpha {
    inner: Box<dyn VideoSource>,
    both: Frame,
}

impl StackedAlpha {
    pub fn new(inner: Box<dyn VideoSource>) -> Self {
        Self { inner, both: Frame::default() }
    }
}

/// Rows either side of the stacked seam a scaled decode does not trust (`StackedAlpha::frame_at`).
const SEAM: usize = 3;

impl VideoSource for StackedAlpha {
    fn size(&self) -> (u32, u32) {
        let (w, h) = self.inner.size();
        (w, h / 2)
    }
    fn frame_at(&mut self, t: f64, w: u32, h: u32, out: &mut Frame) -> bool {
        // decoded at the asked size when that is smaller: a full-frame HTML overlay (1080x3840 stacked)
        // under a preview pane costs 2-4x less (15-20 -> 4-8 ms a frame). The decoder's scaler blends
        // the rows either side of the seam, so the SEAM rows next to it (bottom of the picture, top of
        // the alpha) are not read - their neighbours stand in, below.
        let (sw, sh) = self.size();
        let (sw, sh) = if w < sw || h < sh { (w.min(sw), h.min(sh)) } else { (sw, sh) };
        let scaled = (sw, sh) != self.size();
        if w == 0 || h == 0 || !self.inner.frame_at(t, sw, sh * 2, &mut self.both) {
            return false;
        }
        // (a decoder may hand back another size than asked: fold whatever came)
        let (sw, sh) = (self.both.width, self.both.height / 2);
        if sw == 0 || sh == 0 {
            return false;
        }
        out.resize(w, h);
        out.pts = self.both.pts;
        let (sw, sh) = (sw as usize, sh as usize);
        // ponytail: a fixed margin, wide enough for a bicubic / Lanczos downscale of up to ~3x; the
        // picture loses that many edge rows (repeated) only while it is shown smaller than its size
        let seam = if scaled && sh > 4 * SEAM { SEAM } else { 0 };
        let (colour, alpha) = self.both.rgba.split_at(sw * sh * 4);
        // ponytail: nearest neighbour below the proxy's own size (a small preview pane) - colour and
        // alpha stay paired, so no fringes; a box filter over both halves if the shimmer ever shows
        let xs: Vec<usize> = (0..w as usize).map(|x| x * sw / w as usize * 4).collect();
        for (y, row) in out.rgba.chunks_exact_mut(w as usize * 4).enumerate() {
            let at = (y * sh / h as usize).clamp(seam, sh - 1 - seam) * sw * 4;
            let (colour, alpha) = (&colour[at..at + sw * 4], &alpha[at..at + sw * 4]);
            // indexed on purpose: this crate is built for size, and the iterator version of this
            // loop cost as much as decoding the frame
            for i in 0..xs.len() {
                let (x, d) = (xs[i], &mut row[i * 4..i * 4 + 4]);
                // the ends snap: H.264 and the limited-range round trip leave a flat 0 or 255 a few
                // levels off, and an "opaque" 252 would let the layer below glow through
                let a = alpha[x + 1];
                if a >= 250 {
                    (d[0], d[1], d[2], d[3]) = (colour[x], colour[x + 1], colour[x + 2], 255);
                } else if a <= 5 {
                    (d[0], d[1], d[2], d[3]) = (0, 0, 0, 0);
                } else {
                    let k = RECIP[a as usize];
                    for j in 0..3 {
                        d[j] = ((colour[x + j] as u32 * k) >> 16).min(255) as u8;
                    }
                    d[3] = a;
                }
            }
        }
        true
    }
}

/// Encoder args of every proxy: all-intra H.264 (`-g 1`: seeks and reverse scrubs are free), no audio.
pub const ENCODE: [&str; 13] =
    ["-c:v", "libx264", "-preset", "veryfast", "-g", "1", "-crf", "20", "-pix_fmt", "yuv420p", "-an", "-movflags", "+faststart"];

/// All-intra H.264 on the GPU encoder `enc` (`encoders::best_for`), same file shape as `ENCODE`.
/// None for an encoder this does not know (software then).
fn hw_encode(enc: &str) -> Option<Vec<&'static str>> {
    let v: &[&str] = match enc {
        "h264_nvenc" => &["-c:v", "h264_nvenc", "-preset", "p2", "-rc", "constqp", "-qp", "21", "-g", "1", "-bf", "0"],
        "h264_qsv" => &["-c:v", "h264_qsv", "-preset", "veryfast", "-global_quality", "21", "-g", "1", "-bf", "0"],
        "h264_amf" => &["-c:v", "h264_amf", "-quality", "speed", "-rc", "cqp", "-qp_i", "21", "-qp_p", "21", "-g", "1", "-bf", "0"],
        #[cfg(target_os = "macos")] // an Intel Mac: no constant quality; about what x264 spends on a 540p all-intra proxy
        "h264_videotoolbox" if !crate::engine::encoders::constant_quality() => {
            &["-c:v", "h264_videotoolbox", "-b:v", "20M", "-g", "1", "-bf", "0"]
        }
        "h264_videotoolbox" => &["-c:v", "h264_videotoolbox", "-q:v", "72", "-g", "1", "-bf", "0"],
        _ => return None,
    };
    Some(v.iter().copied().chain(["-pix_fmt", "yuv420p", "-an", "-movflags", "+faststart"]).collect())
}

/// Straight-alpha frames to a stacked proxy `height` tall (colour over alpha). Premultiplied BEFORE
/// the downscale: scaling straight alpha drags the colour hidden under transparent pixels (usually
/// black) into every edge - dark fringes.
pub fn stacked_filter(height: u32) -> String {
    stacked_filter_to(&format!("-2:{}", height.max(2)))
}

/// `stacked_filter` scaled to `size` (an ffmpeg `scale` size, "w:h").
pub fn stacked_filter_to(size: &str) -> String {
    format!(
        "format=gbrap,premultiply=inplace=1,scale={size},format=gbrap,split[c][a];\
         [a]alphaextract,format=yuv420p[m];[c]format=yuv420p[k];[k][m]vstack"
    )
}

/// Transcode `src` into its proxy file on a background thread (temp + rename; the destination never
/// exists half-written). Video only - audio always plays from the original.
pub fn generate(src: String, dst: PathBuf, height: u32) -> Arc<Progress> {
    export::spawn_job("proxy", move |prog| {
        let _badge = BuildingGuard::set(&src); // set + cleared inside the job: no startup race
        run(&src, &dst, height, prog)
    })
}

fn run(src: &str, dst: &PathBuf, height: u32, prog: &Progress) -> Result<(), String> {
    // a plain proxy goes through the GPU encoder when one works (alpha proxies stay on libx264: the
    // stacked filter graph is software anyway); a failed hardware run falls back to software once
    if !is_stacked(dst) {
        if let Some(args) = crate::engine::encoders::best_for("mp4").and_then(|e| hw_encode(&e)) {
            match run_with(src, dst, height, prog, &args) {
                Err(e) if e != export::CANCELLED && !prog.is_cancelled() => eprintln!("hardware proxy failed ({e}), software"),
                r => return r,
            }
        }
    }
    run_with(src, dst, height, prog, &ENCODE)
}

fn run_with(src: &str, dst: &PathBuf, height: u32, prog: &Progress, encode: &[&str]) -> Result<(), String> {
    let ffmpeg = ffpipe::ffmpeg_exe().ok_or(ffpipe::missing("ffmpeg.exe not found"))?;
    #[cfg(target_os = "macos")]
    let (ffmpeg, tonemap) = crate::mac::programs::for_tonemap(ffmpeg, if ffpipe::is_hdr(src) { ffpipe::TONEMAP_YUV } else { "" });
    std::fs::create_dir_all(dir()).map_err(|e| format!("proxies dir: {e}"))?;
    let dur = crate::engine::convert::probe_seconds(std::path::Path::new(src)).unwrap_or(0.0);
    let tmp = export::temp_output(dst);
    let mut cmd = super::bg::command(&ffmpeg);
    cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-progress", "pipe:1"]);
    // the media engine reads the source (H.264, HEVC, ProRes; anything else quietly in software): a 4K proxy takes
    // a third of the processor, which is what the timeline beside it needs. Not for alpha: it drops the plane.
    #[cfg(target_os = "macos")]
    if !is_stacked(dst) {
        cmd.args(["-hwaccel", "videotoolbox"]);
    }
    cmd.arg("-i").arg(src);
    // -2 keeps aspect at an even width; -g 1 = all-intra; no audio (the original supplies it)
    let mut vf = format!("scale=-2:{}", height.max(2)); // ws:html-layer: callers pick the height (`height_for`)
    if ffpipe::is_hdr(src) {
        #[cfg(target_os = "macos")]
        (vf = format!("{tonemap},{vf}"));
        #[cfg(windows)]
        (vf = format!("{},{vf}", ffpipe::TONEMAP_YUV)); // ws:project-color-fps: proxies are SDR like every decode
    }
    if is_stacked(dst) {
        vf = stacked_filter(height);
        // the proxy this source got before proxies kept alpha: same name without the `-a`
        let _ = std::fs::remove_file(stacked_or_plain(src, height, false));
    }
    cmd.args(["-vf", &vf]).args(encode);
    cmd.args(cfr_args(src)); // ws:forum-preview
    cmd.arg(&tmp.0);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("ffmpeg: {e}"))?;
    let tail = export::stderr_tail(&mut child);
    if let Some(out) = child.stdout.take() {
        prog.set(0.0, "Building proxy…");
        for line in std::io::BufReader::new(out).lines() {
            let Ok(line) = line else { break };
            if prog.is_cancelled() {
                let _ = child.kill();
                break;
            }
            if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
                let f = if dur > 0.0 { (us / 1e6 / dur).clamp(0.0, 1.0).min(0.99) as f32 } else { 0.0 };
                prog.set(f, "Building proxy…");
                set_building_fraction(src, f);
            }
        }
    }
    export::wait_ffmpeg(&mut child, tail, prog)?;
    tmp.commit(dst.as_path())
}

// ---- ws:forum-preview ----
/// The constant rate a VFR source's proxy is made at (`playcheck`), None for a constant-rate source or
/// one not probed yet.
pub fn cfr_rate(src: &str) -> Option<f64> {
    crate::media::playcheck::traits(src).filter(|t| t.vfr).map(|t| if t.fps > 0.0 { t.fps } else { 30.0 })
}

/// ffmpeg output options that make the proxy constant-rate (frames repeated or dropped to the even grid,
/// each one still the source frame showing at that time), or none.
pub fn cfr_args(src: &str) -> Vec<String> {
    cfr_rate(src).map_or_else(Vec::new, |r| ["-fps_mode", "cfr", "-r"].iter().map(|s| s.to_string()).chain([format!("{r}")]).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stacked source asked for a smaller picture decodes at that size (a full-frame HTML overlay
    /// under the preview was decoded at 1080x3840 every frame), and the rows the scaler smears across
    /// the seam never reach the picture.
    #[test]
    fn stacked_alpha_decodes_small_and_skips_the_seam() {
        struct Fake(std::sync::Arc<std::sync::Mutex<Vec<(u32, u32)>>>);
        impl VideoSource for Fake {
            fn size(&self) -> (u32, u32) {
                (1080, 3840)
            }
            fn frame_at(&mut self, _t: f64, w: u32, h: u32, out: &mut Frame) -> bool {
                self.0.lock().unwrap().push((w, h));
                out.resize(w, h);
                let half = (h / 2) as usize;
                for (y, px) in out.rgba.chunks_exact_mut(w as usize * 4).enumerate() {
                    // red, opaque; the two rows either side of the seam smeared to grey
                    let smeared = y + 2 >= half && y < half + 2;
                    let v = match (smeared, y < half) {
                        (true, _) => [128, 128, 128, 255],
                        (false, true) => [255, 0, 0, 255],
                        (false, false) => [255; 4],
                    };
                    px.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&v));
                }
                true
            }
        }
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut s = StackedAlpha::new(Box::new(Fake(asked.clone())));
        let mut out = Frame::default();
        assert!(s.frame_at(0.0, 270, 480, &mut out));
        assert_eq!(asked.lock().unwrap().last(), Some(&(270, 960)), "decoded at the asked size");
        for y in [0, 240, 479] {
            let p = &out.rgba[(y * 270 * 4) as usize..][..4];
            assert_eq!(p, [255, 0, 0, 255], "row {y}: red and opaque, nothing from the seam");
        }
        // at its own size (export) nothing is scaled and every row is read
        assert!(s.frame_at(0.0, 1080, 1920, &mut out));
        assert_eq!(asked.lock().unwrap().last(), Some(&(1080, 3840)));
    }

    /// Regression: the proxy scan and the library rows stat'ed every video source several times a
    /// pass - most of the UI thread on a 200-asset project. The mtime is remembered, but a file that
    /// did not exist yet (an HTML render about to be committed) is seen the moment it is written.
    #[test]
    fn proxy_scan_mtime_is_remembered_but_a_new_file_is_seen_at_once() {
        let dir = std::env::temp_dir().join(format!("se-proxy-mtime-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("render.mov");
        let src = f.to_string_lossy().into_owned();
        assert_eq!(mtime_secs(&src), 0, "not written yet");
        std::fs::write(&f, b"x").unwrap();
        let m = mtime_secs(&src);
        assert!(m > 0, "a missing file is not remembered as missing");
        assert_eq!(mtime_secs(&src), m);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One test for the whole ladder (BUILDING/READY are process-global statics - keeping every
    /// assertion in one test avoids parallel-test interference on them).
    #[test]
    fn status_classifies_the_pipeline() {
        use crate::model::{Asset, ClipKind};
        let a = Asset {
            id: 1,
            path: "Z:\\proxy-status-test.mp4".into(),
            kind: ClipKind::Video,
            duration: 10.0,
            width: 3840,
            height: 2160,
            fps: 30.0,
            audio_streams: Vec::new(),
            codec: "hevc".into(),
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
        };
        assert_eq!(status(&a, false, 720), ProxyStatus::NotNeeded, "proxies off");
        let small = Asset { width: 1280, height: 720, codec: "h264".into(), ..a.clone() };
        assert_eq!(status(&small, true, 720), ProxyStatus::NotNeeded, "decodes fine in real time");
        let audio = Asset { kind: ClipKind::Audio, ..a.clone() };
        assert_eq!(status(&audio, true, 720), ProxyStatus::NotNeeded, "audio never proxies");
        assert_eq!(status(&a, true, 720), ProxyStatus::Queued, "eligible, not building, not ready");

        {
            let _g = BuildingGuard::set(&a.path);
            set_building_fraction(&a.path, 0.25);
            assert_eq!(status(&a, true, 720), ProxyStatus::Building(0.25));
        }
        assert_eq!(status(&a, true, 720), ProxyStatus::Queued, "the drop guard cleared the badge");

        set_ready(vec![a.path.to_uppercase()]);
        assert_eq!(status(&a, true, 720), ProxyStatus::Ready, "ready is case-insensitive");
        set_ready(Vec::new());
        assert_eq!(status(&a, true, 720), ProxyStatus::Queued);
    }

    #[test]
    fn alpha_pix_fmts() {
        for p in ["rgba", "argb", "bgra", "abgr", "yuva444p10le", "gbrap", "gbrap12le", "ya8", "pal8", "rgba64be\r"] {
            assert!(pix_fmt_has_alpha(p), "{p}");
        }
        for p in ["yuv420p", "yuv422p10le", "rgb24", "gbrp", "gray", "nv12", ""] {
            assert!(!pix_fmt_has_alpha(p), "{p}");
        }
        assert_eq!(has_alpha("C:\\missing\\clip.mp4"), Some(false), "mp4 is answered without a probe");
    }

    /// The reported bug, end to end: a `.mov` with an alpha channel previewed through its proxy lost
    /// its transparency (the proxy was plain yuv420p) and showed on black. Its proxy is now the
    /// stacked one, the plain one it had before is deleted, and the preview decode composites it.
    #[test]
    fn alpha_source_keeps_its_transparency_through_the_proxy() {
        use crate::media::{Backend, DecoderPool};
        let dir = std::env::temp_dir().join(format!("simple-editor-alpha-proxy-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        // left half transparent (over white - what a careless decode would show), right half blue
        let mov = dir.join("wipe.mov");
        let geq = "format=rgba,geq=r=255*lt(X\\,W/2):g=255*lt(X\\,W/2):b=255:a=255*gte(X\\,W/2)";
        let made = std::process::Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "color=white:s=640x480:d=1:r=10"])
            .args(["-vf", geq, "-c:v", "png"])
            .arg(&mov)
            .status()
            .expect("ffmpeg on PATH");
        assert!(made.success(), "ffmpeg failed to generate the alpha clip");
        let src = mov.to_string_lossy().into_owned();

        // detection: unknown while the probe runs, then alpha
        let t0 = std::time::Instant::now();
        while has_alpha(&src).is_none() {
            assert!(t0.elapsed().as_secs() < 20, "alpha probe never finished");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(has_alpha(&src), Some(true));
        // ws:html-layer: an alpha source below the proxy height still gets one, at its own height
        let mut small = crate::media::probe(&src, crate::media::Backend::Auto).unwrap();
        small.kind = crate::model::ClipKind::Video;
        // ws:forum-preview: eligibility also waits for the frame-rate probe
        while crate::media::playcheck::traits(&src).is_none() {
            assert!(t0.elapsed().as_secs() < 40, "frame-rate probe never finished");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(eligible(&small, 720), "alpha at 480 high, proxy height 720");
        assert_eq!(height_for(&small, 720), 480);
        assert!(!matches!(status(&small, true, 720), ProxyStatus::NotNeeded));

        // invalidation: the stacked proxy has its own name, and building it deletes the old one
        let (old, dst) = (stacked_or_plain(&src, 240, false), proxy_path(&src, 240));
        assert!(is_stacked(&dst) && dst != old, "{dst:?}");
        assert!(!is_stacked(&old) && !is_stacked(&mov));
        std::fs::create_dir_all(super::dir()).unwrap();
        std::fs::write(&old, b"a proxy from before proxies kept alpha").unwrap();
        run(&src, &dst, 240, &Progress::new()).expect("build the proxy");
        assert!(dst.exists() && !old.exists(), "the stale plain proxy is removed");

        // over a red clip, red shows through the left half - in the preview (a pool with the proxy
        // map) and in an export (a pool without one, reading the source) alike
        let red = crate::media::ffpipe::tests::test_mp4(); // red 0-2 s, 320x240
        let mut project = crate::model::Project::from_media(crate::media::probe(&red, Backend::Auto).unwrap());
        let aid = project.add_asset(crate::media::probe(&src, Backend::Auto).unwrap());
        project.insert_asset_clips(aid, 0.0, None);
        let mut pool = DecoderPool::new(Backend::Auto);
        pool.set_proxies([(src.clone(), dst.to_string_lossy().into_owned())].into());
        assert_eq!(pool.video(&src).map(|v| v.size()), Some((320, 240)), "half of the stacked 320x480");
        for (what, pool) in [("preview", &mut pool), ("export", &mut DecoderPool::new(Backend::Auto))] {
            let mut out = Frame::default();
            let mut text = crate::engine::text::TextRasterizer::new();
            crate::engine::compose::Compositor::new().render(&project, 0.5, 320, 240, pool, &mut text, &mut out);
            let px = |x: usize, y: usize| <[u8; 3]>::try_from(&out.rgba[(y * 320 + x) * 4..][..3]).unwrap();
            for (x, y) in [(40, 30), (80, 120), (150, 230)] {
                let [r, g, b] = px(x, y);
                assert!(r > 200 && g < 50 && b < 50, "{what}: the red clip below shows at {x},{y}: {:?}", [r, g, b]);
            }
            for (x, y) in [(170, 10), (240, 120), (300, 230)] {
                let [r, g, b] = px(x, y);
                assert!(r < 50 && g < 50 && b > 200, "{what}: the clip itself shows at {x},{y}: {:?}", [r, g, b]);
            }
            // across the edge red turns into blue and nothing else: no dark (or white) fringe
            for x in 150..170 {
                let [r, g, b] = px(x, 120);
                assert!(r as u32 + b as u32 > 200 && g < 60, "{what}: fringe at {x}: {:?}", [r, g, b]);
            }
        }
        drop(pool); // the decoder holds the proxy open
        let _ = std::fs::remove_file(&dst);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Decode cost of a stacked 720p proxy against a plain one, at full size and at the 5/8 a small
    /// preview asks for; and no bleed across the seam between the halves when the decoder scales.
    /// `cargo test bench_stacked_alpha_proxy -- --ignored --nocapture` (SE_ALPHA_SRC = your own clip)
    #[test]
    #[ignore]
    fn bench_stacked_alpha_proxy() {
        use crate::media::{open_video, Backend};
        let dir = std::env::temp_dir().join("se-bench").join("proxies");
        let _ = std::fs::create_dir_all(&dir);
        let own = std::env::var("SE_ALPHA_SRC").ok();
        let mov = dir.join("alpha1080.mov");
        if own.is_none() && !mov.exists() {
            // transparent top half over an opaque white bottom half: the worst case at the seam
            let geq = "format=rgba,geq=r=255:g=255:b=255:a=255*gte(Y\\,H/2)";
            let st = std::process::Command::new("ffmpeg")
                .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "color=white:s=1920x1080:d=2:r=60"])
                .args(["-vf", geq, "-c:v", "png"])
                .arg(&mov)
                .status();
            assert!(st.is_ok_and(|s| s.success()), "ffmpeg failed");
        }
        let src = own.clone().unwrap_or(mov.to_string_lossy().into_owned());
        let (plain, stacked) = (dir.join("bench.mp4"), dir.join("bench-a.mp4"));
        for dst in [&plain, &stacked] {
            run(&src, dst, 720, &Progress::new()).expect("proxy");
        }
        for (name, path) in [("plain", &plain), ("stacked", &stacked), ("stacked, undivided", &stacked)] {
            let mut v = open_video(&path.to_string_lossy(), Backend::Auto).expect("open");
            if name.ends_with("undivided") {
                v = crate::media::mf::open_video(&path.to_string_lossy()).expect("open");
            }
            let (w, h) = v.size();
            for (w, h) in [(w, h), (w * 5 / 8, h * 5 / 8)] {
                let mut f = Frame::default();
                let mut ms: Vec<f64> = (0..120)
                    .map(|i| {
                        let t0 = std::time::Instant::now();
                        assert!(v.frame_at(i as f64 / 60.0 % 1.0, w, h, &mut f));
                        t0.elapsed().as_secs_f64() * 1e3
                    })
                    .collect();
                ms.drain(..5); // the first frames pay for a seek and a size negotiation
                ms.sort_by(|a, b| a.total_cmp(b));
                eprintln!("{name} {w}x{h}: median {:.2} ms, max {:.2} ms a frame", ms[ms.len() / 2], ms[ms.len() - 1]);
                if name == "stacked" && own.is_none() {
                    let row = |y: u32| f.rgba[(y * w * 4) as usize..][..(w * 4) as usize].to_vec();
                    assert!(row(0).chunks(4).all(|p| p[3] == 0), "top row stays transparent at {w}x{h}");
                    let last = row(h - 1);
                    assert!(
                        last.chunks(4).all(|p| p[3] == 255 && p[0] > 240),
                        "bottom row stays white: {:?}",
                        &last[..4]
                    );
                }
            }
        }
    }

    // ---- ws:page-switch-freeze ----
    /// The Inspector asks `needs_proxy` every frame: the size comes from a cache a worker fills, so the
    /// first ask answers at once (0 = unknown) and a later one has the real size.
    #[test]
    fn file_len_is_read_off_the_callers_thread() {
        let p = std::env::temp_dir().join(format!("se-flen-{}.bin", std::process::id()));
        std::fs::write(&p, vec![0u8; 1234]).unwrap();
        let path = p.to_string_lossy().into_owned();
        assert_eq!(file_len(&path), 0, "unknown until the worker has stat'ed it");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while file_len(&path) != 1234 {
            assert!(std::time::Instant::now() < deadline, "the size never landed");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let _ = std::fs::remove_file(&p);
    }

    // ---- ws:html-layer ----
    #[test]
    fn alpha_proxies_at_any_height_others_only_above_it() {
        use crate::model::{Asset, ClipKind};
        let a = Asset { kind: ClipKind::Video, duration: 4.0, width: 640, height: 361, ..crate::engine::import::placeholder("C:\\x\\small.mp4") };
        // ws:forum-preview: eligibility waits for the frame-rate probe; answer it (constant rate)
        crate::media::playcheck::remember(&a.path, Default::default());
        assert!(!eligible(&a, 720), "plain footage below the proxy height gains nothing");
        let big = Asset { width: 3840, height: 2160, ..a.clone() };
        assert!(eligible(&big, 720));
        assert!(!eligible(&Asset { kind: ClipKind::Image, ..big.clone() }, 720));
        assert!(!eligible(&Asset { proxy: Some(false), ..big.clone() }, 720), "per-source off");
        assert!(eligible(&Asset { proxy: Some(true), ..a.clone() }, 720), "per-source on");
        assert_eq!(height_for(&a, 720), 360, "never taller than the source, always even");
        assert_eq!(height_for(&big, 720), 720);
        assert_eq!(height_for(&big, 2160), 1080, "1080p at most");
    }

    #[test]
    fn classification_proxies_only_what_decodes_too_slowly() {
        // the 1080p 10 Mbit OBS recording: no proxy
        assert!(!decode_heavy("h264", 1920, 1080, 10e6));
        assert!(!decode_heavy("hevc", 1920, 1080, 40e6));
        assert!(!decode_heavy("h264", 1080, 1920, 20e6), "portrait 1080p");
        assert!(!decode_heavy("", 1920, 1080, 0.0), "unknown codec: leave it");
        assert!(decode_heavy("h264", 2560, 1440, 20e6), "over 1080p");
        assert!(decode_heavy("h264", 1920, 1080, 120e6), "over 50 Mbit/s");
        for c in ["png", "qtrle", "rawvideo", "prores", "dnxhd"] {
            assert!(decode_heavy(c, 1280, 720, 5e6), "{c} is intra-heavy");
        }
        assert!(decode_heavy("av1", 1280, 720, 5e6), "MF cannot decode it");
        assert!(decode_heavy("vp9", 1280, 720, 5e6));
        assert!(!decode_heavy("gif", 640, 360, 1e6));
    }

    #[test]
    fn hardware_encoders_are_all_intra_and_unknown_ones_fall_back() {
        for e in ["h264_nvenc", "h264_qsv", "h264_amf", "h264_videotoolbox"] {
            let a = hw_encode(e).unwrap();
            assert!(a.windows(2).any(|w| w == ["-g", "1"]), "{e} all-intra");
            assert!(a.contains(&"-an"));
        }
        assert!(hw_encode("libx264").is_none());
    }

    /// The proxy name is stable for the same (path, mtime, height) and changes with any of them.
    #[test]
    fn proxy_path_is_deterministic() {
        let a = proxy_path("C:\\missing\\clip.mp4", 720);
        assert_eq!(a, proxy_path("C:\\missing\\clip.mp4", 720));
        assert_eq!(a, proxy_path("C:\\MISSING\\CLIP.mp4", 720), "case-insensitive paths hash alike");
        assert_ne!(a, proxy_path("C:\\missing\\clip.mp4", 540));
        assert_ne!(a, proxy_path("C:\\missing\\other.mp4", 720));
        assert!(a.extension().is_some_and(|e| e == "mp4"));
    }
}
