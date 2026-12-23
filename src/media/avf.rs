//! AVFoundation backend, the mac side of `mf` (same names and the same contract, so callers see one module;
//! read `mf`'s header first). Hardware decode of what macOS itself plays, and of the same codecs in
//! Matroska and WebM (`mkv`); everything else (AVI, AV1 on an M1, VP8, Vorbis ...) is refused at open, before anything is decoded, and `Backend::Auto` takes ffmpeg.
//!
//!  * Video: an `AVAssetReader` started at the frame wanted hands out the decoder's own surfaces in
//!    presentation order; `d3d::Vp` converts, scales and turns the one asked for (nothing is negotiated with
//!    the decoder, so a new size costs nothing). A seek is a new reader - 3 ms, plus the decode from the
//!    keyframe before - and an `AVSampleCursor` says in microseconds which frame lies at a time and where its
//!    keyframe is: seeks are frame-exact with the frame's real time, and a request further on in the same GOP
//!    reads on instead of starting over.
//!  * Audio: the same reader with a linear PCM output (f32, stereo, the sound's own rate; it trims encoder
//!    priming and mixes surround down), put on the timeline by time stamp and read at 48 kHz (`resample`).
//!  * Times: AVFoundation applies the file's edit list. Content time 0 is where the first track starts, as in
//!    ffmpeg, so a file that starts at 10 s plays from 0 and a track that starts late stays late.
//!
//! Everything here may run on any thread, one at a time per source; Objective-C temporaries live in a pool per
//! call.

use super::d3d::{self, matrix_of, with_pixels, Turn, Vp};
use super::{AudioSource, Frame, VideoSource, CHANNELS, SAMPLE_RATE};
use crate::model::{Asset, AudioStreamInfo, ClipKind};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2_av_foundation::*;
use objc2_avf_audio::*;
use objc2_core_audio_types::{kAudioFormatLinearPCM, AudioStreamBasicDescription};
use objc2_core_foundation::{CFBoolean, CFRetained, CFString, CFType};
use objc2_core_media::*;
use objc2_core_video::*;
use objc2_foundation::{NSCopying, NSDictionary, NSNumber, NSString, NSURL};
use resample::Resampler;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

/// A request this far ahead (seconds) reads on even past a keyframe: a new reader costs about as much.
const FWD: f64 = 0.5;
/// The same where the file has no sample cursors, so no keyframes are known (`mf::VIDEO_FWD_HNS`).
const FWD_BLIND: f64 = 1.5;
/// Audio: read forward (no seek) when the target is less than 1/`AUDIO_FWD` s past the FIFO.
const AUDIO_FWD: u32 = 2;
/// Audio: start 1/`AUDIO_PREROLL` s early, so a codec that needs a run-up (AAC, Opus) has had it and a seek
/// gives the samples a read from the start gives.
const AUDIO_PREROLL: u32 = 10;
/// Consecutive identical size requests before a zero-copy source follows them (see `mf::STABLE_REQS`).
const STABLE_REQS: u32 = 3;
/// Seconds a reader is given of a file that ran into an error. It reads far ahead, and one that meets the damage
/// there drops the good samples it had yet to hand out: in short pieces, all of them come through.
const PIECE: f64 = 1.0;
/// Safety cap on reads that bring nothing.
const MAX_READS: u32 = 4096;

/// Media Foundation needs COM on every thread that reads; AVFoundation needs nothing.
pub fn init_thread() {}

/// The decode device `interop` shares with GL. An IOSurface belongs to no device: always None, and
/// `interop::Interop::open` does not ask.
pub fn d3d_device() -> Option<()> {
    None
}

/// Set once GL can take `d3d::GpuFrame`s: only then does a preview pool open sources zero-copy.
static ZERO_COPY: AtomicBool = AtomicBool::new(false);
pub fn set_zero_copy(on: bool) {
    ZERO_COPY.store(on, Ordering::Relaxed);
}
pub fn zero_copy() -> bool {
    ZERO_COPY.load(Ordering::Relaxed)
}

// ---------------------------------------------------------------- the file

fn secs(t: CMTime) -> f64 {
    // SAFETY: arithmetic on a value
    let s = unsafe { t.seconds() };
    if s.is_finite() {
        s
    } else {
        0.0
    }
}

/// A piece of a track as the file's edit list plays it: `len` of its media from `src` on, at `dst` in the file.
#[derive(Clone, Copy)]
struct Seg {
    src: CMTime,
    dst: CMTime,
    len: f64,
    /// Played at its own speed (anything else is left to the reader: no sample times are worked out).
    plain: bool,
}

/// An opened file and the times that make its content start at 0.
struct Media {
    asset: Retained<AVURLAsset>,
    video: Option<Retained<AVAssetTrack>>,
    /// By stream number; None for one that is ffmpeg's.
    audio: Vec<Option<Retained<AVAssetTrack>>>,
    /// File time of content time 0: where the first of its tracks starts.
    origin: f64,
    /// Content length.
    duration: f64,
}

fn segments(track: &AVAssetTrack) -> Vec<Seg> {
    // SAFETY: getters of a loaded track
    unsafe {
        let segs = track.segments();
        segs.iter()
            .filter(|s| !s.isEmpty())
            .map(|s| {
                let m = s.timeMapping();
                let (from, to) = (secs(m.source.duration), secs(m.target.duration));
                Seg { src: m.source.start, dst: m.target.start, len: to, plain: (from - to).abs() < 1e-3 }
            })
            .collect()
    }
}

/// Where a track starts in the file (after an initial empty edit).
fn start_of(track: &AVAssetTrack) -> f64 {
    // SAFETY: getter of a loaded track
    segments(track).first().map_or_else(|| secs(unsafe { track.timeRange() }.start), |s| secs(s.dst))
}

fn end_of(track: &AVAssetTrack) -> f64 {
    // SAFETY: getter of a loaded track
    let r = unsafe { track.timeRange() };
    secs(r.start) + secs(r.duration)
}

/// macOS plays VP9 (and, on newer chips, AV1) in hardware but only for an app that asks once.
fn supplemental_decoders() {
    #[link(name = "VideoToolbox", kind = "framework")]
    extern "C" {
        fn VTRegisterSupplementalVideoDecoderIfAvailable(codec: u32);
    }
    static ONCE: Once = Once::new();
    // SAFETY: documented for any codec type; one that does not exist here is ignored
    ONCE.call_once(|| unsafe {
        for c in [b"vp09", b"av01"] {
            VTRegisterSupplementalVideoDecoderIfAvailable(u32::from_be_bytes(*c));
        }
    });
}

/// Is there a decoder for this codec here (VP9 on every Apple chip, AV1 from the M3 on)?
fn decodes(cc: [u8; 4]) -> bool {
    supplemental_decoders();
    // SAFETY: a plain question
    unsafe { objc2_video_toolbox::VTIsHardwareDecodeSupported(u32::from_be_bytes(cc)) }
}

