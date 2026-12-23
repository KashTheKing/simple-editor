//! What every add-on install needs from the system: the SHA-256 of a download, unpacking it, and getting a
//! downloaded program ready to start. Windows' twins sit in `engine::blitz` and the add-on files.

use crate::media::ffpipe;
use std::path::Path;
use std::process::Stdio;

/// `bin/<name>-mac-arm64.json` / `bin/<name>-mac-x64.json`: the library file that names an add-on's
/// downloads for this kind of Mac.
#[macro_export]
macro_rules! mac_manifest {
    ($name:literal) => {
        if cfg!(target_arch = "aarch64") {
            concat!("bin/", $name, "-mac-arm64.json")
        } else {
            concat!("bin/", $name, "-mac-x64.json")
        }
    };
}

/// The text of a manifest compiled in, for this kind of Mac.
#[macro_export]
macro_rules! mac_manifest_text {
    ($name:literal) => {
        if cfg!(target_arch = "aarch64") {
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/library/bin/", $name, "-mac-arm64.json"))
        } else {
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/library/bin/", $name, "-mac-x64.json"))
        }
    };
}

/// Shown for an add-on whose macOS files are not in the library (one we build ourselves, not published yet).
pub const NOT_YET: &str = "This add-on is not available for macOS yet";

/// Lower-case hex SHA-256 of a download. Every install passes here with every file before it uses it, so this
/// is also where a "downloaded from the internet" mark goes (see `ready`): a library or program loaded from
/// a marked file is refused, and a copy or an unpacked archive hands the mark on.
pub fn sha256(path: &Path) -> Result<String, String> {
    unquarantine(path);
    let out = ffpipe::command(Path::new("/usr/bin/shasum"))
        .args(["-a", "256"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("shasum: {e}"))?;
    parse_sum(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| "could not hash the download".to_string())
}

/// The hash in a `shasum` line: its first word (`\` before it when the file name was escaped).
fn parse_sum(text: &str) -> Option<String> {
    let w = text.split_whitespace().next()?.trim_start_matches('\\');
    (w.len() == 64 && w.bytes().all(|b| b.is_ascii_hexdigit())).then(|| w.to_ascii_lowercase())
}

/// Unpack `archive` (zip, wheel, tar.gz, tar.bz2: the system's tar is bsdtar) into `into`, or only `members`
/// of it. Named by its full path: a GNU tar earlier on PATH reads no zip.
pub fn unpack(archive: &Path, into: &Path, members: &[String]) -> Result<(), String> {
    std::fs::create_dir_all(into).map_err(|e| format!("{}: {e}", into.display()))?;
    unquarantine(archive); // tar hands the mark on to everything it unpacks
    let out = ffpipe::command(Path::new("/usr/bin/tar"))
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(into)
        .args(members)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("tar: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("could not unpack: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// Make a downloaded, checked program startable: the execute permission (a plain download, and some zips,
/// have none), and no "downloaded from the internet" mark. curl sets no such mark, but a folder library that
/// a browser downloaded hands it on, and Gatekeeper then refuses to start the program.
pub fn ready(exe: &Path) {
    unquarantine(exe);
    super::sys::make_executable(exe);
}

fn unquarantine(p: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(p.as_os_str().as_bytes()) else { return };
    // SAFETY: two NUL-terminated strings; a file without the attribute just answers an error.
    unsafe { libc::removexattr(path.as_ptr(), c"com.apple.quarantine".as_ptr(), 0) };
}

/// Can this Mac run what `manifest` (its JSON text) installs? A manifest may say `"min_macos": "13.4"`.
pub fn supported(manifest: &str) -> Result<(), String> {
    let v: serde_json::Value = serde_json::from_str(manifest.trim_start_matches('\u{feff}')).unwrap_or_default();
    let Some(want) = v["min_macos"].as_str() else { return Ok(()) };
    let have = super::sys::sysctl_string(c"kern.osproductversion").unwrap_or_default();
    newer(&have, want).then_some(()).ok_or_else(|| format!("This add-on needs macOS {want} or newer (this Mac has {have})"))
}

fn newer(have: &str, want: &str) -> bool {
    let n = |s: &str| -> Vec<u32> { s.split('.').map(|p| p.parse().unwrap_or(0)).chain([0, 0]).take(3).collect() };
    have.is_empty() || n(have) >= n(want)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("se-mac-addons-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_file_is_hashed_whatever_its_name() {
        let d = dir("sha");
        for name in ["plain.bin", "with space.bin", "back\\slash.bin"] {
            let p = d.join(name);
            std::fs::write(&p, b"abc").unwrap();
            assert_eq!(sha256(&p).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", "{name}");
        }
        assert!(sha256(&d.join("none")).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A program inside a zip that carries no execute bit and a quarantine mark (a browser's download):
    /// unpacked and made ready, it starts.
    #[test]
    fn a_quarantined_download_unpacks_and_starts() {
        let d = dir("tar");
        std::fs::write(d.join("tool"), "#!/bin/sh\necho it runs\n").unwrap();
        let zip = d.join("t.zip");
        let ok = std::process::Command::new("/usr/bin/ditto").args(["-c", "-k"]).arg(d.join("tool")).arg(&zip).status().unwrap();
        assert!(ok.success());
        let marked = std::process::Command::new("/usr/bin/xattr")
            .args(["-w", "com.apple.quarantine", "0081;00000000;Test;"])
            .arg(&zip)
            .status()
            .unwrap();
        assert!(marked.success());
        let out = d.join("out");
        unpack(&zip, &out, &[]).unwrap();
        let exe = out.join("tool");
        ready(&exe);
        let o = std::process::Command::new(&exe).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout), "it runs\n");
        let x = std::process::Command::new("/usr/bin/xattr").arg(&exe).output().unwrap();
        assert!(!String::from_utf8_lossy(&x.stdout).contains("quarantine"));
        assert!(unpack(&exe, &out, &[]).unwrap_err().contains("could not unpack"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_add_on_can_ask_for_a_newer_macos() {
        assert!(newer("13.4", "13.4") && newer("14.0.1", "13.4") && newer("27.3", "13.3.1"));
        assert!(!newer("13.3.1", "13.4") && !newer("13", "13.1"));
        assert_eq!(supported("{}"), Ok(()));
        assert!(supported(r#"{"min_macos":"99.0"}"#).unwrap_err().contains("needs macOS 99.0"));
    }

    /// Every manifest for a Mac names real, pinned files, in a pair (Apple silicon and Intel).
    #[test]
    fn mac_manifests_are_pinned_and_paired() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("library/bin");
        let mut seen = 0;
        for f in std::fs::read_dir(&dir).unwrap().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            let Some(base) = name.strip_suffix("-mac-arm64.json") else {
                assert!(!name.ends_with("-mac-x64.json") || dir.join(name.replace("-x64", "-arm64")).is_file(), "{name}: no arm64 twin");
                continue;
            };
            seen += 1;
            for arch in ["arm64", "x64"] {
                let p = dir.join(format!("{base}-mac-{arch}.json"));
                let text = std::fs::read_to_string(&p).unwrap_or_else(|_| panic!("{} is missing", p.display()));
                assert!(!text.contains(".exe\"") && !text.contains(".dll\"") && !text.contains("win_amd64"), "{base} {arch}");
                let v: serde_json::Value = serde_json::from_str(&text).unwrap();
                fn walk(v: &serde_json::Value, n: &mut usize) {
                    if let Some(o) = v.as_object() {
                        if let Some(u) = o.get("url").and_then(|u| u.as_str()) {
                            *n += 1;
                            assert!(u.starts_with("https://"), "{u}");
                            assert_eq!(o["sha256"].as_str().map(str::len), Some(64), "{u}");
                            assert!(o["size"].as_u64().unwrap_or(0) > 0, "{u}");
                        }
                    }
                    match v {
                        serde_json::Value::Array(a) => a.iter().for_each(|x| walk(x, n)),
                        serde_json::Value::Object(o) => o.values().for_each(|x| walk(x, n)),
                        _ => {}
                    }
                }
                let mut n = 0;
                walk(&v, &mut n);
                assert!(n > 0, "{base} {arch} names no download");
            }
        }
        assert!(seen >= 8, "{seen}");
    }
}
