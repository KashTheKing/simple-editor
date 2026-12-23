//! `mf`'s tests on AVFoundation (same names, same fixtures), then the mac ones: every frame and every sample
//! against the ffmpeg backend.

use super::*;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use std::time::Instant;

/// red 0–2 s (bottom half blue), green 2–4 s; audio 0 = 440 Hz "eng", audio 1 = 880 Hz "Music".
fn media() -> Option<String> {
    static P: OnceLock<Option<String>> = OnceLock::new();
    P.get_or_init(|| {
        // (one folder a process: test runs of two worktrees do not write each other's clips)
        let dir = std::env::temp_dir().join(format!("simple-editor-avf-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        let out: PathBuf = dir.join("test.mp4");
        let st = Command::new("ffmpeg")
            .args(["-v", "error", "-y"])
            .args(["-f", "lavfi", "-i", "color=red:s=320x240:d=2,drawbox=y=120:h=120:color=blue:t=fill"])
            .args(["-f", "lavfi", "-i", "color=lime:s=320x240:d=2"])
            .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=4,volume=4"])
            .args(["-f", "lavfi", "-i", "sine=frequency=880:duration=4,volume=4"])
            .args(["-filter_complex", "[0:v][1:v]concat=n=2:v=1[v]", "-map", "[v]", "-map", "2:a", "-map", "3:a"])
            .args(["-r", "30", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-c:a", "aac"])
            .args(["-metadata:s:a:0", "language=eng", "-metadata:s:a:1", "title=Music"])
            .arg(&out)
            .status()
            .ok()?;
        st.success().then(|| out.to_string_lossy().into_owned())
    })
    .clone()
}

/// `ffmpeg <pre> -i test.mp4 <post> <name>` next to the test clip.
fn derive(name: &str, pre: &[&str], post: &[&str]) -> Option<String> {
    let src = media()?;
    let out = PathBuf::from(&src).with_file_name(name);
    let st = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(pre)
        .args(["-i", &src])
        .args(post)
        .arg(&out)
        .status()
        .ok()?;
    st.success().then(|| out.to_string_lossy().into_owned())
}

/// The tests that decode a lot take turns: the machine has one video decoder, and the player's tests, which run at
/// the same time, are about keeping time.
fn turn() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn px(f: &Frame, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * f.width + x) * 4) as usize;
    [f.rgba[i], f.rgba[i + 1], f.rgba[i + 2], f.rgba[i + 3]]
}
fn is_red(p: [u8; 4]) -> bool {
    p[0] > 200 && p[1] < 70 && p[2] < 70
}
fn is_green(p: [u8; 4]) -> bool {
    p[0] < 70 && p[1] > 200 && p[2] < 70
}
fn is_blue(p: [u8; 4]) -> bool {
    p[0] < 70 && p[1] < 70 && p[2] > 200
}
fn zero_crossings(stereo: &[f32]) -> usize {
    let l: Vec<f32> = stereo.chunks_exact(2).map(|c| c[0]).collect();
    l.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count()
}
fn rms(s: &[f32]) -> f64 {
    (s.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>() / s.len().max(1) as f64).sqrt()
}

#[test]
fn probe_reports_streams() {
    let Some(p) = media() else {
        eprintln!("ffmpeg missing; skipped");
        return;
    };
    let a = probe(&p).expect("probe");
    assert_eq!(a.kind, ClipKind::Video);
    assert!((a.duration - 4.0).abs() < 0.1, "duration {}", a.duration);
    assert_eq!((a.width, a.height), (320, 240));
    assert!((a.fps - 30.0).abs() < 0.05, "fps {}", a.fps);
    assert_eq!(a.audio_streams.len(), 2);
    assert_eq!(a.audio_streams[0].index, 0);
    assert_eq!(a.audio_streams[1].index, 1);
    assert_eq!(a.codec, "h264");
    assert_eq!((a.audio_streams[0].language.as_str(), a.audio_streams[1].title.as_str()), ("eng", "Music"));
    assert_eq!(a.audio_streams[0].channels, 1);
    assert_eq!(a.audio_streams[0].sample_rate, 44100);
    assert!(probe("C:/definitely/missing.mp4").is_err());
    assert!(probe("C:/x.png").is_err());
}

#[test]
fn video_frames_seek_scale() {
    let _turn = turn();
    let Some(p) = media() else {
        eprintln!("ffmpeg missing; skipped");
        return;
    };
    let mut v = open_video(&p).expect("open_video");
    assert_eq!(v.size(), (320, 240));
    let mut f = Frame::default();
    assert!(v.frame_at(0.5, 320, 240, &mut f));
    assert_eq!((f.width, f.height), (320, 240));
    assert!(is_red(px(&f, 10, 10)), "top-left {:?}", px(&f, 10, 10));
    assert!(is_blue(px(&f, 10, 230)), "bottom-left {:?} (orientation)", px(&f, 10, 230));
    assert!(v.frame_at(2.5, 320, 240, &mut f));
    assert!(is_green(px(&f, 160, 120)), "{:?}", px(&f, 160, 120));
    assert!(v.frame_at(0.5, 320, 240, &mut f), "seek back");
    assert!(is_red(px(&f, 10, 10)));
    assert!(v.frame_at(1.0, 160, 120, &mut f));
    assert_eq!((f.width, f.height), (160, 120));
    assert!(is_red(px(&f, 5, 5)));
    assert!(is_blue(px(&f, 5, 115)));
    assert!(v.frame_at(1.0, 400, 300, &mut f), "upscale");
    assert_eq!((f.width, f.height), (400, 300));
    assert!(is_red(px(&f, 5, 5)));
    assert!(is_blue(px(&f, 5, 295)));
    assert!(!v.frame_at(10.0, 320, 240, &mut f), "past end");
    assert!(!v.frame_at(4.5, 320, 240, &mut f), "past end (cached eof)");
    assert!(v.frame_at(3.9, 320, 240, &mut f), "near end still decodes");
    assert!(is_green(px(&f, 160, 120)));
    // sequential read timing
    let t0 = Instant::now();
    let mut n = 0;
    for i in 0..100 {
        if v.frame_at(i as f64 / 30.0, 320, 240, &mut f) {
            n += 1;
        }
    }
    let dt = t0.elapsed();
    eprintln!("100 sequential 320x240 frames: {dt:?} ({n} ok)");
    assert_eq!(n, 100);
    assert!(dt.as_secs_f64() < 1.0 || crate::mac::sys::virtual_machine(), "too slow: {dt:?}");
    let t0 = Instant::now();
    for _ in 0..100 {
        assert!(v.frame_at(1.5, 160, 120, &mut f));
    }
    eprintln!("100 repeated frame_at(1.5) @160x120: {:?}", t0.elapsed());
}

/// #158: a zero-copy source hands out GPU frames (the same `Arc` for the same frame) whose pixels
/// match the RGB32 reader's, and still serves CPU callers.
#[test]
fn zero_copy_decode_matches_the_rgb32_reader() {
    let Some(p) = media() else {
        eprintln!("ffmpeg missing; skipped");
        return;
    };
    let mut v = match open_video_gpu(&p) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("SKIPPED: no zero-copy decode here: {e}");
            return;
        }
    };
    assert_eq!(v.size(), (320, 240));
    let g = v.frame_gpu(0.5, 160, 120).expect("GPU frame");
    assert!(g.gpu.is_some() && g.rgba.is_empty() && (g.width, g.height) == (160, 120));
    assert!(Arc::ptr_eq(&g, &v.frame_gpu(0.5, 160, 120).unwrap()), "same frame again: the same Arc");
    let back = g.to_rgba();
    let (top, bottom) = (px(&back, 80, 20), px(&back, 80, 100));
    assert!(is_red(top) && is_blue(bottom), "{top:?} / {bottom:?}");
    let mut f = Frame::default();
    assert!(v.frame_at(3.0, 160, 120, &mut f) && !f.bgrx && f.gpu.is_none());
    assert!(is_green(px(&f, 80, 60)), "{:?}", px(&f, 80, 60));
    let mut c = open_video(&p).unwrap();
    let mut cf = Frame::default();
    assert!(c.frame_at(3.0, 160, 120, &mut cf));
    assert!((cf.pts - f.pts).abs() < 1e-3, "same timing as the RGB32 reader: {} vs {}", cf.pts, f.pts);
    let shared = v.frame_shared(1.0, 160, 120, &mut Vec::new()).unwrap();
    assert!(shared.bgrx && shared.gpu.is_none() && is_red(px(&shared.to_rgba(), 80, 20)));
}

/// #158: only a pool that asked for GPU frames gets them, from `frames_arc` alone; its CPU calls
/// stay RGBA and nothing GPU lands in the source cache.
#[test]
fn only_a_gpu_pool_hands_out_gpu_frames() {
    let Some(p) = media() else {
        eprintln!("ffmpeg missing; skipped");
        return;
    };
    if open_video_gpu(&p).is_err() {
        eprintln!("SKIPPED: no zero-copy decode here");
        return;
    }
    set_zero_copy(true);
    let mut plain = super::super::DecoderPool::new(super::super::Backend::Mf);
    let f = plain.frames_arc(&[(p.as_str(), 0.5, 160, 120)], &mut Vec::new());
    assert!(f[0].as_ref().is_some_and(|f| f.gpu.is_none()), "an ordinary pool decodes as before");
    let mut pool = super::super::DecoderPool::new(super::super::Backend::Mf);
    pool.set_source_cache_bytes(64 << 20);
    pool.set_gpu_frames(true);
    let f = pool.frames_arc(&[(p.as_str(), 0.5, 160, 120)], &mut Vec::new());
    assert!(f[0].as_ref().is_some_and(|f| f.gpu.is_some()), "the GPU pool's layers stay on the GPU");
    assert!(pool.cached(&p, 0.5, 160, 120).is_none(), "GPU frames stay out of the source cache");
    let mut out = Frame::default();
    assert!(pool.frame_at(&p, 3.0, 160, 120, &mut out) && !out.bgrx && out.gpu.is_none());
    assert!(is_green(px(&out, 80, 60)));
}