/// Containers AVFoundation never opens: not even asked (opening one to be told so takes 10 ms).
fn foreign(ext: &str) -> bool {
    matches!(
        ext,
        "avi" | "flv" | "f4v" | "wmv" | "wma" | "asf" | "ogg" | "ogv" | "oga" | "opus" | "mxf" | "rm"
            | "rmvb" | "y4m" | "ivf" | "h264" | "264" | "h265" | "265" | "hevc" | "ape" | "wv" | "mpc" | "dsf"
    )
}

/// Open the file for its picture, or (`sound`) for that audio stream; every stream is listed either way.
fn open_media(path: &str, sound: Option<usize>) -> Result<Media, String> {
    if super::is_image_path(path) {
        return Err("AVFoundation: images are decoded by ffmpeg".into());
    }
    let ext = super::ext(path);
    // MPEG-TS / PS: no edit list, no index, and start times ffmpeg reads another way; it seeks them exactly
    if matches!(ext.as_str(), "ts" | "m2ts" | "mts" | "m2t" | "mpg" | "mpeg" | "vob") {
        return Err("AVFoundation: MPEG-TS/PS is read by ffmpeg".into());
    }
    if foreign(&ext) {
        return Err(format!("AVFoundation: .{ext} is read by ffmpeg"));
    }
    if !std::path::Path::new(path).is_file() {
        return Err("AVFoundation: no such file".into());
    }
    supplemental_decoders();
    // Matroska: through a movie that points into it, whose sounds are the ones macOS decodes
    let made = mkv::is_matroska(&ext).then(|| mkv::movie(path, sound)).transpose()?;
    let real = made.as_ref().map_or(path.into(), |m| m.path.to_string_lossy());
    let mut m = open_url(&real)?;
    if let Some(made) = made {
        m.audio = made.audio.iter().map(|i| i.and_then(|i| m.audio.get(i).cloned().flatten())).collect();
        m.video = m.video.filter(|_| made.video);
    }
    Ok(m)
}

fn open_url(path: &str) -> Result<Media, String> {
    autoreleasepool(|_| {
        // SAFETY: a file URL and the option's documented value type; the synchronous getters block this
        // (never the main) thread until the file's header is read. (`tracks` and its kin are deprecated for
        // the asynchronous loaders, which only move that wait.)
        #[allow(deprecated)]
        unsafe {
            let url = NSURL::fileURLWithPath(&NSString::from_str(path));
            let yes = NSNumber::new_bool(true);
            let options = NSDictionary::from_slices(
                &[AVURLAssetPreferPreciseDurationAndTimingKey],
                &[&*yes as &AnyObject],
            );
            let asset = AVURLAsset::URLAssetWithURL_options(&url, Some(&options));
            let of = |ty: Option<&AVMediaType>| ty.map(|t| asset.tracksWithMediaType(t).to_vec()).unwrap_or_default();
            let (video, audio) = (of(AVMediaTypeVideo).into_iter().next(), of(AVMediaTypeAudio));
            if video.is_none() && audio.is_empty() {
                return Err("AVFoundation: no audio or video streams".into());
            }
            let all = || video.iter().chain(&audio);
            let origin = all().map(|t| start_of(t)).fold(f64::INFINITY, f64::min).max(0.0);
            let end = all().map(|t| end_of(t)).fold(secs(asset.duration()), f64::max);
            let audio = audio.into_iter().map(Some).collect();
            Ok(Media { asset, video, audio, origin, duration: (end - origin).max(0.0) })
        }
    })
}

/// The track's (first) format description.
fn format_of(track: &AVAssetTrack) -> Option<CFRetained<CMFormatDescription>> {
    // SAFETY: `formatDescriptions` holds CMFormatDescriptions; the first one is retained here
    unsafe {
        let all = track.formatDescriptions();
        let first = all.firstObject()?;
        let p = std::ptr::NonNull::new(Retained::as_ptr(&first) as *mut CMFormatDescription)?;
        Some(CFRetained::retain(p))
    }
}

fn fourcc(track: &AVAssetTrack) -> [u8; 4] {
    // SAFETY: getter
    format_of(track).map_or([0; 4], |f| unsafe { f.media_sub_type() }.to_be_bytes())
}

/// A format description extension.
fn extension(f: &CMFormatDescription, key: &CFString) -> Option<CFRetained<CFType>> {
    // SAFETY: a getter for one of the documented keys
    unsafe { f.extension(key) }
}

/// Four-character code -> ffmpeg's codec name ("" when unknown).
fn codec_name(cc: [u8; 4]) -> &'static str {
    match &cc {
        b"avc1" | b"avc3" | b"dva1" | b"dvav" => "h264",
        b"hvc1" | b"hev1" | b"dvh1" | b"dvhe" | b"muxa" => "hevc",
        b"apch" | b"apcn" | b"apcs" | b"apco" | b"ap4h" | b"ap4x" => "prores",
        b"aprn" | b"aprh" => "prores_raw",
        b"vp09" => "vp9",
        b"av01" => "av1",
        b"mp4v" => "mpeg4",
        b"mp2v" | b"hdv1" | b"hdv2" | b"hdv3" | b"xdv1" | b"xdv2" | b"xdv3" => "mpeg2video",
        b"mp1v" => "mpeg1video",
        b"s263" | b"h263" => "h263",
        b"jpeg" | b"mjpa" | b"mjpb" | b"dmb1" => "mjpeg",
        b"dvc " | b"dvcp" | b"dvpp" | b"dv5n" | b"dv5p" | b"dvh2" | b"dvh3" | b"dvh5" | b"dvh6" | b"dvhp" => "dvvideo",
        b"png " => "png",
        b"rle " => "qtrle",
        b"v210" => "v210",
        b"2vuy" | b"yuvs" | b"raw " => "rawvideo",
        b"AVdn" | b"AVdh" => "dnxhd",
        b"aac " | b"aach" | b"aacp" | b"aacl" | b"aace" | b"aacf" | b"aacg" | b"mp4a" => "aac",
        b".mp3" => "mp3",
        b".mp2" => "mp2",
        b"alac" => "alac",
        b"flac" => "flac",
        b"opus" | b"Opus" => "opus",
        b"ac-3" => "ac3",
        b"ec-3" => "eac3",
        b"lpcm" => "pcm",
        b"ulaw" => "pcm_mulaw",
        b"alaw" => "pcm_alaw",
        b"ima4" => "adpcm_ima_qt",
        b"samr" => "amrnb",
        b"sawb" => "amrwb",
        _ => "",
    }
}

/// Frames a second: exactly, from the frame duration, when the file runs at one rate; else the average.
fn frame_rate(track: &AVAssetTrack) -> f64 {
    // SAFETY: getters
    let (avg, step) = unsafe { (track.nominalFrameRate() as f64, secs(track.minFrameDuration())) };
    if step > 0.0 && (avg * step - 1.0).abs() < 1e-3 {
        1.0 / step
    } else {
        avg.max(0.0)
    }
}

