//! Paths as projects and interchange files store them: plain text that may come from the other system.
//! `std::path` on a Mac does not split at `\`, so `C:\Videos\a.mp4` is one long file name there; `of` reads
//! such a text as the path it is. On Windows every function here is what std does (`\` and `/` both split).
//!
//! A `\` is legal in a Mac file name. A Mac path starts with `/`, so those are never touched; only a text
//! with a drive (`C:\`, `C:/`), a network path (`\\nas\share`) or a relative one that is no file here is split.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

/// A text that names a thing of the system: ("Reveal in Explorer", "Reveal in Finder"). The other one is not in the
/// build. A piece of a long text goes inside `concat!`.
#[cfg(windows)]
macro_rules! per_os {
    ($windows:expr, $mac:expr) => {
        $windows
    };
}
#[cfg(not(windows))]
macro_rules! per_os {
    ($windows:expr, $mac:expr) => {
        $mac
    };
}
pub(crate) use per_os;

/// A drive (`C:`, `C:\x`, `C:/x`) or a network path (`\\nas\share`).
pub fn is_windows(s: &str) -> bool {
    let b = s.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && b.get(2).is_none_or(|c| matches!(c, b'\\' | b'/'))) || s.starts_with("\\\\")
}

/// A stored path, for taking its name, stem, extension or folder.
#[cfg(windows)]
pub fn of(s: &str) -> Cow<'_, Path> {
    Cow::Borrowed(Path::new(s))
}

#[cfg(not(windows))]
pub fn of(s: &str) -> Cow<'_, Path> {
    if s.contains('\\') && !s.starts_with('/') && (is_windows(s) || !Path::new(s).exists()) {
        return Cow::Owned(PathBuf::from(s.replace('\\', "/")));
    }
    Cow::Borrowed(Path::new(s))
}

/// The file name of a stored path (the text itself when it has none), as people type it.
pub fn name(s: &str) -> String {
    let n = of(s).file_name().map_or_else(|| s.to_string(), |n| n.to_string_lossy().into_owned());
    #[cfg(target_os = "macos")]
    let n = composed(&n);
    n
}

/// The file name without its extension.
pub fn stem(s: &str) -> String {
    of(s).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The separators that split `s`: both, except in a Mac's own path.
pub fn seps(s: &str) -> &'static [char] {
    if cfg!(windows) || !s.starts_with('/') { &['\\', '/'] } else { &['/'] }
}

/// `s` with `/` between its parts, whichever system wrote it (for a URL, or ffmpeg's file lists).
pub fn slashes(s: &str) -> String {
    if seps(s).len() == 1 { s.to_string() } else { s.replace('\\', "/") }
}

/// The folder of a stored path, as text in its own spelling.
#[cfg(windows)]
pub fn parent(s: &str) -> Option<String> {
    Path::new(s).parent().map(|p| p.to_string_lossy().into_owned())
}

#[cfg(not(windows))]
pub fn parent(s: &str) -> Option<String> {
    s.rfind(seps(s)).map(|i| s[..i.max(1)].to_string())
}

/// The folder of a stored path when a save dialog can open there: on Windows whatever it says, on a Mac
/// only one that exists (a Windows project's `C:\Videos` does not).
pub fn folder(s: &str) -> Option<PathBuf> {
    Path::new(s).parent().filter(|d| cfg!(windows) || d.is_dir()).map(Path::to_path_buf)
}

/// `dir` (stored text) with `parts` below it, in the separators `dir` uses.
pub fn join<'a>(dir: &str, parts: impl Iterator<Item = &'a str>) -> PathBuf {
    if cfg!(windows) || !is_windows(dir) {
        let mut p = PathBuf::from(dir);
        p.extend(parts);
        return p;
    }
    let mut s = dir.trim_end_matches(['\\', '/']).to_string();
    parts.for_each(|x| s += &format!("\\{x}"));
    s.into()
}

/// The project's fields that hold a path: media, linked pages and bins (`path`, `file`), LUTs, matte folders, a browser
/// layer's pictures, the Quick Export folder. Any other text (a title, a caption, a note) only looks like one.
const PATHS: &[&str] = &["path", "file", "linked_folders", "source_video", "lut", "matte", "bg_image", "favicon", "quick_export"];

