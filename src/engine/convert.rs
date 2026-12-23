//! "Convert To…": transcode a media file to another container/format with ffmpeg (no compositor):
//! video ↔ gif, mp4 ↔ mov/mkv/webm, audio extraction (mp3/wav/m4a/flac), optional rescale with a chosen
//! scaler. Runs on a background thread, reports through engine::export::Progress, never writes the
//! destination until done (temp + rename, same as exports), never touches the source.

use crate::engine::export::{self, codec_args, detect_encoders, Progress, AUDIO_EXTS};
use crate::media::ffpipe;
use std::io::BufRead;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct ConvertOptions {
    pub src: PathBuf,
    pub out: PathBuf,
    /// "auto" or an ffmpeg encoder name (see Settings.encoder / export::codec_args).
    pub encoder: String,
    pub crf: u32,
    pub preset: String,
    /// Rescale to this size (None = keep), with ffmpeg flags `scaler` ("neighbor" | "bilinear" | "bicubic"
    /// | "lanczos" | "area" | "spline").
    pub out_size: Option<(u32, u32)>,
    pub scaler: String,
    /// GIF outputs: frame rate (default 15) and palette generation for quality.
    pub gif_fps: u32,
    /// Compression target in bytes. Some = bitrate mode: the video bitrate is derived from the source
    /// duration (minus a fixed audio allowance) and CRF is ignored. None = quality (CRF) mode.
    pub target_bytes: Option<u64>,
    // ---- ws:export-deliver ----
    /// Extra video filter(s) chained after the scale (`deshake`, `setpts=…,minterpolate=…`); video
    /// outputs only.
    pub vf_extra: Option<String>,
    /// An `-af` chain (`afftdn`); video and audio outputs.
    pub af_extra: Option<String>,
    /// The source's audio streams to keep (0-based among its audio streams); None = all. A video output
    /// keeps each as its own track, an audio output mixes them into one.
    pub audio_streams: Option<Vec<usize>>,
    // ---- ws:parity-editing ----
    /// Only this part of the source, in source seconds `[a, b)` (Save Clip as File); None = all of it.
    pub range: Option<(f64, f64)>,
}

/// The `-map` / `-filter_complex` arguments that keep `streams` of the source's audio: one track each
/// in a video file (`mix` false), mixed down to one in an audio file (`mix` true). None = all of them
/// (an audio file: ffmpeg's default pick, the first). `Some([])`: no audio at all.
pub fn audio_map_args(streams: Option<&[usize]>, mix: bool) -> Vec<String> {
    let s = |v: &str| v.to_string();
    match streams {
        None if mix => vec![],
        None => vec![s("-map"), s("0:a?")],
        Some([]) => vec![s("-an")],
        Some([n]) => vec![s("-map"), format!("0:a:{n}")],
        Some(v) if mix => {
            let ins: String = v.iter().map(|n| format!("[0:a:{n}]")).collect();
            vec![s("-filter_complex"), format!("{ins}amix=inputs={}:normalize=0[a]", v.len()), s("-map"), s("[a]")]
        }
        Some(v) => v.iter().flat_map(|n| [s("-map"), format!("0:a:{n}")]).collect(),
    }
}

// ---- ws:parity-editing ----
/// `-ss` before `-i` for a range: a fast seek that is still frame-accurate when re-encoding.
pub fn range_input_args(range: Option<(f64, f64)>) -> Vec<String> {
    match range {
        Some((a, _)) if a > 0.0 => vec!["-ss".into(), format!("{a:.6}")],
        _ => Vec::new(),
    }
}

/// An image-sequence output: the file name holds a frame-number pattern (`frame_%05d.png`).
pub fn is_sequence(out: &std::path::Path) -> bool {
    out.file_name().is_some_and(|n| n.to_string_lossy().contains('%'))
}