fn turn_of(track: &AVAssetTrack) -> Turn {
    // SAFETY: getter
    let m = unsafe { track.preferredTransform() };
    Turn::of(m.a, m.b, m.c, m.d)
}

/// The picture's size as coded (not stretched to its pixel aspect or cut to a clean aperture: ffmpeg's size).
fn coded_size(f: &CMFormatDescription) -> (u32, u32) {
    // SAFETY: a video track's format description
    let d = unsafe { CMVideoFormatDescriptionGetDimensions(f) };
    (d.width.max(0) as u32, d.height.max(0) as u32)
}

/// An audio track's rate and channels.
fn basic_of(track: &AVAssetTrack) -> Option<AudioStreamBasicDescription> {
    let f = format_of(track)?;
    // SAFETY: null, or valid as long as `f` lives; copied out
    unsafe { CMAudioFormatDescriptionGetStreamBasicDescription(&f).as_ref().copied() }
}

/// A track's name, where the file has one (QuickTime `name`, ISO `titl`).
fn title_of(track: &AVAssetTrack) -> String {
    // SAFETY: getters of a loaded track
    unsafe {
        let items = track.metadata();
        let named = items.iter().find(|i| {
            let id = i.identifier().map(|s| s.to_string().to_ascii_lowercase()).unwrap_or_default();
            ["/name", "/titl", ".title", "/%a9nam", "/tnam"].iter().any(|e| id.ends_with(e))
        });
        let text = |i: Retained<AVMetadataItem>| {
            let raw = || i.dataValue().map(|d| String::from_utf8_lossy(&d.to_vec()).trim_end_matches('\0').to_string());
            i.stringValue().map(|s| s.to_string()).or_else(raw)
        };
        named.and_then(text).unwrap_or_default()
    }
}

pub fn probe(path: &str) -> Result<Asset, String> {
    if mkv::is_matroska(&super::ext(path)) {
        return mkv::probe(path);
    }
    let m = open_media(path, None)?;
    let mut asset = Asset {
        id: 0,
        path: path.to_string(),
        kind: ClipKind::Audio,
        duration: m.duration,
        width: 0,
        height: 0,
        fps: 0.0,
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
    };
    autoreleasepool(|_| {
        for (index, t) in m.audio.iter().flatten().enumerate() {
            let basic = basic_of(t);
            asset.audio_streams.push(AudioStreamInfo {
                index,
                channels: basic.map_or(0, |b| b.mChannelsPerFrame),
                sample_rate: basic.map_or(0, |b| b.mSampleRate as u32),
                // SAFETY: getter
                language: unsafe { t.languageCode() }.map(|s| s.to_string()).unwrap_or_default(),
                title: title_of(t),
                codec: codec_name(fourcc(t)).into(),
            });
        }
        if let Some(t) = &m.video {
            asset.kind = ClipKind::Video;
            (asset.width, asset.height) = turn_of(t).size(format_of(t).map_or((0, 0), |f| coded_size(&f)));
            asset.fps = frame_rate(t);
            asset.codec = codec_name(fourcc(t)).into();
        } else if let Some(a) = asset.audio_streams.first() {
            asset.codec = a.codec.clone();
        }
    });
    Ok(asset)
}

// ---------------------------------------------------------------- reading a track

/// A running reader of one track, from a start time to its end or for so many seconds. Dropped, the decode stops.
struct Reader {
    reader: Retained<AVAssetReader>,
    out: Retained<AVAssetReaderTrackOutput>,
}