/// Every path of the other system in `v`, the value of field `key`, that is found in or below `dir`, repointed there.
fn adopt(v: &mut serde_json::Value, key: &str, dir: &Path) {
    use serde_json::Value;
    let there = |s: &str| foreign(s).then(|| beside(dir, s)).flatten().map(|p| p.to_string_lossy().into_owned());
    match v {
        Value::String(s) if PATHS.contains(&key) => {
            if let Some(p) = there(s) {
                *s = p;
            }
        }
        // a gradient wipe names its picture in a line of its source
        Value::String(s) if key == "shader" => {
            if let Some(p) = there(&crate::engine::shaderlib::parse_meta(s).image) {
                *s = crate::engine::shaderlib::with_image(s, &p);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|v| adopt(v, key, dir)),
        // decode overrides, by the path of their file
        Value::Object(o) if key == "media_io" => {
            for k in o.keys().filter(|k| foreign(k)).cloned().collect::<Vec<_>>() {
                if let Some(p) = there(&k) {
                    let v = o.remove(&k).unwrap_or_default();
                    o.insert(p, v);
                }
            }
        }
        // what an HTML layer's fields are is said by its page: only its pictures are paths
        Value::Object(o) if key == "html" => {
            let page = crate::engine::html::parse(o.get("src").and_then(Value::as_str).unwrap_or_default());
            let picture = |n: &str| page.fields.iter().any(|f| f.name == n && f.ty == crate::engine::html::FieldType::Image);
            for (k, v) in o.iter_mut() {
                match v {
                    Value::Object(f) if k == "fields" => {
                        f.iter_mut().filter(|(n, _)| picture(n)).for_each(|(_, v)| adopt(v, "path", dir));
                    }
                    v => adopt(v, k, dir),
                }
            }
        }
        Value::Object(o) => o.iter_mut().for_each(|(k, v)| adopt(v, k, dir)),
        _ => {}
    }
}

/// Could `s` be a path of the other system? (On Windows a text such as "/sub" is no path: two parts at least.)
pub fn foreign(s: &str) -> bool {
    if s.len() > 1024 || s.contains('\n') {
        return false;
    }
    if cfg!(windows) { s.starts_with('/') && !s.starts_with("//") && s.matches('/').count() > 1 } else { is_windows(s) }
}

/// A project that was made on the other system, opened from `dir`: its media, LUTs, pictures and linked
/// folders that moved along with it are found again. Anything else in it stays as it is.
pub fn adopt_project(p: &mut crate::model::Project, dir: &Path) {
    let media = p.assets.iter().map(|a| &a.path);
    if !media.chain(p.linked_bins.iter().map(|b| &b.path)).chain(&p.linked_folders).any(|s| foreign(s)) {
        return;
    }
    let Ok(mut v) = serde_json::from_str(&p.to_json()) else { return };
    adopt(&mut v, "", dir);
    if let Ok(n) = crate::model::Project::from_json(&v.to_string()) {
        *p = n;
    }
}

/// Where `stored` is now, for a project that moved to `dir`: the same sub-folders below `dir` first
/// (`C:\Trip\media\a.mp4` -> `<dir>/Trip/media/a.mp4`, `<dir>/media/a.mp4`), then the bare name in it.
/// ponytail: on Windows only for a path that came from a Mac, its own keep their old rule (the bare name).
pub fn beside(dir: &Path, stored: &str) -> Option<PathBuf> {
    let p = of(stored);
    let parts: Vec<_> = p.components().filter(|c| matches!(c, std::path::Component::Normal(_))).map(|c| c.as_os_str()).collect();
    let from = if cfg!(windows) && !(stored.starts_with('/') && !stored.starts_with("//")) { parts.len().saturating_sub(1) } else { 0 };
    (from..parts.len()).map(|i| dir.join(parts[i..].iter().collect::<PathBuf>())).find(|f| f.exists())
}

/// Do two path texts name the same file, as the usual volumes compare names? Case does not count; on a Mac
/// neither does how an accent is written (a disk or an old app may hand out `e` + `´` for a stored `é`).
#[cfg(windows)]
pub fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

#[cfg(not(windows))]
pub fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || (!a.is_ascii() && !b.is_ascii() && key(a) == key(b))
}

/// The key a path is found under in a map: equal for texts that are `same`.
#[cfg(windows)]
pub fn key(s: &str) -> String {
    s.to_ascii_lowercase()
}

#[cfg(not(windows))]
pub fn key(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    composed(s).to_ascii_lowercase()
}

/// `s` with its accents as single characters (NFC), the form files and other programs' projects use.
#[cfg(target_os = "macos")]
pub fn composed(s: &str) -> String {
    if s.is_ascii() {
        return s.to_string();
    }
    objc2::rc::autoreleasepool(|_| objc2_foundation::NSString::from_str(s).precomposedStringWithCanonicalMapping().to_string())
}

