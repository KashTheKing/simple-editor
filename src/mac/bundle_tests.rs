//! `assets/mac/Info.plist.in` against the code: every file the app opens is in Finder's Open With menu.

use objc2_foundation::NSString;
use objc2_uniform_type_identifiers::UTType;

const PLIST: &str = include_str!("../../assets/mac/Info.plist.in");

/// The `<string>`s from `key` to the end of its array or dict.
fn strings(from: &str, key: &str, end: &str) -> Vec<String> {
    let at = from.find(&format!("<key>{key}</key>")).unwrap_or_else(|| panic!("no {key}"));
    let part = &from[at..];
    let part = &part[..part.find(end).unwrap()];
    part.split("<string>").skip(1).map(|s| s[..s.find("</string>").unwrap()].to_string()).collect()
}

/// (extension, declared type, the types it conforms to) of the plist's own declarations.
fn declared() -> Vec<(String, String, Vec<String>)> {
    PLIST
        .split("<key>UTTypeIdentifier</key>")
        .skip(1)
        .flat_map(|d| {
            let id = d[d.find("<string>").unwrap() + 8..d.find("</string>").unwrap()].to_string();
            let to = strings(d, "UTTypeConformsTo", "</array>");
            strings(d, "UTTypeTagSpecification", "</array>").into_iter().map(move |e| (e, id.clone(), to.clone()))
        })
        .collect()
}

fn document_types(name: &str) -> Vec<String> {
    let at = PLIST.find(&format!("<key>CFBundleTypeName</key><string>{name}</string>")).unwrap();
    strings(&PLIST[at..], "LSItemContentTypes", "</array>")
}

/// Whether Finder offers the app for `.ext` files: by the system's own type (any type it knows for it), or by ours.
fn opens(ext: &str, types: &[String]) -> bool {
    let ns = NSString::from_str(ext);
    let system = UTType::typeWithFilenameExtension(&ns).is_some_and(|t| {
        types.iter().any(|w| UTType::typeWithIdentifier(&NSString::from_str(w)).is_some_and(|w| t.conformsToType(&w)))
    });
    system || declared().iter().any(|(e, id, to)| e == ext && (types.contains(id) || to.iter().any(|t| types.contains(t))))
}

#[test]
fn finder_offers_the_app_for_every_file_it_opens() {
    let (video, audio, image) = (document_types("Video"), document_types("Audio"), document_types("Image"));
    let missing = |exts: &[&str], types: &[String]| exts.iter().filter(|e| !opens(e, types)).map(|e| e.to_string()).collect::<Vec<_>>();
    assert_eq!(missing(crate::contextmenu::VIDEO_EXTS, &video), [""; 0]);
    let sounds = [crate::engine::export::AUDIO_EXTS, &["wma", "aiff", "aif", "m4b", "mka"]].concat();
    assert_eq!(missing(&sounds, &audio), [""; 0]);
    assert!(sounds.iter().all(|e| crate::player::folder::is_playable(std::path::Path::new(&format!("a.{e}")))));
    assert_eq!(missing(&["png", "jpg", "jpeg", "bmp", "webp", "tif", "tiff", "avif", "svg"], &image), [""; 0]);
    assert_eq!(missing(&["sedit"], &document_types("Simple Editor Project")), [""; 0]);
    assert_eq!(missing(&[crate::engine::templates::EXT], &document_types("Simple Editor Template")), [""; 0]);
    assert!(!opens("docx", &video) && !opens("mp3", &image));
    // on an older macOS that has no name for these, ours are what counts
    for e in ["mkv", "webm", "flv", "ogv", "mxf", "vob", "divx", "wmv"] {
        assert!(declared().iter().any(|(x, _, to)| x == e && to.iter().any(|t| t == "public.movie")), "{e}");
    }
}

/// The names other code and macOS rely on.
#[test]
fn the_plist_names_the_binary_and_asks_for_what_the_app_uses() {
    assert!(PLIST.contains("<key>CFBundleExecutable</key><string>simple-editor</string>"));
    for k in ["NSCameraUsageDescription", "NSMicrophoneUsageDescription", "NSAudioCaptureUsageDescription"] {
        assert!(PLIST.contains(k), "{k}: macOS ends the app without it");
    }
    for k in ["<key>LSFileQuarantineEnabled", "<key>LSMultipleInstancesProhibited", "<key>NSQuitAlwaysKeepsWindows"] {
        assert!(!PLIST.contains(k), "{k}");
    }
    let ent = include_str!("../../assets/mac/entitlements.plist");
    assert!(ent.contains("com.apple.security.device.camera") && ent.contains("com.apple.security.device.audio-input"));
}