/// Zero-copy (#158) against the RGB32 reader on heavy sources, both to a 1280x720 preview:
/// `cargo test --release bench_zero_copy -- --ignored --nocapture`. Timing-only.
#[test]
#[ignore]
fn bench_zero_copy() {
    let dir = std::env::temp_dir().join("se-bench");
    let _ = std::fs::create_dir_all(&dir);
    for (name, size, rate) in [("1080p60", "1920x1080", "40M"), ("1440p60", "2560x1440", "120M")] {
        let p = dir.join(format!("{name}-{rate}.mp4"));
        if !p.exists() {
            let ok = Command::new("ffmpeg")
                .args(["-v", "error", "-y", "-f", "lavfi"])
                .args(["-i", &format!("testsrc2=size={size}:rate=60,noise=alls=30:allf=t"), "-t", "4"])
                .args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"])
                .args(["-b:v", rate, "-maxrate", rate, "-bufsize", rate])
                .arg(&p)
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                eprintln!("ffmpeg missing; skipped");
                return;
            }
        }
        let path = p.to_string_lossy().to_string();
        let n = 180;
        let mut cpu = open_video(&path).expect("open");
        let mut f = Frame::default();
        cpu.frame_at(0.0, 1280, 720, &mut f);
        let t0 = Instant::now();
        let ok = (1..=n).filter(|i| cpu.frame_at(*i as f64 / 60.0, 1280, 720, &mut f)).count();
        let dt = t0.elapsed().as_secs_f64() * 1000.0 / ok.max(1) as f64;
        eprintln!("{name} {rate} -> 720p, RGB32 reader (CPU frame): {ok} frames, {dt:.2} ms/frame");
        let Ok(mut gpu) = open_video_gpu(&path) else {
            eprintln!("no zero-copy decode here; skipped");
            return;
        };
        gpu.frame_gpu(0.0, 1280, 720);
        let t0 = Instant::now();
        let mut last = None;
        let mut ok = 0;
        for i in 1..=n {
            last = gpu.frame_gpu(i as f64 / 60.0, 1280, 720).or(last);
            ok += last.is_some() as usize;
        }
        // one readback at the end waits for every queued conversion: the GPU's time is counted
        assert!(last.is_some_and(|l| l.to_rgba().rgba.len() == 1280 * 720 * 4));
        let dt = t0.elapsed().as_secs_f64() * 1000.0 / ok.max(1) as f64;
        eprintln!("{name} {rate} -> 720p, zero-copy (GPU frame):     {ok} frames, {dt:.2} ms/frame");
        let t0 = Instant::now();
        let ok = (1..=n).filter(|i| gpu.frame_at(*i as f64 / 60.0, 1280, 720, &mut f)).count();
        let dt = t0.elapsed().as_secs_f64() * 1000.0 / ok.max(1) as f64;
        eprintln!("{name} {rate} -> 720p, zero-copy read back (CPU):  {ok} frames, {dt:.2} ms/frame");
    }
}

/// Where the milliseconds go on a 4K source: `cargo test --release bench_4k_preview -- --ignored --nocapture`.
/// Not a regular test (generates a 4K file, timing-only) - run it after touching the decode path.
#[test]
#[ignore]
fn bench_4k_preview() {
    let dir = std::env::temp_dir().join("se-bench");
    let _ = std::fs::create_dir_all(&dir);
    let p = dir.join("4k30.mp4");
    if !p.exists() {
        let ok = std::process::Command::new("ffmpeg")
            .args(["-y", "-f", "lavfi", "-i", "testsrc2=size=3840x2160:rate=30", "-t", "2"])
            .args(["-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p"])
            .arg(&p)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            eprintln!("ffmpeg missing; skipped");
            return;
        }
    }
    let path = p.to_string_lossy().to_string();
    let t0 = Instant::now();
    let mut v = open_video(&path).expect("open 4k");
    eprintln!("open_video(4K): {:?}", t0.elapsed());
    let mut f = Frame::default();
    for (dw, dh, label) in [(1280u32, 720u32, "1280x720 preview"), (3840, 2160, "native 4K")] {
        assert!(v.frame_at(0.0, dw, dh, &mut f), "first frame at {label}");
        let t0 = Instant::now();
        let mut n = 0;
        for i in 1..60 {
            if v.frame_at(i as f64 / 30.0, dw, dh, &mut f) {
                n += 1;
            }
        }
        let dt = t0.elapsed();
        eprintln!(
            "4K -> {label}: {n} frames in {dt:?} ({:.1} ms/frame)",
            dt.as_secs_f64() * 1000.0 / n.max(1) as f64
        );
        assert_eq!(n, 59);
        v.frame_at(0.0, dw, dh, &mut f); // seek back so the next size starts cold
    }
}

#[test]
fn audio_streams_read() {
    let Some(p) = media() else {
        eprintln!("ffmpeg missing; skipped");
        return;
    };
    let mut a = open_audio(&p, 0).expect("open_audio 0");
    assert!((a.duration() - 4.0).abs() < 0.1);
    let mut buf = vec![0f32; 4800 * 2];
    a.read_at(1.0, &mut buf);
    let r = rms(&buf);
    assert!((0.1..=1.0).contains(&r), "rms {r}");
    // L == R (mono upmixed)
    assert!(buf.chunks_exact(2).all(|c| (c[0] - c[1]).abs() < 1e-4));
    // sequential block continues without a gap: the sine must stay continuous across the boundary
    let last = buf[buf.len() - 2];
    a.read_at(1.0 + 4800.0 / 48000.0, &mut buf);
    assert!((buf[0] - last).abs() < 0.15, "discontinuity {last} -> {}", buf[0]);
    assert!((0.1..=1.0).contains(&rms(&buf)));
    // repeat read of the same block is served from the FIFO
    let mut again = vec![0f32; 4800 * 2];
    a.read_at(1.0 + 4800.0 / 48000.0, &mut again);
    assert_eq!(buf, again);
    a.read_at(10.0, &mut buf);
    assert!(buf.iter().all(|v| *v == 0.0), "past end must be silent");
    a.read_at(0.5, &mut buf);
    assert!((0.1..=1.0).contains(&rms(&buf)), "seek back after eof");
    // straddling the end: tail zero-filled
    a.read_at(3.95, &mut buf);
    assert!(buf[buf.len() - 2..].iter().all(|v| *v == 0.0));
    // container order: stream 0 = 440 Hz (~88 zero crossings / 0.1 s), stream 1 = 880 Hz (~176)
    a.read_at(1.0, &mut buf);
    let zc0 = zero_crossings(&buf);
    let mut b = open_audio(&p, 1).expect("open_audio 1");
    b.read_at(2.0, &mut buf);
    assert!((0.1..=1.0).contains(&rms(&buf)), "stream 1 rms");
    let zc1 = zero_crossings(&buf);
    eprintln!("zero crossings: stream0={zc0} stream1={zc1}");
    assert!((80..=96).contains(&zc0) && (168..=184).contains(&zc1), "stream order {zc0} {zc1}");
    assert!(open_audio(&p, 2).is_err());
    let t0 = Instant::now();
    let mut t = 0.0;
    for _ in 0..100 {
        a.read_at(t, &mut buf);
        t += 4800.0 / 48000.0;
    }
    eprintln!("100 sequential audio blocks (10 s): {:?}", t0.elapsed());
}

/// Stepping at n/fps must visit every frame once (Matroska's times are rounded to a millisecond).
#[test]
fn steps_every_frame_mkv_and_mp4() {
    let _turn = turn();
    let Some(mkv) = derive("v30.mkv", &[], &["-c", "copy"]) else {
        eprintln!("ffmpeg missing; skipped");
        return;
    };
    for p in [mkv, media().unwrap()] {
        let mut v = open_video(&p).expect("open_video");
        let mut f = Frame::default();
        for n in 0..120 {
            let t = n as f64 / 30.0;
            assert!(v.frame_at(t, 32, 24, &mut f), "{p} frame {n}");
            assert!((f.pts - t).abs() < 0.002, "{p} frame {n}: pts {} (dup/skip)", f.pts);
            let c = px(&f, 1, 1);
            assert!(if n < 60 { is_red(c) } else { is_green(c) }, "{p} frame {n}: {c:?}");
        }
    }
}