impl Reader {
    fn start(
        asset: &AVURLAsset,
        track: &AVAssetTrack,
        settings: &NSDictionary<NSString, AnyObject>,
        from: CMTime,
        secs: Option<f64>,
    ) -> Result<Reader, String> {
        // SAFETY: a loaded track of `asset`, output settings of documented keys and values, and the calls in
        // the order AVAssetReader wants them
        #[cfg(test)]
        READERS.with(|r| r.set(r.get() + 1));
        unsafe {
            let reader = AVAssetReader::assetReaderWithAsset_error(asset)
                .map_err(|e| format!("AVFoundation: {}", e.localizedDescription()))?;
            let out = AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(track, Some(settings));
            out.setAlwaysCopiesSampleData(false);
            if !reader.canAddOutput(&out) {
                return Err("AVFoundation: this track cannot be read".into());
            }
            reader.addOutput(&out);
            let duration = secs.map_or(kCMTimePositiveInfinity, |s| CMTime::with_seconds(s, 1_000_000_000));
            reader.setTimeRange(CMTimeRange { start: from, duration });
            if !reader.startReading() {
                let e = reader.error().map(|e| e.localizedDescription().to_string());
                return Err(format!("AVFoundation: {}", e.unwrap_or_else(|| "reading did not start".into())));
            }
            Ok(Reader { reader, out })
        }
    }
    /// The next sample; None at the end of the track or on an error (`failed`).
    fn next(&self) -> Option<Retained<CMSampleBuffer>> {
        // SAFETY: the reader was started
        #[cfg(test)]
        if OUTAGE.get() {
            return None;
        }
        unsafe { self.out.copyNextSampleBuffer() }
    }
    fn error(&self) -> Option<String> {
        #[cfg(test)]
        if OUTAGE.get() {
            return Some("no decoder just now".into());
        }
        // SAFETY: getters
        unsafe {
            (self.reader.status() == AVAssetReaderStatus::Failed)
                .then(|| self.reader.error().map_or("read failed".into(), |e| e.localizedDescription().to_string()))
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Readers made on this thread.
    static READERS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// This thread's readers fail, as they all do while the system's decoder is away.
    static OUTAGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// When to look past an error again. A damaged file stays damaged, but the system's decoder can also be away for a
/// moment (the Mac woke up, too many videos at once), and what follows must not count as past the end for good: it
/// is asked again after a second, then two, four... up to 16.
#[derive(Default)]
struct Later {
    since: Option<Instant>,
    tries: u32,
}

impl Later {
    const FIRST: Duration = if cfg!(test) { Duration::from_millis(100) } else { Duration::from_secs(1) };
    fn failed(&mut self) {
        (self.since, self.tries) = (Some(Instant::now()), (self.tries + 1).min(5));
    }
    fn due(&self) -> bool {
        self.since.is_some_and(|s| s.elapsed() >= Self::FIRST * (1 << (self.tries - 1)))
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // SAFETY: allowed in every state of a started reader
        autoreleasepool(|_| unsafe { self.reader.cancelReading() });
    }
}

// ---------------------------------------------------------------- video

/// Decoded pictures kept behind the one on show, in bytes: ten at 1080p, two at least.
const KEEP_BYTES: usize = 32 << 20;

/// A decoded picture (the decoder's surface) and its content time.
struct Pic {
    pts: f64,
    buf: CFRetained<CVPixelBuffer>,
}

/// The stretch of content time a reader is given after an error.
#[derive(Clone, Copy)]
struct Piece {
    from: f64,
    to: f64,
    /// `PIECE`, and twice as long after each one without a new picture (one is held); never more than `most`, which
    /// a long piece that met the damage halves.
    len: f64,
    most: f64,
    /// It brought a new picture.
    brought: bool,
}

struct AvfVideo {
    path: String,
    asset: Retained<AVURLAsset>,
    track: Retained<AVAssetTrack>,
    settings: Retained<NSDictionary<NSString, AnyObject>>,
    segs: Vec<Seg>,
    /// The track has sample cursors: seeks know the frame and its keyframe.
    cursors: bool,
    origin: f64,
    /// Display size (upright).
    size: (u32, u32),
    /// How far past the asked-for time a frame's start may lie and still be the one shown: request times come
    /// from rounded or divided numbers. `mf` takes 5 ms; here never more than a third of a frame, for 240 fps.
    tol: f64,
    /// The shortest frame, seconds.
    step: f64,
    /// The YCbCr matrix to read pictures with, where the file does not say.
    matrix: Option<&'static CFString>,
    reader: Option<Reader>,
    /// Decoded pictures in a row: `run[at]` is on show until the one after it starts (not there: not read yet, or
    /// `eof`), and the ones before it are kept a while (`keep` of them), so stepping back, and each stretch of
    /// playing backwards, does not decode the GOP all over again.
    run: VecDeque<Pic>,
    at: usize,
    keep: usize,
    /// `run` covers content time from here: its first picture's time, or the time asked for when the track only
    /// starts later.
    from: f64,
    eof: bool,
    /// Content time the last picture ends, and where the file says it does.
    end: f64,
    full_end: f64,
    /// The reader stopped on an error. An asset that ran into one refuses good parts of the file afterwards too
    /// ("Invalid sample cursor"), and the system's media service can go away under a reader: the next seek opens
    /// the file again, and the request that failed is tried once more (`retried`).
    failed: bool,
    retried: Option<f64>,
    later: Later,
    /// There was an error: read in pieces, this is the running one.
    piece: Option<Piece>,
    landed: Option<f64>,
    exact: bool,
    vp: Vp,
    /// `open_video_gpu`: hands out GPU frames.
    gpu: bool,
    /// See `mf::MfVideo::settle`.
    gpu_size: (u32, u32),
    req_last: (u32, u32),
    req_streak: u32,
    /// The last frames handed out, by (picture time, size): asked again, the same `Arc`.
    last_gpu: Option<(f64, Arc<Frame>)>,
    last_cpu: Option<(f64, Arc<Frame>)>,
    /// The source has an alpha channel: CPU frames are straight-alpha RGBA (`alpha_frame`).
    alpha: bool,
}

// SAFETY: AVFoundation's readers, tracks and cursors may be used from any thread, one at a time, and a source is
// owned and used by one thread at a time (see `mf::MfVideo`).
unsafe impl Send for AvfVideo {}

pub fn open_video(path: &str) -> Result<Box<dyn VideoSource>, String> {
    Ok(Box::new(AvfVideo::open(path, false)?))
}

/// `open_video` for the GPU preview (#158): the same decode handed out as `Frame::gpu` by
/// `VideoSource::frame_gpu`, no pixel copied. Err - the caller opens the source the usual way - for one with an
/// alpha channel, which GPU frames do not carry.
pub fn open_video_gpu(path: &str) -> Result<Box<dyn VideoSource>, String> {
    let v = AvfVideo::open(path, true)?;
    if v.alpha {
        return Err("AVFoundation: zero-copy frames carry no alpha".into());
    }
    Ok(Box::new(v))
}

/// Has ffmpeg the filter its HDR paths need (`zscale`, a build with zimg)? Asked once per ffmpeg found.
pub fn ffmpeg_tonemaps() -> bool {
    use super::ffpipe;
    static KNOWN: Mutex<Option<(std::path::PathBuf, bool)>> = Mutex::new(None);
    let Some(exe) = ffpipe::ffmpeg_exe() else { return false };
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = known.as_ref().filter(|k| k.0 == exe) {
        return k.1;
    }
    // (an unknown filter is only a line of text: ffmpeg exits with 0 either way)
    let out = ffpipe::command(&exe).args(["-hide_banner", "-h", "filter=zscale"]).stdin(std::process::Stdio::null()).output();
    let yes = out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("Filter zscale"));
    *known = Some((exe, yes));
    yes
}

/// PQ or HLG by the format description.
fn is_hdr(f: &CMFormatDescription) -> bool {
    // SAFETY: constant keys
    let trc = unsafe { extension(f, kCMFormatDescriptionExtension_TransferFunction) };
    trc.and_then(|t| t.downcast::<CFString>().ok()).is_some_and(|t| {
        let t = t.to_string();
        t.contains("2084") || t.contains("2100_HLG") || t.contains("HLG")
    })
}

impl AvfVideo {
    fn open(path: &str, gpu: bool) -> Result<AvfVideo, String> {
        let m = open_media(path, None)?;
        let track = m.video.ok_or("AVFoundation: no video stream")?;
        autoreleasepool(|_| {
            let f = format_of(&track).ok_or("AVFoundation: no video format")?;
            let codec = fourcc(&track);
            // SAFETY: getters of a loaded track, constant keys
            let (alpha, tagged, cursors) = unsafe {
                if !track.isDecodable() {
                    let name = String::from_utf8_lossy(&codec).trim().to_string();
                    return Err(format!("AVFoundation: no decoder for {name} on this Mac"));
                }
                let yes = |k| extension(&f, k).and_then(|v| v.downcast::<CFBoolean>().ok()).is_some_and(|b| b.as_bool());
                (
                    yes(kCMFormatDescriptionExtension_ContainsAlphaChannel),
                    extension(&f, kCMFormatDescriptionExtension_YCbCrMatrix).is_some(),
                    track.canProvideSampleCursors(),
                )
            };
            let turn = turn_of(&track);
            let (w, h) = coded_size(&f);
            if w == 0 || h == 0 || w > 16384 || h > 16384 {
                return Err(format!("AVFoundation: bad picture size {w}x{h}"));
            }
            let size = turn.size((w, h));
            // SAFETY: getter
            let min = secs(unsafe { track.minFrameDuration() });
            let fps = frame_rate(&track);
            let step = if min > 0.0 { min } else if fps > 0.0 { 1.0 / fps } else { 1.0 / 30.0 };
            let vp = Vp::new(turn, is_hdr(&f))?;
            let end = end_of(&track) - m.origin;
            let mut v = AvfVideo {
                path: path.to_string(),
                settings: video_settings(alpha),
                segs: segments(&track),
                cursors,
                origin: m.origin,
                size,
                tol: (step * 0.3).min(0.005),
                step,
                // (a JPEG is BT.601 by its own standard, and the decoder says so)
                matrix: (!tagged && codec != *b"jpeg").then(|| matrix_of(h >= 720)),
                reader: None,
                run: VecDeque::new(),
                at: 0,
                keep: (KEEP_BYTES / (w as usize * h as usize * 3 / 2)).clamp(2, 240),
                from: 0.0,
                eof: false,
                end,
                full_end: end,
                failed: false,
                retried: None,
                later: Later::default(),
                piece: None,
                landed: None,
                exact: false,
                vp,
                gpu,
                gpu_size: (0, 0),
                req_last: (0, 0),
                req_streak: 0,
                last_gpu: None,
                last_cpu: None,
                alpha,
                asset: m.asset,
                track,
            };
            // Decode the first picture now: a codec that does not decode shows at open (so Auto falls back to
            // ffmpeg), and the usual first request, at 0, finds it.
            if !v.seek(0.0) || !v.read_until(0.0) {
                let e = v.reader.as_ref().and_then(|r| r.error()).unwrap_or_else(|| "nothing decoded".into());
                return Err(format!("AVFoundation: cannot decode the first video frame: {e}"));
            }
            Ok(v)
        })
    }

    /// The sample shown at content time `t`: its start in the file (exactly) and the content time of the
    /// keyframe it is decoded from. None: not known (no cursors, a sped-up edit).
    fn locate(&self, t: f64) -> Option<(CMTime, f64)> {
        if !self.cursors {
            return None;
        }
        let at = t + self.origin;
        let seg = self.segs.iter().rev().find(|s| at >= secs(s.dst) - 1e-9).or(self.segs.first())?;
        if !seg.plain {
            return None;
        }
        // SAFETY: value arithmetic, and cursors of a loaded track
        unsafe {
            let (src, dst) = (secs(seg.src), secs(seg.dst));
            if at < dst - 1e-9 {
                // before the track starts the reader would make up black frames: its first picture instead
                return Some((seg.dst, (dst - self.origin).max(0.0)));
            }
            let inside = (at - dst).clamp(0.0, (seg.len - 1e-6).max(0.0));
            let want = CMTime::with_seconds(src + inside, 1_000_000_000);
            let c = self.track.makeSampleCursorWithPresentationTimeStamp(want)?;
            let to_file = |p: CMTime| p.subtract(seg.src).add(seg.dst);
            let mut start = to_file(c.presentationTimeStamp());
            if secs(start) > at + 1e-6 {
                return None; // (a cursor that rounds up: let the reader find the frame)
            }
            if secs(start) < dst {
                start = seg.dst; // the edit begins inside this frame
            }
            let key = c.copy();
            for _ in 0..20_000 {
                let s = key.currentSampleSyncInfo();
                if s.sampleIsFullSync.as_bool() || s.sampleIsPartialSync.as_bool() || key.stepInDecodeOrderByCount(-1) == 0 {
                    break;
                }
            }
            let landed = secs(to_file(key.presentationTimeStamp())).min(secs(start)) - self.origin;
            Some((start, landed.max(0.0)))
        }
    }

    /// Start reading at the picture shown at content time `t`. False when the reader would not.
    fn seek(&mut self, t: f64) -> bool {
        self.reader = None; // the old one stops first: two would share the decoder
        if std::mem::take(&mut self.failed) {
            self.piece = Some(Piece { from: t, to: t, len: PIECE, most: f64::INFINITY, brought: false });
            self.reopen();
        }
        self.run.clear();
        (self.at, self.from) = (0, t);
        self.start(t)
    }

    /// The file from the start: an asset that ran into an error is no good any more.
    fn reopen(&mut self) {
        if let Ok(Media { asset, video: Some(track), .. }) = open_media(&self.path, None) {
            (self.asset, self.track) = (asset, track);
        }
    }

    /// `seek`, keeping the pictures read so far.
    fn start(&mut self, t: f64) -> bool {
        let found = self.locate(t);
        // SAFETY: a value
        let from = found.map_or_else(|| unsafe { CMTime::with_seconds(t + self.origin, 1_000_000_000) }, |f| f.0);
        self.landed = found.map(|f| f.1);
        self.eof = false;
        // (past `t`, not past `from`: the picture shown there may be held for longer than a piece, and the next one
        // would then begin where this one did, for ever)
        let begin = secs(from) - self.origin;
        if let Some(p) = &mut self.piece {
            (p.from, p.to, p.brought) = (begin.max(t), begin.max(t) + p.len, false);
        }
        self.reader = Reader::start(&self.asset, &self.track, &self.settings, from, self.piece.map(|p| p.to - begin)).ok();
        self.failed = self.reader.is_none();
        self.reader.is_some()
    }

    fn cur(&self) -> Option<&Pic> {
        self.run.get(self.at)
    }

    /// The reader's next picture onto the end of `run`; at the end, `eof` (and `end` where the pictures really end).
    fn pull(&mut self) {
        let Some(r) = &self.reader else {
            self.eof = true;
            return;
        };
        for _ in 0..MAX_READS {
            let Some(s) = r.next() else { break };
            // SAFETY: getters of a sample buffer; a video output's image buffers are CVPixelBuffers
            let (pts, buf) = unsafe { (s.presentation_time_stamp(), s.image_buffer()) };
            let Some(buf) = buf else { continue }; // a marker, no picture
            if let Some(m) = self.matrix {
                // SAFETY: CoreVideo's own key and one of its constants
                unsafe { buf.set_attachment(kCVImageBufferYCbCrMatrixKey, m, CVAttachmentMode::ShouldPropagate) };
            }
            let pts = secs(pts) - self.origin;
            if self.run.back().is_some_and(|b| pts <= b.pts + 1e-6) {
                continue; // (a piece begins with the picture the one before it ended on)
            }
            self.run.push_back(Pic { pts, buf });
            if let Some(p) = &mut self.piece {
                p.brought = true;
            }
            return;
        }
        self.eof = true;
        let broke = r.error().is_some();
        if let Some(p) = &mut self.piece {
            if !broke && p.to < self.end - 1e-6 {
                p.len = if p.brought { PIECE } else { (p.len * 2.0).min(p.most) };
                let to = p.to;
                self.start(to);
                return;
            }
            if broke && p.len > PIECE {
                // it met the damage and dropped what lies before it: that comes in shorter pieces
                p.most = (p.len / 2.0).max(PIECE);
                p.len = p.most;
                let from = p.from.max(self.run.back().map_or(0.0, |b| b.pts));
                self.reader = None;
                self.reopen();
                self.start(from);
                return;
            }
        }
        if broke {
            // a damaged file: what decoded is what there is (as `mf` treats a read error)
            self.failed = true;
            self.later.failed();
            let last = self.run.back().map_or(self.from, |c| c.pts + self.step);
            self.end = self.end.min(last);
        }
    }

    /// Read on until the picture shown at `t` is the current one. False when there is none.
    fn read_until(&mut self, t: f64) -> bool {
        loop {
            while self.run.get(self.at + 1).is_some_and(|n| n.pts <= t) {
                self.at += 1;
            }
            while self.at > self.keep {
                self.run.pop_front();
                self.at -= 1;
                self.from = self.run[0].pts;
            }
            // half a frame on there cannot be another picture: no need to wait for it
            let more = self.run.len() <= self.at + 1 && self.cur().is_none_or(|c| t >= c.pts + self.step * 0.5);
            if !more || self.eof {
                return self.cur().is_some();
            }
            self.pull();
            if self.run.len() == 1 {
                self.from = self.run[0].pts.min(t);
            }
        }
    }

    /// Make the picture shown at `t` the current one. False at or past the end, or on an error.
    fn ready(&mut self, t: f64) -> bool {
        let t = t.max(0.0) + self.tol;
        if t >= self.end {
            if t >= self.full_end || !self.later.due() {
                return false;
            }
            // past an error: is it still there?
            let end = std::mem::replace(&mut self.end, self.full_end);
            (self.failed, self.retried) = (true, None); // (`seek` opens the file again)
            self.run.clear();
            let ok = self.ready_now(t);
            if ok {
                self.later = Later::default();
            } else {
                self.end = self.end.min(end);
            }
            return ok;
        }
        self.ready_now(t)
    }

    fn ready_now(&mut self, t: f64) -> bool {
        let have = !self.run.is_empty() && t >= self.from;
        if have && self.cur().is_some_and(|c| t < c.pts) {
            self.at = self.run.iter().rposition(|p| p.pts <= t).unwrap_or(0);
            return true;
        }
        let on = have && {
            let head = self.run.back().map_or(self.from, |p| p.pts);
            // in the same GOP a new reader would decode all of what lies between, and more
            t - head < FWD || self.locate(t).map_or(t - head < FWD_BLIND, |(_, key)| key <= head + 1e-6)
        };
        let ok = (on || self.seek(t)) && self.read_until(t) && t < self.end;
        if !self.failed || self.retried == Some(t) {
            return ok;
        }
        (self.retried, self.end) = (Some(t), self.full_end);
        self.seek(t) && self.read_until(t) && t < self.end
    }

    /// See `mf::MfVideo::settle`.
    fn settle(&mut self, w: u32, h: u32) -> (u32, u32) {
        if (w, h) == self.req_last {
            self.req_streak = self.req_streak.saturating_add(1);
        } else {
            (self.req_last, self.req_streak) = ((w, h), 1);
        }
        if self.gpu_size == (0, 0) || self.req_streak >= STABLE_REQS {
            self.gpu_size = (w, h);
        }
        self.gpu_size
    }

    /// `cur` converted to `w` x `h`.
    fn convert(&mut self, w: u32, h: u32) -> Option<d3d::GpuFrame> {
        match self.vp.frame(&self.run.get(self.at)?.buf, w, h) {
            Ok(g) => Some(g),
            Err(e) => {
                static ONCE: Once = Once::new();
                ONCE.call_once(|| eprintln!("video decode: {e}"));
                None
            }
        }
    }

    /// `cur` at `w` x `h` into `out`: BGRX, or straight-alpha RGBA from a source with alpha.
    fn read_back(&mut self, w: u32, h: u32, out: &mut Frame) -> bool {
        let Some(pts) = self.cur().map(|c| c.pts) else { return false };
        let ok = if self.alpha {
            self.cur().is_some_and(|c| alpha_frame(&c.buf, w, h, out))
        } else {
            self.convert(w, h).is_some_and(|g| g.read(out))
        };
        out.pts = pts;
        ok
    }
}

/// What the reader decodes to: the decoder's own surfaces (whatever their format: one conversion less, and
/// 10 bits stay 10 until `Vp` rounds them), or BGRA where the alpha channel is wanted.
fn video_settings(alpha: bool) -> Retained<NSDictionary<NSString, AnyObject>> {
    let empty = NSDictionary::<NSString, AnyObject>::new();
    let bgra = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
    // SAFETY: CoreVideo's keys are CFStrings, which are NSStrings
    unsafe {
        let key = |k: &'static CFString| &*(k as *const CFString as *const NSString);
        let surface = key(kCVPixelBufferIOSurfacePropertiesKey);
        if alpha {
            NSDictionary::from_slices(
                &[surface, key(kCVPixelBufferPixelFormatTypeKey)],
                &[&*empty as &AnyObject, &*bgra as &AnyObject],
            )
        } else {
            NSDictionary::from_slices(&[surface], &[&*empty as &AnyObject])
        }
    }
}

/// A BGRA picture with alpha as straight-alpha RGBA at `w` x `h`: an area average of premultiplied colour, so
/// what hides under transparent pixels does not bleed into the edges. (The turn is not applied: footage with
/// alpha comes from editors, not from phones held sideways.)
fn alpha_frame(buf: &CVPixelBuffer, w: u32, h: u32, out: &mut Frame) -> bool {
    // SAFETY: constant keys
    let premultiplied = unsafe {
        buf.attachment(kCVImageBufferAlphaChannelModeKey, std::ptr::null_mut())
            .and_then(|m| m.downcast::<CFString>().ok())
            .is_some_and(|m| *m == *kCVImageBufferAlphaChannelMode_PremultipliedAlpha)
    };
    let (sw, sh) = (CVPixelBufferGetWidth(buf), CVPixelBufferGetHeight(buf));
    if sw == 0 || sh == 0 {
        return false;
    }
    with_pixels(buf, |p, pitch| {
        out.resize_for_overwrite(w, h);
        // SAFETY: the locked buffer holds `sh` rows of `sw` pixels, `pitch` bytes apart
        let row = |y: usize| unsafe { std::slice::from_raw_parts(p.add(y * pitch), sw * 4) };
        shrink_alpha(row, sw, sh, w as usize, h as usize, premultiplied, &mut out.rgba);
    })
    .is_some()
}

fn shrink_alpha<'a>(
    row: impl Fn(usize) -> &'a [u8],
    sw: usize,
    sh: usize,
    w: usize,
    h: usize,
    premultiplied: bool,
    dst: &mut [u8],
) {
    // source pixels under output pixel i of n: at least one, so a larger output repeats pixels
    let span = |i: usize, n: usize, s: usize| (i * s / n, ((i + 1) * s / n).max(i * s / n + 1));
    let mut acc = vec![[0u32; 4]; w]; // B, G, R (premultiplied, x 255 when straight), A
    for (j, out) in dst.chunks_exact_mut(w * 4).take(h).enumerate() {
        acc.fill([0; 4]);
        let (y0, y1) = span(j, h, sh);
        for y in y0..y1 {
            let src = row(y);
            for (i, a) in acc.iter_mut().enumerate() {
                let (x0, x1) = span(i, w, sw);
                for px in src[x0 * 4..x1 * 4].chunks_exact(4) {
                    let k = if premultiplied { 255 } else { px[3] as u32 };
                    a[0] += px[0] as u32 * k;
                    a[1] += px[1] as u32 * k;
                    a[2] += px[2] as u32 * k;
                    a[3] += px[3] as u32;
                }
            }
        }
        for (i, (d, a)) in out.chunks_exact_mut(4).zip(&acc).enumerate() {
            let (x0, x1) = span(i, w, sw);
            let n = ((x1 - x0) * (y1 - y0)) as u32;
            let un = |v: u32| if a[3] == 0 { 0 } else { ((v + a[3] / 2) / a[3]).min(255) as u8 };
            d.copy_from_slice(&[un(a[2]), un(a[1]), un(a[0]), ((a[3] + n / 2) / n) as u8]);
        }
    }
}

impl VideoSource for AvfVideo {
    fn size(&self) -> (u32, u32) {
        self.size
    }
    fn frame_at(&mut self, t: f64, w: u32, h: u32, out: &mut Frame) -> bool {
        autoreleasepool(|_| {
            if w == 0 || h == 0 || !self.ready(t) || !self.read_back(w, h, out) {
                return false;
            }
            out.make_rgba();
            true
        })
    }
    fn set_exact(&mut self, on: bool) {
        self.exact = on;
    }
    fn seek_landed(&self) -> Option<f64> {
        self.landed
    }
    /// See `mf::MfVideo::frame_gpu`: None sends the caller to `frame_shared`.
    fn frame_gpu(&mut self, t: f64, w: u32, h: u32) -> Option<Arc<Frame>> {
        if !self.gpu || self.exact || w == 0 || h == 0 || self.vp.failed() || self.vp.live() >= d3d::MAX_LIVE {
            return None;
        }
        autoreleasepool(|_| {
            if !self.ready(t) {
                return None;
            }
            let (w, h) = self.settle(w, h);
            let pts = self.cur()?.pts;
            if let Some((p, f)) = &self.last_gpu {
                if *p == pts && (f.width, f.height) == (w, h) {
                    return Some(f.clone());
                }
            }
            self.last_gpu = None; // its surface may go back to the pool before the next is taken
            let g = self.convert(w, h)?;
            let f = Arc::new(Frame { width: w, height: h, pts, gpu: Some(Arc::new(g)), ..Frame::default() });
            self.last_gpu = Some((pts, f.clone()));
            Some(f)
        })
    }
    /// One copy, out of the converted surface; the same frame asked again is the same `Arc`.
    fn frame_shared(&mut self, t: f64, w: u32, h: u32, spare: &mut Vec<Frame>) -> Option<Arc<Frame>> {
        autoreleasepool(|_| {
            if w == 0 || h == 0 || !self.ready(t) {
                return None;
            }
            let pts = self.cur()?.pts;
            if let Some((p, f)) = &self.last_cpu {
                if *p == pts && (f.width, f.height) == (w, h) {
                    return Some(f.clone());
                }
            }
            // the last frame's buffer again when nobody holds it any more
            let old = self.last_cpu.take().and_then(|(_, f)| Arc::try_unwrap(f).ok());
            let mut f = old.or_else(|| spare.pop()).unwrap_or_default();
            if !self.read_back(w, h, &mut f) {
                spare.push(f);
                return None;
            }
            let f = Arc::new(f);
            self.last_cpu = Some((pts, f.clone()));
            Some(f)
        })
    }
}

// ---------------------------------------------------------------- audio

struct AvfAudio {
    path: String,
    stream: usize,
    /// See `AvfVideo`.
    failed: bool,
    retried: Option<i64>,
    later: Later,
    /// Up to this frame, see `AvfVideo`.
    piece: Option<i64>,
    asset: Retained<AVURLAsset>,
    track: Retained<AVAssetTrack>,
    settings: Retained<NSDictionary<NSString, AnyObject>>,
    origin: f64,
    duration: f64,
    /// The rate the reader delivers: the sound's own (`resample` makes 48 kHz of it).
    rate: u32,
    rs: Resampler,
    reader: Option<Reader>,
    /// Decoded stereo at `rate`; `fifo_pos` = the number of its first frame (content time x rate), valid when
    /// `located`.
    fifo: Vec<f32>,
    fifo_pos: i64,
    located: bool,
    /// The number of the frame after the last (known once the end was read).
    eof_at: Option<i64>,
    /// Where the sound starts (a track may start later than the file).
    first: i64,
}

// SAFETY: see `AvfVideo`.
unsafe impl Send for AvfAudio {}

pub fn open_audio(path: &str, stream: usize) -> Result<Box<dyn AudioSource>, String> {
    let m = open_media(path, Some(stream))?;
    if mkv::mp4_sounds(path).is_some_and(|n| n != m.audio.len()) {
        return Err("AVFoundation: a sound track of this file is unknown to macOS".into());
    }
    let track = m.audio.get(stream).cloned().flatten().ok_or_else(|| format!("AVFoundation: no audio stream {stream}"))?;
    // Dolby's decoder here drops its own 256 samples of delay, on top of what the edit list drops, and not
    // after a seek: 5 ms off, or a jump. ffmpeg's is right; without ffmpeg, 5 ms is better than silence.
    if matches!(&autoreleasepool(|_| fourcc(&track)), b"ac-3" | b"ec-3") {
        if let Ok(a) = super::ffpipe::open_audio(path, stream) {
            return Ok(a);
        }
    }
    Ok(Box::new(AvfAudio::open(path, stream, m, track)?))
}

/// Interleaved f32 stereo at `rate` (a surround track is mixed down as ffmpeg does it).
fn pcm_settings(rate: u32) -> Retained<NSDictionary<NSString, AnyObject>> {
    let int = |v: u32| NSNumber::new_i32(v as i32);
    let (yes, no) = (NSNumber::new_bool(true), NSNumber::new_bool(false));
    let (pcm, rate, ch, bits) = (int(kAudioFormatLinearPCM), int(rate), int(CHANNELS as u32), int(32));
    // SAFETY: AVFAudio's constant keys, each with the kind of value it documents
    let pairs: [(Option<&NSString>, &NSNumber); 7] = unsafe {
        [
            (AVFormatIDKey, &pcm),
            (AVSampleRateKey, &rate),
            (AVNumberOfChannelsKey, &ch),
            (AVLinearPCMBitDepthKey, &bits),
            (AVLinearPCMIsFloatKey, &yes),
            (AVLinearPCMIsBigEndianKey, &no),
            (AVLinearPCMIsNonInterleaved, &no),
        ]
    };
    let (keys, values): (Vec<&NSString>, Vec<&AnyObject>) =
        pairs.iter().filter_map(|(k, v)| Some(((*k)?, *v as &AnyObject))).unzip();
    NSDictionary::from_slices(&keys, &values)
}

impl AvfAudio {
    fn open(path: &str, stream: usize, m: Media, track: Retained<AVAssetTrack>) -> Result<AvfAudio, String> {
        autoreleasepool(|_| {
            // SAFETY: getter of a loaded track
            if !unsafe { track.isDecodable() } {
                return Err("AVFoundation: no decoder for this sound".to_string());
            }
            let own = basic_of(&track).map_or(0.0, |b| b.mSampleRate);
            let rate = if (8000.0..=192_000.0).contains(&own) { own as u32 } else { SAMPLE_RATE };
            let mut a = AvfAudio {
                path: path.to_string(),
                stream,
                failed: false,
                retried: None,
                later: Later::default(),
                piece: None,
                settings: pcm_settings(rate),
                rate,
                rs: Resampler::new(rate),
                origin: m.origin,
                duration: m.duration,
                asset: m.asset,
                track,
                reader: None,
                fifo: Vec::new(),
                fifo_pos: 0,
                located: false,
                eof_at: None,
                first: 0,
            };
            // Decode the first samples now: what does not decode shows at open (so Auto falls back to ffmpeg), and
            // the usual first read, at 0, finds them.
            a.seek(0);
            for _ in 0..MAX_READS {
                if a.located || !a.decode_more(0) {
                    break;
                }
            }
            if !a.located {
                return Err("AVFoundation: cannot decode the first audio samples".into());
            }
            a.first = a.fifo_pos;
            Ok(a)
        })
    }

