//! The user's web browser: the Windows default (the https `UserChoice` ProgId -> its open command) or
//! the one picked in Settings ▸ General ▸ Web browser. Used wherever the app sends the user to a
//! browser: links, the snapshot extension's install steps, the folder the extension's snapshots land in.
//! (The headless page renderer in `engine::html` is not this: it is part of the app, not the user's.)

use std::path::{Path, PathBuf};
use std::sync::RwLock;
#[cfg(windows)]
use winreg::enums::{HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
#[cfg(windows)]
use winreg::RegKey;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// Chrome, Edge, Brave, Vivaldi, Opera, Arc, Chromium: the snapshot extension works as is.
    Chromium,
    /// Firefox: no "save as one file" (MHTML), so no extension; Ctrl+S ▸ Web Page, complete instead.
    Firefox,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Browser {
    pub name: String,
    pub exe: PathBuf,
}

/// Known browsers by exe file name: (exe stem, name, family, extensions page, profile folder under
/// %LOCALAPPDATA% or, for Opera, %APPDATA%; "" = unknown).
const KNOWN: &[(&str, &str, Family, &str, &str)] = &[
    ("chrome", "Google Chrome", Family::Chromium, "chrome://extensions", r"L:Google\Chrome\User Data\Default"),
    ("msedge", "Microsoft Edge", Family::Chromium, "edge://extensions", r"L:Microsoft\Edge\User Data\Default"),
    ("brave", "Brave", Family::Chromium, "brave://extensions", r"L:BraveSoftware\Brave-Browser\User Data\Default"),
    ("vivaldi", "Vivaldi", Family::Chromium, "vivaldi://extensions", r"L:Vivaldi\User Data\Default"),
    ("opera", "Opera", Family::Chromium, "opera://extensions", r"R:Opera Software\Opera Stable"),
    ("arc", "Arc", Family::Chromium, "chrome://extensions", ""),
    ("chromium", "Chromium", Family::Chromium, "chrome://extensions", r"L:Chromium\User Data\Default"),
    ("firefox", "Firefox", Family::Firefox, "about:debugging#/runtime/this-firefox", ""),
];

impl Browser {
    fn known(&self) -> Option<&'static (&'static str, &'static str, Family, &'static str, &'static str)> {
        let text = self.exe.to_string_lossy();
        let stem = crate::paths::of(&text).file_stem()?.to_string_lossy().to_ascii_lowercase();
        // Opera's own launcher is `launcher.exe` inside its folder
        let stem = if stem == "launcher" && self.exe.to_string_lossy().to_ascii_lowercase().contains("opera") { "opera".into() } else { stem };
        // a bundle has the browser's name, not its exe's ("Google Chrome.app")
        #[cfg(target_os = "macos")]
        let stem = match stem.as_str() {
            "google chrome" => "chrome".into(),
            "microsoft edge" => "msedge".into(),
            "brave browser" => "brave".into(),
            "opera gx" => "opera".into(),
            _ => stem,
        };
        KNOWN.iter().find(|k| k.0 == stem)
    }
    /// A browser for an exe path, named from the table (or the file name).
    pub fn from_exe(exe: &Path) -> Self {
        let mut b = Self { name: String::new(), exe: exe.to_path_buf() };
        b.name = match b.known() {
            Some(k) if k.0 == "opera" && exe.to_string_lossy().to_ascii_lowercase().contains("opera gx") => "Opera GX".into(),
            Some(k) => k.1.into(),
            None => Some(crate::paths::stem(&exe.to_string_lossy())).filter(|s| !s.is_empty()).unwrap_or_else(|| "Browser".into()),
        };
        b
    }
    pub fn family(&self) -> Family {
        self.known().map_or(Family::Other, |k| k.2)
    }
    /// The address of the page that loads an unpacked extension, when known.
    pub fn extensions_page(&self) -> Option<&'static str> {
        self.known().map(|k| k.3)
    }
    /// The browser's own profile folder (where its `Preferences` live), when known.
    #[cfg(windows)]
    fn profile(&self) -> Option<PathBuf> {
        let k = self.known()?;
        let gx = self.name == "Opera GX";
        let rel = if gx { r"R:Opera Software\Opera GX Stable" } else { k.4 };
        let (var, rel) = rel.split_once(':')?;
        let base = std::env::var_os(if var == "L" { "LOCALAPPDATA" } else { "APPDATA" })?;
        Some(PathBuf::from(base).join(rel))
    }
    #[cfg(target_os = "macos")]
    fn profile(&self) -> Option<PathBuf> {
        let rel = match self.known()?.0 {
            "chrome" => "Google/Chrome/Default",
            "msedge" => "Microsoft Edge/Default",
            "brave" => "BraveSoftware/Brave-Browser/Default",
            "vivaldi" => "Vivaldi/Default",
            "opera" if self.name == "Opera GX" => "com.operasoftware.OperaGX/Default",
            "opera" => "com.operasoftware.Opera/Default",
            "arc" => "Arc/User Data/Default",
            "chromium" => "Chromium/Default",
            _ => return None,
        };
        Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support").join(rel))
    }
    /// Where this browser saves downloads: its own setting when it has changed it, else the Windows
    /// Downloads folder. ponytail: reads the Default profile only; other profiles use the Windows folder.
    pub fn download_dirs(&self) -> Vec<PathBuf> {
        let mut v = vec![windows_downloads()];
        let custom = self.profile().and_then(|p| std::fs::read_to_string(p.join("Preferences")).ok()).and_then(|t| chromium_download_dir(&t));
        if let Some(d) = custom.filter(|d| !v.contains(d)) {
            v.insert(0, d);
        }
        v
    }
    /// The steps that load the snapshot extension in this browser, one string per step.
    pub fn extension_steps(&self) -> Vec<String> {
        match (self.family(), self.extensions_page()) {
            (Family::Firefox, _) => vec![
                "Firefox cannot save a page as one file (.mhtml), so the extension does not work there.".into(),
                crate::hotkeys::words("Instead press Ctrl+S on the page, pick \"Web Page, complete\", then use \"Import a saved page…\" below.").into(),
            ],
            #[cfg(target_os = "macos")]
            _ if self.name == "Safari" => vec![
                "Safari cannot load this extension: open the page in Chrome, Edge, Brave or another Chromium browser,".into(),
                "or save it there as \"Web Page, Complete\" and use \"Import a saved page…\" below.".into(),
            ],
            (_, page) => vec![
                format!(
                    "In {} open {}, turn on Developer mode, click Load unpacked and pick that folder.",
                    self.name,
                    page.unwrap_or("the extensions page")
                ),
                crate::hotkeys::words("On any page click the extension's button (or press Alt+Shift+S). The page appears here.").into(),
            ],
        }
    }
    /// Open `url` in this browser.
    #[cfg(windows)]
    pub fn open(&self, url: &str) -> Result<(), String> {
        std::process::Command::new(&self.exe).arg(url).spawn().map(|_| ()).map_err(|e| format!("{}: {e}", self.name))
    }
    #[cfg(target_os = "macos")]
    pub fn open(&self, url: &str) -> Result<(), String> {
        crate::mac::workspace::open_with(&self.exe, url)
    }
}

