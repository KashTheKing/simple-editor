//! The app as macOS sees it: quitting, documents from Finder, the menu bar, the Dock.
//!
//! winit owns the `NSApplicationDelegate` (it panics when another one is set) and answers only "launched" and
//! "terminating", so the rest is added to its class, before the launch: `applicationShouldTerminate:` (⌘Q, Dock
//! ▸ Quit, log-out go through the same close as the red button, unsaved prompt and all),
//! `application:openURLs:` (double-click, Open With, a drop on the Dock icon) and the Dock menu.
//!
//! What they ask for waits in a queue the running window empties once a frame (`take`): the editor in
//! `ui::app::mac_ctl`, the player in `player::mac`.
//!
//! Which app gets a document (`plans/mac-port`): a media file always gets a player process of its own, as on
//! Windows; anything else opens in the running editor. macOS hands a document to any one running copy of the
//! app, so a player that gets a project passes it to the editor (`hand_to_editor`), or starts one.

use super::window;
use crate::settings::Settings;
use eframe::egui;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, NSObject, NSObjectProtocol, Sel};
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// What macOS, or the native menu, asked of the app.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Documents, in Finder's order.
    Open(Vec<PathBuf>),
    /// ⌘W with the main window in front.
    CloseFront,
    Menu(MenuItem),
}

/// The native menu's items that are the app's own business.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(isize)]
pub enum MenuItem {
    Settings = 1,
    Shortcuts,
    WhatsNew,
}

/// A quit macOS is waiting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Quit {
    None,
    /// Log-out, restart, shut-down: macOS holds everything until it gets a yes or a no.
    Held,
}

thread_local! {
    static CTX: RefCell<Option<egui::Context>> = const { RefCell::new(None) };
    static QUEUE: RefCell<Vec<Request>> = const { RefCell::new(Vec::new()) };
    static QUIT: Cell<Quit> = const { Cell::new(Quit::None) };
    /// The editor is what runs here (the player has no Settings).
    static EDITOR: Cell<bool> = const { Cell::new(false) };
    static TARGET: RefCell<Option<Retained<Target>>> = const { RefCell::new(None) };
    static ACTIVITY: RefCell<Option<Retained<objc2::runtime::ProtocolObject<dyn NSObjectProtocol>>>> = const { RefCell::new(None) };
}

fn push(r: Request) {
    QUEUE.with(|q| q.borrow_mut().push(r));
    wake();
}

fn wake() {
    CTX.with(|c| {
        if let Some(c) = &*c.borrow() {
            c.request_repaint_of(egui::ViewportId::ROOT);
        }
    });
}

/// What was asked since the last call.
pub fn take() -> Vec<Request> {
    QUEUE.with(|q| std::mem::take(&mut *q.borrow_mut()))
}

/// Asked again in the next frame, before anything newer.
pub fn put_back(mut requests: Vec<Request>) {
    QUEUE.with(|q| {
        requests.append(&mut q.borrow_mut());
        *q.borrow_mut() = requests;
    });
    wake();
}

// ---- start ----

/// Before the event loop: be there when AppKit is about to finish launching - winit's delegate is in place by
/// then, and the document that launched the app has not been handed over yet.
pub fn install() {
    if MainThreadMarker::new().is_none() {
        return;
    }
    thread_local!(static DONE: Cell<bool> = const { Cell::new(false) });
    if DONE.with(|d| d.replace(true)) {
        return;
    }
    let ready = block2::RcBlock::new(|_: std::ptr::NonNull<NSNotification>| {
        if let Some(mtm) = MainThreadMarker::new() {
            extend_delegate(mtm);
            menu_bar(mtm);
        }
    });
    // SAFETY: AppKit posts it on the main thread (queue None = where it is posted); the observer lives on
    unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSApplicationWillFinishLaunchingNotification),
            None,
            None,
            &ready,
        );
    }
}

/// In the first frame, when the window exists but nothing of it is on screen: winit's window classes, and the
/// context to wake. Later calls do nothing.
pub fn attach(ctx: &egui::Context) {
    if CTX.with(|c| c.borrow().is_some()) {
        return;
    }
    CTX.with(|c| *c.borrow_mut() = Some(ctx.clone()));
    window::install();
    ctx.add_plugin(window::State);
    if let Some(mtm) = MainThreadMarker::new() {
        super::dock_icon::set_unbundled(mtm);
    }
}