    fn fifo_end(&self) -> i64 {
        self.fifo_pos + (self.fifo.len() / CHANNELS) as i64
    }

    fn seek(&mut self, f0: i64) -> bool {
        let start = (f0 - (self.rate / AUDIO_PREROLL) as i64).max(0);
        self.fifo.clear();
        self.located = false;
        self.reader = None;
        if std::mem::take(&mut self.failed) {
            self.piece = Some(0);
            if let Ok(m) = open_media(&self.path, Some(self.stream)) {
                if let Some(track) = m.audio.get(self.stream).cloned().flatten() {
                    (self.asset, self.track) = (m.asset, track);
                }
            }
        }
        self.start(start)
    }

    /// Read from frame `start` on (what is in the FIFO stays).
    fn start(&mut self, start: i64) -> bool {
        // SAFETY: value arithmetic; whole frames after the origin
        let from =
            unsafe { CMTime::with_seconds(self.origin, 1_000_000_000).add(CMTime::new(start, self.rate as i32)) };
        self.piece = self.piece.map(|_| start + (PIECE * self.rate as f64) as i64);
        self.reader = Reader::start(&self.asset, &self.track, &self.settings, from, self.piece.map(|_| PIECE)).ok();
        self.failed = self.reader.is_none();
        self.reader.is_some()
    }

