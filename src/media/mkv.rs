//! Matroska and WebM for AVFoundation (`avf`), which opens neither - though it decodes what is usually inside:
//! H.264 and HEVC from OBS, VP9 and Opus from the web. Media Foundation reads them on Windows; through the ffmpeg
//! pipe a 4K recording does not play.
//!
//! No stream is copied. `movie` writes a REFERENCE movie to the cache: an MP4 header whose sample tables give, for
//! every frame, where in the original file its bytes lie (`dref` with a URL, which AVFoundation follows between
//! local files). Matroska stores these codecs' frames exactly as MP4 does, so the header is all that is missing -
//! about 30 bytes a frame, 7 MB for an hour at 60 fps. To make it, the file's block headers are read once.
//!
//! What cannot be done this way - other codecs, compressed or cropped tracks, transparent WebM - is an error, and
//! ffmpeg plays the file as before. So does the first opening of a file so big that reading its block headers takes
//! a while: that goes on in the background and the next opening finds the movie.

use crate::model::{Asset, AudioStreamInfo, ClipKind};
use std::collections::HashMap;
use std::fs::File;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How long an opening waits for the block headers to be read before it leaves that to the background.
const WAIT: Duration = Duration::from_millis(1500);
/// Reference movies not used for this long are deleted (they are made again when needed).
const KEEP: Duration = Duration::from_secs(60 * 24 * 3600);

pub fn is_matroska(ext: &str) -> bool {
    matches!(ext, "mkv" | "webm" | "mka" | "mk3d")
}

// ---------------------------------------------------------------- reading

/// Positioned reads through a window: block headers lie close together where the frames are small.
struct Bytes<'a> {
    file: &'a File,
    len: u64,
    buf: Vec<u8>,
    at: u64,
}

impl Bytes<'_> {
    fn new(file: &File) -> std::io::Result<Bytes<'_>> {
        Ok(Bytes { len: file.metadata()?.len(), file, buf: Vec::new(), at: 0 })
    }
    /// `n` (small) bytes at `pos`; fewer at the end of the file.
    fn get(&mut self, pos: u64, n: usize) -> &[u8] {
        let inside = pos >= self.at && pos.saturating_add(n as u64) <= self.at + self.buf.len() as u64;
        if !inside {
            self.buf.resize(n.max(4096), 0);
            let mut have = 0;
            while have < self.buf.len() {
                match self.file.read_at(&mut self.buf[have..], pos + have as u64) {
                    Ok(0) | Err(_) => break,
                    Ok(k) => have += k,
                }
            }
            self.buf.truncate(have);
            self.at = pos;
        }
        let from = (pos - self.at) as usize;
        &self.buf[from.min(self.buf.len())..(from + n).min(self.buf.len())]
    }
    /// An EBML number at `pos` and its length; an ID keeps its marker bit, an unknown size is None.
    fn vint(&mut self, pos: u64, id: bool) -> Option<(Option<u64>, u64)> {
        let b = self.get(pos, 8);
        let (v, n) = vint(b)?;
        Some(if id { (Some(v), n) } else { (sized(v, n), n) })
    }
    /// The element at `pos`: (id, where its data starts, where it ends - None when it does not say).
    fn element(&mut self, pos: u64) -> Option<(u64, u64, Option<u64>)> {
        let (id, a) = self.vint(pos, true)?;
        let (size, b) = self.vint(pos + a, false)?;
        Some((id?, pos + a + b, size.map(|s| pos + a + b + s)))
    }
}

/// The number at the head of `b`, marker included, and its length.
fn vint(b: &[u8]) -> Option<(u64, u64)> {
    let first = *b.first()?;
    let n = first.leading_zeros() as usize + 1;
    if n > 8 || b.len() < n {
        return None;
    }
    Some((b[..n].iter().fold(0, |v, b| v << 8 | *b as u64), n as u64))
}

/// A size without its marker; all ones means "unknown".
fn sized(v: u64, n: u64) -> Option<u64> {
    let mask = (1u64 << (7 * n)) - 1;
    (v & mask != mask).then_some(v & mask)
}

fn uint(b: &[u8]) -> u64 {
    b.iter().take(8).fold(0, |v, b| v << 8 | *b as u64)
}
fn float(b: &[u8]) -> f64 {
    match b.len() {
        4 => f32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f64,
        8 => f64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
        _ => 0.0,
    }
}
fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).trim_end_matches('\0').to_string()
}

/// The children of a small element read whole: (id, data).
fn children(b: &[u8]) -> impl Iterator<Item = (u64, &[u8])> {
    let mut at = 0usize;
    std::iter::from_fn(move || {
        let (id, n) = vint(&b[at..])?;
        let (v, m) = vint(&b[at + n as usize..])?;
        let from = at + (n + m) as usize;
        let len = sized(v, m).map(|s| s as usize).filter(|s| *s <= b.len() - from)?;
        at = from + len;
        Some((id, &b[from..at]))
    })
}

#[derive(Clone, Default, Debug)]
struct Track {
    number: u64,
    /// 1 video, 2 audio.
    kind: u64,
    codec: String,
    private: Vec<u8>,
    /// Nanoseconds per frame, 0 = not said.
    frame_ns: u64,
    delay_ns: u64,
    language: String,
    title: String,
    width: u32,
    height: u32,
    rate: f64,
    channels: u32,
    /// (primaries, transfer, matrix, full range), where said.
    colour: Option<[u8; 4]>,
    /// Degrees the picture has to be turned by, clockwise.
    turn: i32,
    /// Why this track is left to ffmpeg.
    refuse: Option<&'static str>,
}

struct Header {
    tracks: Vec<Track>,
    /// Nanoseconds per timestamp unit.
    scale: u64,
    duration: f64,
    /// Where the segment's elements start and end.
    from: u64,
    to: u64,
    /// Where the index of keyframes is, when the file has one.
    cues: Option<u64>,
}