/// Display-matrix rotation and mirroring: both probes report display dims, and both decoders deliver the same
/// upright picture - on the GPU path too.
#[test]
fn rotated_video_reports_display_size() {
    let _turn = turn();
    let corners = "color=black:s=320x240:d=1,drawbox=w=160:h=120:color=red:t=fill,\
        drawbox=x=160:w=160:h=120:color=lime:t=fill,drawbox=y=120:w=160:h=120:color=blue:t=fill";
    let args = ["-f", "lavfi", "-i", corners, "-pix_fmt", "yuv420p", "-c:v", "libx264"];
    let Some(plain) = clip("corners.mp4", &args) else { return };
    for (i, pre) in [
        &["-display_rotation", "90"][..],
        &["-display_rotation", "180"],
        &["-display_rotation", "270"],
        &["-display_hflip"],
        &["-display_vflip"],
        &["-display_rotation", "90", "-display_hflip"],
    ]
    .iter()
    .enumerate()
    {
        let name = format!("rot{i}.mp4");
        let all: Vec<&str> = pre.iter().copied().chain(["-i", &plain, "-c", "copy"]).collect();
        let p = clip(&name, &all).expect("rotated copy");
        let want = if pre[0] == "-display_rotation" && pre[1] != "180" { (240, 320) } else { (320, 240) };
        assert_eq!(probe(&p).map(|a| (a.width, a.height)), Ok(want), "{pre:?} avf probe");
        assert_eq!(crate::media::ffpipe::probe(&p).map(|a| (a.width, a.height)), Ok(want), "{pre:?} ffprobe");
        let (w, h) = want;
        let mut ff = Frame::default();
        assert!(crate::media::ffpipe::open_video(&p).unwrap().frame_at(0.5, w, h, &mut ff));
        let mut v = open_video(&p).expect("avf");
        assert_eq!(v.size(), want);
        let mut f = Frame::default();
        assert!(v.frame_at(0.5, w, h, &mut f));
        let gpu = open_video_gpu(&p).expect("zero-copy").frame_gpu(0.5, w, h).expect("GPU frame").to_rgba().into_owned();
        for (x, y) in [(20, 20), (w - 20, 20), (20, h - 20), (w - 20, h - 20)] {
            for (what, got) in [("CPU", &f), ("GPU", &gpu)] {
                let off = (0..3).map(|k| (px(got, x, y)[k] as i32 - px(&ff, x, y)[k] as i32).abs()).max().unwrap();
                assert!(off < 40, "{pre:?} {what} at {x},{y}: {:?}, ffmpeg {:?}", px(got, x, y), px(&ff, x, y));
            }
        }
    }
}

/// Containers whose first timestamp is not 0 (an initial empty edit):
/// content time 0 = first sample, like ffmpeg/ffprobe, so the clip neither starts frozen nor loses
/// its tail. MPEG-TS is left to ffmpeg.
#[test]
fn offset_start_is_content_relative() {
    let _turn = turn();
    let (Some(ts), Some(mp4), Some(mov)) = (
        derive("off.ts", &[], &["-c", "copy", "-f", "mpegts"]),
        derive("off10.mp4", &[], &["-c", "copy", "-output_ts_offset", "10"]),
        derive("off10.mov", &[], &["-c", "copy", "-output_ts_offset", "10"]),
    ) else {
        eprintln!("ffmpeg missing; skipped");
        return;
    };
    assert!(open_video(&ts).is_err() && open_audio(&ts, 0).is_err(), "TS goes to ffmpeg");
    assert!(crate::media::open_video(&ts, crate::media::Backend::Auto).is_ok());
    for p in [mp4, mov] {
        let mut v = open_video(&p).expect("open_video");
        let mut f = Frame::default();
        for (t, green) in [(0.5, false), (2.5, true), (0.5, false), (3.9, true), (0.0, false)] {
            assert!(v.frame_at(t, 32, 24, &mut f), "{p} frame_at({t})");
            let c = px(&f, 1, 1);
            assert!(if green { is_green(c) } else { is_red(c) }, "{p} t={t}: {c:?} pts {}", f.pts);
            assert!((f.pts - t).abs() < 0.05, "{p} t={t}: pts {}", f.pts);
        }
        assert!(!v.frame_at(4.5, 32, 24, &mut f), "{p} past end");
        let mut a = open_audio(&p, 0).expect("open_audio");
        let mut buf = vec![0f32; 4800 * 2];
        for t in [0.0, 1.0, 3.8, 0.5] {
            a.read_at(t, &mut buf);
            let r = rms(&buf);
            assert!((0.1..=1.0).contains(&r), "{p} audio t={t}: rms {r}");
        }
    }
}

/// Two clips of one MP3 at different source times seek on every block. Every read
/// has to come back, and with sound.
#[test]
fn mp3_survives_a_seek_storm() {
    let _turn = turn();
    let post = ["-vn", "-map", "0:a:0", "-ar", "44100", "-c:a", "libmp3lame"];
    let Some(p) = derive("seek441.mp3", &[], &post) else {
        eprintln!("SKIP: no ffmpeg");
        return;
    };
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut a = open_audio(&p, 0).expect("open_audio");
        let mut buf = vec![0f32; 1025 * 2];
        let mut quiet = 0;
        for k in 0..300 {
            for t in [1.5, 0.5] {
                a.read_at(t + (k % 90) as f64 * 1024.0 / 48000.0, &mut buf);
                quiet += (rms(&buf) < 0.1) as u32;
            }
        }
        let _ = tx.send(quiet);
    });
    let quiet = rx.recv_timeout(std::time::Duration::from_secs(60)).expect("an MP3 read never returned");
    assert_eq!(quiet, 0, "blocks that came back silent");
}

// ---------------------------------------------------------------- against the ffmpeg backend

/// `ffmpeg <args> <name>` in the test folder; None (said) without ffmpeg or its encoder.
fn clip(name: &str, args: &[&str]) -> Option<String> {
    let out = PathBuf::from(media()?).with_file_name(name);
    let ok = Command::new("ffmpeg").args(["-v", "error", "-y"]).args(args).arg(&out).status().is_ok_and(|s| s.success());
    if !ok {
        eprintln!("SKIPPED: ffmpeg cannot make {name}");
    }
    ok.then(|| out.to_string_lossy().into_owned())
}

/// Mean absolute difference per channel of two RGBA frames (0-255).
fn diff(a: &Frame, b: &Frame) -> f64 {
    assert_eq!((a.width, a.height), (b.width, b.height));
    let sum: u64 = a.rgba.chunks_exact(4).zip(b.rgba.chunks_exact(4)).map(|(a, b)| (0..3).map(|k| a[k].abs_diff(b[k]) as u64).sum::<u64>()).sum();
    sum as f64 / (a.width * a.height * 3) as f64
}

/// (appended after the source filter: the picture is BT.709 and says so)
const TAG: &str = "setparams=colorspace=bt709:color_primaries=bt709:color_trc=bt709";

/// Every frame of `p` decoded forwards by ffmpeg, then the same times asked of AVFoundation in a shuffled order
/// and forwards: the same picture (a neighbour of testsrc2 differs by far more) with the frame's own time.
fn frames_match(p: &str, fps: f64, n: usize, tol: f64) {
    let (w, h) = (640, 360); // the clips' own size: two scalers are not the same filter
    let mut ff = crate::media::ffpipe::open_video(p).expect("ffmpeg");
    let want: Vec<Frame> = (0..n)
        .map(|i| {
            let mut f = Frame::default();
            assert!(ff.frame_at((i as f64 + 0.25) / fps, w, h, &mut f), "ffmpeg frame {i}");
            f
        })
        .collect();
    let apart = want.windows(2).map(|w| diff(&w[0], &w[1])).fold(f64::INFINITY, f64::min);
    let mut v = open_video(p).expect("avf");
    let mut f = Frame::default();
    // (a sixth of them: the whole test run shares one video decoder with the player's timing tests)
    let shuffled = (0..n).step_by(6).map(|i| i * 37 % n).collect::<Vec<_>>();
    for (how, order) in [("seek", shuffled), ("read on", (0..n).collect())] {
        let mut worst = 0f64;
        for i in order {
            let t = i as f64 / fps;
            assert!(v.frame_at(t, w, h, &mut f), "{p} {how} frame {i}");
            assert!((f.pts - t).abs() < 0.0015, "{p} {how} frame {i}: pts {} for {t}", f.pts);
            let d = diff(&f, &want[i]);
            assert!(d < tol, "{p} {how} frame {i}: {d:.2} off (neighbours are {apart:.2} apart)");
            worst = worst.max(d);
        }
        eprintln!("{} {how}: worst frame {worst:.2} off, neighbours {apart:.2} apart", p.rsplit('/').next().unwrap());
        assert!(worst < apart, "a neighbour would have passed too");
    }
    let end = n as f64 / fps;
    assert!(!v.frame_at(end + 0.01, w, h, &mut f), "{p}: past the end");
    assert!(v.frame_at(end - 0.5 / fps, w, h, &mut f), "{p}: the last frame shows to its end");
}

#[test]
fn seeks_are_frame_exact_on_a_long_gop_h264_with_b_frames() {
    let _turn = turn();
    let src = &format!("testsrc2=s=640x360:r=30:d=5,{TAG}");
    let a = vec!["-f", "lavfi", "-i", src, "-c:v", "libx264", "-g", "150", "-bf", "3", "-pix_fmt", "yuv420p", "-crf", "16"];
    let Some(p) = clip("gop264.mp4", &a) else { return };
    frames_match(&p, 30.0, 150, 4.0);
}

