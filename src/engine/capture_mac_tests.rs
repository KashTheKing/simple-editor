//! Whole recordings on macOS: synthetic pictures and sound through the code behind ScreenCaptureKit's callbacks, into
//! a finished mp4 (they need ffmpeg, no permission), and one of a real window.

use super::*;
use crate::engine::audio_tap::TONE;
use crate::engine::webcam::{Bubble, CamSpec, Corner};

fn dir(tag: &str) -> Option<PathBuf> {
    ffpipe::ffmpeg_exe()?;
    let d = std::env::temp_dir().join(format!("se-mac-rec-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&d).ok()?;
    Some(d)
}

fn wait(mut done: impl FnMut() -> bool) -> bool {
    let t = Instant::now();
    while t.elapsed().as_secs() < 60 {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn ffmpeg_bytes(args: &[&str]) -> Vec<u8> {
    let o = ffpipe::command(&ffpipe::ffmpeg_exe().unwrap()).args(["-v", "error"]).args(args).stdin(Stdio::null()).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    o.stdout
}

fn packet_times(p: &Path) -> Vec<f64> {
    let o = ffpipe::command(&ffpipe::ffprobe_exe().unwrap())
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "packet=pts_time", "-of", "csv=p=0"])
        .arg(p)
        .output()
        .unwrap();
    let mut v: Vec<f64> = String::from_utf8_lossy(&o.stdout).lines().filter_map(|l| l.trim_end_matches(',').parse().ok()).collect();
    v.sort_by(f64::total_cmp);
    v
}

fn pattern(what: &str, w: u32, h: u32) -> CaptureSource {
    CaptureSource::App { hwnd: 1, title: format!("test pattern {what} {w} {h}"), pid: TONE }
}

fn seconds(p: &Progress) -> f64 {
    p.status().strip_prefix("Recording ").and_then(|r| r.trim_end_matches(" s").parse().ok()).unwrap_or(0.0)
}

/// Pause for two seconds in the middle, twice: the file is as long as the recording without them, no frame is
/// missing around the seams, and the timer and the status count only what is recorded.
#[test]
fn a_paused_recording_has_no_hole() {
    let Some(d) = dir("pause") else { return };
    let out = d.join("rec.mp4");
    let cap = start_screen(ScreenCaptureOptions {
        out: out.clone(),
        fps: 30,
        source: pattern("moving", 320, 240),
        audio: AudioMode::None,
        tracks: vec![TrackSpec { name: "App".into(), kind: TrackKind::App, on: true }],
        preview: true,
        ..Default::default()
    })
    .unwrap();
    let p = cap.progress();
    assert!(wait(|| seconds(&p) > 0.8), "{}", p.status());
    let pauses = cap.pauses().unwrap();
    for _ in 0..2 {
        pauses.set(true);
        std::thread::sleep(Duration::from_millis(400));
        let (at, shown) = (cap.elapsed(), cap.preview().unwrap().generation());
        std::thread::sleep(Duration::from_millis(1600));
        assert!((cap.elapsed() - at).abs() < 0.05, "the timer stands: {at} {}", cap.elapsed());
        assert!(cap.preview().unwrap().generation() > shown + 10, "the preview runs on");
        // the sidecar knows, should the app crash now
        assert!(!read_parts(&part_paths(&out).0).unwrap().pauses.is_empty());
        pauses.set(false);
        // (the timer: the status is the encoder's last report, which may be from before or during the pause)
        let from = cap.elapsed();
        assert!(wait(|| cap.elapsed() > from + 0.8), "{}", p.status());
    }
    let timer = cap.elapsed();
    cap.stop();
    assert!(wait(|| p.is_done()));
    assert_eq!(p.error(), None);
    let len = verify(&out).unwrap();
    assert!(len > 2.0 && (len - timer).abs() < 0.7, "{len} s, the timer said {timer}");
    let t = packet_times(&out);
    let worst = t.windows(2).map(|w| w[1] - w[0]).fold(0.0, f64::max);
    assert!(worst < 0.4, "a hole of {worst} s"); // 2 s each before they are closed
    assert!((t[t.len() - 1] - len).abs() < 0.2, "the picture ends at {:?}, the file at {len}", t.last());
    let a = ffpipe::probe(&out.to_string_lossy()).unwrap();
    assert_eq!(a.audio_streams.len(), 1);
    let _ = std::fs::remove_dir_all(&d);
}

/// The cut in the sound is where the cut in the picture is, to the millisecond: a ramp whose value is its time.
#[test]
fn the_sound_is_cut_with_the_picture() {
    let Some(d) = dir("cut") else { return };
    let out = d.join("rec.mp4");
    let (json, video, system, _) = part_paths(&out);
    // 1 s of picture, 2 s of nothing, 1 s of picture
    ffmpeg_bytes(&[
        "-f", "lavfi", "-i", "testsrc=size=160x120:rate=30:duration=2", "-vf", "setpts='PTS+gte(T,1)*2/TB'", "-fps_mode", "vfr", "-c:v",
        "libx264", "-tune", "zerolatency", "-g", "60", "-y", &video.to_string_lossy(),
    ]);
    // the sound began 0.25 s before the first frame
    let ramp: Vec<u8> = (0..48_000 * 9 / 2).flat_map(|i| [(i as f32 / 48_000.0) / 10.0; 2]).flat_map(f32::to_le_bytes).collect();
    std::fs::write(&system, ramp).unwrap();
    let t0 = 1_800_000_000_000_000u64;
    let parts = RecParts {
        out: out.clone(),
        video,
        video_t0_us: t0,
        audio: AudioMode::System,
        system: Some(AudioPart { path: system, rate: 48_000, channels: 2, t0_us: t0 - 250_000 }),
        pauses: vec![(t0 + 1_010_000, t0 + 2_990_000)],
        ..Default::default()
    };
    write_parts(&json, &parts).unwrap();
    assert_eq!(finalize(&json), Ok(out.clone()));
    let t = packet_times(&out);
    assert_eq!(t.len(), 60);
    assert!((t[59] - 1.99).abs() < 0.03 && t.windows(2).all(|w| w[1] - w[0] < 0.06), "{:?}", &t[25..35]);
    let pcm = ffmpeg_bytes(&["-i", &out.to_string_lossy(), "-ar", "48000", "-f", "f32le", "-"]);
    let at = |s: f64| f32::from_le_bytes(pcm[(s * 48_000.0) as usize * 8..][..4].try_into().unwrap()) as f64 * 10.0;
    assert!((at(0.5) - 0.75).abs() < 0.02, "before: {}", at(0.5));
    assert!((at(1.5) - (1.5 + 0.25 + 1.98)).abs() < 0.02, "after: {}", at(1.5));
    let _ = std::fs::remove_dir_all(&d);
}

/// A half-size recording with the camera in its corner: the round picture is in the video itself, flipped, and the
/// screen's colours are BT.709 all the way into the file.
#[test]
fn a_bubble_is_in_the_recording() {
    let Some(d) = dir("bubble") else { return };
    let out = d.join("rec.mp4");
    let cam = CamSpec { device: "test".into(), format: None, mirror: true };
    let cap = start_screen(ScreenCaptureOptions {
        out: out.clone(),
        source: pattern("still", 1280, 720),
        audio: AudioMode::None,
        scale: 50,
        bubble: Some(Bubble { cam, size: 200, corner: Corner::TopLeft }),
        ..Default::default()
    })
    .unwrap();
    let p = cap.progress();
    assert!(wait(|| seconds(&p) > 0.8), "{}", p.status());
    cap.stop();
    assert!(wait(|| p.is_done()));
    assert_eq!(p.error(), None);
    let px = ffmpeg_bytes(&["-ss", "0.5", "-i", &out.to_string_lossy(), "-frames:v", "1", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"]);
    assert_eq!(px.len(), 640 * 360 * 3);
    let at = |x: usize, y: usize| [0, 1, 2].map(|c| px[(y * 640 + x) * 3 + c] as i32);
    let near = |a: [i32; 3], b: [i32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 12);
    assert!(near(at(500, 300), [200, 40, 40]), "{:?}", at(500, 300));
    // 100 px across, 12 px from the corner
    assert!(near(at(35, 62), [0; 3]) && near(at(90, 62), [255; 3]), "{:?} {:?}", at(35, 62), at(90, 62));
    assert!(near(at(14, 14), [200, 40, 40]), "outside the circle: {:?}", at(14, 14));
    let _ = std::fs::remove_dir_all(&d);
}

/// Quality mode asks VideoToolbox for what the exports ask it for: a constant quality where it takes one, else a
/// bitrate that follows the CRF and the picture.
#[test]
fn a_recording_uses_the_exports_quality() {
    use crate::engine::export::videotoolbox_capture as rate;
    let hd = 1920.0 * 1080.0 * 30.0;
    assert_eq!(rate("h264_videotoolbox", 23, hd, true), ["-q:v", "67"]);
    let kbps = |crf, px| rate("h264_videotoolbox", crf, px, false)[1].trim_end_matches('k').parse::<f64>().unwrap();
    assert!((5500.0..6500.0).contains(&kbps(23, hd)) && kbps(17, hd) > 1.9 * kbps(23, hd));
    assert!((kbps(23, 2.0 * hd) / kbps(23, hd) - 2.0).abs() < 0.01, "60 fps");
    let o = ScreenCaptureOptions { bitrate_kbps: 0, crf: 30, fps: 60, ..Default::default() };
    let a = video_args_with(&o, Path::new("v.mkv"), Some((2880, 1800)), Some("h264_videotoolbox".into())).join(" ");
    let want = rate("h264_videotoolbox", 30, 2880.0 * 1800.0 * 60.0, crate::engine::encoders::constant_quality()).join(" ");
    assert!(a.contains(&want), "{want}: {a}");
    let o = ScreenCaptureOptions { bitrate_kbps: 9000, ..o };
    let a = video_args_with(&o, Path::new("v.mkv"), Some((2880, 1800)), Some("h264_videotoolbox".into())).join(" ");
    assert!(a.contains("-b:v 9000k"), "a bitrate the user set stays: {a}");
}

/// A 5K screen on the hardware encoder: HEVC, tagged for QuickTime. (H.264 there stops at 4096 pixels.)
#[test]
fn a_5k_screen_is_recorded_on_the_hardware() {
    let v = |e: &[&str]| e.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let (h264, both) = (Some("h264_videotoolbox".to_string()), v(&["h264_videotoolbox", "hevc_videotoolbox"]));
    assert_eq!(encoder_for(h264.clone(), (3456, 2234), &both), h264);
    assert_eq!(encoder_for(h264.clone(), (5120, 2880), &both).as_deref(), Some("hevc_videotoolbox"));
    assert_eq!(encoder_for(h264.clone(), (5120, 2880), &both[..1]), None);
    assert_eq!(encoder_for(None, (5120, 2880), &both), None, "x264 was picked");
    let Some(d) = dir("5k") else { return };
    crate::engine::encoders::start();
    if !wait(crate::engine::encoders::done) || crate::engine::encoders::working().len() < 2 {
        return println!("skipped: no hardware encoder");
    }
    let out = d.join("rec.mp4");
    let o = ScreenCaptureOptions { out: out.clone(), source: pattern("still", 5120, 2880), audio: AudioMode::None, encoder: "gpu".into(), ..Default::default() };
    let cap = start_screen(o).unwrap();
    let p = cap.progress();
    assert!(wait(|| seconds(&p) > 0.8 || p.is_done()), "{}", p.status());
    cap.stop();
    assert!(wait(|| p.is_done()));
    assert_eq!(p.error(), None);
    let tag = ffpipe::command(&ffpipe::ffprobe_exe().unwrap())
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=codec_tag_string,width", "-of", "csv=p=0"])
        .arg(&out)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&tag.stdout).trim(), "hvc1,5120");
    let _ = std::fs::remove_dir_all(&d);
}

/// The user stops the sharing from the menu bar: the recording ends by itself and is finished like any other.
#[test]
fn sharing_stopped_from_outside_ends_the_recording() {
    let Some(d) = dir("ends") else { return };
    let out = d.join("rec.mp4");
    let o = ScreenCaptureOptions { out: out.clone(), source: pattern("ends", 320, 240), audio: AudioMode::None, fps: 10, ..Default::default() };
    let cap = start_screen(o).unwrap();
    let p = cap.progress();
    assert!(wait(|| p.is_done()), "{}", p.status());
    assert_eq!(p.error(), None);
    assert!(verify(&out).unwrap() > 0.4);
    drop(cap);
    let _ = std::fs::remove_dir_all(&d);
}

/// One application for real: the helper's window and its (silent) sound.
#[test]
fn a_real_window_and_its_sound() {
    use crate::engine::wgc::tests as sck;
    if !sck::allowed() {
        return;
    }
    let (Some(d), Some(win)) = (dir("app"), sck::Helper::start("se-helper-app")) else { return };
    let out = d.join("rec.mp4");
    let cap = start_screen(ScreenCaptureOptions {
        out: out.clone(),
        source: CaptureSource::App { hwnd: win.window, title: "se-helper-app".into(), pid: win.pid() },
        tracks: default_tracks().into_iter().filter(|t| t.kind != TrackKind::Mic).collect(),
        preview: true,
        ..Default::default()
    })
    .unwrap();
    let p = cap.progress();
    assert!(wait(|| seconds(&p) > 1.5), "{}", p.status());
    assert_eq!(cap.tap_error(), None);
    assert!(cap.levels()[0].is_some() && cap.levels()[2].is_some());
    assert!(cap.preview().unwrap().generation() > 10);
    cap.stop();
    assert!(wait(|| p.is_done()));
    assert_eq!(p.error(), None);
    let a = ffpipe::probe(&out.to_string_lossy()).unwrap();
    assert_eq!((a.width % 2, a.audio_streams.len()), (0, 2), "All audio and App audio");
    assert_eq!(a.width * 200, a.height * 320);
    let _ = std::fs::remove_dir_all(&d);
}

/// Sound for real: a tone another app plays is in its App audio and in the system's, in step with what its window
/// shows, and not in the App audio of a third app.
#[test]
#[ignore = "plays a very quiet 60 Hz tone for a second and a half"]
fn an_apps_sound_is_heard_and_in_step() {
    use crate::engine::wgc::tests as sck;
    if !sck::allowed() {
        return;
    }
    let Some(d) = dir("sound") else { return };
    let tone = d.join("tone.wav");
    ffmpeg_bytes(&["-f", "lavfi", "-i", "sine=frequency=60:duration=1.5:sample_rate=48000", "-ac", "2", "-y", &tone.to_string_lossy()]);
    std::env::set_var("SE_HELPER_SOUND", &tone);
    let Some(mut win) = sck::Helper::start("se-helper-sound") else { return };
    // another program, not a second helper: ScreenCaptureKit tells programs apart, not two runs of one
    let finder = ffpipe::command(Path::new("/usr/bin/pgrep")).args(["-x", "Finder"]).output().unwrap();
    let finder = String::from_utf8_lossy(&finder.stdout).lines().next().and_then(|l| l.parse().ok()).unwrap();
    let quiet = AudioTap::start(TapSource::App(finder), Some(d.join("quiet.f32")));
    let out = d.join("rec.mp4");
    let cap = start_screen(ScreenCaptureOptions {
        out: out.clone(),
        fps: 60,
        source: CaptureSource::App { hwnd: win.window, title: "se-helper-sound".into(), pid: win.pid() },
        tracks: default_tracks().into_iter().filter(|t| t.kind != TrackKind::Mic).collect(),
        ..Default::default()
    })
    .unwrap();
    let p = cap.progress();
    assert!(wait(|| seconds(&p) > 1.0), "{}", p.status());
    win.tell(b'p');
    std::thread::sleep(Duration::from_millis(1500));
    cap.stop();
    assert!(wait(|| p.is_done()));
    assert_eq!(p.error(), None);
    quiet.stop();
    let floats = |b: Vec<u8>| b.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect::<Vec<f32>>();
    let silent = floats(std::fs::read(d.join("quiet.f32")).unwrap());
    assert!(silent.len() > 48_000 && silent.iter().all(|s| s.abs() < 1e-4), "another app's tap hears it");
    let y = ffmpeg_bytes(&["-i", &out.to_string_lossy(), "-vf", "crop=2:2:200:200,format=gray", "-fps_mode", "passthrough", "-f", "rawvideo", "-"]);
    let frame = y.chunks_exact(4).position(|f| f[0] > 220).expect("the flash");
    let flash = packet_times(&out)[frame];
    for track in ["0:a:0", "0:a:1"] {
        let s = floats(ffmpeg_bytes(&["-i", &out.to_string_lossy(), "-map", track, "-ac", "1", "-ar", "48000", "-f", "f32le", "-"]));
        let peak = s.iter().fold(0f32, |m, v| m.max(v.abs()));
        let onset = s.iter().position(|v| v.abs() > 0.002).map(|i| i as f64 / 48_000.0);
        println!("{track}: peak {peak:.4}, sound at {onset:?}, flash at {flash:.3}");
        assert!(onset.is_some_and(|t| (t - flash).abs() < 0.25), "{track}: {onset:?}, flash {flash}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// A minute's worth of numbers: `SE_BENCH_ENC` = x264 / gpu, `SE_BENCH_FPS`.
/// `cargo test record_bench -- --ignored --nocapture`
#[test]
#[ignore = "records the whole main display for ten seconds"]
fn record_bench() {
    let Some(d) = dir("bench") else { return };
    let Some(r) = crate::mac::screen::displays().into_iter().find(|d| d.main).map(|d| d.rect) else { return };
    let enc = std::env::var("SE_BENCH_ENC").unwrap_or_else(|_| "gpu".into());
    let fps = std::env::var("SE_BENCH_FPS").ok().and_then(|f| f.parse().ok()).unwrap_or(60);
    crate::engine::encoders::start();
    assert!(wait(crate::engine::encoders::done));
    let out = d.join("bench.mp4");
    let cpu = |who| {
        // SAFETY: a plain out struct
        unsafe {
            let mut u: libc::rusage = std::mem::zeroed();
            libc::getrusage(who, &mut u);
            (u.ru_utime.tv_sec + u.ru_stime.tv_sec) as f64 + (u.ru_utime.tv_usec + u.ru_stime.tv_usec) as f64 / 1e6
        }
    };
    let cap = start_screen(ScreenCaptureOptions {
        out: out.clone(),
        fps,
        source: CaptureSource::Region(r[0], r[1], r[2] as u32, r[3] as u32),
        audio: AudioMode::None,
        encoder: enc.clone(),
        preview: true,
        ..Default::default()
    })
    .unwrap();
    let p = cap.progress();
    assert!(wait(|| seconds(&p) > 0.5));
    let (c0, t0, g0) = (cpu(libc::RUSAGE_SELF), Instant::now(), cap.preview().unwrap().generation());
    std::thread::sleep(Duration::from_secs(10));
    let ours = (cpu(libc::RUSAGE_SELF) - c0) / t0.elapsed().as_secs_f64() * 100.0;
    let preview = (cap.preview().unwrap().generation() - g0) as f64 / t0.elapsed().as_secs_f64();
    let (k0, secs) = (cpu(libc::RUSAGE_CHILDREN), cap.elapsed());
    cap.stop();
    assert!(wait(|| p.is_done()));
    assert_eq!(p.error(), None);
    let theirs = (cpu(libc::RUSAGE_CHILDREN) - k0) / secs * 100.0;
    let (t, a) = (packet_times(&out), ffpipe::probe(&out.to_string_lossy()).unwrap());
    let len = t[t.len() - 1] - t[0];
    println!(
        "BENCH {enc} {}x{}@{fps}: {} frames in {len:.1} s = {:.1} fps | cpu: us {ours:.0} %, ffmpeg {theirs:.0} % (with the mux) | preview {preview:.0} fps | {:.1} Mbit/s",
        a.width,
        a.height,
        t.len(),
        t.len() as f64 / len,
        std::fs::metadata(&out).unwrap().len() as f64 * 8e-6 / len
    );
    let _ = std::fs::remove_dir_all(&d);
}