fn track(b: &[u8]) -> Track {
    let mut t = Track { language: "eng".into(), rate: 8000.0, channels: 1, ..Track::default() };
    for (id, d) in children(b) {
        match id {
            0xD7 => t.number = uint(d),
            0x83 => t.kind = uint(d),
            0x86 => t.codec = text(d),
            0x63A2 => t.private = d.to_vec(),
            0x23E383 => t.frame_ns = uint(d),
            0x56AA => t.delay_ns = uint(d),
            0x22B59C => t.language = text(d),
            0x536E => t.title = text(d),
            0x6D80 => t.refuse = Some("its frames are compressed or encrypted"),
            0xE0 => {
                for (id, d) in children(d) {
                    match id {
                        0xB0 => t.width = uint(d) as u32,
                        0xBA => t.height = uint(d) as u32,
                        0x54AA | 0x54BB | 0x54CC | 0x54DD if uint(d) != 0 => t.refuse = Some("it is cropped"),
                        0x53C0 if uint(d) != 0 => t.refuse = Some("it is see-through"),
                        0x55B0 => {
                            let mut c = [2u8, 2, 2, 0];
                            for (id, d) in children(d) {
                                match id {
                                    0x55BB => c[0] = uint(d) as u8,
                                    0x55BA => c[1] = uint(d) as u8,
                                    0x55B1 => c[2] = uint(d) as u8,
                                    0x55B9 => c[3] = (uint(d) == 2) as u8,
                                    _ => {}
                                }
                            }
                            t.colour = Some(c);
                        }
                        0x7670 => {
                            for (id, d) in children(d) {
                                match id {
                                    0x7675 => t.turn = -float(d).round() as i32,
                                    0x7671 if uint(d) != 0 => t.refuse = Some("it is a 360 degree picture"),
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            0xE1 => {
                for (id, d) in children(d) {
                    match id {
                        0xB5 => t.rate = float(d),
                        0x9F => t.channels = uint(d) as u32,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    if t.turn % 90 != 0 {
        t.refuse = Some("it is turned by an odd angle");
    }
    t.turn = t.turn.rem_euclid(360);
    t
}

const SEGMENT: u64 = 0x1853_8067;
const CLUSTER: u64 = 0x1F43_B675;
const CUES: u64 = 0x1C53_BB6B;

fn header(r: &mut Bytes) -> Option<Header> {
    let (id, _, end) = r.element(0)?;
    if id != 0x1A45_DFA3 {
        return None;
    }
    let mut at = end?;
    let mut h = Header { tracks: Vec::new(), scale: 1_000_000, duration: 0.0, from: 0, to: r.len, cues: None };
    loop {
        let (id, data, end) = r.element(at)?;
        if id == SEGMENT {
            (h.from, h.to) = (data, end.unwrap_or(r.len).min(r.len));
            break;
        }
        at = end?;
    }
    let mut at = h.from;
    let mut units = 0.0;
    while at < h.to {
        let Some((id, data, end)) = r.element(at) else { break };
        if id == CLUSTER {
            break; // the tracks come before the first cluster in every file a player can stream
        }
        let end = end?;
        // (attached fonts and the like are stepped over, not read)
        if matches!(id, 0x1549_A966 | 0x1654_AE6B | 0x114D_9B74) && end - data < 16 << 20 {
            let b = r.get(data, (end - data) as usize).to_vec();
            for (id, d) in children(&b) {
                match id {
                    0x2AD7B1 => h.scale = uint(d).max(1),
                    0x4489 => units = float(d),
                    0xAE => h.tracks.push(track(d)),
                    0x4DBB => {
                        let of = |id: u64| children(d).find(|c| c.0 == id).map(|c| uint(c.1));
                        if of(0x53AB) == Some(CUES) {
                            h.cues = of(0x53AC).and_then(|p| h.from.checked_add(p));
                        }
                    }
                    _ => {}
                }
            }
        }
        at = end;
    }
    h.duration = units * h.scale as f64 / 1e9;
    // (a track is two bytes of the file and a hundred here: thousands of them are not a video)
    (1..=128).contains(&h.tracks.len()).then_some(h)
}

// ---------------------------------------------------------------- what is inside

/// Matroska codec name -> ffmpeg's ("" when unknown).
fn codec_name(c: &str) -> &'static str {
    match c {
        "V_MPEG4/ISO/AVC" => "h264",
        "V_MPEGH/ISO/HEVC" => "hevc",
        "V_VP9" => "vp9",
        "V_VP8" => "vp8",
        "V_AV1" => "av1",
        "V_PRORES" => "prores",
        "V_FFV1" => "ffv1",
        "V_THEORA" => "theora",
        "V_MJPEG" => "mjpeg",
        "V_MPEG2" => "mpeg2video",
        "V_MPEG1" => "mpeg1video",
        "V_MPEG4/ISO/ASP" | "V_MPEG4/ISO/SP" | "V_MPEG4/ISO/AP" => "mpeg4",
        "A_OPUS" => "opus",
        "A_VORBIS" => "vorbis",
        "A_MPEG/L3" => "mp3",
        "A_MPEG/L2" => "mp2",
        "A_AC3" => "ac3",
        "A_EAC3" => "eac3",
        "A_DTS" => "dts",
        "A_TRUEHD" => "truehd",
        "A_FLAC" => "flac",
        "A_ALAC" => "alac",
        "A_PCM/INT/LIT" | "A_PCM/INT/BIG" | "A_PCM/FLOAT/IEEE" => "pcm",
        c if c.starts_with("A_AAC") => "aac",
        _ => "",
    }
}

/// How a sound's packets are timed: (time scale, that many units a packet), None = by the Opus packet itself.
fn packets(t: &Track) -> Option<(u32, Option<u32>)> {
    match t.codec.as_str() {
        "A_AAC" => {
            // the config's own rate: with SBR the core runs at half the output's
            let (rate, frame) = aac_config(&t.private)?;
            Some((rate, Some(frame)))
        }
        "A_OPUS" if t.private.len() >= 19 => Some((48000, None)),
        _ => None,
    }
}

/// Rate and frame length of an AudioSpecificConfig.
fn aac_config(b: &[u8]) -> Option<(u32, u32)> {
    const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];
    let bits = (0..16).fold(0u128, |v, i| v << 8 | b.get(i).copied().unwrap_or(0) as u128); // (at most 71 are read)
    let take = |at: u32, n: u32| (bits >> (128 - at - n)) & ((1 << n) - 1);
    let mut at = 5;
    if b.len() < 2 || take(0, 5) == 31 {
        return None;
    }
    let sbr = matches!(take(0, 5), 5 | 29);
    let rate = |at: &mut u32| {
        let i = take(*at, 4) as usize;
        *at += 4;
        if i == 15 {
            *at += 24;
            return Some(take(*at - 24, 24) as u32);
        }
        RATES.get(i).copied()
    };
    let core = rate(&mut at)?;
    at += 4; // channels
    if sbr {
        rate(&mut at)?;
        at += 5; // the core's object type
    }
    Some((core, if take(at, 1) == 1 { 960 } else { 1024 }))
}

/// Opus samples (48 kHz) in a packet, from its first two bytes (RFC 6716, 3.1).
fn opus_samples(b: &[u8]) -> u32 {
    let Some(toc) = b.first() else { return 960 };
    let (config, frames) = (toc >> 3, toc & 3);
    let frame = match config {
        0..=11 => [480, 960, 1920, 2880][config as usize % 4],
        12..=15 => [480, 960][config as usize % 2],
        _ => [120, 240, 480, 960][config as usize % 4],
    };
    frame * match frames {
        0 => 1,
        1 | 2 => 2,
        _ => (b.get(1).copied().unwrap_or(1) & 63) as u32,
    }
}

/// Why this track cannot go through a reference movie; None when it can.
fn unfit(t: &Track) -> Option<&'static str> {
    if t.refuse.is_some() {
        return t.refuse;
    }
    let fit = match t.kind {
        1 => {
            let codec = match t.codec.as_str() {
                "V_MPEG4/ISO/AVC" if t.private.len() > 6 => true,
                "V_MPEGH/ISO/HEVC" if t.private.len() > 22 => true,
                "V_VP9" => super::decodes(*b"vp09"),
                "V_AV1" if t.private.len() >= 4 => super::decodes(*b"av01"),
                _ => false,
            };
            codec && t.width > 0 && t.height > 0
        }
        2 => packets(t).is_some(),
        _ => false,
    };
    (!fit).then_some("macOS does not decode its codec")
}

/// The library's facts about the file, from its header alone.
pub fn probe(path: &str) -> Result<Asset, String> {
    let file = File::open(path).map_err(|e| format!("AVFoundation: {e}"))?;
    let h = Bytes::new(&file).ok().and_then(|mut r| header(&mut r)).ok_or("AVFoundation: not a readable Matroska file")?;
    let mut a = Asset {
        id: 0,
        path: path.to_string(),
        kind: ClipKind::Audio,
        duration: h.duration,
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
    if h.duration <= 0.0 || !h.duration.is_finite() {
        return Err("AVFoundation: a Matroska file without a duration".into()); // ffprobe measures the packets
    }
    for t in h.tracks.iter().filter(|t| t.kind == 2) {
        a.audio_streams.push(AudioStreamInfo {
            index: a.audio_streams.len(),
            channels: t.channels,
            sample_rate: t.rate as u32,
            language: t.language.clone(),
            title: t.title.clone(),
            codec: codec_name(&t.codec).into(),
        });
    }
    if let Some(v) = h.tracks.iter().find(|t| t.kind == 1) {
        let lying = v.turn % 180 != 0;
        a.kind = ClipKind::Video;
        (a.width, a.height) = if lying { (v.height, v.width) } else { (v.width, v.height) };
        a.fps = if v.frame_ns > 0 { 1e9 / v.frame_ns as f64 } else { 0.0 };
        a.codec = codec_name(&v.codec).into();
        if a.fps <= 0.0 {
            return Err("AVFoundation: a Matroska file without a frame rate".into());
        }
    } else {
        a.codec = a.audio_streams.first().ok_or("AVFoundation: no audio or video streams")?.codec.clone();
    }
    Ok(a)
}

// ---------------------------------------------------------------- the blocks

/// One frame: where its bytes are, when it is shown (timestamp units), whether decoding can start on it.
#[derive(Clone, Copy)]
struct Sample {
    at: u64,
    len: u32,
    ts: i64,
    key: bool,
}

/// Threads reading block headers: each read waits for the disk (0.1 ms on one that has not cached the file), and
/// an SSD answers many at once - one after the other, an hour of recording would take half a minute.
const READERS: usize = 16;
/// The most frames an index is made for (32 bytes each while it is): 14 hours of 60 fps with two sounds. A file can
/// claim far more than it could hold in earnest.
const MOST: usize = 1 << 23;

/// Where clusters start, by the file's own index; just the start of the data when it has none.
fn clusters(r: &mut Bytes, h: &Header) -> Vec<u64> {
    let mut at = vec![h.from];
    let index = h.cues.and_then(|c| r.element(c)).filter(|(id, ..)| *id == CUES);
    if let Some((_, data, Some(end))) = index {
        if end <= r.len && end - data < 64 << 20 {
            let b = r.get(data, (end - data) as usize).to_vec();
            for (_, point) in children(&b).filter(|c| c.0 == 0xBB) {
                for (_, place) in children(point).filter(|c| c.0 == 0xB7) {
                    at.extend(children(place).filter(|c| c.0 == 0xF1).filter_map(|c| h.from.checked_add(uint(c.1))));
                }
            }
        }
    }
    at.sort_unstable();
    at.dedup();
    // an index that points anywhere but at clusters is not used
    let good = at[1..].iter().step_by((at.len() / 8).max(1)).all(|p| r.element(*p).is_some_and(|e| e.0 == CLUSTER));
    if !good {
        at.truncate(1);
    }
    at
}

/// Every frame of the tracks numbered `wanted`, in the order of the file; an error when there are over `most`.
fn samples(file: &File, h: &Header, wanted: &[u64], most: usize) -> std::io::Result<Vec<Vec<Sample>>> {
    let starts = clusters(&mut Bytes::new(file)?, h);
    let each = starts.len().div_ceil(READERS);
    let parts: Vec<(u64, u64)> = (0..starts.len())
        .step_by(each)
        .map(|i| (starts[i], starts.get(i + each).copied().unwrap_or(h.to)))
        .collect();
    let left = AtomicUsize::new(most);
    let read = |(from, to)| samples_in(&mut Bytes::new(file)?, from, to, wanted, &left).ok_or_else(|| std::io::Error::other("too many frames"));
    let mut out: Vec<Vec<Sample>> = vec![Vec::new(); wanted.len()];
    let done: Vec<_> = std::thread::scope(|s| {
        let work: Vec<_> = parts.into_iter().map(|p| s.spawn(move || read(p))).collect();
        work.into_iter().map(|w| w.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
    });
    for part in done {
        for (all, some) in out.iter_mut().zip(part?) {
            all.extend(some);
        }
    }
    Ok(out)
}

/// `samples` of the elements between `from` and `to`, taken off what is `left`; None when that runs out.
fn samples_in(r: &mut Bytes, from: u64, to: u64, wanted: &[u64], left: &AtomicUsize) -> Option<Vec<Vec<Sample>>> {
    let mut out: Vec<Vec<Sample>> = vec![Vec::new(); wanted.len()];
    let mut at = from;
    let mut cluster = 0i64;
    // one flat walk: a cluster (and a block group) is stepped into, so one that does not say its size needs no
    // special care - whatever follows it is simply the next element
    let mut group: Option<(usize, usize, bool, u64)> = None; // (track, first sample, has references, end)
    while at < to {
        let Some((id, data, end)) = r.element(at) else { break };
        if let Some((t, first, refs, stop)) = group {
            if at >= stop {
                for s in &mut out[t][first..] {
                    s.key = !refs;
                }
                group = None;
            }
        }
        match (id, end) {
            (CLUSTER, _) => at = data,
            (0xE7, Some(e)) => {
                cluster = uint(r.get(data, (e - data).min(8) as usize)) as i64;
                at = e;
            }
            (0xA0, Some(e)) => {
                group = Some((usize::MAX, 0, false, e));
                at = data;
            }
            (0xA3 | 0xA1, Some(e)) => {
                if let Some(i) = block(r, data, e, cluster, wanted, &mut out) {
                    let n = out[i.0].len() - i.1;
                    left.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |l| l.checked_sub(n)).ok()?;
                    if let Some(g) = &mut group {
                        (g.0, g.1) = i;
                    }
                }
                at = e;
            }
            (0xFB, Some(e)) => {
                if let Some(g) = &mut group {
                    g.2 = true;
                }
                at = e;
            }
            (_, Some(e)) => at = e,
            (_, None) => break,
        }
        // a group around a track nobody asked for
        if group.is_some_and(|g| g.0 == usize::MAX && at >= g.3) {
            group = None;
        }
    }
    if let Some((t, first, refs, _)) = group.filter(|g| g.0 != usize::MAX) {
        for s in &mut out[t][first..] {
            s.key = !refs;
        }
    }
    Some(out)
}

/// The frames of the block at `data`..`end` (several when it is laced); (track, index of the first). None for one
/// that contradicts itself: every frame has a byte at least, and lies inside the block.
fn block(r: &mut Bytes, data: u64, end: u64, cluster: i64, wanted: &[u64], out: &mut [Vec<Sample>]) -> Option<(usize, usize)> {
    if end > r.len || end - data > u32::MAX as u64 {
        return None; // the file was cut off inside this frame
    }
    let head = r.get(data, 12).to_vec();
    let (number, n) = vint(&head)?;
    let t = wanted.iter().position(|w| Some(*w) == sized(number, n))?;
    let rest = head.get(n as usize..n as usize + 3)?;
    let (ts, flags) = (cluster.checked_add(i16::from_be_bytes([rest[0], rest[1]]) as i64)?, rest[2]);
    let first = out[t].len();
    let mut at = data + n + 3;
    let mut push = |at: u64, len: u64| out[t].push(Sample { at, len: len as u32, ts, key: flags & 0x80 != 0 });
    let lacing = flags >> 1 & 3;
    if at >= end {
        return None;
    }
    if lacing == 0 {
        push(at, end - at);
        return Some((t, first));
    }
    let count = *r.get(at, 1).first()? as u64 + 1;
    at += 1;
    if count > end - at {
        return None;
    }
    let mut sizes = Vec::new();
    match lacing {
        2 => sizes = vec![(end - at) / count; count as usize - 1],
        1 => {
            for _ in 1..count {
                let mut size = 0u64;
                loop {
                    let b = *r.get(at, 1).first()?;
                    at += 1;
                    size += b as u64;
                    if b != 255 {
                        break;
                    }
                }
                sizes.push(size);
            }
        }
        _ => {
            let mut size = 0i64;
            for i in 1..count {
                let (v, n) = vint(r.get(at, 8))?;
                let v = sized(v, n)? as i64;
                // the first is a size, the others are differences around the middle of their range
                size = if i == 1 { v } else { size + v - ((1i64 << (7 * n - 1)) - 1) };
                at += n;
                sizes.push(u64::try_from(size).ok().filter(|s| *s < end - data)?);
            }
        }
    }
    let last = end.checked_sub(at)?.checked_sub(sizes.iter().sum())?;
    if last == 0 || sizes.contains(&0) {
        return None;
    }
    for s in sizes.into_iter().chain([last]) {
        push(at, s);
        at += s;
    }
    Some((t, first))
}

// ---------------------------------------------------------------- the movie

fn boxed(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let n: usize = parts.iter().map(|p| p.len()).sum();
    let mut b = Vec::with_capacity(n + 8);
    b.extend(((n + 8) as u32).to_be_bytes());
    b.extend(kind);
    parts.iter().for_each(|p| b.extend(*p));
    b
}
/// How many sound tracks an MP4 / QuickTime file has. AVFoundation keeps quiet about one it does not know (MP3 in
/// an .mp4), and the ones after it would then answer to the wrong number. None: not that kind of file.
pub fn mp4_sounds(path: &str) -> Option<usize> {
    let file = File::open(path).ok()?;
    let mut r = Bytes::new(&file).ok()?;
    let (mut todo, mut n, mut movie) = (vec![(0u64, r.len)], 0, false);
    while let Some((mut at, end)) = todo.pop() {
        while at + 8 <= end {
            let head = r.get(at, 32).to_vec();
            let (len, skip) = match uint(head.get(..4)?) {
                1 => (uint(head.get(8..16)?), 16),
                0 => (end - at, 8),
                n => (n, 8),
            };
            if len < skip {
                return None;
            }
            let next = at.saturating_add(len).min(end); // (a crafted length must not lead back)
            match &head[4..8] {
                b"moov" | b"trak" | b"mdia" => {
                    movie = true;
                    todo.push((at + skip, next));
                }
                b"hdlr" if head.get(16..20) == Some(b"soun") => n += 1,
                _ => {}
            }
            at = next;
        }
    }
    movie.then_some(n)
}

/// The numbers of a box's body, each as big-endian bytes.
macro_rules! be {
    ($($v:expr),* $(,)?) => {{ let mut b: Vec<u8> = Vec::new(); $( b.extend($v.to_be_bytes()); )* b }};
}

/// The media timescale of a picture track: microseconds.
const US: i64 = 1_000_000;

/// A track's timing and tables, whatever it holds.
struct Timed {
    scale: u32,
    /// (samples running, units each).
    stts: Vec<(u32, u32)>,
    ctts: Vec<(u32, u32)>,
    /// (length in movie units, media time or -1 for a hole).
    edits: Vec<(i64, i64)>,
    media_len: u64,
}

fn runs(v: impl Iterator<Item = u32>) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for x in v {
        match out.last_mut() {
            Some((n, y)) if *y == x => *n += 1,
            _ => out.push((1, x)),
        }
    }
    out
}

/// Picture times in microseconds: Matroska rounds them to a millisecond, so where the track gives its frame
/// duration and every time fits that grid, the grid's exact time stands in.
fn picture_times(s: &[Sample], scale: u64, frame_ns: u64) -> Vec<i64> {
    let ns = |s: &Sample| s.ts * scale as i64;
    let first = s.iter().map(ns).min().unwrap_or(0);
    let f = frame_ns as f64;
    let slack = scale as f64 * 0.75 + 1000.0;
    let on = |t: i64| ((t - first) as f64 / f).round();
    if frame_ns > 0 && s.iter().all(|s| ((ns(s) - first) as f64 - on(ns(s)) * f).abs() <= slack) {
        return s.iter().map(|s| ((first as f64 + on(ns(s)) * f) / 1000.0).round() as i64).collect();
    }
    s.iter().map(|s| ns(s) / 1000).collect()
}

fn time_pictures(s: &[Sample], scale: u64, frame_ns: u64) -> Timed {
    let shown = picture_times(s, scale, frame_ns);
    let mut order = shown.clone();
    order.sort_unstable();
    // decode times: the picture times in order, early enough for every frame to be decoded before it is shown
    let shift = order.iter().zip(&shown).map(|(d, p)| d - p).max().unwrap_or(0).max(0);
    let gaps = order.windows(2).map(|w| w[1] - w[0]);
    let usual = if frame_ns > 0 { frame_ns as i64 / 1000 } else { gaps.clone().filter(|g| *g > 0).min().unwrap_or(US / 30) };
    let (first, last) = (order.first().copied().unwrap_or(0), order.last().copied().unwrap_or(0));
    let len = last - first + usual;
    let mut edits = vec![(len, shift)];
    if first > 0 {
        edits.insert(0, (first, -1));
    }
    Timed {
        scale: US as u32,
        stts: runs(gaps.chain([usual]).map(|g| g.clamp(0, u32::MAX as i64) as u32)),
        ctts: runs(order.iter().zip(&shown).map(|(d, p)| (p - d + shift) as u32)),
        edits,
        media_len: len as u64,
    }
}

fn time_sound(r: &mut Bytes, s: &[Sample], scale: u64, t: &Track, rate: u32, each: Option<u32>) -> Timed {
    let durs: Vec<u32> = s.iter().map(|s| each.unwrap_or_else(|| opus_samples(r.get(s.at, 2)))).collect();
    let skip = (t.delay_ns as f64 * rate as f64 / 1e9).round() as i64; // the encoder's run-up: not heard
    let movie = |units: i64| (units as f64 * US as f64 / rate as f64).round() as i64;
    // packets follow each other to the sample; the (rounded) block times only say where the sound pauses
    let mut edits: Vec<(i64, i64)> = Vec::new();
    let (mut media, mut from) = (0i64, 0i64);
    let mut at = s.first().map_or(0.0, |s| s.ts as f64 * scale as f64 / 1e9); // the current run's start
    if at > 0.0005 {
        edits.push(((at * US as f64) as i64, -1));
    } else {
        at = 0.0;
    }
    for (s, d) in s.iter().zip(&durs) {
        let should = s.ts as f64 * scale as f64 / 1e9;
        let is = at + (media - from) as f64 / rate as f64;
        // (laced frames carry their block's time, so only a block that comes later than the sound counts)
        if should > is + 0.05 {
            edits.push((movie(media - from), from));
            edits.push((((should - is) * US as f64) as i64, -1));
            (at, from) = (should, media);
        }
        media += *d as i64;
    }
    edits.push((movie(media - from), from));
    if let Some(e) = edits.iter_mut().find(|e| e.1 == 0) {
        *e = ((e.0 - movie(skip)).max(1), skip);
    }
    Timed { scale: rate, stts: runs(durs.into_iter()), ctts: Vec::new(), edits, media_len: media as u64 }
}

/// Table entries of `n` big-endian u32s behind a version word and a count.
fn table(kind: &[u8; 4], n: usize, body: Vec<u8>) -> Vec<u8> {
    boxed(kind, &[&be![0u32, n as u32], &body])
}

/// An `esds` for AAC with this AudioSpecificConfig.
fn esds(config: &[u8]) -> Vec<u8> {
    let tag = |t: u8, b: &[u8]| {
        let n = b.len();
        let mut v = vec![t, 0x80, 0x80 | (n >> 7) as u8, (n & 127) as u8];
        v.extend(b);
        v
    };
    let mut dec = vec![0x40, 0x15, 0, 0, 0];
    dec.extend(be![0u32, 0u32]);
    dec.extend(tag(5, config));
    let mut es = be![0u16];
    es.push(0);
    es.extend(tag(4, &dec));
    es.extend(tag(6, &[2]));
    boxed(b"esds", &[&be![0u32], &tag(3, &es)])
}

fn sample_entry(r: &mut Bytes, t: &Track, s: &[Sample]) -> Option<Vec<u8>> {
    let mut e = vec![0u8; 6];
    e.extend(be![1u16]);
    if t.kind == 2 {
        e.extend([0u8; 8]);
        let (rate, _) = packets(t)?;
        e.extend(be![t.channels.clamp(1, 8) as u16, 16u16, 0u32, rate.min(65535) << 16]);
        return Some(match t.codec.as_str() {
            "A_OPUS" => {
                // OpusHead is little-endian; dOps the same fields big-endian, version 0
                let p = &t.private;
                let mut d = vec![0u8, p[9]];
                d.extend([p[11], p[10], p[15], p[14], p[13], p[12], p[17], p[16], p[18]]);
                d.extend(&p[19..]);
                boxed(b"Opus", &[&e, &boxed(b"dOps", &[&d])])
            }
            _ => boxed(b"mp4a", &[&e, &esds(&t.private)]),
        });
    }
    e.extend([0u8; 16]);
    e.extend(be![t.width as u16, t.height as u16, 0x48_0000u32, 0x48_0000u32, 0u32, 1u16]);
    e.extend([0u8; 32]);
    e.extend(be![24u16, -1i16]);
    let colr = match t.colour {
        Some([p, c, m, full]) => boxed(b"colr", &[b"nclx", &be![p as u16, c as u16, m as u16], &[full << 7]]),
        None => Vec::new(),
    };
    Some(match t.codec.as_str() {
        "V_MPEG4/ISO/AVC" => boxed(b"avc1", &[&e, &boxed(b"avcC", &[&t.private]), &colr]),
        "V_MPEGH/ISO/HEVC" => boxed(b"hvc1", &[&e, &boxed(b"hvcC", &[&t.private]), &colr]),
        "V_AV1" => boxed(b"av01", &[&e, &boxed(b"av1C", &[&t.private]), &colr]),
        _ => {
            let (profile, bits, sub, full) = vp9_format(r.get(s.first()?.at, 16))?;
            let c = t.colour.unwrap_or([2, 2, 2, 0]);
            // level 5.1: what the decoder asks of a file that does not say
            let d = [1, 0, 0, 0, profile, 51, bits << 4 | sub << 1 | (full | c[3]), c[0], c[1], c[2], 0, 0];
            boxed(b"vp09", &[&e, &boxed(b"vpcC", &[&d]), &colr])
        }
    })
}

/// Profile, bits, `vpcC`'s chroma code and full range of a VP9 keyframe (its uncompressed header).
fn vp9_format(b: &[u8]) -> Option<(u8, u8, u8, u8)> {
    let bits = (0..16).fold(0u128, |v, i| v << 8 | b.get(i).copied().unwrap_or(0) as u128);
    let mut at = 0;
    let mut take = |n: u32| {
        at += n;
        ((bits >> (128 - at)) & ((1 << n) - 1)) as u32
    };
    if take(2) != 2 {
        return None;
    }
    let profile = take(1) | take(1) << 1;
    if profile == 3 {
        take(1);
    }
    // shown as it is stored, no reference frames
    if take(1) != 0 || take(1) != 0 {
        return None;
    }
    take(2);
    if take(24) != 0x498342 {
        return None;
    }
    let depth = if profile >= 2 { 10 + 2 * take(1) } else { 8 };
    let srgb = take(3) == 7;
    let full = if srgb { 1 } else { take(1) };
    // 4:2:0 (sited left) in profiles 0 and 2, 4:2:2 / 4:4:4 in the others
    let sub = match profile & 1 {
        0 => 0,
        _ if srgb || take(1) == 0 => 3,
        _ => 2,
    };
    Some((profile as u8, depth as u8, sub, full as u8))
}

fn percent(path: &str) -> String {
    let mut s = String::from("file://");
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

fn trak(r: &mut Bytes, id: u32, t: &Track, s: &[Sample], scale: u64, url: &str) -> Option<Vec<u8>> {
    let time = match t.kind {
        1 => time_pictures(s, scale, t.frame_ns),
        _ => {
            let (rate, each) = packets(t)?;
            time_sound(r, s, scale, t, rate, each)
        }
    };
    let len: i64 = time.edits.iter().map(|e| e.0).sum();
    let (w, h) = (t.width << 16, t.height << 16);
    let one = 0x1_0000i32;
    let m = match t.turn {
        90 => [0, one, -one, 0],
        180 => [-one, 0, 0, -one],
        270 => [0, -one, one, 0],
        _ => [one, 0, 0, one],
    };
    let matrix = be![m[0], m[1], 0i32, m[2], m[3], 0i32, 0i32, 0i32, 0x4000_0000i32];
    let volume = if t.kind == 2 { 0x100u16 } else { 0 };
    let tkhd = boxed(
        b"tkhd",
        &[&be![0x0100_0007u32, 0u64, 0u64, id, 0u32, len as u64, 0u64, 0u16, 0u16, volume, 0u16], &matrix, &be![w, h]],
    );
    let mut elst = be![0x0100_0000u32, time.edits.len() as u32];
    for (len, at) in &time.edits {
        elst.extend(be![*len as u64, *at, 0x1_0000u32]);
    }
    let lang = t.language.bytes().chain(*b"und").take(3).fold(0u16, |v, b| v << 5 | (b.to_ascii_lowercase().wrapping_sub(0x60) & 31) as u16);
    let mdhd = boxed(b"mdhd", &[&be![0x0100_0000u32, 0u64, 0u64, time.scale, time.media_len, lang, 0u16]]);
    let handler: &[u8; 4] = if t.kind == 1 { b"vide" } else { b"soun" };
    let hdlr = boxed(b"hdlr", &[&be![0u32, 0u32], handler, &[0; 13]]);
    let head = if t.kind == 1 { boxed(b"vmhd", &[&be![1u32, 0u64]]) } else { boxed(b"smhd", &[&be![0u64]]) };
    let url = boxed(b"url ", &[&be![0u32], url.as_bytes(), &[0]]);
    let dinf = boxed(b"dinf", &[&boxed(b"dref", &[&be![0u32, 1u32], &url])]);
    let pairs = |v: &[(u32, u32)]| v.iter().flat_map(|(a, b)| be![*a, *b]).collect::<Vec<u8>>();
    let mut stbl = boxed(b"stsd", &[&be![0u32, 1u32], &sample_entry(r, t, s)?]);
    stbl.extend(table(b"stts", time.stts.len(), pairs(&time.stts)));
    if time.ctts.iter().any(|c| c.1 != 0) {
        stbl.extend(table(b"ctts", time.ctts.len(), pairs(&time.ctts)));
    }
    if s.iter().any(|s| !s.key) && t.kind == 1 {
        let keys: Vec<u8> = (1u32..).zip(s).filter(|(_, s)| s.key).flat_map(|(i, _)| i.to_be_bytes()).collect();
        stbl.extend(table(b"stss", keys.len() / 4, keys));
    }
    stbl.extend(table(b"stsc", 1, be![1u32, 1u32, 1u32]));
    stbl.extend(boxed(b"stsz", &[&be![0u32, 0u32, s.len() as u32], &s.iter().flat_map(|s| s.len.to_be_bytes()).collect::<Vec<u8>>()]));
    stbl.extend(table(b"co64", s.len(), s.iter().flat_map(|s| s.at.to_be_bytes()).collect()));
    if t.kind == 2 {
        // how many packets before the wanted one the decoder has to run up over. Without this AVFoundation takes
        // the sound for an old iTunes file and drops 2112 samples of its own accord.
        let back = if t.codec == "A_OPUS" { -(3840 / time.stts.first().map_or(960, |s| s.1.max(120)) as i16).max(1) } else { -1i16 };
        stbl.extend(boxed(b"sgpd", &[&be![0x0100_0000u32], b"roll", &be![2u32, 1u32, back]]));
        stbl.extend(boxed(b"sbgp", &[&be![0u32], b"roll", &be![1u32, s.len() as u32, 1u32]]));
    }
    let minf = boxed(b"minf", &[&head, &dinf, &boxed(b"stbl", &[&stbl])]);
    let mdia = boxed(b"mdia", &[&mdhd, &hdlr, &minf]);
    Some(boxed(b"trak", &[&tkhd, &boxed(b"edts", &[&boxed(b"elst", &[&elst])]), &mdia]))
}

/// The whole reference movie for `path`.
pub(super) fn write(path: &str) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| format!("AVFoundation: {e}"))?;
    let mut r = Bytes::new(&file).map_err(|e| format!("AVFoundation: {e}"))?;
    let h = header(&mut r).ok_or("AVFoundation: not a readable Matroska file")?;
    let video = h.tracks.iter().find(|t| t.kind == 1).filter(|t| unfit(t).is_none());
    let tracks: Vec<&Track> = video.into_iter().chain(h.tracks.iter().filter(|t| t.kind == 2 && unfit(t).is_none())).collect();
    let wanted: Vec<u64> = tracks.iter().map(|t| t.number).collect();
    let all = samples(&file, &h, &wanted, MOST).map_err(|e| format!("AVFoundation: {e}"))?;
    // (every time below is counted in nanoseconds, 64 bits of them: 146 years)
    if all.iter().flatten().any(|s| s.ts.unsigned_abs().checked_mul(h.scale).is_none_or(|ns| ns > 1 << 62)) {
        return Err("AVFoundation: a Matroska file with impossible times".into());
    }
    let url = percent(path);
    let mut traks = Vec::new();
    for (i, (t, mut s)) in tracks.iter().zip(all).enumerate() {
        if t.kind == 1 {
            // nothing decodes before the first keyframe
            let first = s.iter().position(|s| s.key).ok_or("AVFoundation: no keyframe in this Matroska file")?;
            s.drain(..first);
        }
        // (an empty sound track still takes its place: streams are found by number)
        let made = if s.is_empty() { None } else { trak(&mut r, i as u32 + 1, t, &s, h.scale, &url) };
        traks.extend(made.ok_or("AVFoundation: a track of this Matroska file has nothing to play")?);
    }
    let len = (h.duration * US as f64) as u64;
    let unit = be![0x1_0000i32, 0i32, 0i32, 0i32, 0x1_0000i32, 0i32, 0i32, 0i32, 0x4000_0000i32];
    let mvhd = boxed(
        b"mvhd",
        &[&be![0x0100_0000u32, 0u64, 0u64, US as u32, len, 0x1_0000u32, 0x100u16, 0u16, 0u64], &unit, &[0; 24], &be![wanted.len() as u32 + 1]],
    );
    let mut out = boxed(b"ftyp", &[b"isom", &be![0u32], b"isommp42"]);
    out.extend(boxed(b"moov", &[&mvhd, &traks]));
    Ok(out)
}

/// What `movie` found: the reference movie, and which of its sound tracks each of the file's is.
pub struct Movie {
    pub path: PathBuf,
    /// By stream number: the movie's sound track, or None (ffmpeg's).
    pub audio: Vec<Option<usize>>,
    pub video: bool,
}

/// Movies being written right now, by path (one writer a file, whoever else wants it waits).
static WRITING: Mutex<Option<HashMap<PathBuf, Arc<Job>>>> = Mutex::new(None);
#[derive(Default)]
struct Job(Mutex<Option<Result<(), String>>>, Condvar);

fn movie_path(path: &str) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let m = std::fs::metadata(path).ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    // (the last number: this file's own version - older movies are not read)
    (path, m.len(), m.mtime(), m.mtime_nsec(), 2).hash(&mut h);
    Some(crate::settings::Settings::cache_dir().join("mkv").join(format!("{:016x}.mp4", h.finish())))
}

/// The reference movie of a Matroska file for its picture or (`audio`) one of its sounds; made on first use. Err
/// quickly, before the file is gone through, when macOS cannot decode that track.
pub fn movie(path: &str, audio: Option<usize>) -> Result<Movie, String> {
    let file = File::open(path).map_err(|e| format!("AVFoundation: {e}"))?;
    let h = Bytes::new(&file).ok().and_then(|mut r| header(&mut r)).ok_or("AVFoundation: not a readable Matroska file")?;
    let video = h.tracks.iter().find(|t| t.kind == 1);
    let sounds: Vec<&Track> = h.tracks.iter().filter(|t| t.kind == 2).collect();
    let asked = match audio {
        None => video.ok_or("AVFoundation: no video stream")?,
        Some(n) => sounds.get(n).copied().ok_or_else(|| format!("AVFoundation: no audio stream {n}"))?,
    };
    if let Some(why) = unfit(asked) {
        return Err(format!("AVFoundation: this {} track is left to ffmpeg: {why}", codec_name(&asked.codec)));
    }
    let mut ours = 0usize..;
    let audio = sounds.iter().map(|t| if unfit(t).is_none() { ours.next() } else { None }).collect();
    let out = movie_path(path).ok_or("AVFoundation: no such file")?;
    make(path, &out)?;
    Ok(Movie { path: out, audio, video: video.is_some_and(|v| unfit(v).is_none()) })
}

fn make(path: &str, out: &Path) -> Result<(), String> {
    if out.is_file() {
        return Ok(());
    }
    let (job, mine) = {
        let mut w = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        let w = w.get_or_insert_with(HashMap::new);
        match w.get(out) {
            Some(j) => (j.clone(), false),
            None => (w.entry(out.to_path_buf()).or_default().clone(), true),
        }
    };
    if mine {
        let (path, out, job) = (path.to_string(), out.to_path_buf(), job.clone());
        let work = move || {
            let r = write(&path).and_then(|b| save(&out, &b));
            *job.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            job.1.notify_all();
            WRITING.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).remove(&out);
        };
        std::thread::Builder::new().name("mkv-index".into()).spawn(work).map_err(|e| format!("AVFoundation: {e}"))?;
    }
    let until = Instant::now() + WAIT;
    let mut done = job.0.lock().unwrap_or_else(|e| e.into_inner());
    while done.is_none() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("AVFoundation: this Matroska file is still being gone through".into());
        }
        done = job.1.wait_timeout(done, left).unwrap_or_else(|e| e.into_inner()).0;
    }
    done.clone().unwrap_or(Ok(()))
}

fn save(out: &Path, b: &[u8]) -> Result<(), String> {
    let e = |e: std::io::Error| format!("AVFoundation: cannot write to the cache folder: {e}");
    let dir = out.parent().ok_or("AVFoundation: no cache folder")?;
    std::fs::create_dir_all(dir).map_err(e)?;
    for old in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let unused = old.metadata().and_then(|m| m.accessed()).is_ok_and(|t| t.elapsed().is_ok_and(|t| t > KEEP));
        if unused {
            let _ = std::fs::remove_file(old.path());
        }
    }
    let tmp = out.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&tmp, b).map_err(e)?;
    std::fs::rename(&tmp, out).map_err(e)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn numbers_and_sizes() {
        assert_eq!(vint(&[0x81]), Some((0x81, 1)));
        assert_eq!(vint(&[0x1A, 0x45, 0xDF, 0xA3]), Some((0x1A45_DFA3, 4)));
        assert_eq!(sized(0x81, 1), Some(1));
        assert_eq!(sized(0xFF, 1), None, "unknown size");
        assert_eq!(sized(0x01FF_FFFF_FFFF_FFFF, 8), None);
        assert_eq!(vint(&[]), None);
        assert_eq!(vint(&[0x40]), None, "cut off");
    }

    #[test]
    fn sound_packets_know_their_length() {
        assert_eq!(aac_config(&[0x11, 0x90]), Some((48000, 1024))); // AAC-LC 48 kHz stereo
        assert_eq!(aac_config(&[0x12, 0x10]), Some((44100, 1024)));
        assert_eq!(aac_config(&[0x2B, 0x11, 0x88, 0x00]), Some((24000, 1024)), "SBR: the core's rate");
        assert!(aac_config(&[0x2F, 0x80, 0x5D, 0xC0, 7, 0x80]).is_some(), "SBR with both rates written out");
        assert_eq!(opus_samples(&[0xFC]), 960); // CELT, 20 ms, one frame
        assert_eq!(opus_samples(&[0xFD]), 1920); // two frames
        assert_eq!(opus_samples(&[0x03, 0x02]), 960); // SILK, two 10 ms frames by count
    }

    #[test]
    fn rounded_times_snap_to_the_frame_rate() {
        // 29.97 fps, stored in whole milliseconds, two frames out of order
        let ns = 33_366_667u64;
        let s: Vec<Sample> =
            [0i64, 2, 1, 3].iter().map(|k| Sample { at: 0, len: 1, ts: (*k as f64 * ns as f64 / 1e6).round() as i64, key: *k == 0 }).collect();
        assert_eq!(picture_times(&s, 1_000_000, ns), [0, 66_733, 33_367, 100_100]);
        let t = time_pictures(&s, 1_000_000, ns);
        let pts: Vec<i64> = {
            let steps = t.stts.iter().flat_map(|(n, v)| vec![*v as i64; *n as usize]);
            let dts: Vec<i64> = steps.scan(0i64, |d, v| { *d += v; Some(*d - v) }).collect();
            let off = t.ctts.iter().flat_map(|(n, v)| vec![*v as i64; *n as usize]);
            dts.iter().zip(off).map(|(d, o)| d + o - t.edits[0].1).collect()
        };
        assert_eq!(pts, [0, 66_733, 33_367, 100_100], "decode time + offset - edit gives the picture times back");
        // a variable rate keeps its own times
        let vfr: Vec<Sample> = [0i64, 40, 95].iter().map(|t| Sample { at: 0, len: 1, ts: *t, key: true }).collect();
        assert_eq!(picture_times(&vfr, 1_000_000, 40_000_000), [0, 40_000, 95_000]);
    }

    /// Xiph, EBML and fixed-size lacing give every frame its own place.
    #[test]
    fn laced_blocks_come_apart() {
        let dir = std::env::temp_dir().join(format!("se-mkv-lace-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (flags, sizes, want) in [
            (0x02u8, vec![2u8, 255, 1, 3], vec![(9u64, 3u32), (12, 256), (268, 2)]), // Xiph: 3, 256, rest
            (0x04, vec![2], vec![(5, 2), (7, 2), (9, 2)]),
            (0x06, vec![2, 0x83, 0xBE], vec![(7, 3), (10, 2), (12, 2)]), // EBML: 3, then -1, rest
        ] {
            let mut b = vec![0x81, 0, 5, flags];
            let sizes = if flags == 2 { vec![2, 3, 255, 1] } else { sizes };
            b.extend(&sizes);
            let end = want.last().map(|(a, n)| a + *n as u64).unwrap();
            let shift = (4 + sizes.len()) as i64 - want[0].0 as i64;
            b.resize((end as i64 + shift) as usize, 7);
            let p = dir.join("b");
            std::fs::write(&p, &b).unwrap();
            let f = File::open(&p).unwrap();
            let mut r = Bytes::new(&f).unwrap();
            let mut out = vec![Vec::new()];
            assert_eq!(block(&mut r, 0, b.len() as u64, 100, &[1], &mut out), Some((0, 0)));
            let got: Vec<(i64, u32)> = out[0].iter().map(|s| (s.at as i64 - shift, s.len)).collect();
            assert_eq!(got, want.iter().map(|(a, n)| (*a as i64, *n)).collect::<Vec<_>>(), "lacing {flags}");
            assert!(out[0].iter().all(|s| s.ts == 105));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An element: its ID, a 4-byte size, its data.
    pub(in super::super) fn el(id: u64, data: &[u8]) -> Vec<u8> {
        let mut b: Vec<u8> = id.to_be_bytes().into_iter().skip_while(|b| *b == 0).collect();
        b.extend((0x1000_0000 | data.len() as u32).to_be_bytes());
        b.extend(data);
        b
    }
    /// A small Matroska file: an H.264 track (1), an AAC one (2), one cluster with `blocks`, and an index that points
    /// at it.
    pub(in super::super) fn small_mkv(blocks: &[u8]) -> Vec<u8> {
        let info = [el(0x2AD7B1, &1_000_000u32.to_be_bytes()), el(0x4489, &4000f64.to_be_bytes())].concat();
        let picture = [el(0xB0, &[64]), el(0xBA, &[36])].concat();
        let video = [el(0xD7, &[1]), el(0x83, &[1]), el(0x86, b"V_MPEG4/ISO/AVC"), el(0x63A2, &[1, 100, 0, 10, 255, 225, 0, 0, 1]), el(0x23E383, &33_333_333u32.to_be_bytes()), el(0xE0, &picture)];
        let sound = [el(0xD7, &[2]), el(0x83, &[2]), el(0x86, b"A_AAC"), el(0x63A2, &[0x11, 0x90]), el(0xE1, &[el(0xB5, &48000f32.to_be_bytes()), el(0x9F, &[2])].concat())];
        let tracks = [el(0xAE, &video.concat()), el(0xAE, &sound.concat())].concat();
        let cluster = el(CLUSTER, &[el(0xE7, &[0]), blocks.to_vec()].concat());
        let seek = |cues: usize| el(0x114D_9B74, &el(0x4DBB, &[el(0x53AB, &(CUES as u32).to_be_bytes()), el(0x53AC, &(cues as u32).to_be_bytes())].concat()));
        let head = [el(0x1549_A966, &info), el(0x1654_AE6B, &tracks)].concat();
        let head = [seek(seek(0).len() + head.len() + cluster.len()), head].concat();
        let place = [el(0xF7, &[1]), el(0xF1, &(head.len() as u32).to_be_bytes())].concat();
        let cues = el(CUES, &el(0xBB, &[el(0xB3, &[0]), el(0xB7, &place)].concat()));
        [el(0x1A45_DFA3, &[]), el(SEGMENT, &[head, cluster, cues].concat())].concat()
    }
    fn put(name: &str, b: &[u8]) -> String {
        let p = std::env::temp_dir().join(format!("se-{}-{name}", std::process::id()));
        std::fs::write(&p, b).unwrap();
        p.to_string_lossy().into_owned()
    }

    /// Seven bytes that claim to be 256 frames of nothing: a few MB of them asked for gigabytes.
    #[test]
    fn a_block_never_holds_more_frames_than_bytes() {
        let key = |track: u8, body: &[u8]| el(0xA3, &[&[0x80 | track, 0, 0], body].concat());
        for lacing in [0x02u8, 0x04, 0x06] {
            let empty: Vec<u8> = (0..2000).flat_map(|_| key(1, &[0x80 | lacing, 255])).collect();
            let sizes: Vec<u8> = [vec![0x80 | lacing, 255], vec![if lacing == 2 { 0 } else { 0x80 }; 255]].concat();
            let nothing: Vec<u8> = (0..20).flat_map(|_| key(1, &sizes)).collect();
            for blocks in [empty, nothing] {
                let b = small_mkv(&[key(1, &[0x80, 1, 2, 3]), key(2, &[0x80, 1, 2, 3]), blocks].concat());
                let p = put(&format!("lace{lacing}.mkv"), &b);
                let made = write(&p).expect("its two real frames");
                let _ = std::fs::remove_file(&p);
                assert!(made.len() < 3000, "lacing {lacing}: {} bytes of movie from {}", made.len(), b.len());
            }
        }
        // and there is a most, for one that is big enough to hold them
        let p = put("many.mkv", &small_mkv(&(0..100).flat_map(|_| key(1, &[0x84, 1, 9, 9])).collect::<Vec<u8>>()));
        let f = File::open(&p).unwrap();
        let h = header(&mut Bytes::new(&f).unwrap()).unwrap();
        assert!(clusters(&mut Bytes::new(&f).unwrap(), &h).len() == 2, "its index is used");
        assert_eq!(samples(&f, &h, &[1], 200).unwrap()[0].len(), 200);
        assert!(samples(&f, &h, &[1], 199).is_err());
        let _ = std::fs::remove_file(&p);
    }

    /// A box that says it is almost 2^64 long takes the walk round to the start of the file again.
    #[test]
    fn a_box_size_that_wraps_ends_the_walk() {
        let key = |track: u8| el(0xA3, &[0x80 | track, 0, 0, 0x80, 1, 2, 3]);
        let mut b = write(&put("wrap.mkv", &small_mkv(&[key(1), key(2)].concat()))).unwrap();
        assert_eq!(mp4_sounds(&put("wrap.mp4", &b)), Some(1));
        let size = (b.len() as u64).wrapping_neg();
        b.extend([&be![1u32][..], b"free", &size.to_be_bytes()].concat());
        assert_eq!(mp4_sounds(&put("wrap.mp4", &b)), Some(1));
        // the same inside the movie
        let at = b.windows(4).position(|w| w == b"mvhd").unwrap() - 4;
        b[at..at + 16].copy_from_slice(&[&be![1u32][..], b"mvhd", &(at as u64).wrapping_neg().to_be_bytes()].concat());
        assert_eq!(mp4_sounds(&put("wrap.mp4", &b)), Some(0), "what follows it cannot be found");
        for f in ["wrap.mkv", "wrap.mp4"] {
            let _ = std::fs::remove_file(put(f, &[]));
        }
    }

    #[test]
    fn paths_become_urls() {
        assert_eq!(percent("/a b/ü#1.mkv"), "file:///a%20b/%C3%BC%231.mkv");
    }

    /// How long the block headers of a big file take: `SE_MKV=<file> cargo test bench_matroska_index -- --ignored
    /// --nocapture`. Timing-only.
    #[test]
    #[ignore]
    fn bench_matroska_index() {
        let Ok(p) = std::env::var("SE_MKV") else { return };
        let t0 = Instant::now();
        let b = write(&p).expect("a reference movie");
        let size = std::fs::metadata(&p).unwrap().len();
        eprintln!("{} MB gone through in {:?}, {} KB of movie", size >> 20, t0.elapsed(), b.len() >> 10);
    }
}