// ---- ws:export-deliver ----
/// The ffmpeg filter a bake runs over its rendered clip(s) before the swap. Every one is a filter
/// ffmpeg.exe already ships - no new dependency, no NN.
#[derive(Clone, Debug, PartialEq)]
pub enum BakeFilter {
    /// Single-pass `deshake` (not the two-pass vidstab pair - see the issue's simplifications).
    Stabilize,
    /// `afftdn` spectral audio denoise.
    Denoise,
    /// Optical-flow slow motion: `setpts=(1/factor)*PTS,minterpolate=fps=<fps>:mi_mode=mci`.
    /// `factor` 0.5 = half speed; `fps` = the rendered file's frame rate (the project's).
    SlowMo { factor: f64, fps: f64 },
    // ---- ws:parity-preview-tools ----
    /// Video denoise: `hqdn3d` (fast, spatial + temporal) or, with `best`, `nlmeans` (non-local means,
    /// much slower, keeps more detail). `strength` 0 = light, 1 = medium, 2 = strong.
    DenoiseVideo { strength: u8, best: bool },
    /// `bwdif` (Bob Weaver) deinterlace, one frame out per frame in (the frame rate is kept), every
    /// frame treated as interlaced - files often carry no or wrong field flags.
    Deinterlace,
}

/// An ffmpeg `atempo` chain playing audio at `factor` x with its pitch kept. One `atempo` takes 0.5..100,
/// so slower speeds chain halvings: 0.25 -> `atempo=0.5,atempo=0.5`.
pub fn atempo_chain(factor: f64) -> String {
    let mut f = factor.clamp(0.01, 100.0);
    let mut parts = Vec::new();
    while f < 0.5 {
        parts.push("atempo=0.5".to_string());
        f /= 0.5;
    }
    parts.push(format!("atempo={f:.6}"));
    parts.join(",")
}

// ---- ws:parity-preview-tools ----
/// The `-vf` of a `DenoiseVideo` bake: three steps per filter, light to strong.
pub fn denoise_video_vf(strength: u8, best: bool) -> String {
    let i = strength.min(2) as usize;
    if best {
        // nlmeans: s = denoising strength (default 1), p / r = patch / research size (odd)
        let s = [1.5, 3.0, 6.0][i];
        format!("nlmeans=s={s}:p=7:r=15")
    } else {
        // hqdn3d: luma_spatial:chroma_spatial:luma_tmp:chroma_tmp (its own default is 4:3:6:4.5)
        ["hqdn3d=2:1.5:3:2.25", "hqdn3d=4:3:6:4.5", "hqdn3d=8:6:12:9"][i].to_string()
    }
}

/// The `-vf` of a `Deinterlace` bake.
pub const DEINTERLACE_VF: &str = "bwdif=mode=send_frame:parity=auto:deint=all";

/// The `ConvertOptions` `start_bake_filter` runs - pure, so the filter strings are testable.
pub fn bake_filter_opts(
    src: PathBuf,
    out: PathBuf,
    filter: &BakeFilter,
    encoder: String,
    crf: u32,
    preset: String,
) -> ConvertOptions {
    let (vf_extra, af_extra) = match filter {
        BakeFilter::Stabilize => (Some("deshake".to_string()), None),
        BakeFilter::Denoise => (None, Some("afftdn".to_string())),
        BakeFilter::SlowMo { factor, fps } => {
            let factor = factor.clamp(0.05, 1.0);
            let vf = format!("setpts={:.4}*PTS,minterpolate=fps={}:mi_mode=mci", 1.0 / factor, fps.max(1.0));
            // the sound slows with the picture, pitch kept (Keep Pitch's promise for bakes too)
            (Some(vf), Some(atempo_chain(factor)))
        }
        BakeFilter::DenoiseVideo { strength, best } => (Some(denoise_video_vf(*strength, *best)), None),
        BakeFilter::Deinterlace => (Some(DEINTERLACE_VF.to_string()), None),
    };
    ConvertOptions {
        audio_streams: None,
        src,
        out,
        encoder,
        crf,
        preset,
        out_size: None,
        scaler: String::new(),
        gif_fps: 15,
        target_bytes: None,
        vf_extra,
        af_extra,
        range: None,
    }
}