/// The exe in a shell open command: `"C:\…\chrome.exe" --single-argument %1` or an unquoted path.
#[cfg(any(windows, test))]
pub fn exe_from_command(cmd: &str) -> Option<PathBuf> {
    let cmd = cmd.trim();
    let exe = if let Some(rest) = cmd.strip_prefix('"') {
        rest.split('"').next()?
    } else {
        let lower = cmd.to_ascii_lowercase();
        &cmd[..lower.find(".exe").map(|i| i + 4).unwrap_or(cmd.len())]
    };
    let exe = exe.trim();
    (!exe.is_empty()).then(|| PathBuf::from(exe))
}

/// `download.default_directory` in a Chromium `Preferences` file.
pub fn chromium_download_dir(prefs: &str) -> Option<PathBuf> {
    let v: serde_json::Value = serde_json::from_str(prefs).ok()?;
    let d = v.get("download")?.get("default_directory")?.as_str()?;
    (!d.trim().is_empty()).then(|| PathBuf::from(d))
}

/// The Windows Downloads folder (moved or not).
#[cfg(windows)]
pub fn windows_downloads() -> PathBuf {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders")
        .and_then(|k| k.get_value::<String, _>("{374DE290-123F-4565-9164-39C4925E467B}"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Downloads")).unwrap_or_default())
}

#[cfg(target_os = "macos")]
pub fn windows_downloads() -> PathBuf {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Downloads")).unwrap_or_default()
}

/// The default browser's ProgId for https (Windows 11 24H2 keeps it in `UserChoiceLatest`).
#[cfg(windows)]
fn default_prog_id() -> Option<String> {
    let base = r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations";
    let hk = RegKey::predef(HKEY_CURRENT_USER);
    ["https", "http"].iter().find_map(|scheme| {
        [format!(r"{base}\{scheme}\UserChoiceLatest\ProgId"), format!(r"{base}\{scheme}\UserChoice")]
            .iter()
            .find_map(|k| hk.open_subkey(k).and_then(|k| k.get_value::<String, _>("ProgId")).ok())
            .filter(|p| !p.is_empty())
    })
}

/// The Windows default browser: its ProgId's open command, named by `Application\ApplicationName`.
#[cfg(windows)]
pub fn default_browser() -> Option<Browser> {
    let id = default_prog_id()?;
    let cls = RegKey::predef(HKEY_CLASSES_ROOT);
    let cmd: String = cls.open_subkey(format!(r"{id}\shell\open\command")).and_then(|k| k.get_value("")).ok()?;
    let mut b = Browser::from_exe(&exe_from_command(&cmd)?);
    if b.known().is_none() {
        if let Ok(n) = cls.open_subkey(format!(r"{id}\Application")).and_then(|k| k.get_value::<String, _>("ApplicationName")) {
            if !n.starts_with('@') {
                b.name = n;
            }
        }
    }
    Some(b)
}

#[cfg(target_os = "macos")]
pub fn default_browser() -> Option<Browser> {
    crate::mac::workspace::app_for("https://example.com").map(|a| Browser::from_exe(&a))
}

/// Every browser registered with Windows (`Clients\StartMenuInternet`, machine and user), by name.
#[cfg(windows)]
pub fn installed() -> Vec<Browser> {
    let mut v: Vec<Browser> = Vec::new();
    for hk in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        let Ok(root) = RegKey::predef(hk).open_subkey(r"SOFTWARE\Clients\StartMenuInternet") else { continue };
        for name in root.enum_keys().flatten() {
            let cmd = root.open_subkey(format!(r"{name}\shell\open\command")).and_then(|k| k.get_value::<String, _>(""));
            let Some(exe) = cmd.ok().and_then(|c| exe_from_command(&c)) else { continue };
            if name.eq_ignore_ascii_case("IEXPLORE.EXE") || !exe.is_file() || v.iter().any(|b| b.exe == exe) {
                continue;
            }
            v.push(Browser::from_exe(&exe));
        }
    }
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// The browsers in the Applications folders (every other app that can open a link - a terminal, a mail
/// app - registers for https too, so Launch Services' own list is no list of browsers).
#[cfg(target_os = "macos")]
pub fn installed() -> Vec<Browser> {
    const APPS: &[&str] =
        &["Arc", "Brave Browser", "Chromium", "Firefox", "Google Chrome", "Microsoft Edge", "Opera", "Opera GX", "Safari", "Vivaldi"];
    let home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Applications"));
    let dirs: Vec<PathBuf> = std::iter::once(PathBuf::from("/Applications")).chain(home).collect();
    let mut v: Vec<Browser> = APPS
        .iter()
        .filter_map(|a| dirs.iter().map(|d| d.join(format!("{a}.app"))).find(|p| p.is_dir()))
        .map(|p| Browser::from_exe(&p))
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// `Settings.web_browser` as last applied ("" = the Windows default).
static CHOICE: RwLock<String> = RwLock::new(String::new());

/// Remember the browser picked in Settings (an exe path, "" = the Windows default).
pub fn set_choice(exe: &str) {
    *CHOICE.write().unwrap_or_else(|e| e.into_inner()) = exe.trim().to_string();
}

/// `Settings.web_browser` as last applied ("" = the default).
#[cfg(target_os = "macos")]
pub fn choice() -> String {
    CHOICE.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The program that can draw pages for `engine::html`: `choice` when it is a Chromium browser, else the
/// first one this Mac has. (Arc and Opera have no headless mode that answers DevTools: never those.)
#[cfg(target_os = "macos")]
pub fn renderer(choice: &str) -> Option<PathBuf> {
    use crate::mac::workspace::{app_with_id, executable};
    const IDS: &[(&str, &str)] = &[
        ("Microsoft Edge", "com.microsoft.edgemac"),
        ("Google Chrome", "com.google.Chrome"),
        ("Chromium", "org.chromium.Chromium"),
        ("Brave Browser", "com.brave.Browser"),
        ("Vivaldi", "com.vivaldi.Vivaldi"),
    ];
    let picked = Browser::from_exe(Path::new(choice));
    let picked = (picked.family() == Family::Chromium && !matches!(picked.known().map(|k| k.0), Some("arc" | "opera"))).then_some(picked.exe);
    let home = std::env::home_dir().map(|h| h.join("Applications"));
    let dirs: Vec<PathBuf> = std::iter::once(PathBuf::from("/Applications")).chain(home).collect();
    let placed = IDS.iter().flat_map(|(a, _)| dirs.iter().map(move |d| d.join(format!("{a}.app"))));
    picked.into_iter().chain(placed).find_map(|app| executable(&app)).or_else(|| IDS.iter().find_map(|(_, id)| executable(&app_with_id(id)?)))
}

/// The browser to send the user to: the one picked in Settings, else the Windows default.
pub fn current() -> Option<Browser> {
    let c = CHOICE.read().unwrap_or_else(|e| e.into_inner()).clone();
    if c.is_empty() {
        default_browser()
    } else {
        Some(Browser::from_exe(Path::new(&c)))
    }
}

/// Open a web address in the user's browser (a file or folder: Explorer, as before).
pub fn open_url(url: &str) {
    let web = url.starts_with("http://") || url.starts_with("https://");
    let picked = !CHOICE.read().unwrap_or_else(|e| e.into_inner()).is_empty();
    if web && picked {
        if let Some(b) = current() {
            if b.open(url).is_ok() {
                return;
            }
        }
    }
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(url).spawn();
    #[cfg(target_os = "macos")]
    crate::mac::workspace::open(url);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exe_is_read_from_quoted_and_bare_open_commands() {
        let c = r#""C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe" --single-argument %1"#;
        assert_eq!(exe_from_command(c), Some(PathBuf::from(r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe")));
        assert_eq!(exe_from_command(r"C:\Firefox\firefox.exe -osint -url %1"), Some(PathBuf::from(r"C:\Firefox\firefox.exe")));
        assert_eq!(exe_from_command("  "), None);
    }

    #[test]
    fn browsers_are_named_and_sorted_into_families_by_exe() {
        let b = |p: &str| Browser::from_exe(Path::new(p));
        let cases = [
            (r"C:\Program Files\Google\Chrome\Application\chrome.exe", "Google Chrome", Family::Chromium, Some("chrome://extensions")),
            (r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe", "Microsoft Edge", Family::Chromium, Some("edge://extensions")),
            (r"C:\Users\u\AppData\Local\Vivaldi\Application\vivaldi.exe", "Vivaldi", Family::Chromium, Some("vivaldi://extensions")),
            (r"C:\Users\u\AppData\Local\Programs\Opera GX\launcher.exe", "Opera GX", Family::Chromium, Some("opera://extensions")),
            (r"C:\Program Files\Mozilla Firefox\firefox.exe", "Firefox", Family::Firefox, Some("about:debugging#/runtime/this-firefox")),
            (r"C:\Tools\SomeBrowser.exe", "SomeBrowser", Family::Other, None),
        ];
        for (exe, name, fam, page) in cases {
            let x = b(exe);
            assert_eq!((x.name.as_str(), x.family(), x.extensions_page()), (name, fam, page), "{exe}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn app_bundles_are_named_and_sorted_into_families() {
        let b = |p: &str| Browser::from_exe(Path::new(p));
        for (app, name, fam) in [
            ("/Applications/Google Chrome.app", "Google Chrome", Family::Chromium),
            ("/Applications/Brave Browser.app", "Brave", Family::Chromium),
            ("/Applications/Opera GX.app", "Opera GX", Family::Chromium),
            ("/Applications/Firefox.app", "Firefox", Family::Firefox),
            ("/Applications/Safari.app", "Safari", Family::Other),
        ] {
            assert_eq!((b(app).name.as_str(), b(app).family()), (name, fam), "{app}");
        }
        assert!(b("/Applications/Google Chrome.app").profile().unwrap().ends_with("Google/Chrome/Default"));
        assert!(installed().iter().any(|b| b.name == "Safari"), "every Mac has Safari");
        assert!(default_browser().is_some());
    }

    /// The page renderer: the chosen browser when it can do it, any other one the Mac has when it cannot.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_page_renderer_is_a_chromium_browser() {
        let Some(any) = renderer("") else { return };
        assert!(any.is_file() && any.to_string_lossy().contains(".app/Contents/MacOS/"), "{}", any.display());
        for no in ["/Applications/Safari.app", "/Applications/Firefox.app", "/Applications/Arc.app", "/no/Google Chrome.app"] {
            assert_eq!(renderer(no).as_ref(), Some(&any), "{no}");
        }
        for b in installed().iter().filter(|b| b.family() == Family::Chromium && !matches!(b.name.as_str(), "Arc" | "Opera" | "Opera GX")) {
            assert!(renderer(&b.exe.to_string_lossy()).unwrap().starts_with(&b.exe), "{}", b.name);
        }
    }

    #[test]
    fn the_extension_steps_name_the_chosen_browser_and_its_extensions_page() {
        let chrome = Browser::from_exe(Path::new(r"C:\x\chrome.exe")).extension_steps().join(" ");
        assert!(chrome.contains("Google Chrome") && chrome.contains("chrome://extensions"));
        let edge = Browser::from_exe(Path::new(r"C:\x\msedge.exe")).extension_steps().join(" ");
        assert!(edge.contains("edge://extensions") && !edge.contains("chrome://"));
        let ff = Browser::from_exe(Path::new(r"C:\x\firefox.exe")).extension_steps().join(" ");
        assert!(ff.contains("Web Page, complete") && !ff.contains("Load unpacked"), "Firefox gets the saved-page route");
        let other = Browser::from_exe(Path::new(r"C:\x\web.exe")).extension_steps().join(" ");
        assert!(other.contains("the extensions page"));
    }

    #[test]
    fn a_chromium_download_folder_is_read_from_its_preferences() {
        assert_eq!(chromium_download_dir(r#"{"download":{"default_directory":"D:\\Dl"}}"#), Some(PathBuf::from(r"D:\Dl")));
        assert_eq!(chromium_download_dir(r#"{"download":{"prompt_for_download":true}}"#), None);
        assert_eq!(chromium_download_dir("not json"), None);
    }
}
