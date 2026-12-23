//! Every add-on for real: installed through the app's own code from its upstream, then used on something made
//! here. Ignored, because each downloads between 28 MB and 1.6 GB. Run them in a scratch profile (`APPDATA` and
//! `LOCALAPPDATA` set to a folder of your own), one at a time:
//! `cargo test mac::addons_real::deepfilter -- --ignored --nocapture`

use crate::engine::export::Progress;
use crate::engine::{deepfilter, enhance, fast_whisper, transcribe, tts, tts_addon, vlm};
use crate::media::ffpipe;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// A scratch folder; panics unless the profile is redirected (these tests replace installed add-ons).
fn scratch(name: &str) -> PathBuf {
    assert!(std::env::var_os("APPDATA").is_some(), "run in a scratch profile: set APPDATA and LOCALAPPDATA");
    let d = std::env::temp_dir().join(format!("se-real-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str], out: &Path) {
    let o = ffpipe::command(&ffpipe::ffmpeg_exe().expect("ffmpeg")).args(["-v", "error", "-y"]).args(args).arg(out).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

fn size(p: &Path) -> (u32, u32) {
    let a = ffpipe::probe(&p.to_string_lossy()).unwrap();
    (a.width, a.height)
}

/// Speech from the system's own voice, never played.
fn speech(text: &str, wav: &Path) {
    let o = tts::command(text, None, wav).output().unwrap();
    assert!(o.status.success() && wav.is_file(), "{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
#[ignore = "downloads 28 MB"]
fn deepfilter() {
    let d = scratch("dfn");
    let exe = deepfilter::install(&Progress::new()).unwrap();
    eprintln!("{} {:?}", exe.display(), deepfilter::version());
    let (voice, noisy) = (d.join("voice.wav"), d.join("noisy.wav"));
    speech("This is a voice in a very noisy room, and we want the room to go away.", &voice);
    let v = voice.to_string_lossy();
    ffmpeg(&["-i", &v, "-f", "lavfi", "-i", "anoisesrc=color=pink:amplitude=0.06:seed=1", "-filter_complex", "[0]aresample=48000,apad=pad_dur=1[v];[v][1]amix=inputs=2:normalize=0:duration=first", "-ar", "48000"], &noisy);
    let len = ffpipe::probe(&noisy.to_string_lossy()).unwrap().duration;
    let out = d.join("clean.wav");
    let req = deepfilter::Request { src: noisy.clone(), range: (0.0, len), strength: 1.0, engine: deepfilter::Engine::DeepFilter, out: out.clone() };
    let t = Instant::now();
    deepfilter::run(&req, &Progress::new()).unwrap();
    // the padded second at the end holds nothing but the noise
    let tail = |f: &Path| -> f64 {
        let o = ffpipe::command(&ffpipe::ffmpeg_exe().unwrap())
            .args(["-hide_banner", "-ss", &format!("{}", len - 0.7), "-i"])
            .arg(f)
            .args(["-af", "volumedetect", "-f", "null", "-"])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&o.stderr).into_owned();
        log.split("mean_volume:").nth(1).unwrap().trim().split(' ').next().unwrap().parse().unwrap()
    };
    let (a, b) = (tail(&noisy), tail(&out));
    eprintln!("the room: {a} dB -> {b} dB, {:.1} s for {len:.1} s", t.elapsed().as_secs_f64());
    assert!(b < a - 12.0, "{a} -> {b}");
    assert!((ffpipe::probe(&out.to_string_lossy()).unwrap().duration - len).abs() < 0.05);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
#[ignore = "downloads 52 MB; runs on the graphics card"]
fn enhancer() {
    let d = scratch("esr");
    let exe = enhance::install(&Progress::new()).unwrap();
    eprintln!("{} {:?}", exe.display(), enhance::version());
    let src = d.join("in.mp4");
    ffmpeg(&["-f", "lavfi", "-i", "testsrc2=s=320x180:r=10:d=1", "-f", "lavfi", "-i", "sine=d=1", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"], &src);
    let out = d.join("out.mp4");
    let req = enhance::Request { src, still: false, range: (0.0, 1.0), fps: 10.0, scale: 2, model: enhance::Model::Game, out: out.clone() };
    let t = Instant::now();
    enhance::run(&req, &Progress::new()).unwrap();
    eprintln!("10 frames in {:.1} s", t.elapsed().as_secs_f64());
    assert_eq!(size(&out), (640, 360));
    assert_eq!(ffpipe::probe(&out.to_string_lossy()).unwrap().audio_streams.len(), 1);
    // it is the same picture: scaled back down, close to the source
    let o = ffpipe::command(&ffpipe::ffmpeg_exe().unwrap())
        .args(["-hide_banner", "-i"])
        .arg(&out)
        .arg("-i")
        .arg(&req.src)
        .args(["-filter_complex", "[0:v]scale=320:180[a];[a][1:v]psnr", "-f", "null", "-"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&o.stderr).into_owned();
    let psnr: f64 = log.split("average:").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    eprintln!("PSNR against the source {psnr}");
    assert!(psnr > 18.0, "{psnr}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
#[ignore = "downloads 295 MB"]
fn describer() {
    let d = scratch("vlm");
    vlm::install(vlm::DEFAULT, &Progress::new()).unwrap();
    assert!(vlm::available());
    let png = d.join("frame.png");
    // three frames of a clip side by side, as a style is learned: green glows on purple
    let pic = Path::new(env!("CARGO_MANIFEST_DIR")).join("library/templates/meme-cut/pc-on-fire.mp4");
    ffmpeg(&["-i", &pic.to_string_lossy(), "-vf", "fps=1,scale=384:-2,tile=3x1", "-frames:v", "1"], &png);
    let t = Instant::now();
    let r = vlm::describe(&png, vlm::DEFAULT).unwrap();
    eprintln!("{:.1} s: {r:?}", t.elapsed().as_secs_f64());
    assert!(r.raw.contains("green") && r.raw.contains("purple"), "{r:?}");
    let _ = std::fs::remove_dir_all(&d);
}

fn say_with(engine: tts::Engine, addon: tts_addon::Addon) {
    tts_addon::install(addon, &Progress::new()).unwrap();
    eprintln!("{addon:?}: {:.0} MB on disk", addon.disk_size() as f64 / 1e6);
    let d = scratch(addon.id());
    let mut s = tts::Speech::new("The quick brown fox jumps over the lazy dog, then naps in the sun.");
    s.engine = engine;
    let out = d.join("out.wav");
    let t = Instant::now();
    let (prog, asset) = tts::speak_to_wav(&s, &out, crate::media::Backend::Ffmpeg);
    while !prog.is_done() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(prog.error(), None);
    let a = asset.lock().unwrap().take().unwrap().unwrap();
    eprintln!("{addon:?}: {:.1} s of speech in {:.1} s", a.duration, t.elapsed().as_secs_f64());
    assert!((2.0..10.0).contains(&a.duration), "{}", a.duration);
    // what it said, heard back by faster-whisper when that is installed here
    if fast_whisper::available() && fast_whisper::have_model("ggml-tiny.en.bin") {
        let heard = transcript(&out, a.duration, false).0.join(" ").to_lowercase();
        eprintln!("heard back: {heard}");
        assert!(["quick", "fox", "lazy", "sun"].iter().filter(|w| heard.contains(**w)).count() >= 3, "{heard}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
#[ignore = "downloads 154 MB"]
fn kokoro() {
    say_with(tts::Engine::Kokoro, tts_addon::Addon::Kokoro);
}

#[test]
#[ignore = "downloads 1.6 GB"]
fn chatterbox() {
    say_with(tts::Engine::Chatterbox, tts_addon::Addon::Chatterbox);
}

fn transcript(wav: &Path, dur: f64, align: bool) -> (Vec<String>, Vec<f64>, fast_whisper::RunInfo) {
    run_engine(wav, dur, align, fast_whisper::Engine::Faster)
}

fn run_engine(wav: &Path, dur: f64, align: bool, engine: fast_whisper::Engine) -> (Vec<String>, Vec<f64>, fast_whisper::RunInfo) {
    let job = transcribe::start(transcribe::Options {
        path: wav.to_string_lossy().into_owned(),
        src_start: 0.0,
        src_duration: dur,
        model: "ggml-tiny.en.bin".into(),
        language: "en".into(),
        words: true,
        prompt: String::new(),
        islands: Vec::new(),
        engine,
        align,
    });
    while !job.progress.is_done() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(job.progress.error(), None);
    let s = job.segments();
    (s.iter().map(|x| x.text.clone()).collect(), s.iter().map(|x| x.start).collect(), job.info())
}

const LINE: &str = "Welcome back to the channel. Today we are testing how well captions line up with speech.";

#[test]
#[ignore = "downloads 500 MB (the runtime, the aligner, the tiny model)"]
fn faster_whisper() {
    let d = scratch("fw");
    fast_whisper::install("ggml-tiny.en.bin", &Progress::new()).unwrap();
    eprintln!("{:?}, {:.0} MB", fast_whisper::version(), fast_whisper::disk_size() as f64 / 1e6);
    let (a, b, wav) = (d.join("a.wav"), d.join("b.wav"), d.join("speech.wav"));
    speech(LINE, &a);
    speech("This sentence comes after a pause.", &b);
    let first = ffpipe::probe(&a.to_string_lossy()).unwrap().duration;
    let (sa, sb) = (a.to_string_lossy().into_owned(), b.to_string_lossy().into_owned());
    ffmpeg(&["-i", &sa, "-i", &sb, "-filter_complex", "[0]apad=pad_dur=3[p];[p][1]concat=n=2:v=0:a=1"], &wav);
    let dur = ffpipe::probe(&wav.to_string_lossy()).unwrap().duration;
    for align in [false, true] {
        let (words, starts, info) = transcript(&wav, dur, align);
        eprintln!("align {align}: {info:?}\n  {}", words.join(" "));
        let heard = words.join(" ").to_lowercase();
        for w in ["welcome", "channel", "captions", "speech", "sentence", "pause"] {
            assert!(heard.contains(w), "{w}: {heard}");
        }
        // the word after the pause is placed after the pause
        let i = words.iter().position(|w| w.to_lowercase().starts_with("sentence")).unwrap();
        eprintln!("  the second line starts at {first:.2} + 3 s; \"sentence\" at {:.2}", starts[i]);
        assert!(starts[i] > first + 2.8 && starts[i] < first + 4.5, "{}", starts[i]);
        assert!(!align || info.aligned > 15, "{info:?}");
    }
    // dictation: one short take, words only
    let t = Instant::now();
    let said = transcribe::plain_text_fast(&a, "ggml-tiny.en.bin").unwrap();
    eprintln!("dictated in {:.1} s: {said}", t.elapsed().as_secs_f64());
    assert!(said.to_lowercase().contains("welcome back to the channel"), "{said}");
    let _ = std::fs::remove_dir_all(&d);
}

/// whisper.cpp comes from Homebrew (or a folder set in Settings): skips when it is not there.
#[test]
#[ignore = "needs Homebrew's whisper-cpp; downloads the 78 MB tiny model"]
fn whisper_cpp() {
    let Some(exe) = transcribe::exe() else { return eprintln!("skipped: no whisper-cli here") };
    eprintln!("{}", exe.display());
    let d = scratch("wcpp");
    let p = transcribe::download_model("ggml-tiny.en.bin");
    while !p.is_done() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(p.error(), None);
    let wav = d.join("speech.wav");
    speech(LINE, &wav);
    let dur = ffpipe::probe(&wav.to_string_lossy()).unwrap().duration;
    let (words, _, _) = run_engine(&wav, dur, false, fast_whisper::Engine::WhisperCpp);
    let heard = words.join(" ").to_lowercase();
    eprintln!("{heard}");
    assert!(heard.contains("channel") && heard.contains("captions"), "{heard}");
    let _ = std::fs::remove_dir_all(&d);
}