/// Stage 2 of a bake: run `filter` over the rendered `src` into `out` - the same temp-file /
/// `-progress` / codec plumbing `run_convert` already has, not a second ffmpeg invocation path.
pub fn start_bake_filter(
    src: PathBuf,
    out: PathBuf,
    filter: BakeFilter,
    encoder: String,
    crf: u32,
    preset: String,
) -> Arc<Progress> {
    start_convert(bake_filter_opts(src, out, &filter, encoder, crf, preset))
}

/// Audio allowance subtracted from a size target, bits per second. Matches `codec_args`' AAC default.
const AUDIO_BPS: f64 = 128_000.0;

/// Video bitrate (bits/s) that lands `target` bytes over `dur` seconds, leaving room for the audio.
/// None when the numbers make no sense (no duration, or the target is smaller than the audio track).
pub fn target_bitrate(target: u64, dur: f64) -> Option<u32> {
    if dur <= 0.0 || target == 0 {
        return None;
    }
    // 2 % container overhead: muxing is never free, and overshooting the target is the failure people notice
    let total = target as f64 * 8.0 * 0.98 / dur;
    let v = total - AUDIO_BPS;
    (v >= 32_000.0).then(|| v as u32)
}

/// Start a conversion; progress 0..1 by parsing ffmpeg `-progress pipe:1` (out_time_us) against the
/// input duration from ffprobe. `codec_args(ext, ...)` from export.rs picks the codecs; gif gets
/// `fps=<gif_fps>[,scale=...:flags=<scaler>],split[s0][s1];[s0]palettegen[p];[s1][p]paletteuse`.
pub fn start_convert(opts: ConvertOptions) -> Arc<Progress> {
    export::spawn_job("convert", move |prog| run_convert(&opts, prog))
}