/// A file or folder nothing should list: Finder's own files (`.DS_Store`), the `._name` halves a Mac leaves
/// on other disks, and the packages that look like folders but are one document (a Photos library, an app).
#[cfg(target_os = "macos")]
pub fn is_package(p: &Path) -> bool {
    const PACKAGES: &[&str] = &[
        "app", "photoslibrary", "photolibrary", "aplibrary", "migratedphotolibrary", "imovielibrary", "tvlibrary", "musiclibrary", "theater", "fcpbundle",
        "fcpproject", "fcpevent", "logicx", "band", "bundle", "framework", "plugin", "component", "vst", "vst3", "kext", "pkg", "mpkg", "rtfd", "key", "pages",
        "numbers", "sparsebundle", "backupbundle", "xcodeproj", "playground", "lrdata", "lrlibrary", "cocatalog", "dvdmedia", "motn", "screenflow", "tscproj", "cmproj",
    ];
    p.extension().is_some_and(|e| PACKAGES.iter().any(|x| e.eq_ignore_ascii_case(x))) && p.is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The documents are public: none names the home folder of whoever wrote it (`~`, `$HOME`, `%USERPROFILE%`).
    #[test]
    fn documents_name_no_home_folder() {
        let git = std::process::Command::new("git").args(["ls-files", "-z", "*.md", "*.mdx", "*.sh", "*.ps1", "*.txt", "*.yml"]).output();
        let Some(list) = git.ok().filter(|o| o.status.success()) else { return println!("no git here: skipped") };
        for f in String::from_utf8_lossy(&list.stdout).split('\0').filter(|f| !f.is_empty()) {
            let Ok(text) = std::fs::read_to_string(f) else { continue };
            for (n, line) in text.lines().enumerate() {
                let line = line.replace('\\', "/");
                let named = line.split("/Users/").skip(1).any(|rest| rest.starts_with(|c: char| c.is_alphanumeric()));
                assert!(!named, "{f}:{}: {line}", n + 1);
            }
        }
    }

    #[test]
    fn both_separators_split() {
        for s in [r"C:\My Videos\trip\a b.mp4", "C:/My Videos/trip/a b.mp4", r"\\nas\share\trip\a b.mp4", "/Users/k/trip/a b.mp4", r"C:/My Videos\trip/a b.mp4"] {
            assert_eq!((name(s).as_str(), stem(s).as_str()), ("a b.mp4", "a b"), "{s}");
            assert_eq!(of(s).parent().unwrap().file_name().unwrap(), "trip", "{s}");
        }
        assert_eq!(name(r"media\a.mp4"), "a.mp4");
        assert_eq!(name("a.mp4"), "a.mp4");
        assert_eq!(name("/"), "/");
        assert!(is_windows("C:") && is_windows("d:/x") && is_windows(r"\\nas\x"));
        assert!(!is_windows("/x") && !is_windows("a:b") && !is_windows("https://x") && !is_windows(r"a\b"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_backslash_in_a_mac_name_is_part_of_it() {
        assert_eq!(name(r"/Users/k/AC\DC.mp4"), r"AC\DC.mp4");
        assert_eq!(of(r"/Users/k/AC\DC.mp4").parent().unwrap(), Path::new("/Users/k"));
    }

    #[test]
    fn a_moved_project_finds_its_media_by_sub_folder_then_by_name() {
        let d = std::env::temp_dir().join(format!("se-beside-{}", std::process::id()));
        std::fs::create_dir_all(d.join("media")).unwrap();
        std::fs::write(d.join("media/a.mp4"), b"1").unwrap();
        std::fs::write(d.join("a.mp4"), b"2").unwrap();
        let foreign = if cfg!(windows) { "/Users/k/Trip/media/a.mp4" } else { r"D:\Trip\media\a.mp4" };
        assert_eq!(beside(&d, foreign), Some(d.join("media").join("a.mp4")), "the sub-folder wins over a file of the same name");
        assert_eq!(beside(&d, if cfg!(windows) { "/x/a.mp4" } else { r"D:\x\a.mp4" }), Some(d.join("a.mp4")));
        assert_eq!(beside(&d, "/x/none.mp4"), None);
        assert_eq!(beside(&d, ""), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn names_compare_without_case() {
        assert!(same("C:/A.mp4", "c:/a.MP4") && key("C:/A.mp4") == "c:/a.mp4");
        assert!(!same("/a/b.mp4", "/a/c.mp4"));
        // NFC against NFD
        #[cfg(target_os = "macos")]
        {
            assert!(same("/v/Caf\u{e9}.mp4", "/V/Cafe\u{301}.mp4"));
            assert_eq!(key("/v/Caf\u{e9}"), key("/v/cafe\u{301}"));
            assert_eq!(composed("Cafe\u{301}"), "Caf\u{e9}");
        }
    }
}
