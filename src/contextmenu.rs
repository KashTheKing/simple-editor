//! Explorer context menu: "Edit with Simple Editor" for video files (HKCU, no admin needed).
//! Appears in the classic menu ("Show more options" on Windows 11). Registered per extension because
//! several video extensions (.mov/.m4v/.flv/.ts/.mts/.mpg) have no PerceivedType=video.

#[cfg(windows)]
use std::io::ErrorKind;
#[cfg(windows)]
use winreg::enums::HKEY_CURRENT_USER;
#[cfg(windows)]
use winreg::RegKey;

/// The key list shared with the installer / uninstaller (`tools/se-setup`), so both write and remove the same keys.
#[path = "shell_keys.rs"]
pub(crate) mod shell_keys;
pub(crate) use shell_keys::VIDEO_EXTS;
#[cfg(windows)]
use shell_keys::{menu_key as key, LEGACY_MENU_KEY as LEGACY_KEY, MENU_LABEL};

#[cfg(windows)]
fn exe() -> String {
    std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}

/// True if the menu entry exists and points at this executable.
#[cfg(windows)]
pub fn is_installed() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(format!(r"{}\command", key("mp4")))
        .ok()
        .and_then(|k| k.get_value::<String, _>("").ok())
        .map(|v| v.to_ascii_lowercase().contains(&exe().to_ascii_lowercase()))
        .unwrap_or(false)
}

#[cfg(windows)]
pub fn install() -> std::io::Result<()> {
    let hk = RegKey::predef(HKEY_CURRENT_USER);
    let _ = hk.delete_subkey_all(LEGACY_KEY); // would duplicate the entry for .mp4 etc.
    let exe = exe();
    for ext in VIDEO_EXTS {
        let key = key(ext);
        let (k, _) = hk.create_subkey(&key)?;
        k.set_value("", &MENU_LABEL)?;
        k.set_value("Icon", &format!("\"{exe}\",0"))?;
        let (c, _) = hk.create_subkey(format!(r"{key}\command"))?;
        c.set_value("", &format!("\"{exe}\" \"%1\""))?;
    }
    notify();
    Ok(())
}

#[cfg(windows)]
pub fn uninstall() -> std::io::Result<()> {
    let hk = RegKey::predef(HKEY_CURRENT_USER);
    let _ = hk.delete_subkey_all(LEGACY_KEY);
    let mut r = Ok(());
    for ext in VIDEO_EXTS {
        match hk.delete_subkey_all(key(ext)) {
            Err(e) if e.kind() != ErrorKind::NotFound => r = Err(e),
            _ => {}
        }
    }
    notify();
    r
}

#[cfg(windows)]
fn notify() {
    use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

/// The `.app` this runs from, if it does (a bare dev binary: no).
#[cfg(target_os = "macos")]
fn bundle() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().find(|a| a.extension().is_some_and(|e| e == "app")).map(std::path::Path::to_path_buf)
}

/// Finder's Open With lists every app whose Info.plist declares the file type: being a bundle is enough.
#[cfg(target_os = "macos")]
pub fn is_installed() -> bool {
    bundle().is_some()
}

/// Launch Services reads the bundle's file types now, not whenever Finder next notices it.
#[cfg(target_os = "macos")]
pub fn install() -> std::io::Result<()> {
    let app = bundle().ok_or_else(|| std::io::Error::other("only the installed app can be in Finder's Open With menu"))?;
    crate::mac::workspace::register(&app).map_err(std::io::Error::other)
}

#[cfg(target_os = "macos")]
pub fn uninstall() -> std::io::Result<()> {
    Err(std::io::Error::other("Finder's Open With menu lists the app for as long as it is installed"))
}

/// Show `path` in File Explorer: its folder opens with the file selected (a folder path opens itself;
/// a missing file opens the nearest existing parent). The one place every "Reveal / Open file location"
/// goes through: explorer only understands `/select,"C:\dir\file"` as ONE raw argument with backslashes -
/// std's `.arg()` quotes the whole `/select,...` when the path has spaces (explorer then opens Documents)
/// and asset paths are stored with forward slashes (no match, nothing selected).
#[cfg(windows)]
pub(crate) fn reveal(path: &std::path::Path) {
    let win = path.to_string_lossy().replace('/', "\\");
    let p = std::path::Path::new(&win);
    let mut cmd = std::process::Command::new("explorer.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if p.is_file() {
            cmd.raw_arg(format!("/select,\"{win}\""));
        } else if p.is_dir() {
            cmd.raw_arg(format!("\"{win}\""));
        } else if let Some(d) = p.ancestors().skip(1).find(|a| a.is_dir()) {
            cmd.raw_arg(format!("\"{}\"", d.display()));
        }
    }
    let _ = cmd.spawn();
}

#[cfg(target_os = "macos")]
pub(crate) fn reveal(path: &std::path::Path) {
    if path.is_file() {
        crate::mac::workspace::reveal(path);
    } else if let Some(d) = path.ancestors().find(|a| a.is_dir()) {
        crate::mac::workspace::open(&d.to_string_lossy());
    }
}

/// The argument `reveal` hands explorer for a file (pure, for the test).
#[cfg(test)]
fn select_arg(path: &str) -> String {
    format!("/select,\"{}\"", path.replace('/', "\\"))
}

#[cfg(test)]
mod reveal_tests {
    #[test]
    fn select_is_one_quoted_backslash_argument() {
        assert_eq!(super::select_arg("C:/My Videos/a b.mp4"), r#"/select,"C:\My Videos\a b.mp4""#);
    }
}