// ---- ws:parity-editing ----
/// Library ▸ Export Each As: convert `list` one after another (one ffmpeg at a time, so a batch of fifty
/// files does not start fifty encoders) as ONE job. Progress is (files done + this file's fraction) / n;
/// cancel stops the current file and skips the rest. A file that fails is reported at the end, the rest
/// still run.
pub fn start_batch(list: Vec<ConvertOptions>) -> Arc<Progress> {
    export::spawn_job("batch export", move |prog| {
        let n = list.len().max(1);
        let mut failed: Vec<String> = Vec::new();
        for (i, opts) in list.iter().enumerate() {
            if prog.is_cancelled() {
                return Err("cancelled".into());
            }
            let name = opts.out.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let child = Progress::new();
            let r = std::thread::scope(|s| {
                let h = s.spawn(|| run_convert(opts, &child));
                while !h.is_finished() {
                    if prog.is_cancelled() {
                        child.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    let f = (i as f32 + child.fraction()) / n as f32;
                    prog.set(f.min(0.99), format!("{} of {n} · {name}", i + 1));
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                h.join().unwrap_or_else(|_| Err("crashed".into()))
            });
            if let Err(e) = r {
                if prog.is_cancelled() {
                    return Err("cancelled".into());
                }
                failed.push(format!("{name}: {e}"));
            }
        }
        if failed.is_empty() {
            prog.set(1.0, format!("Exported {} file{}", list.len(), if list.len() == 1 { "" } else { "s" }));
            Ok(())
        } else {
            Err(format!("{} of {n} failed - {}", failed.len(), failed.join("; ")))
        }
    })
}

/// Where Export Each As writes `src` as `ext` inside `dir`: the source's name with the new extension,
/// numbered (`name (2).mp4`) rather than overwriting anything - the source itself included.
pub fn batch_out_path(dir: &std::path::Path, src: &std::path::Path, ext: &str) -> PathBuf {
    let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "output".into());
    let mut out = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while out.exists() || out == src {
        out = dir.join(format!("{stem} ({n}).{ext}"));
        n += 1;
    }
    out
}

fn run_convert(opts: &ConvertOptions, prog: &Progress) -> Result<(), String> {
    let ffmpeg = ffpipe::ffmpeg_exe().ok_or(ffpipe::missing("ffmpeg.exe not found"))?;
    let ext = export::ext_of(&opts.out);
    let tmp = export::temp_output(&opts.out);
    let dur = match opts.range {
        Some((a, b)) => (b - a).max(0.0),
        None => probe_duration(&opts.src).unwrap_or(0.0),
    };
    let scaler = if opts.scaler.is_empty() { "lanczos" } else { &opts.scaler };
    let scale = opts.out_size.map(|(w, h)| format!("scale={w}:{h}:flags={scaler}"));

    let mut cmd = ffpipe::command(&ffmpeg);
    cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-progress", "pipe:1"]);
    cmd.args(range_input_args(opts.range));
    cmd.arg("-i").arg(&opts.src);
    if let Some((a, b)) = opts.range {
        cmd.args(["-t".to_string(), format!("{:.6}", (b - a).max(0.0))]);
    }
    if ext == "gif" {
        let fps = opts.gif_fps.max(1);
        let mut chain = format!("fps={fps}");
        if let Some(s) = &scale {
            chain.push(',');
            chain.push_str(s);
        }
        chain.push_str(",split[s0][s1];[s0]palettegen[p];[s1][p]paletteuse");
        cmd.args(["-filter_complex", &chain, "-an"]);
    } else if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "webp") {
        let mut vf = scale.clone().unwrap_or_default();
        if let Some(extra) = opts.vf_extra.as_deref().filter(|s| !s.is_empty()) {
            vf = if vf.is_empty() { extra.to_string() } else { format!("{vf},{extra}") };
        }
        if !vf.is_empty() {
            cmd.args(["-vf", &vf]);
        }
        if is_sequence(&opts.out) {
            cmd.args(["-an", "-start_number", "1"]);
        } else {
            cmd.args(["-frames:v", "1", "-update", "1"]);
        }
    } else if AUDIO_EXTS.contains(&ext.as_str()) {
        cmd.arg("-vn");
        cmd.args(audio_map_args(opts.audio_streams.as_deref(), true));
        if let Some(af) = &opts.af_extra {
            cmd.args(["-af", af]);
        }
        cmd.args(codec_args(&ext, &opts.encoder, opts.crf, &opts.preset, &detect_encoders()));
    } else {
        let mut args = codec_args(&ext, &opts.encoder, opts.crf, &opts.preset, &detect_encoders());
        #[cfg(target_os = "macos")] // an Intel Mac's encoder runs at a bitrate: fit it to this picture
        if let Ok(a) = crate::media::ffpipe::probe(&opts.src.to_string_lossy()) {
            args = crate::engine::export::videotoolbox_rate(args, a.width as f64 * a.height as f64 * a.fps);
        }
        if let Some(bps) = opts.target_bytes.and_then(|t| target_bitrate(t, dur)) {
            // bitrate mode: drop the quality knob the codec args set and cap the rate instead
            strip_quality(&mut args);
            let (b, buf) = (format!("{bps}"), format!("{}", bps * 2));
            args.extend(["-b:v".into(), b.clone(), "-maxrate".into(), b, "-bufsize".into(), buf]);
        }
        let mut vf = scale.unwrap_or_default();
        if let Some(extra) = opts.vf_extra.as_deref().filter(|s| !s.is_empty()) {
            if !vf.is_empty() {
                vf.push(',');
            }
            vf.push_str(extra);
        }
        if args.iter().any(|a| a == "yuv420p" || a == "nv12") {
            // even-size guard (no-op on even input): the source size is not probed here
            if !vf.is_empty() {
                vf.push(',');
            }
            vf.push_str("pad=ceil(iw/2)*2:ceil(ih/2)*2");
        }
        if !vf.is_empty() {
            cmd.args(["-vf", &vf]);
        }
        if let Some(af) = &opts.af_extra {
            cmd.args(["-af", af]);
        }
        // keep every audio stream (or the ones asked for) - ffmpeg's default selection keeps only one
        cmd.args(["-map", "0:v:0?"]);
        cmd.args(audio_map_args(opts.audio_streams.as_deref(), false));
        cmd.args(args);
    }
    // a sequence writes its frames straight into place (no single file to swap in)
    let seq = is_sequence(&opts.out);
    cmd.arg(if seq { opts.out.as_path() } else { tmp.0.as_path() });
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("ffmpeg: {e}"))?;
    let tail = export::stderr_tail(&mut child);

    // read -progress key=value lines from stdout until EOF (cancel kills ffmpeg → EOF)
    if let Some(out) = child.stdout.take() {
        prog.set(0.0, "Converting…");
        for line in std::io::BufReader::new(out).lines() {
            let Ok(line) = line else { break };
            if prog.is_cancelled() {
                let _ = child.kill();
                break;
            }
            if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
                let t = us / 1e6;
                if dur > 0.0 {
                    prog.set((t / dur).clamp(0.0, 1.0).min(0.99) as f32, format!("Converting {t:.1} / {dur:.1} s"));
                } else {
                    prog.set(0.0, format!("Converting {t:.1} s"));
                }
            }
        }
    }
    export::wait_ffmpeg(&mut child, tail, prog)?; // returns Err(CANCELLED) when cancelled
    if seq {
        return Ok(());
    }
    tmp.commit(&opts.out)
}

