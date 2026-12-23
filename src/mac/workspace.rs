//! Finder's side of the app (NSWorkspace, NSFileManager): open, reveal, trash, which app opens what.

use objc2_app_kit::{NSWorkspace, NSWorkspaceOpenConfiguration};
use objc2_foundation::{NSArray, NSFileManager, NSString, NSURL};
use std::path::{Path, PathBuf};

use objc2::rc::Retained;

fn file(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

/// A web address (`scheme://…`, `mailto:`) or a path.
fn url_of(target: &str) -> Option<Retained<NSURL>> {
    if target.contains("://") || target.starts_with("mailto:") {
        NSURL::URLWithString(&NSString::from_str(target))
    } else {
        Some(file(Path::new(target)))
    }
}

/// Open an address, a file or a folder in the app the user has for it.
pub fn open(target: &str) -> bool {
    url_of(target).is_some_and(|u| NSWorkspace::sharedWorkspace().openURL(&u))
}

/// Open `target` in the app at `app` (a `.app` bundle).
pub fn open_with(app: &Path, target: &str) -> Result<(), String> {
    if !app.exists() {
        return Err(format!("{} is no longer there", app.display()));
    }
    let u = url_of(target).ok_or_else(|| format!("not an address: {target}"))?;
    NSWorkspace::sharedWorkspace().openURLs_withApplicationAtURL_configuration_completionHandler(
        &NSArray::from_retained_slice(&[u]),
        &file(app),
        &NSWorkspaceOpenConfiguration::configuration(),
        None,
    );
    Ok(())
}

/// The app (`….app`) that opens `target` by default.
pub fn app_for(target: &str) -> Option<PathBuf> {
    let app = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&*url_of(target)?)?;
    app.path().map(|p| PathBuf::from(p.to_string()))
}

/// Where the app with this bundle id is installed, if it is.
pub fn app_with_id(id: &str) -> Option<PathBuf> {
    let app = NSWorkspace::sharedWorkspace().URLForApplicationWithBundleIdentifier(&NSString::from_str(id))?;
    app.path().map(|p| PathBuf::from(p.to_string()))
}

/// The program inside the app at `app`, by its Info.plist (None: no app there).
pub fn executable(app: &Path) -> Option<PathBuf> {
    let b = objc2_foundation::NSBundle::bundleWithPath(&NSString::from_str(&app.to_string_lossy()))?;
    b.executablePath().map(|p| PathBuf::from(p.to_string())).filter(|p| p.is_file())
}

/// The name Finder shows for the disk `path` is on ("Macintosh HD"); the nearest folder that exists answers.
pub fn volume_name(path: &Path) -> Option<String> {
    use objc2_foundation::NSURLVolumeLocalizedNameKey;
    let there = path.ancestors().find(|p| p.exists())?;
    let mut v = None;
    // SAFETY: the key's value is a string (checked below) or nothing
    unsafe { file(there).getResourceValue_forKey_error(&mut v, NSURLVolumeLocalizedNameKey) }.ok()?;
    v?.downcast::<NSString>().ok().map(|s| s.to_string())
}

/// Finder comes to the front with the file selected in its folder.
pub fn reveal(path: &Path) {
    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[file(path)]));
}

/// Move a file or folder to the Trash.
pub fn trash(path: &Path) -> Result<(), String> {
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&file(path), None)
        .map_err(|e| format!("Couldn't move it to the Trash: {}", e.localizedDescription()))
}

/// A file's Finder tags, by name.
pub fn tags(path: &Path) -> Result<Vec<String>, String> {
    use objc2_foundation::NSURLTagNamesKey;
    let mut v = None;
    // SAFETY: the key's value is an array of strings (checked below) or nothing
    unsafe { file(path).getResourceValue_forKey_error(&mut v, NSURLTagNamesKey) }.map_err(|e| e.localizedDescription().to_string())?;
    let Some(a) = v.and_then(|v| v.downcast::<NSArray>().ok()) else { return Ok(Vec::new()) };
    Ok(a.into_iter().filter_map(|t| t.downcast::<NSString>().ok()).map(|s| s.to_string()).collect())
}

/// Replace a file's Finder tags (none: removes them).
pub fn set_tags(path: &Path, tags: &[String]) -> Result<(), String> {
    use objc2_foundation::NSURLTagNamesKey;
    let names: Vec<_> = tags.iter().map(|t| NSString::from_str(t)).collect();
    let names = NSArray::from_retained_slice(&names);
    // SAFETY: an array of strings is what this key takes
    unsafe { file(path).setResourceValue_forKey_error(Some(&*names), NSURLTagNamesKey) }.map_err(|e| e.localizedDescription().to_string())
}

#[link(name = "CoreServices", kind = "framework")]
extern "C" {
    fn LSRegisterURL(url: *const NSURL, update: u8) -> i32;
}

/// Have Launch Services read `app`'s Info.plist (the file types it opens) now.
pub fn register(app: &Path) -> Result<(), String> {
    // SAFETY: an NSURL is a CFURL (toll-free), alive across the call
    match unsafe { LSRegisterURL(&*file(app), 1) } {
        0 => Ok(()),
        e => Err(format!("Launch Services error {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_and_disks_are_looked_up() {
        let safari = app_with_id("com.apple.Safari").expect("every Mac has Safari");
        assert!(executable(&safari).unwrap().ends_with("Contents/MacOS/Safari"));
        assert!(executable(Path::new("/no/such.app")).is_none() && app_with_id("no.such.app").is_none());
        assert!(app_for("https://example.com").is_some_and(|a| a.is_dir()));
        assert!(volume_name(Path::new("/no/such/folder")).is_some_and(|n| !n.is_empty()), "the disk of the nearest folder there is");
        assert!(open_with(Path::new("/no/such.app"), "/tmp").unwrap_err().contains("no longer there"));
    }

    /// Leaves nothing: the file is taken out of the Trash again.
    #[test]
    #[ignore = "uses the user's Trash"]
    fn a_file_goes_to_the_trash() {
        let name = format!("se-trash-test-{}.txt", std::process::id());
        let p = std::env::home_dir().unwrap().join("Library/Caches").join(&name);
        std::fs::write(&p, b"x").unwrap();
        trash(&p).unwrap();
        assert!(!p.exists());
        let there = std::env::home_dir().unwrap().join(".Trash").join(&name);
        std::fs::remove_file(&there).unwrap();
        assert!(trash(&p).unwrap_err().contains("Trash"), "a file that is gone says so");
    }
}