#[test]
fn seeks_are_frame_exact_on_hevc_at_23_976() {
    let _turn = turn();
    let src = &format!("testsrc2=s=640x360:r=24000/1001,{TAG}");
    let mut a = vec!["-f", "lavfi", "-i", src, "-frames:v", "119", "-c:v", "libx265", "-preset", "fast", "-tag:v", "hvc1", "-pix_fmt", "yuv420p"];
    a.extend(["-x265-params", "log-level=error:keyint=120:bframes=4", "-crf", "16"]);
    let Some(p) = clip("gop265.mp4", &a) else { return };
    assert!((probe(&p).unwrap().fps - 24000.0 / 1001.0).abs() < 1e-4, "{}", probe(&p).unwrap().fps);
    frames_match(&p, 24000.0 / 1001.0, 119, 4.0);
}

#[test]
fn ten_bit_hevc_decodes_like_ffmpeg() {
    let _turn = turn();
    let src = &format!("testsrc2=s=640x360:r=30:d=2,{TAG}");
    let mut a = vec!["-f", "lavfi", "-i", src, "-c:v", "libx265", "-preset", "fast", "-tag:v", "hvc1", "-pix_fmt", "yuv420p10le"];
    a.extend(["-x265-params", "log-level=error", "-crf", "16"]);
    let Some(p) = clip("ten265.mp4", &a) else { return };
    frames_match(&p, 30.0, 60, 4.0);
}

#[test]
fn prores_and_full_range_decode_like_ffmpeg() {
    let _turn = turn();
    let src = &format!("testsrc2=s=640x360:r=25:d=1,{TAG}");
    let a = vec!["-f", "lavfi", "-i", src, "-c:v", "prores_ks", "-profile:v", "3", "-pix_fmt", "yuv422p10le"];
    if let Some(p) = clip("prores.mov", &a) {
        frames_match(&p, 25.0, 25, 4.0);
    }
    let mut a = vec!["-f", "lavfi", "-i", src, "-vf", "scale=in_range=tv:out_range=pc,format=yuv420p"];
    a.extend(["-color_range", "pc", "-c:v", "libx264", "-crf", "16"]);
    if let Some(p) = clip("full264.mp4", &a) {
        frames_match(&p, 25.0, 25, 4.0);
    }
}

/// Frames of unequal length: each shows from its own start until the next one's.
#[test]
fn variable_frame_rates_hold_each_frame_until_the_next() {
    let _turn = turn();
    // 25 fps with frames 5-9, 12 and 20-22 left out
    let vf = "select='not(between(n,5,9)+eq(n,12)+between(n,20,22))'";
    let a = ["-f", "lavfi", "-i", "testsrc2=s=320x180:r=25:d=2", "-vf", vf, "-fps_mode", "vfr", "-c:v", "libx264", "-pix_fmt", "yuv420p"];
    let Some(p) = clip("vfr.mp4", &a) else { return };
    let kept: Vec<usize> = (0..50).filter(|n| !((5..=9).contains(n) || *n == 12 || (20..=22).contains(n))).collect();
    let mut v = open_video(&p).unwrap();
    let mut f = Frame::default();
    for order in [(0..50).collect::<Vec<usize>>(), (0..50).rev().collect()] {
        for n in order {
            let t = n as f64 / 25.0 + 0.02;
            let want = *kept.iter().rev().find(|k| **k <= n).unwrap() as f64 / 25.0;
            assert!(v.frame_at(t, 64, 36, &mut f), "at {t}");
            assert!((f.pts - want).abs() < 1e-3, "at {t}: the frame of {}, want {want}", f.pts);
        }
    }
}

/// What a caller learns about where a seek started: the keyframe at or before it.
#[test]
fn seeks_say_which_keyframe_they_started_from() {
    let _turn = turn();
    let a = ["-f", "lavfi", "-i", "testsrc2=s=320x180:r=30:d=4", "-c:v", "libx264", "-g", "30", "-keyint_min", "30", "-sc_threshold", "0", "-pix_fmt", "yuv420p"];
    let Some(p) = clip("keys.mp4", &a) else { return };
    let mut v = open_video(&p).unwrap();
    let mut f = Frame::default();
    for (t, key) in [(3.5, 3.0), (1.2, 1.0), (2.0, 2.0), (0.4, 0.0)] {
        assert!(v.frame_at(t, 64, 36, &mut f));
        let got = v.seek_landed().expect("known");
        assert!((got - key).abs() < 1e-3, "seek to {t} started at {got}, want {key}");
    }
}

/// Alpha comes back straight, as ffmpeg gives it, and never as a GPU frame.
#[test]
fn alpha_sources_keep_their_alpha() {
    let _turn = turn();
    let src = "color=red:s=320x180:r=25:d=1,format=rgba,geq=r=255:g=0:b=0:a='if(lt(X,160),255,if(lt(X,240),128,0))'";
    for (name, codec) in [
        ("a4444.mov", &["-c:v", "prores_ks", "-profile:v", "4444", "-pix_fmt", "yuva444p10le"][..]),
        ("ahevc.mov", &["-c:v", "hevc_videotoolbox", "-alpha_quality", "1", "-tag:v", "hvc1", "-pix_fmt", "bgra", "-b:v", "8M"]),
    ] {
        let a: Vec<&str> = ["-f", "lavfi", "-i", src].iter().chain(codec).copied().collect();
        let Some(p) = clip(name, &a) else { continue };
        assert!(open_video_gpu(&p).is_err(), "{name}: no zero-copy for alpha");
        let mut v = open_video(&p).expect(name);
        let mut f = Frame::default();
        for (w, h) in [(320, 180), (100, 60)] {
            assert!(v.frame_at(0.5, w, h, &mut f), "{name}");
            for (x, want) in [(w / 4, 255i32), (w * 5 / 8, 128), (w * 7 / 8, 0)] {
                let c = px(&f, x, h / 2);
                assert!((c[3] as i32 - want).abs() <= 6, "{name} {w}x{h} at {x}: {c:?}, alpha {want}");
                assert!(want == 0 || (c[0] > 225 && c[1] < 30 && c[2] < 30), "{name} {w}x{h} at {x}: {c:?} is no red");
            }
        }
        let s = v.frame_shared(0.5, 100, 60, &mut Vec::new()).unwrap();
        assert!(!s.bgrx && (px(&s, 62, 30)[3] as i32 - 128).abs() <= 6, "shared frames carry it too");
    }
}

#[test]
fn shrinking_with_alpha_averages_premultiplied() {
    // opaque white beside transparent black: half as opaque, and still white
    let src = [255u8, 255, 255, 255, 0, 0, 0, 0];
    let mut out = [0u8; 4];
    shrink_alpha(|_| &src, 2, 1, 1, 1, false, &mut out);
    assert_eq!(out, [255, 255, 255, 128]);
    // premultiplied half-red (B, G, R, A) comes back full red
    shrink_alpha(|_| &[0, 0, 128, 128], 1, 1, 1, 1, true, &mut out);
    assert_eq!(out, [255, 0, 0, 128]);
    let mut up = [0u8; 16];
    shrink_alpha(|_| &src, 2, 1, 4, 1, false, &mut up);
    assert_eq!(up, [255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0]);
}

/// Codecs this Mac has no decoder for are told at open, quickly; Auto then plays them through ffmpeg.
#[test]
fn what_avfoundation_cannot_decode_goes_to_ffmpeg() {
    let _turn = turn();
    let src = ["-f", "lavfi", "-i", "testsrc2=s=320x180:r=25:d=1"];
    for (name, codec) in [
        ("png.mov", &["-c:v", "png"][..]),
        ("dnx.mov", &["-c:v", "dnxhd", "-profile:v", "dnxhr_lb", "-pix_fmt", "yuv422p"]),
        ("x.avi", &["-c:v", "mpeg4"]),
        ("vp8.webm", &["-c:v", "libvpx", "-deadline", "realtime", "-cpu-used", "8"]),
        ("ffv1.mkv", &["-c:v", "ffv1"]),
    ] {
        let a: Vec<&str> = src.iter().chain(codec).copied().collect();
        let Some(p) = clip(name, &a) else { continue };
        let t0 = Instant::now();
        let e = open_video(&p).err().unwrap_or_else(|| panic!("{name} opened"));
        eprintln!("{name}: {e} ({:?})", t0.elapsed());
        assert!(t0.elapsed().as_millis() < 500, "{name}: refusing took {:?}", t0.elapsed());
        let mut f = Frame::default();
        let mut v = crate::media::open_video(&p, crate::media::Backend::Auto).expect("ffmpeg takes it");
        assert!(v.frame_at(0.5, 64, 36, &mut f));
    }
}

/// The whole of a stream as the backend reads it in blocks, left channel.
fn left(a: &mut dyn AudioSource, secs: f64) -> Vec<f32> {
    let mut all = Vec::new();
    let mut buf = vec![0f32; 1024 * 2];
    while (all.len() as f64) < secs * 48000.0 {
        a.read_at(all.len() as f64 / 48000.0, &mut buf);
        all.extend(buf.chunks_exact(2).map(|c| c[0]));
    }
    all
}

