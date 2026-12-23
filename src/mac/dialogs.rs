//! Open and save panels. The app's dialogs are written against `rfd::FileDialog`; on macOS that name is this
//! type (`extern crate self as rfd` in `main.rs`), because rfd leaves out what the callers count on: it merges
//! all file types into one list, so a save dialog has no way to pick one (Quick Export, Export) and "All files"
//! greys out every file. Here several types become a pop-up in the panel, as Windows' dropdown.
//!
//! While a panel is up the menu bar has an Edit menu: ⌘C / ⌘V / ⌘A in a system text field come from its items,
//! and the app has none of its own (`mac::app::menu_bar`).

use objc2::rc::Retained;
use objc2::runtime::NSObject;
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString, NSURL};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    name: String,
    exts: Vec<String>,
}

impl Filter {
    /// "All files" (`*`): no restriction.
    fn any(&self) -> bool {
        self.exts.iter().any(|e| e == "*" || e.is_empty())
    }
}

/// The part of `rfd::FileDialog` the app uses.
#[derive(Clone, Debug, Default)]
pub struct FileDialog {
    filters: Vec<Filter>,
    title: Option<String>,
    name: Option<String>,
    dir: Option<PathBuf>,
}

impl FileDialog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_filter(mut self, name: impl Into<String>, extensions: &[impl ToString]) -> Self {
        self.filters.push(Filter { name: name.into(), exts: extensions.iter().map(|e| e.to_string()).collect() });
        self
    }

    pub fn set_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn set_file_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn set_directory(mut self, dir: impl AsRef<Path>) -> Self {
        self.dir = Some(dir.as_ref().to_path_buf());
        self
    }

    pub fn pick_file(self) -> Option<PathBuf> {
        self.open(true, false)?.pop()
    }

    pub fn pick_files(self) -> Option<Vec<PathBuf>> {
        self.open(true, true)
    }

    pub fn pick_folder(self) -> Option<PathBuf> {
        self.open(false, false)?.pop()
    }

    pub fn pick_folders(self) -> Option<Vec<PathBuf>> {
        self.open(false, true)
    }

    pub fn save_file(self) -> Option<PathBuf> {
        #[cfg(debug_assertions)]
        if let Some(mut v) = super::walk::answer() {
            return v.pop();
        }
        let mtm = MainThreadMarker::new()?;
        objc2::rc::autoreleasepool(|_| {
            let panel = NSSavePanel::savePanel(mtm);
            let _types = self.prepare_save(&panel, mtm);
            run(&panel, mtm).then(|| panel.URL().and_then(|u| path_of(&u))).flatten()
        })
    }

    fn open(self, files: bool, many: bool) -> Option<Vec<PathBuf>> {
        #[cfg(debug_assertions)]
        if let Some(v) = super::walk::answer() {
            return Some(v);
        }
        let mtm = MainThreadMarker::new()?;
        objc2::rc::autoreleasepool(|_| {
            let panel = NSOpenPanel::openPanel(mtm);
            let _types = self.prepare_open(&panel, files, many, mtm);
            run(&panel, mtm).then(|| panel.URLs().iter().filter_map(|u| path_of(&u)).collect::<Vec<_>>()).filter(|v| !v.is_empty())
        })
    }

    fn common(&self, panel: &NSSavePanel) {
        if let Some(t) = &self.title {
            panel.setMessage(Some(&NSString::from_str(t)));
        }
        if let Some(d) = self.dir.as_ref().filter(|d| d.is_dir()) {
            panel.setDirectoryURL(Some(&NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&d.to_string_lossy()), true)));
        }
    }

    fn prepare_save(&self, panel: &NSSavePanel, mtm: MainThreadMarker) -> Option<Retained<Types>> {
        self.common(panel);
        panel.setCanCreateDirectories(true);
        // the extension is part of the name here, and what picks the format
        panel.setExtensionHidden(false);
        if let Some(n) = &self.name {
            panel.setNameFieldStringValue(&NSString::from_str(n));
        }
        self.types(panel, true, mtm)
    }

    fn prepare_open(&self, panel: &NSOpenPanel, files: bool, many: bool, mtm: MainThreadMarker) -> Option<Retained<Types>> {
        self.common(panel);
        panel.setCanChooseFiles(files);
        panel.setCanChooseDirectories(!files);
        panel.setCanCreateDirectories(!files);
        panel.setAllowsMultipleSelection(many);
        let t = if files { self.types(panel, false, mtm) } else { None };
        panel.setAccessoryViewDisclosed(true);
        t
    }

    /// The first type applies; more than one get a pop-up. Its target lives as long as the returned value.
    fn types(&self, panel: &NSSavePanel, saving: bool, mtm: MainThreadMarker) -> Option<Retained<Types>> {
        allow(panel, &self.filters, 0, saving);
        if self.filters.len() < 2 {
            return None;
        }
        let t = Types::new(mtm, Choice { panel: panel.retain_self(), filters: self.filters.clone(), saving });
        let popup = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::new(NSPoint::new(74.0, 6.0), NSSize::new(290.0, 26.0)), false);
        for f in &self.filters {
            // through the menu: addItemWithTitle drops an earlier item of the same name
            let item = NSMenuItem::new(mtm);
            item.setTitle(&NSString::from_str(&f.name));
            if let Some(m) = popup.menu() {
                m.addItem(&item);
            }
        }
        popup.selectItemAtIndex(0);
        // SAFETY: `Types` answers `sePick:` and outlives the panel's run
        unsafe {
            popup.setTarget(Some(&t));
            popup.setAction(Some(sel!(sePick:)));
        }
        let label = NSTextField::labelWithString(&NSString::from_str(if saving { "Format:" } else { "Show:" }), mtm);
        label.setAlignment(NSTextAlignment::Right);
        label.setFrame(NSRect::new(NSPoint::new(0.0, 11.0), NSSize::new(68.0, 17.0)));
        let view = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(380.0, 38.0)));
        view.addSubview(&label);
        view.addSubview(&popup);
        panel.setAccessoryView(Some(&view));
        Some(t)
    }
}