/// Remove `-crf N` / `-qp N` / `-cq N` pairs so an explicit bitrate is not fighting a quality target.
fn strip_quality(args: &mut Vec<String>) {
    let mut i = 0;
    while i < args.len() {
        #[cfg(target_os = "macos")] // VideoToolbox's
        if args[i] == "-q:v" && i + 1 < args.len() {
            args.drain(i..i + 2);
            continue;
        }
        if matches!(args[i].as_str(), "-crf" | "-qp" | "-cq" | "-global_quality") && i + 1 < args.len() {
            args.drain(i..i + 2);
        } else {
            i += 1;
        }
    }
}

#[cfg(test)]
mod target_tests {
    use super::*;

    /// A size target becomes a video bitrate that leaves room for the audio, and refuses impossible asks.
    #[test]
    fn bitrate_from_a_size_target() {
        // 10 MB over 60 s = 1.307 Mbit/s total, minus 128 kbit/s of audio
        let bps = target_bitrate(10_000_000, 60.0).unwrap();
        assert!((1_170_000..=1_190_000).contains(&bps), "{bps}");
        // round trip: the encoded video plus the audio allowance lands within 2 % of the target
        let bytes = (bps as f64 + 128_000.0) * 60.0 / 8.0;
        assert!((bytes - 10_000_000.0).abs() < 10_000_000.0 * 0.03, "{bytes}");
        assert_eq!(target_bitrate(10_000_000, 0.0), None, "no duration, no bitrate");
        assert_eq!(target_bitrate(1_000, 60.0), None, "smaller than the audio track");
        // the bitrate override wins over the codec's quality knob
        let mut args: Vec<String> =
            ["-c:v", "libx264", "-crf", "23", "-pix_fmt", "yuv420p"].iter().map(|s| s.to_string()).collect();
        strip_quality(&mut args);
        assert!(!args.iter().any(|a| a == "-crf" || a == "23"), "{args:?}");
        assert!(args.iter().any(|a| a == "libx264"));
    }
}