fn extend_delegate(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    let Some(class) = AnyClass::get(c"WinitApplicationDelegate") else { return };
    type Obj = AnyObject;
    let should: extern "C-unwind" fn(&Obj, Sel, &NSApplication) -> NSApplicationTerminateReply = should_terminate;
    let open: extern "C-unwind" fn(&Obj, Sel, &NSApplication, &NSArray<NSURL>) = open_urls;
    let dock: extern "C-unwind" fn(&Obj, Sel, &NSApplication) -> *mut NSMenu = dock_menu;
    let secure: extern "C-unwind" fn(&Obj, Sel, &NSApplication) -> objc2::runtime::Bool = secure_state;
    // SAFETY: each has the signature NSApplicationDelegate documents for its selector
    unsafe {
        window::set_method(class, sel!(applicationShouldTerminate:), std::mem::transmute::<_, Imp>(should), c"Q@:@");
        window::set_method(class, sel!(application:openURLs:), std::mem::transmute::<_, Imp>(open), c"v@:@@");
        window::set_method(class, sel!(applicationDockMenu:), std::mem::transmute::<_, Imp>(dock), c"@@:@");
        window::set_method(class, sel!(applicationSupportsSecureRestorableState:), std::mem::transmute::<_, Imp>(secure), c"B@:@");
    }
    // AppKit looks up what a delegate answers when it is set: set the same one again
    if let Some(d) = app.delegate() {
        app.setDelegate(None);
        app.setDelegate(Some(&d));
    }
}

extern "C-unwind" fn secure_state(_: &AnyObject, _: Sel, _: &NSApplication) -> objc2::runtime::Bool {
    objc2::runtime::Bool::YES
}

/// Run `f`; a panic in it must not unwind into AppKit.
fn guard<R>(or: R, f: impl FnOnce() -> R) -> R {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(or)
}

// ---- quit ----

extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: &NSApplication) -> NSApplicationTerminateReply {
    guard(NSApplicationTerminateReply::TerminateNow, || {
        let Some(ctx) = CTX.with(|c| c.borrow().clone()) else { return NSApplicationTerminateReply::TerminateNow };
        // the same request the red button makes: prompt, recorder, export, settings, clean_exit
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
        wake();
        if quit_reason().is_some_and(session_ends) {
            QUIT.with(|q| q.set(Quit::Held));
            NSApplicationTerminateReply::TerminateLater
        } else {
            NSApplicationTerminateReply::TerminateCancel // the window closes by itself once it may, and ends the run
        }
    })
}

/// Why the system quits us (`kAEQuitReason` of the quit event), None for a plain Quit.
fn quit_reason() -> Option<u32> {
    let e = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent()?;
    // SAFETY: takes a four-char code, returns a descriptor or nil (objc2-foundation leaves it out)
    let why: Option<Retained<NSAppleEventDescriptor>> = unsafe { msg_send![&e, attributeDescriptorForKeyword: four(b"why?")] };
    Some(why?.enumCodeValue()).filter(|c| *c != 0)
}

const fn four(c: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*c)
}

/// Log out (asked or not), restart, shut down.
fn session_ends(reason: u32) -> bool {
    [b"logo", b"rlgo", b"rrst", b"rsdn"].iter().any(|r| four(r) == reason)
}

pub fn quit_held() -> bool {
    QUIT.with(|q| q.get()) == Quit::Held
}

/// Answer a held quit: the window closes (true), or the user kept it open (false: the log-out stops).
pub fn answer_quit(yes: bool) {
    if !quit_held() {
        return;
    }
    QUIT.with(|q| q.set(Quit::None));
    later(move |mtm| NSApplication::sharedApplication(mtm).replyToApplicationShouldTerminate(yes));
}