fn path_of(u: &NSURL) -> Option<PathBuf> {
    u.path().map(|p| PathBuf::from(p.to_string()))
}

/// What the panel accepts while type `i` is picked. Saving: that type's extension is the one added to a bare
/// name, and any other offered extension the user types is accepted as typed (the caller goes by it).
fn accepted(filters: &[Filter], i: usize, saving: bool) -> Option<Vec<String>> {
    let f = filters.get(i)?;
    if f.any() {
        return None;
    }
    let mut v = f.exts.clone();
    if saving {
        if filters.iter().any(Filter::any) {
            return None;
        }
        for e in filters.iter().flat_map(|f| &f.exts) {
            if !v.contains(e) {
                v.push(e.clone());
            }
        }
    }
    Some(v)
}

#[allow(deprecated)] // allowedContentTypes goes by a type's preferred extension: ".jpg" would become ".jpeg"
fn allow(panel: &NSSavePanel, filters: &[Filter], i: usize, saving: bool) {
    let types = accepted(filters, i, saving).map(|v| v.iter().map(|e| NSString::from_str(e)).collect::<Vec<_>>());
    panel.setAllowedFileTypes(types.map(|t| NSArray::from_retained_slice(&t)).as_deref());
}

/// `name` with the extension of the type just picked in place of its old one (only a known one is replaced:
/// "take.2" keeps its ".2").
fn renamed(name: &str, filters: &[Filter], i: usize) -> String {
    let Some(new) = filters.get(i).filter(|f| !f.any()).and_then(|f| f.exts.first()) else { return name.to_string() };
    let known = |e: &str| filters.iter().flat_map(|f| &f.exts).any(|x| x.eq_ignore_ascii_case(e));
    match name.rsplit_once('.') {
        Some((stem, old)) if known(old) => format!("{stem}.{new}"),
        _ => format!("{name}.{new}"),
    }
}

struct Choice {
    panel: Retained<NSSavePanel>,
    filters: Vec<Filter>,
    saving: bool,
}

define_class!(
    // SAFETY: NSObject has no subclassing rules; no Drop
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SimpleEditorFileTypes"]
    #[ivars = Choice]
    struct Types;

    impl Types {
        #[unsafe(method(sePick:))]
        fn pick(&self, from: &NSPopUpButton) {
            self.choose(from.indexOfSelectedItem().max(0) as usize);
        }
    }
);

impl Types {
    fn new(mtm: MainThreadMarker, c: Choice) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(c);
        // SAFETY: NSObject's init
        unsafe { msg_send![super(this), init] }
    }

    fn choose(&self, i: usize) {
        let c = self.ivars();
        allow(&c.panel, &c.filters, i, c.saving);
        if c.saving {
            let name = renamed(&c.panel.nameFieldStringValue().to_string(), &c.filters, i);
            c.panel.setNameFieldStringValue(&NSString::from_str(&name));
        }
    }
}

trait RetainSelf {
    fn retain_self(&self) -> Retained<NSSavePanel>;
}

impl RetainSelf for NSSavePanel {
    fn retain_self(&self) -> Retained<NSSavePanel> {
        objc2::Message::retain(self)
    }
}

/// Show the panel; true = the user chose. An automation run (`SE_BACKGROUND`) has nobody to ask: cancelled.
fn run(panel: &NSSavePanel, mtm: MainThreadMarker) -> bool {
    if crate::winpos::background() || cfg!(test) {
        return false;
    }
    let app = NSApplication::sharedApplication(mtm);
    let key = app.keyWindow();
    let edit = EditMenu::add(&app, mtm);
    let r = panel.runModal();
    drop(edit);
    if let Some(k) = key {
        k.makeKeyAndOrderFront(None); // the window that asked, not whichever is next
    }
    r == NSModalResponseOK
}