/// By how many samples `b` runs late against `a` (to a tenth), and the difference left once lined up (of `a`'s
/// level).
fn lag(a: &[f32], b: &[f32]) -> (f64, f64) {
    let (from, n) = (24_000usize, 9_600usize);
    let err = |d: f64| {
        let (mut e, mut s) = (0f64, 0f64);
        for i in (from..from + n).step_by(3) {
            let at = i as f64 + d;
            let (k, f) = (at.floor() as usize, at.fract());
            // (cubic between samples: a straight line would call every fraction a difference)
            let (p0, p1, p2, p3) = (b[k - 1] as f64, b[k] as f64, b[k + 1] as f64, b[k + 2] as f64);
            let y = p1 + 0.5 * f * (p2 - p0 + f * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + f * (3.0 * (p1 - p2) + p3 - p0)));
            let x = a[i] as f64;
            (e, s) = (e + (x - y) * (x - y), s + x * x);
        }
        (e / s.max(1e-9)).sqrt()
    };
    let best = |it: &mut dyn Iterator<Item = f64>| it.map(|d| (d, err(d))).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
    let (d, _) = best(&mut (-3000..=3000).map(|d| d as f64));
    best(&mut (-12..=12).map(|k| d + k as f64 / 10.0))
}

/// Sound lies where the file it was made from has it, to the sample, in every codec macOS reads - encoder
/// priming included - and a seek gives the samples a read from the start gives.
#[test]
fn audio_lines_up_to_the_sample() {
    let _turn = turn();
    // a sweep: no two places alike
    let src = "aevalsrc='0.4*sin(2*PI*(200*t+700*t*t))|0.4*sin(2*PI*(300*t+500*t*t))':s=48000:d=3";
    let video = ["-f", "lavfi", "-i", "color=red:s=64x64:r=30:d=3", "-c:v", "libx264", "-pix_fmt", "yuv420p"];
    let Some(wav) = clip("truth.wav", &["-f", "lavfi", "-i", src, "-c:a", "pcm_f32le"]) else { return };
    let truth = left(crate::media::ffpipe::open_audio(&wav, 0).expect("ffmpeg").as_mut(), 2.5);
    let mut bad = Vec::new();
    for (name, args) in [
        ("s.wav", &["-c:a", "pcm_s16le"][..]),
        ("s441.wav", &["-c:a", "pcm_s16le", "-ar", "44100"]),
        ("s96.wav", &["-c:a", "pcm_s24le", "-ar", "96000"]),
        ("s22.wav", &["-c:a", "pcm_s16le", "-ar", "22050"]),
        ("s.aiff", &["-c:a", "pcm_s16be"]),
        ("s.m4a", &["-c:a", "aac", "-b:a", "192k"]),
        ("s441.m4a", &["-c:a", "aac", "-ar", "44100", "-b:a", "192k"]),
        ("salac.m4a", &["-c:a", "alac"]),
        ("s.mp3", &["-c:a", "libmp3lame", "-b:a", "192k"]),
        ("s441.mp3", &["-c:a", "libmp3lame", "-ar", "44100", "-b:a", "192k"]),
        ("s.flac", &["-c:a", "flac"]),
        ("s441.flac", &["-c:a", "flac", "-ar", "44100"]),
        ("s.mp4", &["-c:a", "aac", "-b:a", "192k"]),
        ("s441.mp4", &["-c:a", "aac", "-b:a", "192k", "-ar", "44100"]),
        ("sat.mov", &["-c:a", "aac_at", "-b:a", "192k"]),
        ("sac3.mp4", &["-c:a", "ac3", "-b:a", "192k"]),
        ("seac3.mp4", &["-c:a", "eac3", "-b:a", "192k"]),
        ("sopus.mp4", &["-c:a", "libopus", "-b:a", "192k"]),
        ("sflac.mp4", &["-c:a", "flac"]),
        ("spcm.mov", &["-c:a", "pcm_s16le"]),
        ("s.mkv", &["-c:a", "aac", "-b:a", "192k"]),
        ("s441.mkv", &["-c:a", "aac", "-b:a", "192k", "-ar", "44100"]),
        ("sopus.mkv", &["-c:a", "libopus", "-b:a", "192k"]),
        ("sopus.webm", &["-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8", "-c:a", "libopus", "-b:a", "192k"]),
    ] {
        let mut a = vec!["-i", wav.as_str()];
        if [".mp4", ".mov", ".mkv", ".webm"].iter().any(|e| name.ends_with(e)) {
            a.extend(video);
        }
        a.extend(args);
        let Some(p) = clip(name, &a) else { continue };
        let ff = lag(&truth, &left(crate::media::ffpipe::open_audio(&p, 0).expect("ffmpeg").as_mut(), 2.5)).0;
        let mut src = match open_audio(&p, 0) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{name}: {e}");
                continue;
            }
        };
        let av = left(src.as_mut(), 2.5);
        let (d, e) = lag(&truth, &av);
        // the same place reached by a seek
        let mut seek = 0f64;
        let mut buf = vec![0f32; 4800 * 2];
        for t in [1.7, 0.3, 2.1, 0.9] {
            src.read_at(t, &mut buf);
            let at = (t * 48000.0) as usize;
            seek = buf.chunks_exact(2).zip(&av[at..]).map(|(a, b)| (a[0] - b).abs() as f64).fold(seek, f64::max);
        }
        eprintln!("{name}: {d:.1} samples late (ffmpeg {ff:.1}), {:.1}% off; after seeks up to {seek:.4} off", e * 100.0);
        if d.abs() > 0.6 || e > 0.05 || seek > 0.02 {
            bad.push(format!("{name}: {d} samples late, {e} different, seeks {seek}"));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// A track that starts later than the file stays that much later: sound against picture as recorded.
#[test]
fn a_late_track_stays_late() {
    let _turn = turn();
    let a = ["-f", "lavfi", "-i", "testsrc2=s=320x180:r=30:d=2", "-itsoffset", "0.5", "-f", "lavfi", "-i", "sine=440:d=1"];
    let codecs = ["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"];
    let Some(p) = clip("late.mp4", &a.into_iter().chain(codecs).collect::<Vec<_>>()) else { return };
    let mut a = open_audio(&p, 0).unwrap();
    let mut buf = vec![0f32; 9600 * 2];
    for (t, loud) in [(0.0, false), (0.2, false), (0.6, true), (0.1, false), (1.2, true)] {
        a.read_at(t, &mut buf);
        assert_eq!(rms(&buf) > 0.05, loud, "at {t}: {}", rms(&buf));
    }
    a.read_at(0.45, &mut buf);
    let start = buf.chunks_exact(2).position(|c| c[0].abs() > 0.01).unwrap() as f64 / 48000.0 + 0.45;
    assert!((start - 0.5).abs() < 0.002, "the sound starts at {start}");
    // and the other way round: the picture starts later, its first frame stands in until then
    let v = ["-f", "lavfi", "-i", "sine=440:d=2", "-itsoffset", "0.5", "-f", "lavfi", "-i", "color=lime:s=320x180:r=30:d=1"];
    let Some(p) = clip("latev.mp4", &v.into_iter().chain(codecs).collect::<Vec<_>>()) else { return };
    let mut v = open_video(&p).unwrap();
    let mut f = Frame::default();
    for t in [0.0, 0.3, 0.6, 1.2, 0.1] {
        assert!(v.frame_at(t, 64, 36, &mut f));
        assert!(is_green(px(&f, 20, 20)), "at {t}: {:?}", px(&f, 20, 20));
        assert!(t < 0.5 && (f.pts - 0.5).abs() < 0.03 || (f.pts - t).abs() < 0.04, "at {t}: the frame of {}", f.pts);
    }
}

/// Dialogue lives in the centre channel: a surround track is mixed down as ffmpeg does, not cut to its front pair.
#[test]
fn surround_is_mixed_down_like_ffmpeg() {
    let _turn = turn();
    // one tone a channel: FL 300, FR 500, C 700, LFE 60, SL 900, SR 1100 Hz
    let src = "aevalsrc='0.2*sin(2*PI*300*t)|0.2*sin(2*PI*500*t)|0.2*sin(2*PI*700*t)|0.2*sin(2*PI*60*t)|0.2*sin(2*PI*900*t)|0.2*sin(2*PI*1100*t)':s=48000:d=2:c=5.1";
    for (name, codec) in [("s51.m4a", "aac"), ("s51.wav", "pcm_s16le"), ("s51.mp4", "ac3")] {
        let Some(p) = clip(name, &["-f", "lavfi", "-i", src, "-c:a", codec]) else { continue };
        assert_eq!(probe(&p).unwrap().audio_streams[0].channels, 6);
        // how loud a tone is in the left channel
        let level = |s: &[f32], hz: f64| {
            let (mut re, mut im) = (0f64, 0f64);
            for (i, v) in s[9600..57600].iter().enumerate() {
                let a = std::f64::consts::TAU * hz * i as f64 / 48000.0;
                (re, im) = (re + *v as f64 * a.cos(), im + *v as f64 * a.sin());
            }
            (re * re + im * im).sqrt() / 24000.0
        };
        let (av, ff) = (
            left(open_audio(&p, 0).expect(name).as_mut(), 1.5),
            left(crate::media::ffpipe::open_audio(&p, 0).unwrap().as_mut(), 1.5),
        );
        for (what, hz) in [("FL", 300.0), ("FR", 500.0), ("C", 700.0), ("LFE", 60.0), ("SL", 900.0), ("SR", 1100.0)] {
            let (a, f) = (level(&av, hz), level(&ff, hz));
            eprintln!("{name} {what}: {a:.4}, ffmpeg {f:.4}");
            assert!((a - f).abs() < 0.02, "{name} {what} in the left channel: {a:.4}, ffmpeg {f:.4}");
        }
    }
}

/// HDR comes down to SDR on its own: a grey ramp in PQ and in HLG ends up near ffmpeg's tone map, white not
/// clipped below 100 nits, and never as the washed-out picture of an unconverted signal.
#[test]
fn hdr_is_tone_mapped_without_ffmpeg() {
    let _turn = turn();
    let nits = [0.0, 5.0, 20.0, 100.0, 203.0, 1000.0];
    let pq = |n: f64| {
        let p = (n / 10000.0f64).powf(0.1593017578125);
        ((0.8359375 + 18.8515625 * p) / (1.0 + 18.6875 * p)).powf(78.84375)
    };
    let hlg = |n: f64| {
        let e = (n / 1000.0f64).powf(1.0 / 1.2);
        if e <= 1.0 / 12.0 { (3.0 * e).sqrt() } else { 0.17883277 * (12.0 * e - 0.28466892).ln() + 0.55991073 }
    };
    let bars = |f: &dyn Fn(f64) -> f64| {
        let step = |i: usize| (64.0 + 876.0 * f(nits[i])).round() as i32;
        (0..6).rev().fold("0".to_string(), |rest, i| format!("if(lt(X,{}),{},{rest})", (i + 1) * 40, step(i)))
    };
    for (name, trc, y) in [("pq.mp4", "smpte2084", bars(&pq)), ("hlg.mp4", "arib-std-b67", bars(&hlg))] {
        let vf = format!("format=yuv420p10le,geq=lum='{y}':cb=512:cr=512,setparams=color_primaries=bt2020:color_trc={trc}:colorspace=bt2020nc:range=tv");
        let x = format!("log-level=error:colorprim=bt2020:transfer={trc}:colormatrix=bt2020nc:hdr10=1");
        let a = ["-f", "lavfi", "-i", "color=black:s=240x64:r=10:d=1", "-vf", &vf, "-c:v", "libx265", "-x265-params", &x, "-tag:v", "hvc1", "-pix_fmt", "yuv420p10le"];
        let Some(p) = clip(name, &a) else { return };
        assert!(crate::media::ffpipe::is_hdr(&p));
        let mut f = Frame::default();
        assert!(open_video(&p).unwrap().frame_at(0.5, 240, 64, &mut f));
        let got: Vec<u8> = (0..6).map(|i| px(&f, i * 40 + 20, 32)[1]).collect();
        eprintln!("{name}: {nits:?} nits -> {got:?}");
        // ffmpeg's hable curve gives 0, 50, 87, 157, 193, 255
        assert!(got.windows(2).all(|w| w[0] < w[1]) && got[0] < 6 && got[5] > 245, "{name}: {got:?}");
        assert!((100..=205).contains(&got[3]), "{name}: 100 nits at {}", got[3]);
        // whichever way it is decoded, Auto opens it
        assert!(crate::media::open_video(&p, crate::media::Backend::Auto).unwrap().frame_at(0.5, 240, 64, &mut f) || ffmpeg_tonemaps());
    }
}

/// H.264 with B-frames, HEVC at 23.976 and VP9
/// come out frame for frame as ffmpeg has them, from the file's own bytes.
#[test]
fn matroska_and_webm_decode_like_ffmpeg() {
    let _turn = turn();
    let src = |fps: &str| format!("testsrc2=s=640x360:r={fps},{TAG}");
    let (s30, s24) = (src("30"), src("24000/1001"));
    for (name, input, fps, n, codec) in [
        ("m264.mkv", &s30, 30.0, 150, &["-c:v", "libx264", "-g", "150", "-bf", "3", "-pix_fmt", "yuv420p", "-crf", "16"][..]),
        ("m265 \u{e9}#1.mkv", &s24, 24000.0 / 1001.0, 72, &["-c:v", "libx265", "-preset", "fast", "-pix_fmt", "yuv420p10le", "-crf", "16", "-x265-params", "log-level=error:bframes=4"]),
        ("mvp9.webm", &s30, 30.0, 60, &["-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8", "-pix_fmt", "yuv420p", "-b:v", "8M"]),
    ] {
        let frames = n.to_string();
        let a: Vec<&str> = ["-f", "lavfi", "-i", input, "-frames:v", &frames].iter().chain(codec).copied().collect();
        let Some(p) = clip(name, &a) else { continue };
        if open_video(&p).is_err() && crate::mac::sys::virtual_machine() {
            continue; // no hardware decoder, and no other one for this codec: ffmpeg takes it
        }
        let (ours, ff) = (probe(&p).expect(name), crate::media::ffpipe::probe(&p).unwrap());
        assert_eq!((ours.width, ours.height, &ours.codec), (ff.width, ff.height, &ff.codec));
        assert!((ours.duration - ff.duration).abs() < 1e-3 && (ours.fps - ff.fps).abs() < 0.01, "{ours:?} / {ff:?}");
        frames_match(&p, fps, n, 4.0);
        assert!(open_video_gpu(&p).unwrap().frame_gpu(0.5, 320, 180).is_some(), "{name}: zero-copy too");
    }
}

/// Streams keep their numbers when only some of them are ours: the Vorbis one goes to ffmpeg, the AAC one after it
/// is still number 1. Names and languages come from the header; a turned picture stands upright.
#[test]
fn matroska_streams_keep_their_numbers_and_names() {
    let _turn = turn();
    let a = ["-f", "lavfi", "-i", "color=red:s=320x240:r=30:d=2", "-f", "lavfi", "-i", "sine=440:d=2", "-f", "lavfi", "-i", "sine=880:d=2"];
    let b = ["-map", "0", "-map", "1", "-map", "2", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a:0", "flac", "-c:a:1", "aac"];
    let c = ["-metadata:s:a:0", "language=ger", "-metadata:s:a:1", "title=Commentary"];
    let all: Vec<&str> = a.into_iter().chain(b).chain(c).collect();
    let Some(p) = clip("two.mkv", &all) else { return };
    let i = probe(&p).unwrap();
    let s: Vec<(&str, &str, &str)> = i.audio_streams.iter().map(|s| (s.codec.as_str(), s.language.as_str(), s.title.as_str())).collect();
    assert_eq!(s, [("flac", "ger", ""), ("aac", "und", "Commentary")]);
    let e = open_audio(&p, 0).err().expect("FLAC in Matroska is ffmpeg's");
    assert!(e.contains("flac"), "{e}");
    let mut buf = vec![0f32; 4800 * 2];
    open_audio(&p, 1).expect("AAC is ours").read_at(1.0, &mut buf);
    assert!((168..=184).contains(&zero_crossings(&buf)), "880 Hz: {}", zero_crossings(&buf));
    assert!(open_audio(&p, 2).is_err());
    let Some(plain) = clip("up.mp4", &["-f", "lavfi", "-i", "color=red:s=320x240:d=1,drawbox=y=120:h=120:color=blue:t=fill", "-c:v", "libx264", "-pix_fmt", "yuv420p"]) else { return };
    let Some(p) = clip("turned.mkv", &["-display_rotation", "90", "-i", &plain, "-c", "copy"]) else { return };
    let mut ff = Frame::default();
    assert!(crate::media::ffpipe::open_video(&p).unwrap().frame_at(0.5, 240, 320, &mut ff));
    let mut v = open_video(&p).unwrap();
    assert_eq!((v.size(), probe(&p).map(|a| (a.width, a.height))), ((240, 320), Ok((240, 320))));
    let mut f = Frame::default();
    assert!(v.frame_at(0.5, 240, 320, &mut f));
    assert_eq!((is_red(px(&f, 20, 160)), is_blue(px(&f, 220, 160))), (is_red(px(&ff, 20, 160)), is_blue(px(&ff, 220, 160))));
    assert!(is_red(px(&f, 20, 160)) != is_red(px(&f, 220, 160)));
}

/// macOS says nothing of an MP3 track in an .mp4: asked for by number, the AAC one behind it must not answer.
#[test]
fn a_hidden_sound_track_does_not_shift_the_others() {
    let a = ["-f", "lavfi", "-i", "sine=440:d=2", "-f", "lavfi", "-i", "sine=880:d=2", "-map", "0", "-map", "1", "-c:a:0", "libmp3lame", "-c:a:1", "aac"];
    let Some(p) = clip("hidden.mp4", &a) else { return };
    assert_eq!(mkv::mp4_sounds(&p), Some(2));
    let mut buf = vec![0f32; 4800 * 2];
    for (n, crossings) in [(0, 80..=96), (1, 168..=184)] {
        let mut a = crate::media::open_audio(&p, n, crate::media::Backend::Auto).unwrap();
        a.read_at(0.9, &mut buf); // (ffmpeg's MP3 needs a run-up after a seek)
        a.read_at(1.0, &mut buf);
        assert!(crossings.contains(&zero_crossings(&buf)), "stream {n}: {}", zero_crossings(&buf));
    }
    assert_eq!(mkv::mp4_sounds(&media().unwrap()), Some(2));
}

/// The system's decoder is away for a moment (the Mac woke up, too many videos at once): what was asked for meanwhile
/// is there again soon after, picture and sound, and so is everything behind it. It used to be the end of the file.
#[test]
fn a_decoder_that_was_away_is_asked_again() {
    let a = ["-f", "lavfi", "-i", "color=lime:s=320x240:r=30:d=6", "-f", "lavfi", "-i", "sine=440:r=48000:d=6", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"];
    let Some(p) = clip("away.mp4", &a) else { return };
    let (mut v, mut s) = (open_video(&p).unwrap(), open_audio(&p, 0).unwrap());
    let (mut f, mut b) = (Frame::default(), vec![0f32; 2048]);
    let loud = |b: &[f32]| b.iter().fold(0f32, |m, x| m.max(x.abs())) > 0.05;
    assert!(v.frame_at(1.0, 320, 240, &mut f));
    s.read_at(1.0, &mut b);
    assert!(loud(&b));
    OUTAGE.set(true);
    for t in [3.0, 3.5] {
        assert!(!v.frame_at(t, 320, 240, &mut f), "{t}: nothing decodes");
        s.read_at(t, &mut b);
        assert!(!loud(&b), "{t}: silence");
    }
    std::thread::sleep(Later::FIRST * 3);
    assert!(!v.frame_at(3.0, 320, 240, &mut f), "asked again, and still away");
    OUTAGE.set(false);
    std::thread::sleep(Later::FIRST * 9);
    for t in [3.0, 4.0, 5.5] {
        assert!(v.frame_at(t, 320, 240, &mut f) && is_green(px(&f, 160, 120)), "{t}: back");
        s.read_at(t, &mut b);
        assert!(loud(&b), "{t}: the sound too");
    }
    assert!(!v.frame_at(6.5, 320, 240, &mut f), "the end is still the end");
}

/// Files cut short, empty or full of something else: an error at open, or the frames that are there and then the
/// end - never a hang or a crash.
#[test]
fn damaged_files_end_softly() {
    let _turn = turn();
    let a = ["-f", "lavfi", "-i", "testsrc2=s=320x180:r=30:d=4", "-f", "lavfi", "-i", "sine=440:d=4", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "30", "-c:a", "aac", "-movflags", "+faststart"];
    let Some(whole) = clip("whole.mp4", &a) else { return };
    let mkv = clip("whole.mkv", &["-i", &whole, "-c", "copy"]).unwrap();
    let dir = PathBuf::from(&whole);
    let put = |name: &str, b: &[u8]| {
        let p = dir.with_file_name(name);
        std::fs::write(&p, b).unwrap();
        p.to_string_lossy().into_owned()
    };
    for (src, ext) in [(&whole, "mp4"), (&mkv, "mkv")] {
        let b = std::fs::read(src).unwrap();
        let p = put(&format!("cut.{ext}"), &b[..b.len() / 2]);
        let mut f = Frame::default();
        let mut v = open_video(&p).expect("the first half is there");
        let shown = (0..120).filter(|i| v.frame_at(*i as f64 / 30.0, 64, 36, &mut f)).count();
        assert!((20..110).contains(&shown), "cut.{ext}: {shown} frames of 120");
        assert!(!v.frame_at(3.9, 64, 36, &mut f), "cut.{ext}: nothing near the end");
        assert!(v.frame_at(0.5, 64, 36, &mut f), "cut.{ext}: the start still plays");
        let mut sound = open_audio(&p, 0).expect("sound");
        let mut buf = vec![0f32; 9600];
        sound.read_at(3.9, &mut buf);
        sound.read_at(0.5, &mut buf);
        assert!(rms(&buf) > 0.05, "cut.{ext}: {}", rms(&buf));
        for (name, b) in [("empty", &b[..0]), ("head", &b[..40]), ("noise", &[0x5Au8; 5000][..])] {
            let p = put(&format!("{name}.{ext}"), b);
            assert!(open_video(&p).is_err() && open_video_gpu(&p).is_err() && open_audio(&p, 0).is_err() && probe(&p).is_err(), "{name}.{ext}");
        }
        // every byte of the header in turn is not worth the time; every 7th is
        let mut b = std::fs::read(src).unwrap();
        for i in (0..600.min(b.len())).step_by(7) {
            let old = std::mem::replace(&mut b[i], 0xFF);
            let p = put(&format!("bent.{ext}"), &b);
            if let Ok(mut v) = open_video(&p) {
                v.frame_at(1.0, 64, 36, &mut f);
            }
            b[i] = old;
        }
    }
}

/// A pool keeps 16 decoders and opens more ahead of cuts: two dozen at once all deliver, and keep delivering in
/// turn (`SE_MANY=<file>` tries a heavier one than the test clip).
#[test]
fn two_dozen_sources_live_side_by_side() {
    let _turn = turn();
    let Some(p) = std::env::var("SE_MANY").ok().or_else(media) else { return };
    let mut all: Vec<_> = (0..24).map(|i| open_video_gpu(&p).unwrap_or_else(|e| panic!("source {i}: {e}"))).collect();
    for round in 0..20 {
        for (i, v) in all.iter_mut().enumerate() {
            let t = i as f64 * 0.1 + round as f64 / 30.0;
            assert!(v.frame_gpu(t, 320, 180).is_some(), "source {i} at {t}");
        }
    }
}

/// Stepping back a few frames costs no seek, and reading on afterwards neither: the pictures just decoded are kept.
#[test]
fn stepping_back_does_not_decode_the_gop_again() {
    let _turn = turn();
    let a = ["-f", "lavfi", "-i", "testsrc2=s=320x180:r=30:d=8", "-c:v", "libx264", "-g", "240", "-pix_fmt", "yuv420p"];
    let Some(p) = clip("steps.mp4", &a) else { return };
    let mut v = AvfVideo::open(&p, false).unwrap();
    let mut f = Frame::default();
    assert!(v.frame_at(7.5, 64, 36, &mut f));
    let first = v.reader.as_ref().map(|r| Retained::as_ptr(&r.reader));
    for n in (200..=225).rev().chain(200..=235).chain([210, 239, 205]) {
        let t = n as f64 / 30.0;
        assert!(v.frame_at(t, 64, 36, &mut f));
        assert!((f.pts - t).abs() < 1e-3, "frame {n}: {}", f.pts);
    }
    assert_eq!(first, v.reader.as_ref().map(|r| Retained::as_ptr(&r.reader)), "one reader did it all");
    assert!(v.run.len() <= v.keep + 2, "{} kept", v.run.len());
    // big pictures are kept by the handful
    assert_eq!((KEEP_BYTES / (3840 * 2160 * 3 / 2)).clamp(2, 240), 2);
}

/// Run `f` on a thread of its own and give up on it after `secs`: a decoder that never answers fails the test
/// instead of holding up the whole run.
fn within<T: Send + 'static>(secs: u64, what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(f()));
    rx.recv_timeout(std::time::Duration::from_secs(secs)).unwrap_or_else(|_| panic!("{what}: no answer in {secs} s"))
}

/// A slideshow or a screen recording that was cut short: after the error the file is read in pieces, and a picture
/// held for longer than a piece must not send the reader back to its own start for ever.
#[test]
fn a_cut_file_with_long_held_pictures_keeps_answering() {
    let _turn = turn();
    // 30 fps for 2 s, then a picture every 3 s
    let a = ["-f", "lavfi", "-i", "testsrc2=s=320x180:r=30:d=40", "-vf", "select='lt(t,2)+not(mod(n,90))'", "-fps_mode", "vfr", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-movflags", "+faststart"];
    let Some(whole) = clip("held.mp4", &a) else { return };
    let b = std::fs::read(&whole).unwrap();
    let held = |t: f64| if t < 2.0 { (t * 30.0 + 1e-6).floor() / 30.0 } else { (t / 3.0).floor().max(59.0 / 90.0) * 3.0 };
    for percent in [70, 80, 90, 95] {
        let p = whole.replace("held", &format!("held-{percent}"));
        std::fs::write(&p, &b[..b.len() * percent / 100]).unwrap();
        let got = within(20, &format!("cut to {percent} %"), move || {
            let (mut v, mut f) = (open_video(&p).expect("the start is there"), Frame::default());
            (0..80).filter_map(|i| v.frame_at(i as f64 / 2.0, 64, 36, &mut f).then_some((i as f64 / 2.0, f.pts))).collect::<Vec<_>>()
        });
        eprintln!("cut to {percent} %: {} of 80 answered, the last at {:?}", got.len(), got.last());
        assert!(got.len() >= 4, "the first two seconds play");
    }
    // the media service going away under a reader of a healthy file ends the same way
    let got = within(20, "a healthy file after an error", move || {
        let (mut v, mut f) = (AvfVideo::open(&whole, false).unwrap(), Frame::default());
        v.failed = true;
        let ts = [4.9, 5.9, 11.5, 30.0, 2.9];
        ts.map(|t| (t, v.frame_at(t, 64, 36, &mut f).then_some(f.pts)))
    });
    for (t, pts) in got {
        assert!(pts.is_some_and(|p| (p - held(t)).abs() < 1e-3), "at {t}: {pts:?}, want {}", held(t));
    }
}

/// After an error a picture held for a quarter of an hour is crossed in a few steps, not in one reader per second,
/// and the pictures after it still all come, up to where the file is cut.
#[test]
fn a_picture_held_for_minutes_is_crossed_in_a_few_steps() {
    let _turn = turn();
    // at 0 and 1 s, then one a second from 900 s to 1000 s
    let a = ["-f", "lavfi", "-i", "testsrc2=s=320x180:r=1:d=1001", "-vf", "select='lt(n,2)+gte(n,900)'", "-fps_mode", "vfr", "-c:v", "libx264", "-g", "10", "-pix_fmt", "yuv420p", "-movflags", "+faststart"];
    let Some(whole) = clip("long-hold.mp4", &a) else { return };
    let opened = |f: &mut dyn FnMut()| {
        let before = READERS.with(|r| r.get());
        f();
        READERS.with(|r| r.get()) - before
    };
    let (mut v, mut f) = (AvfVideo::open(&whole, false).unwrap(), Frame::default());
    v.failed = true;
    let n = opened(&mut || assert!(v.frame_at(100.0, 64, 36, &mut f)));
    assert!((f.pts - 1.0).abs() < 1e-3, "{}", f.pts);
    assert!(n < 16, "{n} readers for one picture");
    for t in [899.0f64, 901.5, 950.2] {
        let want = if t < 900.0 { 1.0 } else { t.floor() };
        assert!(v.frame_at(t, 64, 36, &mut f) && (f.pts - want).abs() < 1e-3, "at {t}: {}", f.pts);
    }
    // cut short: a long piece that meets the damage is read again in shorter ones, down to the last good second
    let b = std::fs::read(&whole).unwrap();
    let p = whole.replace("long-hold", "long-hold-cut");
    std::fs::write(&p, &b[..b.len() * 70 / 100]).unwrap();
    let (mut v, mut last) = (AvfVideo::open(&p, false).unwrap(), 0.0);
    let n = opened(&mut || {
        for t in std::iter::once(100).chain(895..1000) {
            if v.frame_at(t as f64 + 0.5, 64, 36, &mut f) {
                let want = if t < 900 { 1.0 } else { t as f64 };
                assert!((f.pts - want).abs() < 1e-3, "at {t}: {}", f.pts);
                last = f.pts;
            }
        }
    });
    eprintln!("cut: answered up to {last}, {n} readers");
    assert!(last > 930.0, "good pictures after the hold were lost: {last}");
    assert!(n < 600, "{n} readers");
}

/// Opening and reading leave nothing in the thread's own autorelease pool: the editor's audio thread, which opens a
/// source for every file and voice, drains it only when it ends.
#[test]
fn an_opened_file_leaves_nothing_behind_in_the_thread() {
    use objc2::ffi::{objc_autoreleasePoolPop, objc_autoreleasePoolPush};
    fn check<T>(what: &str, f: impl Fn() -> T) {
        f(); // (what is made once for the whole process)
        // SAFETY: a pool pushed and popped here, on one thread. A pool is a mark on a stack of pointers: the next
        // one's lies right behind it when nothing was put there in between.
        let left = unsafe {
            let a = objc_autoreleasePoolPush();
            let made = f(); // (its end is not measured: AVFoundation leaves a few small objects then)
            let b = objc_autoreleasePoolPush();
            objc_autoreleasePoolPop(a);
            drop(made);
            (b as isize - a as isize) / size_of::<usize>() as isize - 1
        };
        assert_eq!(left, 0, "{what}: objects left behind");
    }
    let Some(p) = media() else { return };
    check("sound", || {
        let mut a = open_audio(&p, 0).unwrap();
        a.read_at(1.0, &mut [0f32; 9600]);
        a
    });
    check("picture", || {
        let mut v = open_video(&p).unwrap();
        assert!(v.frame_at(1.0, 64, 36, &mut Frame::default()));
        v
    });
}

/// The address space it has written to, in bytes (what Activity Monitor calls Memory).
fn footprint(pid: u32) -> u64 {
    // SAFETY: plain old data of the version asked for, read only when the call filled it
    unsafe {
        let mut r: libc::rusage_info_v2 = std::mem::zeroed();
        let ok = libc::proc_pid_rusage(pid as i32, libc::RUSAGE_INFO_V2, (&mut r as *mut libc::rusage_info_v2).cast()) == 0;
        if ok { r.ri_phys_footprint } else { 0 }
    }
}

/// Small files with their ends cut off, bits turned over and numbers replaced, through the index of `mkv`, the box
/// walk and the readers: an error or some frames, but never a hang, a panic, or memory the file does not account
/// for. In a process of its own, which is stopped when it breaks the limits.
#[test]
fn bent_files_cost_neither_time_nor_memory() {
    if let Some(dir) = std::env::var_os("SE_BENT_FILES") {
        return bend(&PathBuf::from(dir));
    }
    let dir = std::env::temp_dir().join(format!("se-bent-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let name = module_path!().split_once("::").unwrap().1.to_string() + "::bent_files_cost_neither_time_nor_memory";
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", &name, "--nocapture", "--test-threads=1"]).env("SE_BENT_FILES", &dir).env("APPDATA", &dir).env("LOCALAPPDATA", &dir);
    let mut c = c.stdout(std::process::Stdio::null()).spawn().unwrap();
    let limit = if crate::mac::sys::virtual_machine() { 900 } else { 90 }; // (7 s on an M1)
    let (t0, mut most) = (Instant::now(), 0);
    let how = loop {
        if let Some(s) = c.try_wait().unwrap() {
            break if s.success() { None } else { Some("failed (its message is above)") };
        }
        most = most.max(footprint(c.id()));
        let why = if most > 1 << 30 { Some("takes over 1 GB") } else if t0.elapsed().as_secs() > limit { Some("never ends") } else { None };
        if why.is_some() {
            let _ = c.kill();
            let _ = c.wait();
            break why;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    eprintln!("bent files: {:.1} s, {} MB at most", t0.elapsed().as_secs_f64(), most >> 20);
    if let Some(how) = how {
        panic!("a bent file {how}: the last one is in {}", dir.display());
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// The work of the test above. The files are the same every time.
fn bend(dir: &std::path::Path) {
    use mkv::tests::{el, small_mkv};
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut any = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 16) as usize % n.max(1)
    };
    let mut bent = |b: &[u8]| {
        let mut b = b.to_vec();
        if any(4) == 0 {
            b.truncate(any(b.len()));
        }
        for _ in 0..any(4) + 1 {
            let n = b.len();
            // most of what a parser reads is at the two ends
            let i = [any(n), any(n.min(1500)), n.saturating_sub(1 + any(1500))][any(3)];
            let end = n.min(i + 1 + any(8));
            match any(4) {
                0 => b[i.min(n)..end].fill(0xFF),
                1 => b[i.min(n)..end].fill(0),
                2 => b[i.min(n)..end].iter_mut().for_each(|x| *x = any(256) as u8),
                _ => b.iter_mut().skip(i).take(1).for_each(|x| *x ^= 1 << any(8)),
            }
        }
        b
    };
    let put = |name: &str, b: &[u8]| {
        let p = dir.join(name);
        std::fs::write(&p, b).unwrap();
        p.to_string_lossy().into_owned()
    };
    // plain, laced in the three ways, and in groups
    let key = |track: u8, body: &[u8]| el(0xA3, &[&[0x80 | track, 0, 0], body].concat());
    let blocks = [
        key(1, &[0x80, 1, 2, 3, 4]),
        key(2, &[0x80, 1, 2, 3]),
        key(2, &[0x82, 2, 3, 1, 9, 9, 9, 9, 9, 9]),
        key(2, &[0x84, 1, 9, 9, 9, 9]),
        key(2, &[0x86, 2, 0x83, 0xBE, 9, 9, 9, 9, 9, 9, 9]),
        el(0xA0, &[el(0xA1, &[0x81, 0, 33, 0, 7, 7, 7]), el(0xFB, &[1])].concat()),
    ];
    let small = small_mkv(&blocks.concat());
    let boxes = mkv::write(&put("small.mkv", &small)).expect("a sound file to start from");
    for _ in 0..1500 {
        let b = bent(&small);
        let p = put("bent.mkv", &b);
        let _ = mkv::probe(&p);
        if let Ok(made) = mkv::write(&p) {
            assert!(made.len() < 4000 + b.len() * 40, "{} bytes of movie from {}", made.len(), b.len());
        }
        mkv::mp4_sounds(&put("bent.mp4", &bent(&boxes)));
    }
    // real ones, through the readers
    let make = |name: &str, codecs: &[&str]| {
        let a = ["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=128x72:r=10:d=1.5", "-f", "lavfi", "-i", "sine=440:d=1.5", "-pix_fmt", "yuv420p", "-g", "5"];
        let out = dir.join(name);
        Command::new("ffmpeg").args(a).args(codecs).arg(&out).status().is_ok_and(|s| s.success()).then(|| std::fs::read(&out).unwrap())
    };
    let h264 = ["-c:v", "libx264", "-c:a", "aac"];
    let vp9 = ["-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8", "-c:a", "libopus"];
    for (ext, codecs) in [("mp4", &h264[..]), ("mkv", &h264[..]), ("webm", &vp9[..])] {
        let Some(whole) = make(&format!("whole.{ext}"), codecs) else { continue };
        for i in 0..40 {
            // (a new name each time: AVFoundation remembers what it knew of a file)
            let p = put(&format!("bent{i}.{ext}"), &bent(&whole));
            if ext != "mp4" {
                let _ = mkv::write(&p); // here a panic is this test's, not a background thread's
            }
            let _ = probe(&p);
            if let Ok(mut v) = open_video(&p) {
                let mut f = Frame::default();
                [0.0, 0.75, 1.4, 0.3].map(|t| v.frame_at(t, 64, 36, &mut f));
            }
            if let Ok(mut a) = open_audio(&p, 0) {
                let mut buf = vec![0f32; 960];
                [0.0, 1.2, 0.5].map(|t| a.read_at(t, &mut buf));
            }
            let _ = std::fs::remove_file(&p);
        }
    }
}