/// Run `f` on the main run loop, after what runs there now (a frame inside winit's handler). Not through the main
/// dispatch queue: that stands still while one of its own blocks waits, and a held quit waits in a loop.
pub fn later(f: impl FnOnce(MainThreadMarker) + 'static) {
    let f = Cell::new(Some(f));
    let block = block2::RcBlock::new(move || {
        if let (Some(mtm), Some(f)) = (MainThreadMarker::new(), f.take()) {
            guard((), || f(mtm));
        }
    });
    // SAFETY: AppKit's constants; the block runs on this same (main) thread
    unsafe {
        let modes = NSArray::from_slice(&[NSRunLoopCommonModes, NSModalPanelRunLoopMode]);
        NSRunLoop::mainRunLoop().performInModes_block(&modes, &block);
    }
}

// ---- documents ----

extern "C-unwind" fn open_urls(_: &AnyObject, _: Sel, _: &NSApplication, urls: &NSArray<NSURL>) {
    guard((), || {
        let files: Vec<PathBuf> =
            urls.iter().filter(|u| u.isFileURL()).filter_map(|u| u.path()).map(|p| PathBuf::from(p.to_string())).collect();
        if !files.is_empty() {
            push(Request::Open(files));
        }
    });
}

/// What opening `files` comes down to: each media file a player of its own; the first project in the editor and
/// any other in an editor of its own; pictures, folders, templates and the like into the editor too.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub players: Vec<PathBuf>,
    /// One project, or any number of other files.
    pub editor: Vec<PathBuf>,
    pub more_editors: Vec<PathBuf>,
}

/// Windows Explorer stops at 15 too.
const MOST: usize = 15;

fn is_project(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("sedit"))
}

pub fn plan(files: Vec<PathBuf>) -> Plan {
    let mut p = Plan::default();
    let (projects, mut files): (Vec<_>, Vec<_>) = files.into_iter().partition(|f| is_project(f));
    let mut projects = projects.into_iter().take(MOST);
    p.editor.extend(projects.next());
    p.more_editors.extend(projects);
    p.players = files.extract_if(.., |f| crate::player::folder::is_playable(f)).take(MOST).collect();
    files.retain(|f| !crate::player::folder::is_playable(f));
    if p.editor.is_empty() {
        p.editor = files;
    } else {
        p.more_editors.extend(files); // not into the project that is about to be replaced
    }
    p
}

/// The document this launch is for: Finder's arrives before the window does. The rest of a selection goes on
/// as if the app were running. Call once, from the app creator.
pub fn launch_document() -> Option<PathBuf> {
    let mut first = None;
    QUEUE.with(|q| {
        for r in q.borrow_mut().iter_mut() {
            if let Request::Open(files) = r {
                // a project wins: the editor is the one app there is one of
                let i = files.iter().position(|f| !crate::player::folder::is_playable(f)).unwrap_or(0);
                if first.is_none() && !files.is_empty() {
                    first = Some(files.remove(i));
                }
            }
        }
        q.borrow_mut().retain(|r| !matches!(r, Request::Open(f) if f.is_empty()));
    });
    first
}

/// Another copy of the app, with `args`: a player for a file, an editor for a project or for nothing.
pub fn spawn(args: &[OsString]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if let Some(bundle) = bundle_of(&exe) {
        let config = NSWorkspaceOpenConfiguration::configuration();
        config.setCreatesNewApplicationInstance(true);
        config.setActivates(!crate::winpos::background());
        config.setAddsToRecentItems(false);
        let args: Vec<_> = args.iter().map(|a| NSString::from_str(&a.to_string_lossy())).collect();
        config.setArguments(&NSArray::from_retained_slice(&args));
        // Launch Services starts it with its own environment: ours goes along (a test profile, SE_BACKGROUND)
        let ours = |k: &str| (k.starts_with("SE_") && k != "SE_MAC_PROBE") || matches!(k, "APPDATA" | "LOCALAPPDATA");
        let mut env: Vec<_> = std::env::vars().filter(|(k, _)| ours(k)).collect();
        env.extend(std::env::var("SE_MAC_PROBE_NEXT").map(|v| ("SE_MAC_PROBE".into(), v))); // (`mac::probe`)
        let (keys, values): (Vec<_>, Vec<_>) = env.iter().map(|(k, v)| (NSString::from_str(k), NSString::from_str(v))).unzip();
        let keys: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
        config.setEnvironment(&NSDictionary::from_retained_objects(&keys, &values));
        let url = NSURL::fileURLWithPath(&NSString::from_str(&bundle.to_string_lossy()));
        NSWorkspace::sharedWorkspace().openApplicationAtURL_configuration_completionHandler(&url, &config, None);
        return Ok(());
    }
    let next = std::env::var("SE_MAC_PROBE_NEXT").unwrap_or_default(); // (`mac::probe`)
    let mut c = std::process::Command::new(exe)
        .args(args)
        .env("SE_MAC_PROBE", next)
        .stdin(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    std::thread::spawn(move || c.wait()); // reaped when it ends
    Ok(())
}

/// The `.app` an executable sits in (`X.app/Contents/MacOS/x`).
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let app = exe.parent()?.parent()?.parent()?;
    app.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")).then(|| app.to_path_buf())
}

