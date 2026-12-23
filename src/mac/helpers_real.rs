//! Our own add-on programs, as `scripts/build-helpers-mac.sh` left them in dist/helpers-mac: installed through the
//! app's code from a folder library whose manifests are the ones to publish, before anything is published. Ignored:
//! the models and ONNX Runtime still download from upstream. In a scratch profile, one at a time:
//! `APPDATA=… LOCALAPPDATA=… cargo test mac::helpers_real::se_html -- --ignored --nocapture`
//! Then the add-ons' own real runs work in that profile: `bgremove_real_run`, `sam2_real`, `demucs_real_run`, `blitz_tests`.

use crate::engine::export::Progress;
use crate::engine::{bgremove, blitz, demucs, sam2};
use crate::model::BgQuality;
use std::path::{Path, PathBuf};

/// A library folder with only our manifests, their release addresses turned into files beside them; the scratch
/// profile's settings point at it.
fn library() -> PathBuf {
    assert!(std::env::var_os("APPDATA").is_some(), "run in a scratch profile: set APPDATA and LOCALAPPDATA");
    let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("dist/helpers-mac");
    let lib = std::env::temp_dir().join(format!("se-helpers-library-{}", std::process::id()));
    std::fs::create_dir_all(lib.join("bin")).unwrap();
    for f in std::fs::read_dir(built.join("library/bin")).expect("run scripts/build-helpers-mac.sh first").flatten() {
        let text = std::fs::read_to_string(f.path()).unwrap();
        let ours = "https://github.com/KashTheKing/simple-editor/releases/download/";
        let mut out = String::new();
        for (i, part) in text.split(ours).enumerate() {
            match part.split_once('/') {
                Some((_, rest)) if i > 0 => out.push_str(&format!("bin/{rest}")),
                _ => out.push_str(part),
            }
        }
        std::fs::write(lib.join("bin").join(f.file_name()), out).unwrap();
    }
    for f in std::fs::read_dir(&built).unwrap().flatten().filter(|f| f.path().is_file()) {
        std::fs::copy(f.path(), lib.join("bin").join(f.file_name())).unwrap();
    }
    let mut s = crate::settings::Settings::load();
    s.library_dir = lib.to_string_lossy().into_owned();
    s.save();
    lib
}

#[test]
#[ignore = "needs dist/helpers-mac"]
fn se_html() {
    let lib = library();
    let exe = blitz::install(&Progress::new()).unwrap();
    eprintln!("{}", exe.display());
    assert!(blitz::helper_exe().is_some_and(|p| p == exe));
    let _ = std::fs::remove_dir_all(lib);
}

#[test]
#[ignore = "needs dist/helpers-mac; downloads 270 MB"]
fn se_matte() {
    let lib = library();
    for q in [BgQuality::Fast, BgQuality::Best] {
        bgremove::install(q, &Progress::new()).unwrap();
        assert!(bgremove::available(q));
    }
    eprintln!("{} {:?}", bgremove::dir().display(), bgremove::version());
    let _ = std::fs::remove_dir_all(lib);
}

#[test]
#[ignore = "needs dist/helpers-mac; downloads 210 MB"]
fn se_sam2() {
    let lib = library();
    let exe = sam2::install(&Progress::new()).unwrap();
    eprintln!("{} {:?}", exe.display(), sam2::version());
    assert!(sam2::available());
    let _ = std::fs::remove_dir_all(lib);
}

#[test]
#[ignore = "needs dist/helpers-mac; downloads 84 MB"]
fn stems() {
    let lib = library();
    let exe = demucs::install(&Progress::new()).unwrap();
    eprintln!("{} {:?}", exe.display(), demucs::version());
    assert!(demucs::available());
    let _ = std::fs::remove_dir_all(lib);
}