/// Container duration in seconds via ffprobe (used by the Compress window to size a bitrate).
pub fn probe_seconds(path: &std::path::Path) -> Option<f64> {
    probe_duration(path)
}

/// Container duration in seconds via ffprobe.
fn probe_duration(path: &std::path::Path) -> Option<f64> {
    let o = ffpipe::command(&ffpipe::ffprobe_exe()?)
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    String::from_utf8_lossy(&o.stdout).trim().parse().ok()
}

/// Output extensions offered by the converter UI.
pub const TARGETS: &[&str] = &["mp4", "mov", "mkv", "webm", "gif", "avi", "mp3", "wav", "m4a", "flac", "png", "jpg"];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::export::tests::{gen_media, temp_dir, wait_done};

    fn opts(src: &std::path::Path, out: PathBuf) -> ConvertOptions {
        ConvertOptions {
            audio_streams: None,
            src: src.to_path_buf(),
            out,
            encoder: "auto".into(),
            crf: 30,
            preset: "ultrafast".into(),
            out_size: None,
            scaler: "bicubic".into(),
            gif_fps: 12,
            target_bytes: None,
            vf_extra: None,
            af_extra: None,
            range: None,
        }
    }

    // ---- ws:export-deliver ----
    #[test]
    fn bake_filters_build_expected_args() {
        let o =
            |f: &BakeFilter| bake_filter_opts("in.mp4".into(), "out.mp4".into(), f, "auto".into(), 20, "fast".into());
        let s = o(&BakeFilter::Stabilize);
        assert_eq!(s.vf_extra.as_deref(), Some("deshake"));
        assert_eq!(s.af_extra, None);
        let d = o(&BakeFilter::Denoise);
        assert_eq!(d.af_extra.as_deref(), Some("afftdn"));
        assert_eq!(d.vf_extra, None);
        let m = o(&BakeFilter::SlowMo { factor: 0.5, fps: 30.0 });
        let vf = m.vf_extra.unwrap();
        assert!(vf.contains("setpts=2.0000*PTS"), "{vf}");
        assert!(vf.contains("minterpolate=fps=30"), "{vf}");
        assert_eq!(m.af_extra.as_deref(), Some("atempo=0.500000"), "the sound slows too, pitch kept");
        assert_eq!(atempo_chain(0.25), "atempo=0.5,atempo=0.500000");
        assert_eq!(atempo_chain(0.1), "atempo=0.5,atempo=0.5,atempo=0.5,atempo=0.800000");
        assert_eq!((m.encoder.as_str(), m.crf, m.preset.as_str()), ("auto", 20, "fast"));

        let dir = temp_dir("bake");
        let Some(src) = gen_media(&dir) else {
            eprintln!("ffmpeg missing - skipped");
            return;
        };
        // the two cheap filters really run end to end through run_convert's plumbing
        let stab = dir.join("stab.mp4");
        let prog =
            start_bake_filter(src.clone(), stab.clone(), BakeFilter::Stabilize, "auto".into(), 30, "ultrafast".into());
        assert_eq!(wait_done(&prog), None);
        assert_eq!(probe(&stab, "stream=width,height").lines().next(), Some("320,240"));
        let den = dir.join("den.mp4");
        let prog = start_bake_filter(src, den.clone(), BakeFilter::Denoise, "auto".into(), 30, "ultrafast".into());
        assert_eq!(wait_done(&prog), None);
        let d: f64 = probe(&den, "format=duration").parse().expect("duration");
        assert!((d - 4.0).abs() < 0.3, "{d}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- ws:parity-preview-tools ----
    #[test]
    fn video_cleanup_filters_build_expected_args() {
        let o =
            |f: &BakeFilter| bake_filter_opts("in.mp4".into(), "out.mp4".into(), f, "auto".into(), 20, "fast".into());
        let d = o(&BakeFilter::DenoiseVideo { strength: 1, best: false });
        assert_eq!(d.vf_extra.as_deref(), Some("hqdn3d=4:3:6:4.5"), "medium = hqdn3d's own default");
        assert_eq!(d.af_extra, None, "the sound is left alone");
        assert_eq!(denoise_video_vf(0, false), "hqdn3d=2:1.5:3:2.25");
        assert_eq!(denoise_video_vf(9, false), "hqdn3d=8:6:12:9", "out of range = strong");
        assert_eq!(denoise_video_vf(0, true), "nlmeans=s=1.5:p=7:r=15");
        assert_eq!(denoise_video_vf(2, true), "nlmeans=s=6:p=7:r=15");
        let i = o(&BakeFilter::Deinterlace);
        assert_eq!(i.vf_extra.as_deref(), Some(DEINTERLACE_VF));
        assert!(DEINTERLACE_VF.contains("mode=send_frame"), "one frame per frame: the clip's timing holds");
        assert_eq!(i.af_extra, None);

        let dir = temp_dir("bake-video");
        let Some(src) = gen_media(&dir) else {
            eprintln!("ffmpeg missing - skipped");
            return;
        };
        // every variant runs end to end and keeps the size and length the clip's timing relies on
        for (name, f) in [
            ("dn.mp4", BakeFilter::DenoiseVideo { strength: 2, best: false }),
            ("nl.mp4", BakeFilter::DenoiseVideo { strength: 0, best: true }),
            ("di.mp4", BakeFilter::Deinterlace),
        ] {
            let out = dir.join(name);
            let prog = start_bake_filter(src.clone(), out.clone(), f, "auto".into(), 30, "ultrafast".into());
            assert_eq!(wait_done(&prog), None, "{name}");
            assert_eq!(probe(&out, "stream=width,height").lines().next(), Some("320,240"), "{name}");
            let d: f64 = probe(&out, "format=duration").parse().expect("duration");
            assert!((d - 4.0).abs() < 0.3, "{name}: {d}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn probe(path: &std::path::Path, entries: &str) -> String {
        let o = ffpipe::command(&ffpipe::ffprobe_exe().unwrap())
            .args(["-v", "error", "-show_entries", entries, "-of", "csv=p=0"])
            .arg(path)
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    #[test]
    fn convert_real() {
        let dir = temp_dir("convert");
        let Some(src) = gen_media(&dir) else {
            eprintln!("ffmpeg missing - skipped");
            return;
        };
        // → gif (palette chain)
        let gif = dir.join("out.gif");
        assert_eq!(wait_done(&start_convert(opts(&src, gif.clone()))), None);
        assert!(gif.exists());
        assert_eq!(probe(&gif, "format=format_name"), "gif");
        // → mp3, duration ≈ 4 s
        let mp3 = dir.join("out.mp3");
        assert_eq!(wait_done(&start_convert(opts(&src, mp3.clone()))), None);
        let d: f64 = probe(&mp3, "format=duration").parse().expect("duration");
        assert!((d - 4.0).abs() < 0.3, "{d}");
        // → mp4 rescaled to 160x120 with bicubic
        let mp4 = dir.join("small.mp4");
        let o = ConvertOptions { out_size: Some((160, 120)), ..opts(&src, mp4.clone()) };
        let prog = start_convert(o);
        assert_eq!(wait_done(&prog), None);
        assert!(prog.fraction() > 0.5, "{}", prog.fraction());
        assert_eq!(probe(&mp4, "stream=width,height").lines().next(), Some("160,120"));
        // both source audio streams survive (default stream selection would keep one)
        let audio = probe(&mp4, "stream=codec_type").lines().filter(|l| *l == "audio").count();
        assert_eq!(audio, 2, "audio streams kept");
        // failure (bad source) reports an error and leaves no output
        let bad = dir.join("bad.mp4");
        assert!(wait_done(&start_convert(opts(&dir.join("missing.mp4"), bad.clone()))).is_some());
        assert!(!bad.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