// ---- one editor to open projects in ----

/// The editor's note: its process id, in a file it holds locked for as long as it runs.
fn note() -> PathBuf {
    Settings::dir().join("editor.pid")
}

fn lock(f: &std::fs::File) -> bool {
    use std::os::fd::AsRawFd;
    // SAFETY: a live descriptor
    unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

/// This process is an editor now: it takes the projects other copies are given. The first one that runs keeps
/// that; when it ends, the lock goes with it.
pub fn be_the_editor() {
    if EDITOR.with(|e| e.replace(true)) {
        return;
    }
    listen();
    hold_note(&note());
}

fn hold_note(path: &Path) -> bool {
    use std::io::Write;
    thread_local!(static HELD: RefCell<Option<std::fs::File>> = const { RefCell::new(None) });
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let Ok(mut f) = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(path) else { return false };
    if !lock(&f) {
        return false;
    }
    let _ = f.set_len(0);
    let _ = write!(f, "{}", std::process::id());
    HELD.with(|h| *h.borrow_mut() = Some(f));
    true
}

/// The editor that runs, if one does.
fn running_editor(note: &Path) -> Option<u32> {
    let f = std::fs::OpenOptions::new().read(true).write(true).open(note).ok()?;
    if lock(&f) {
        return None; // nobody holds it: that editor has ended
    }
    std::fs::read_to_string(note).ok()?.trim().parse().ok()
}

fn mailbox(pid: u32) -> Retained<NSString> {
    NSString::from_str(&format!("com.kashtheking.simple-editor.open.{pid}"))
}

/// Projects other copies pass on arrive as a notification addressed to this process.
fn listen() {
    let got = block2::RcBlock::new(|n: std::ptr::NonNull<NSNotification>| {
        guard((), || {
            // SAFETY: a live notification, for the call
            let path = unsafe { n.as_ref() }.object().and_then(|o| o.downcast::<NSString>().ok());
            if let Some(p) = path.map(|p| PathBuf::from(p.to_string())).filter(|p| p.exists()) {
                push(Request::Open(vec![p]));
            }
        });
    });
    // SAFETY: delivered on the main thread, where it is registered; the observer lives on
    unsafe {
        NSDistributedNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(&mailbox(std::process::id())),
            None,
            None,
            &got,
        );
    }
}

/// Open `path` in the editor that runs, else start one with it.
pub fn hand_to_editor(path: &Path) -> Result<(), String> {
    let Some(pid) = running_editor(&note()) else { return spawn(&[path.into()]) };
    let text = NSString::from_str(&path.to_string_lossy());
    // SAFETY: a string object and no userInfo are property list types, as a distributed notification needs
    unsafe {
        NSDistributedNotificationCenter::defaultCenter().postNotificationName_object_userInfo_deliverImmediately(&mailbox(pid), Some(&text), None, true);
    }
    if !crate::winpos::background() {
        if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid as i32) {
            app.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
        }
    }
    Ok(())
}

