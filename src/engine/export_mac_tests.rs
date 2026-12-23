//! Exports through VideoToolbox: the arguments for both kinds of Mac, and real files from each encoder, read
//! back with ffprobe.

use super::tests::*;
use super::*;
use crate::engine::encoders;

fn joined(enc: &str, ext: &str, crf: u32) -> String {
    codec_args(ext, enc, crf, "medium", &[]).join(" ")
}

/// The probe, finished (every test here asks for it; the first runs it).
fn working() -> Vec<String> {
    encoders::start();
    let t = std::time::Instant::now();
    while !encoders::done() && t.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(50));
    }
    encoders::working()
}

fn has(enc: &str) -> bool {
    let ok = working().iter().any(|e| e == enc);
    if !ok {
        eprintln!("skipped: {enc} does not run here");
    }
    ok
}

#[test]
fn quality_is_a_scale_or_a_bitrate_fitted_to_the_picture() {
    assert_eq!([16, 23, 36].map(videotoolbox_q), [80, 67, 42]);
    let q = |enc: &str, crf| codec_args("mp4", enc, crf, "medium", &[]).iter().skip_while(|a| *a != "-q:v").nth(1).and_then(|v| v.parse::<u32>().ok());
    if encoders::constant_quality() {
        assert_eq!((q("h264_videotoolbox", 23), q("hevc_videotoolbox", 23)), (Some(67), Some(73)));
        assert_eq!(q("hevc_videotoolbox", 0), Some(100), "never past the end of the scale");
    }
    // an Intel Mac: about 6 Mb/s for 1080p30 at the default quality, less for HEVC, double for 6 CRF less
    let (h264, hevc) = (videotoolbox_kbps(false, 23), videotoolbox_kbps(true, 23));
    assert!((5500..6500).contains(&h264) && hevc < h264, "{h264} {hevc}");
    assert!((videotoolbox_kbps(false, 17) as f64 / h264 as f64 - 2.0).abs() < 0.01);
    let args = |b: &str| ["-c:v", "h264_videotoolbox", "-b:v", b, "-c:a", "aac", "-b:a", "192k"].map(String::from).to_vec();
    let rate = |px: f64| videotoolbox_rate(args("6000k"), px)[3].clone();
    assert_eq!(rate(1920.0 * 1080.0 * 60.0), "12000k");
    assert_eq!(rate(1280.0 * 720.0 * 30.0), "2667k");
    assert_eq!(rate(64.0 * 64.0), "100k", "a floor");
    assert_eq!(videotoolbox_rate(args("6000k"), 1e8)[7], "192k", "the audio keeps its own");
    let x264 = codec_args("mp4", "libx264", 23, "medium", &[]);
    assert_eq!(videotoolbox_rate(x264.clone(), 1.0), x264);
}

#[test]
fn hevc_is_tagged_for_quicktime_and_prores_stays_in_its_files() {
    assert!(joined("hevc_videotoolbox", "mp4", 23).contains("-tag:v hvc1"));
    assert!(joined("hevc_videotoolbox", "mov", 23).contains("-tag:v hvc1"));
    assert!(joined("h264_videotoolbox", "mp4", 23).contains("-profile:v high -pix_fmt yuv420p -movflags +faststart"));
    assert!(joined("prores_videotoolbox", "mov", 23).contains("-c:v prores_videotoolbox -profile:v hq -pix_fmt p210le"));
    assert!(joined("prores_videotoolbox", "mp4", 23).contains("-c:v libx264"), "an MP4 holds no ProRes");
    let p = codec_args("mov", "prores_videotoolbox", 23, "", &[]);
    assert_eq!(target_args(p.clone(), 5000), p, "ProRes has no bitrate to aim at");
    let ten = deep_args(codec_args("mp4", "hevc_videotoolbox", 23, "", &[]), "hevc_videotoolbox").join(" ");
    assert!(ten.contains("-pix_fmt p010le -profile:v main10"), "{ten}");
}