/// `mac::probe`: a save panel with two formats, the second picked - what AppKit then says, and a picture of the
/// pop-up. The panel is never shown.
#[cfg(debug_assertions)]
pub fn check(mtm: MainThreadMarker, picture: &str) -> String {
    let d = FileDialog::new().set_title("Quick export").set_directory("/tmp").set_file_name("clip.mp4");
    let d = d.add_filter("MP4 video", &["mp4"]).add_filter("MOV video", &["mov"]).add_filter("GIF", &["gif"]);
    let panel = NSSavePanel::savePanel(mtm);
    let Some(t) = d.prepare_save(&panel, mtm) else { return "no pop-up".into() };
    let popup = panel.accessoryView().and_then(|v| v.subviews().iter().find_map(|s| s.downcast::<NSPopUpButton>().ok()));
    let Some(popup) = popup else { return "no pop-up".into() };
    popup.selectItemAtIndex(1);
    // SAFETY: the button's own target and action, as a click sends them
    unsafe { popup.sendAction_to(popup.action(), popup.target().as_deref()) };
    if let Some(v) = panel.accessoryView() {
        if let Some(rep) = v.bitmapImageRepForCachingDisplayInRect(v.bounds()) {
            v.cacheDisplayInRect_toBitmapImageRep(v.bounds(), &rep);
            // SAFETY: no properties
            let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &objc2_foundation::NSDictionary::new()) };
            let _ = png.map(|p| std::fs::write(picture, p.to_vec()));
        }
    }
    drop(t);
    #[allow(deprecated)]
    let types: Vec<String> = panel.allowedFileTypes().map(|a| a.iter().map(|s| s.to_string()).collect()).unwrap_or_default();
    format!("{} items, name {:?}, types {types:?}, in {:?}", popup.numberOfItems(), panel.nameFieldStringValue().to_string(), panel.directoryURL().and_then(|u| path_of(&u)))
}

/// An Edit menu for as long as this lives.
struct EditMenu {
    bar: Retained<NSMenu>,
    item: Retained<NSMenuItem>,
}

impl EditMenu {
    fn add(app: &NSApplication, mtm: MainThreadMarker) -> Option<Self> {
        let bar = app.mainMenu()?;
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("Edit"));
        for (title, action, key) in [
            ("Undo", sel!(undo:), "z"),
            ("Redo", sel!(redo:), "Z"),
            ("Cut", sel!(cut:), "x"),
            ("Copy", sel!(copy:), "c"),
            ("Paste", sel!(paste:), "v"),
            ("Select All", sel!(selectAll:), "a"),
        ] {
            // SAFETY: the responder chain's own actions
            let i = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(title), Some(action), &NSString::from_str(key))
            };
            menu.addItem(&i);
        }
        let item = NSMenuItem::new(mtm);
        item.setSubmenu(Some(&menu));
        bar.insertItem_atIndex(&item, 1.min(bar.numberOfItems()));
        Some(Self { bar, item })
    }
}

impl Drop for EditMenu {
    fn drop(&mut self) {
        self.bar.removeItem(&self.item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filters(v: &[(&str, &[&str])]) -> Vec<Filter> {
        v.iter().fold(FileDialog::new(), |d, (n, e)| d.add_filter(*n, e)).filters
    }

    #[test]
    fn all_files_means_no_restriction() {
        let f = filters(&[("Media", &["mp4", "mov"]), ("Project", &["sedit"]), ("All files", &["*"])]);
        assert_eq!(accepted(&f, 0, false), Some(vec!["mp4".into(), "mov".into()]));
        assert_eq!(accepted(&f, 1, false), Some(vec!["sedit".into()]));
        assert_eq!(accepted(&f, 2, false), None);
        assert_eq!(accepted(&filters(&[("Theme", &["xml", "*"])]), 0, false), None, "a * among others counts");
        assert_eq!(accepted(&[], 0, false), None);
    }

    #[test]
    fn the_picked_format_is_the_default_and_a_typed_one_is_taken() {
        let f = filters(&[("MP4", &["mp4"]), ("MOV", &["mov"]), ("GIF", &["gif"])]);
        assert_eq!(accepted(&f, 1, true).unwrap(), ["mov", "mp4", "gif"], "AppKit adds the first to a bare name");
        let any = filters(&[("MP4", &["mp4"]), ("Any (by extension)", &["*"])]);
        assert_eq!(accepted(&any, 0, true), None, "any extension may be typed");
    }

    #[test]
    fn picking_a_format_renames_the_file() {
        let f = filters(&[("MP4", &["mp4"]), ("MOV", &["mov"]), ("Any", &["*"])]);
        assert_eq!(renamed("clip.mp4", &f, 1), "clip.mov");
        assert_eq!(renamed("clip.MP4", &f, 1), "clip.mov");
        assert_eq!(renamed("take.2", &f, 1), "take.2.mov");
        assert_eq!(renamed("clip", &f, 0), "clip.mp4");
        assert_eq!(renamed("clip.mp4", &f, 2), "clip.mp4", "any: as it is");
    }
}