/// To the front, out of the Dock if it was minimised: a document was opened in us, or we have a question.
pub fn show(w: &NSWindow) {
    if crate::winpos::background() {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    if app.isHidden() {
        app.unhide(None);
    }
    if w.isMiniaturized() {
        w.deminiaturize(None);
    }
    #[allow(deprecated)] // `activate` (macOS 14) asks the front app first; a document was just opened in us
    app.activateIgnoringOtherApps(true);
    w.makeKeyAndOrderFront(None);
}

/// Apple menu and Dock ▸ Recent Items.
pub fn note_recent(path: &Path) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    NSDocumentController::sharedDocumentController(mtm).noteNewRecentDocumentURL(&url);
}

/// While `on` (an export, a recording): no idle sleep, and no App Nap when the windows are covered.
pub fn busy(on: bool) {
    ACTIVITY.with(|a| {
        let mut a = a.borrow_mut();
        if on == a.is_some() {
            return;
        }
        let p = NSProcessInfo::processInfo();
        if let Some(old) = a.take() {
            // SAFETY: the token this began, ended once
            unsafe { p.endActivity(&old) };
        }
        if on {
            *a = Some(p.beginActivityWithOptions_reason(NSActivityOptions::UserInitiated, &NSString::from_str("Exporting or recording")));
        }
    });
}

// ---- the menu bar and the Dock ----

define_class!(
    // SAFETY: NSObject has no subclassing rules; no Drop
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SimpleEditorMenuTarget"]
    struct Target;

    impl Target {
        #[unsafe(method(seCloseFront:))]
        fn close_front(&self, _: Option<&AnyObject>) {
            guard((), || close_front(self.mtm()));
        }

        #[unsafe(method(seMenu:))]
        fn menu(&self, item: &NSMenuItem) {
            let all = [MenuItem::Settings, MenuItem::Shortcuts, MenuItem::WhatsNew];
            if let Some(m) = all.into_iter().find(|m| *m as isize == item.tag()) {
                guard((), || push(Request::Menu(m)));
            }
        }

        #[unsafe(method(seAbout:))]
        fn about(&self, _: Option<&AnyObject>) {
            guard((), || about(self.mtm()));
        }

        #[unsafe(method(seNewWindow:))]
        fn new_window(&self, _: Option<&AnyObject>) {
            guard((), || {
                if let Err(e) = spawn(&[]) {
                    eprintln!("new window: {e}");
                }
            });
        }

        #[unsafe(method(seOpenURL:))]
        fn open_url(&self, item: &NSMenuItem) {
            guard((), || {
                if let Some(u) = item.representedObject().and_then(|o| o.downcast::<NSString>().ok()) {
                    crate::engine::browsers::open_url(&u.to_string());
                }
            });
        }

        // the player has no settings or shortcut sheet of its own
        #[unsafe(method(validateMenuItem:))]
        fn validate(&self, item: &NSMenuItem) -> bool {
            item.action() != Some(sel!(seMenu:)) || EDITOR.with(|e| e.get())
        }
    }
);

fn target(mtm: MainThreadMarker) -> Retained<Target> {
    TARGET.with(|t| {
        t.borrow_mut()
            .get_or_insert_with(|| {
                let this = Target::alloc(mtm).set_ivars(());
                // SAFETY: NSObject's init
                unsafe { msg_send![super(this), init] }
            })
            .clone()
    })
}

/// ⌘W: the window in front. A popped-out one, a player or a dialog closes; the editor's own window hands it to
/// the editor (its tab, a panel).
fn close_front(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    let Some(key) = app.keyWindow().or_else(|| app.mainWindow()).or_else(main_window) else { return };
    if EDITOR.with(|e| e.get()) && main_window().is_some_and(|m| m == key) {
        push(Request::CloseFront);
    } else {
        key.performClose(None);
    }
}

thread_local!(static MAIN: Cell<isize> = const { Cell::new(0) });

/// The window the editor / player itself draws in.
pub fn set_main_window(w: &NSWindow) {
    MAIN.with(|m| m.set(w.windowNumber()));
    // eframe names the app menu after the window in its first frames: the player's would be "holiday"
    thread_local!(static FRAMES: Cell<u8> = const { Cell::new(0) });
    if FRAMES.with(|f| f.replace(f.get().saturating_add(1))) < 10 {
        let menu = NSApplication::sharedApplication(w.mtm()).mainMenu().and_then(|m| m.itemAtIndex(0)).and_then(|i| i.submenu());
        if let Some(m) = menu {
            m.setTitle(&NSString::from_str("Simple Editor"));
        }
    }
}