    /// Decode one more buffer into the FIFO. False at the end or on an error.
    fn decode_more(&mut self, f0: i64) -> bool {
        let Some(s) = self.reader.as_ref().and_then(|r| r.next()) else {
            self.failed = self.reader.as_ref().is_none_or(|r| r.error().is_some());
            if self.failed && self.retried != Some(f0) {
                self.retried = Some(f0);
                return self.seek(f0);
            }
            if let Some(to) = self.piece.filter(|to| !self.failed && (*to as f64) < self.duration * self.rate as f64) {
                return self.start(to);
            }
            if self.failed {
                self.later.failed();
            }
            let e = if self.located { self.fifo_end() } else { f0 };
            self.eof_at = Some(self.eof_at.map_or(e, |x| x.min(e)));
            return false;
        };
        // SAFETY: getters of a sample buffer; the copy is bounded by the block's own length
        unsafe {
            let Some(block) = s.data_buffer() else { return true };
            let n = block.data_length() / 4;
            if n == 0 {
                return true;
            }
            let at = ((secs(s.presentation_time_stamp()) - self.origin) * self.rate as f64).round() as i64;
            if !self.located {
                (self.fifo_pos, self.located) = (at, true);
            } else if at > self.fifo_end() + self.rate as i64 / 100 {
                // an edit left a hole here: silence until the sound goes on
                let gap = (at - self.fifo_end()).min(60 * self.rate as i64) as usize;
                self.fifo.resize(self.fifo.len() + gap * CHANNELS, 0.0);
            }
            let old = self.fifo.len();
            self.fifo.resize(old + n, 0.0);
            let to = std::ptr::NonNull::new_unchecked(self.fifo.as_mut_ptr().add(old) as *mut std::ffi::c_void);
            if block.copy_data_bytes(0, n * 4, to) != 0 {
                self.fifo.truncate(old);
            }
        }
        true
    }
}

impl AudioSource for AvfAudio {
    fn duration(&self) -> f64 {
        self.duration
    }
    fn read_at(&mut self, t: f64, out: &mut [f32]) {
        out.fill(0.0);
        let n = (out.len() / CHANNELS) as i64;
        if n == 0 {
            return;
        }
        let m = (t.max(0.0) * SAMPLE_RATE as f64).round() as i64;
        // the frames of the source this block is made of (the kernel reaches a little past both ends)
        let (f0, f1) = self.rs.span(m, n);
        let mut past = None; // the error this block lies behind
        if self.eof_at.is_some_and(|e| f0 >= e) {
            if !self.later.due() {
                return;
            }
            past = self.eof_at.take();
            (self.failed, self.retried, self.located) = (true, None, false); // (`seek` opens the file again)
        }
        autoreleasepool(|_| {
            let before = self.located && f0 < self.fifo_pos && self.fifo_pos > self.first;
            let ahead = self.located && f0 > self.fifo_end() + (self.rate / AUDIO_FWD) as i64;
            if (!self.located || before || ahead) && !self.seek(f0) {
                return;
            }
            let mut reads = 0;
            while !(self.located && self.fifo_end() >= f1) && reads < MAX_READS {
                reads += 1;
                if !self.decode_more(f0) {
                    break;
                }
            }
        });
        if let Some(e) = past {
            if self.failed {
                self.eof_at = Some(self.eof_at.map_or(e, |x| x.min(e)));
            } else {
                self.later = Later::default();
            }
        }
        if !self.located {
            return;
        }
        self.rs.run(&self.fifo, self.fifo_pos, m, out);
        // Drop everything before this block (a repeat read of the same t stays free).
        let drop = ((f0 - self.fifo_pos).max(0) as usize).min(self.fifo.len() / CHANNELS);
        if drop > 0 {
            self.fifo.drain(..drop * CHANNELS);
            self.fifo_pos += drop as i64;
        }
    }
}

#[path = "mkv.rs"]
mod mkv;
#[path = "resample.rs"]
mod resample;

#[cfg(test)]
#[path = "avf_tests.rs"]
mod tests;