/// H.264, HEVC 8-bit and ProRes from the same project: right codec, right colour tags, whole length.
#[test]
fn every_videotoolbox_encoder_writes_a_file() {
    let dir = temp_dir("vt");
    let Some(src) = gen_media(&dir) else { return eprintln!("skipped: no ffmpeg") };
    let text = Arc::new(Mutex::new(TextRasterizer::new()));
    let p = Project::from_media(asset(&src.to_string_lossy(), 2));
    for (enc, ext, codec, pix) in [
        ("h264_videotoolbox", "mp4", "h264", "yuv420p"),
        ("hevc_videotoolbox", "mp4", "hevc", "yuv420p"),
        ("prores_videotoolbox", "mov", "prores", "yuv422p10le"),
    ] {
        if !has(enc) {
            continue;
        }
        let out = dir.join(format!("{enc}.{ext}"));
        let opts = ExportOptions { encoder: enc.into(), ..opts_for(out.clone()) };
        let prog = start_export(p.clone(), opts, text.clone());
        assert_eq!(wait_done(&prog), None, "{enc}");
        assert!(!prog.status().contains("software"), "{enc}: {}", prog.status());
        let a = ffpipe::probe(&out.to_string_lossy()).unwrap();
        assert_eq!(a.codec, codec);
        assert!((a.duration - 4.0).abs() < 0.2, "{enc}: {}", a.duration);
        let s = probe_streams(&out);
        assert!(s.contains(&format!("pix_fmt={pix}\n")), "{enc}: {s}");
        assert!(s.contains("color_space=bt709") && s.contains("color_transfer=bt709") && s.contains("color_primaries=bt709"), "{enc}: {s}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A target size is met within a fifth, for both codecs.
#[test]
fn a_target_size_is_kept() {
    let dir = temp_dir("vt-target");
    let Some(ff) = ffpipe::ffmpeg_exe() else { return };
    let src = dir.join("noise.mp4");
    let ok = ffpipe::command(&ff)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=6,noise=alls=30:allf=t", "-c:v", "libx264", "-crf", "12", "-pix_fmt", "yuv420p"])
        .arg(&src)
        .status()
        .unwrap();
    assert!(ok.success());
    let mut a = asset(&src.to_string_lossy(), 0);
    (a.width, a.height, a.fps, a.duration) = (640, 360, 30.0, 6.0);
    let p = Project::from_media(a);
    for enc in ["h264_videotoolbox", "hevc_videotoolbox"] {
        if !has(enc) {
            continue;
        }
        let out = dir.join(format!("{enc}.mp4"));
        let opts = ExportOptions { encoder: enc.into(), target_bytes: Some(1_500_000), ..opts_for(out.clone()) };
        let prog = start_export(p.clone(), opts, Arc::new(Mutex::new(TextRasterizer::new())));
        assert_eq!(wait_done(&prog), None);
        let got = std::fs::metadata(&out).unwrap().len();
        eprintln!("{enc}: {got} bytes for 1500000 asked");
        assert!((1_100_000..1_800_000).contains(&got), "{enc}: {got}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// HDR by hand-picked HEVC: 10 bits, BT.2020 PQ, tagged so QuickTime opens it.
#[test]
fn hevc_writes_hdr10_bits() {
    if !has("hevc_videotoolbox") {
        return;
    }
    if let Err(e) = crate::mac::programs::with("zscale", "HDR video") {
        return eprintln!("skipped: {e}");
    }
    let dir = temp_dir("vt-hdr");
    let src = gen_media(&dir).unwrap();
    let mut p = Project::from_media(asset(&src.to_string_lossy(), 2));
    p.color = ColorSpace::Hdr10;
    let out = dir.join("hdr.mp4");
    let opts = ExportOptions { encoder: "hevc_videotoolbox".into(), ..opts_for(out.clone()) };
    assert_eq!(wait_done(&start_export(p, opts, Arc::new(Mutex::new(TextRasterizer::new())))), None);
    let s = probe_streams(&out);
    assert!(s.contains("pix_fmt=yuv420p10le\n") && s.contains("color_transfer=smpte2084") && s.contains("color_primaries=bt2020"), "{s}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A white shape over nothing keeps its transparency and its colour in both of the Mac's alpha codecs. The HEVC
/// one is read back by AVFoundation too when ffmpeg shows only its colour layer.
#[test]
fn transparent_movs_keep_their_alpha() {
    let dir = temp_dir("vt-alpha");
    if ffpipe::ffmpeg_exe().is_none() {
        return eprintln!("skipped: no ffmpeg");
    }
    let w = working();
    for (codec, name) in [("", "prores"), (HEVC_ALPHA, "hevc")] {
        let out = dir.join(format!("{name}.mov"));
        let opts = ExportOptions { alpha: true, encoder: codec.into(), ..opts_for(out.clone()) };
        let prog = start_export(shape_over_nothing(), opts, Arc::new(Mutex::new(TextRasterizer::new())));
        assert_eq!(wait_done(&prog), None, "{name}");
        eprintln!("{name}: {} {} bytes, {}", ffprobe_pix_fmt(&out), std::fs::metadata(&out).unwrap().len(), prog.status());
        let got = ffpipe::probe(&out.to_string_lossy()).unwrap().codec;
        if codec == HEVC_ALPHA && w.iter().any(|e| e == "hevc_videotoolbox") {
            assert_eq!(got, "hevc");
        } else {
            assert_eq!(got, "prores");
        }
        assert_overlay(&first_rgba(&out), name);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A ProRes export that VideoToolbox gives up on is still ProRes: whoever asked for it edits or grades it.
#[test]
fn prores_that_fails_in_hardware_stays_prores() {
    let dir = temp_dir("vt-prores-retry");
    let Some(src) = gen_media(&dir) else { return eprintln!("skipped: no ffmpeg") };
    let p = Project::from_media(asset(&src.to_string_lossy(), 2));
    let out = dir.join("a.mov");
    let opts = ExportOptions { encoder: "prores_videotoolbox".into(), ..opts_for(out.clone()) };
    let text = Arc::new(Mutex::new(TextRasterizer::new()));
    let note = Some("prores_videotoolbox stopped partway - finished in software".to_string());
    run_export_with(&p, &opts, &text, &Progress::new(), note, &mut None).unwrap();
    assert_eq!(ffpipe::probe(&out.to_string_lossy()).unwrap().codec, "prores");
    assert!(probe_streams(&out).contains("pix_fmt=yuv422p10le"));
    let _ = std::fs::remove_dir_all(&dir);
}