pub fn main_window() -> Option<Retained<NSWindow>> {
    NSApplication::sharedApplication(MainThreadMarker::new()?).windowWithWindowNumber(MAIN.with(|m| m.get()))
}

fn about(mtm: MainThreadMarker) {
    let s = NSString::from_str;
    let (name, version, none) = (s("Simple Editor"), s(env!("CARGO_PKG_VERSION")), s(""));
    // SAFETY: the option keys are constants and each value has the type its key documents
    unsafe {
        let keys = [NSAboutPanelOptionApplicationName, NSAboutPanelOptionApplicationVersion, NSAboutPanelOptionVersion];
        let values: [Retained<AnyObject>; 3] = [name.into(), version.into(), none.into()];
        let options = NSDictionary::from_retained_objects(&keys, &values);
        NSApplication::sharedApplication(mtm).orderFrontStandardAboutPanelWithOptions(&options);
    }
}

/// App, Window and Help. The editor's own menu row has the rest: a native item with ⌘C, ⌘V, ⌘Z... would take
/// the key before the app sees it.
fn menu_bar(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    let t = target(mtm);
    let bar = NSMenu::new(mtm);
    let (none, command) = (NSEventModifierFlags::empty(), NSEventModifierFlags::Command);
    let add = |menu: &NSMenu, title: &str, action: Sel, key: &str, mods: NSEventModifierFlags, own: bool| {
        // SAFETY: the action is AppKit's own or one of `Target`'s
        let i = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(title), Some(action), &NSString::from_str(key))
        };
        i.setKeyEquivalentModifierMask(mods);
        if own {
            // SAFETY: the target outlives the menu (`TARGET`)
            unsafe { i.setTarget(Some(&t)) };
        }
        menu.addItem(&i);
        i
    };
    let line = |menu: &NSMenu| menu.addItem(&NSMenuItem::separatorItem(mtm));
    let sub = |title: &str| {
        let (item, menu) = (NSMenuItem::new(mtm), NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title)));
        item.setSubmenu(Some(&menu));
        bar.addItem(&item);
        menu
    };

    let m = sub("Simple Editor");
    add(&m, "About Simple Editor", sel!(seAbout:), "", none, true);
    line(&m);
    add(&m, "Settings\u{2026}", sel!(seMenu:), ",", command, true).setTag(MenuItem::Settings as isize);
    line(&m);
    let services = NSMenu::new(mtm);
    let item = NSMenuItem::new(mtm);
    item.setTitle(&NSString::from_str("Services"));
    item.setSubmenu(Some(&services));
    m.addItem(&item);
    line(&m);
    add(&m, "Hide Simple Editor", sel!(hide:), "h", command, false);
    add(&m, "Hide Others", sel!(hideOtherApplications:), "h", command | NSEventModifierFlags::Option, false);
    add(&m, "Show All", sel!(unhideAllApplications:), "", none, false);
    line(&m);
    add(&m, "Quit Simple Editor", sel!(terminate:), "q", command, false);

    let w = sub("Window");
    add(&w, "New Window", sel!(seNewWindow:), "", none, true);
    add(&w, "Close", sel!(seCloseFront:), "w", command, true);
    line(&w);
    add(&w, "Minimize", sel!(performMiniaturize:), "m", command, false);
    add(&w, "Zoom", sel!(performZoom:), "", none, false);
    // no key here: ⌃⌘F is the app's own full screen, the picture alone (F11)
    add(&w, "Enter Full Screen", sel!(toggleFullScreen:), "", none, false);
    line(&w);
    add(&w, "Bring All to Front", sel!(arrangeInFront:), "", none, false);

    let h = sub("Help");
    let link = |title: &str, url: &str| {
        let i = add(&h, title, sel!(seOpenURL:), "", none, true);
        // SAFETY: any object may be represented
        unsafe { i.setRepresentedObject(Some(&NSString::from_str(url))) };
    };
    link("Tutorial & Docs", crate::ui::app::mac_ctl::docs_url());
    add(&h, "Keyboard Shortcuts", sel!(seMenu:), "", none, true).setTag(MenuItem::Shortcuts as isize);
    add(&h, "What\u{2019}s New", sel!(seMenu:), "", none, true).setTag(MenuItem::WhatsNew as isize);
    line(&h);
    link("Report a Bug\u{2026}", &crate::ui::app::mac_ctl::bug_report_url());

    app.setMainMenu(Some(&bar));
    app.setServicesMenu(Some(&services));
    app.setWindowsMenu(Some(&w));
    app.setHelpMenu(Some(&h));
}

/// The Dock icon's menu: a second editor beside this one (macOS adds the open windows and recent projects).
extern "C-unwind" fn dock_menu(_: &AnyObject, _: Sel, _: &NSApplication) -> *mut NSMenu {
    guard(std::ptr::null_mut(), || {
        let Some(mtm) = MainThreadMarker::new() else { return std::ptr::null_mut() };
        let menu = NSMenu::new(mtm);
        // SAFETY: the action is `Target`'s, which outlives the menu
        unsafe {
            let i = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str("New Window"),
                Some(sel!(seNewWindow:)),
                &NSString::from_str(""),
            );
            i.setTarget(Some(&target(mtm)));
            menu.addItem(&i);
        }
        Retained::autorelease_ptr(menu)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(v: &[&str]) -> Vec<PathBuf> {
        v.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn media_gets_players_and_a_project_the_editor() {
        let p = plan(paths(&["/a.mp4", "/b.sedit", "/c.wav", "/d.sedit"]));
        assert_eq!(p, Plan { players: paths(&["/a.mp4", "/c.wav"]), editor: paths(&["/b.sedit"]), more_editors: paths(&["/d.sedit"]) });
        let p = plan(paths(&["/a.png", "/b.jpg", "/c.mov"]));
        assert_eq!((p.editor, p.players), (paths(&["/a.png", "/b.jpg"]), paths(&["/c.mov"])), "a picture is not played");
        assert_eq!(plan((0..40).map(|i| format!("/{i}.mov").into()).collect()).players.len(), MOST);
    }

    #[test]
    fn the_launch_document_decides_and_the_rest_waits() {
        QUEUE.with(|q| *q.borrow_mut() = vec![Request::Open(paths(&["/a.mp4", "/b.sedit"]))]);
        assert_eq!(launch_document(), Some("/b.sedit".into()), "a project makes it the editor");
        assert_eq!(take(), [Request::Open(paths(&["/a.mp4"]))]);
        QUEUE.with(|q| *q.borrow_mut() = vec![Request::Open(paths(&["/a.mp4"]))]);
        assert_eq!(launch_document(), Some("/a.mp4".into()));
        assert!(take().is_empty());
        assert_eq!(launch_document(), None, "opened by itself");
    }

    #[test]
    fn log_out_is_told_from_quit() {
        assert!(session_ends(four(b"rlgo")) && session_ends(four(b"rsdn")) && session_ends(four(b"rrst")));
        assert!(!session_ends(four(b"quia")), "Quit All");
    }

    #[test]
    fn an_exe_knows_its_bundle() {
        assert_eq!(bundle_of(Path::new("/A/Simple Editor.app/Contents/MacOS/simple-editor")), Some("/A/Simple Editor.app".into()));
        assert_eq!(bundle_of(Path::new("/p/target/debug/simple-editor")), None);
    }

    /// The first editor holds the note; a second one leaves it alone, and once it ends nobody answers.
    #[test]
    fn one_editor_answers_for_all() {
        let p = std::env::temp_dir().join(format!("se-editor-pid-{}", std::process::id()));
        assert_eq!(running_editor(&p), None);
        assert!(hold_note(&p));
        assert_eq!(running_editor(&p), Some(std::process::id()));
        assert!(!lock(&std::fs::File::open(&p).unwrap()), "taken");
        std::fs::write(&p, "1").unwrap(); // (a thread-local file handle: another thread's would still hold it)
        assert_eq!(running_editor(&p), Some(1));
        let _ = std::fs::remove_file(&p);
    }
}
