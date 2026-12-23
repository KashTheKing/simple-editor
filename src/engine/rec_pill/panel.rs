//! `rec_pill`'s macOS half: the same pill and hotkey, as AppKit wants them - on the main thread, inside the app's own
//! event loop, which keeps running while the windows are in the Dock.
//!
//! * The pill is a non-activating panel above everything, on every Space and over full-screen apps: a click on it
//!   never takes the keyboard from the app being recorded. It is left out of the capture (`capturekit::keep_out`).
//! * The hotkey is Carbon's `RegisterEventHotKey`: the one global shortcut that needs no permission.
//! * Beyond Windows: Pause / Resume, and the pill goes away by itself when the recording ended from outside (the
//!   user stopped the sharing in the menu bar).

use super::{hide_windows, restore_windows, Hotkey};
use crate::engine::export::Progress;
use crate::engine::rec_pause::Pauses;
use crate::mac::capturekit::keep_out;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, Sel};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{ns_string, NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSize, NSString, NSTimer};
use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::c_void;
use std::sync::Arc;
use std::time::Instant;

const W: f64 = 294.0;
const H: f64 = 44.0;

/// What a press needs: the pill's buttons, its timer and the hotkey all end up here.
pub struct State {
    stop: Cell<bool>,
    wake: Box<dyn Fn() + Send>,
    hidden: Vec<isize>,
    start: Instant,
    /// The running recording's, once it runs (`Pill::attach`).
    recording: RefCell<Option<(Arc<Pauses>, Arc<Progress>)>>,
    label: OnceCell<Retained<NSTextField>>,
    pause: OnceCell<Retained<NSButton>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; main-thread only, no Drop
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SimpleEditorPillTarget"]
    #[ivars = State]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(stop:))]
        fn stop(&self, _from: Option<&AnyObject>) {
            self.press();
        }
        #[unsafe(method(pause:))]
        fn pause(&self, _from: Option<&AnyObject>) {
            if let Some((p, _)) = &*self.ivars().recording.borrow() {
                p.set(!p.paused());
            }
            self.show();
            (self.ivars().wake)();
        }
        #[unsafe(method(tick:))]
        fn tick(&self, _timer: Option<&AnyObject>) {
            let ended = self.ivars().recording.borrow().as_ref().is_some_and(|(_, p)| p.is_done());
            if ended {
                self.press(); // the windows come back and the app takes the file in
            }
            self.show();
        }
    }
);

impl Target {
    fn press(&self) {
        let st = self.ivars();
        if !st.stop.replace(true) {
            restore_windows(&st.hidden);
            (st.wake)();
        }
    }
    /// The timer's text and the Pause button's name.
    fn show(&self) {
        let st = self.ivars();
        let rec = st.recording.borrow();
        let paused = rec.as_ref().is_some_and(|(p, _)| p.paused());
        let out = rec.as_ref().map(|(p, _)| p.total()).unwrap_or_default();
        let s = st.start.elapsed().saturating_sub(out).as_secs();
        if let Some(l) = st.label.get() {
            l.setStringValue(&NSString::from_str(&format!("{} {}:{:02}", if paused { "PAUSED" } else { "REC" }, s / 60, s % 60)));
        }
        if let Some(b) = st.pause.get() {
            b.setEnabled(rec.is_some());
            b.setTitle(if paused { ns_string!("Resume") } else { ns_string!("Pause") });
        }
    }
}

define_class!(
    // SAFETY: NSButton may be subclassed; nothing but one override
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[name = "SimpleEditorPillButton"]
    struct PillButton;

    unsafe impl NSObjectProtocol for PillButton {}

    impl PillButton {
        /// The panel is never the key window: without this the first click would only "touch" it.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _e: Option<&NSEvent>) -> bool {
            true
        }
    }
);

/// The running pill / hotkey. Dropping it restores whatever it hid.
pub struct Pill {
    target: Option<Retained<Target>>,
    panel: Option<Retained<NSPanel>>,
    timer: Option<Retained<NSTimer>>,
    hotkey: Option<Registered>,
    hidden: Vec<isize>,
    /// Why the hotkey couldn't be registered (another app owns it), if so.
    pub hotkey_error: Option<String>,
}

impl Pill {
    /// `hide`: our windows to minimise and keep out of the capture (empty = only the hotkey, no pill).
    pub fn start(wake: impl Fn() + Send + 'static, hotkey: Option<Hotkey>, hide: Vec<isize>) -> Pill {
        if !hide.is_empty() {
            hide_windows(&hide);
        }
        let mut pill = Pill { target: None, panel: None, timer: None, hotkey: None, hidden: hide.clone(), hotkey_error: None };
        let Some(mtm) = MainThreadMarker::new() else {
            pill.hotkey_error = hotkey.map(|_| "The stop hotkey isn't available here.".to_string());
            return pill;
        };
        let target = Target::alloc(mtm).set_ivars(State {
            stop: Cell::new(false),
            wake: Box::new(wake),
            hidden: hide,
            start: Instant::now(),
            recording: RefCell::new(None),
            label: OnceCell::new(),
            pause: OnceCell::new(),
        });
        // SAFETY: NSObject's init
        let target: Retained<Target> = unsafe { msg_send![super(target), init] };
        if !pill.hidden.is_empty() {
            let panel = panel(mtm, &target);
            keep_out(panel.windowNumber(), true);
            // an automation run never covers the user's windows
            if !crate::winpos::background() {
                panel.orderFrontRegardless();
            }
            pill.panel = Some(panel);
        }
        target.show();
        // SAFETY: the timer is invalidated before the target goes (Drop)
        pill.timer = Some(unsafe {
            let t = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(0.5, &target, sel!(tick:), None, true);
            NSRunLoop::mainRunLoop().addTimer_forMode(&t, NSRunLoopCommonModes); // also while a menu is open
            t
        });
        if let Some(k) = hotkey {
            match Registered::new(k, &target) {
                Ok(r) => pill.hotkey = Some(r),
                Err(e) => pill.hotkey_error = Some(e),
            }
        }
        pill.target = Some(target);
        pill
    }

    /// The recording this pill is for: what Pause pauses, and what ends the pill when it ends by itself.
    pub fn attach(&self, c: &crate::engine::capture::Capture) {
        if let (Some(t), Some(p)) = (&self.target, c.pauses()) {
            *t.ivars().recording.borrow_mut() = Some((p, c.progress()));
            t.show();
        }
    }

    /// The pill's Stop or the hotkey was pressed.
    pub fn stop_requested(&self) -> bool {
        self.target.as_ref().is_some_and(|t| t.ivars().stop.get())
    }
}

impl Drop for Pill {
    fn drop(&mut self) {
        self.hotkey = None;
        if let Some(t) = self.timer.take() {
            t.invalidate();
        }
        if let Some(p) = self.panel.take() {
            keep_out(p.windowNumber(), false);
            p.close();
        }
        restore_windows(&self.hidden);
    }
}

fn panel(mtm: MainThreadMarker, target: &Target) -> Retained<NSPanel> {
    let screen = NSScreen::mainScreen(mtm).map(|s| s.visibleFrame()).unwrap_or(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1440.0, 900.0)));
    let at = NSRect::new(
        NSPoint::new((screen.origin.x + (screen.size.width - W) / 2.0).round(), screen.origin.y + screen.size.height - H - 8.0),
        NSSize::new(W, H),
    );
    let p = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        at,
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    // SAFETY: plain setters; we hold the panel, so closing it must not release it once more
    unsafe { p.setReleasedWhenClosed(false) };
    p.setTitle(ns_string!("Simple Editor recording"));
    p.setLevel(NSStatusWindowLevel);
    p.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    p.setHidesOnDeactivate(false);
    p.setSharingType(NSWindowSharingType::None);
    p.setMovableByWindowBackground(true);
    p.setOpaque(false);
    p.setBackgroundColor(Some(&NSColor::clearColor()));
    p.setHasShadow(true);
    // SAFETY: a constant AppKit exports
    p.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
    // plain dark, not glass: it has to read on whatever is being recorded
    let back = NSBox::initWithFrame(NSBox::alloc(mtm), NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(W, H)));
    back.setBoxType(NSBoxType::Custom);
    back.setTitlePosition(NSTitlePosition::NoTitle);
    back.setContentViewMargins(NSSize::new(0.0, 0.0));
    back.setCornerRadius(H / 2.0);
    back.setFillColor(&NSColor::colorWithSRGBRed_green_blue_alpha(0.12, 0.12, 0.13, 0.97));
    back.setBorderColor(&NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 0.18));
    let dot = NSTextField::labelWithString(ns_string!("●"), mtm);
    dot.setTextColor(Some(&NSColor::systemRedColor()));
    dot.setFrame(NSRect::new(NSPoint::new(16.0, (H - 17.0) / 2.0), NSSize::new(16.0, 17.0)));
    let label = NSTextField::labelWithString(ns_string!(""), mtm);
    label.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(13.0, unsafe { NSFontWeightMedium })));
    label.setTextColor(Some(&NSColor::whiteColor()));
    label.setFrame(NSRect::new(NSPoint::new(32.0, (H - 17.0) / 2.0), NSSize::new(88.0, 17.0)));
    let button = |title: &NSString, action: Sel, x: f64, w: f64| -> Retained<NSButton> {
        let b = PillButton::alloc(mtm).set_ivars(());
        // SAFETY: NSButton's own initialiser; the target outlives the panel (`Pill` holds both)
        let b: Retained<PillButton> = unsafe { msg_send![super(b), initWithFrame: NSRect::new(NSPoint::new(x, (H - 28.0) / 2.0), NSSize::new(w, 28.0))] };
        b.setTitle(title);
        b.setBezelStyle(NSBezelStyle::Push);
        // SAFETY: the selectors are the target's
        unsafe {
            b.setTarget(Some(target));
            b.setAction(Some(action));
        }
        b.into_super()
    };
    let pause = button(ns_string!("Pause"), sel!(pause:), 122.0, 74.0);
    let stop = button(ns_string!("Stop"), sel!(stop:), 200.0, 80.0);
    if let Some(i) = NSImage::imageWithSystemSymbolName_accessibilityDescription(ns_string!("stop.fill"), None) {
        stop.setImage(Some(&i));
        stop.setImagePosition(NSCellImagePosition::ImageLeading);
    }
    for v in [&*dot as &NSView, &label, &pause, &stop] {
        back.addSubview(v);
    }
    p.setContentView(Some(&back));
    let _ = target.ivars().label.set(label);
    let _ = target.ivars().pause.set(pause);
    p
}

// ---- the hotkey ----

type Ref = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct HotKeyId {
    signature: u32,
    id: u32,
}
#[repr(C)]
struct EventType {
    class: u32,
    kind: u32,
}

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn RegisterEventHotKey(key: u32, mods: u32, id: HotKeyId, target: Ref, options: u32, out: *mut Ref) -> i32;
    fn UnregisterEventHotKey(hotkey: Ref) -> i32;
    fn GetApplicationEventTarget() -> Ref;
    fn InstallEventHandler(
        target: Ref,
        handler: extern "C" fn(Ref, Ref, *mut c_void) -> i32,
        n: usize,
        types: *const EventType,
        data: *mut c_void,
        out: *mut Ref,
    ) -> i32;
    fn RemoveEventHandler(handler: Ref) -> i32;
}

const KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const HOTKEY_PRESSED: u32 = 5;
const NOT_OURS: i32 = -9874; // eventNotHandledErr
const TAKEN: i32 = -9878; // eventHotKeyExistsErr

/// A registered hotkey; dropping it gives it back.
struct Registered {
    keys: Vec<Ref>,
    handler: Ref,
}

impl Registered {
    fn new(k: Hotkey, target: &Target) -> Result<Registered, String> {
        let key = mac_key(k.vk).ok_or("The stop hotkey's key isn't on a Mac keyboard.")?;
        // SAFETY: Carbon calls on the main thread with valid out pointers; the handler gets `target`, which lives
        // longer than this (`Pill` drops the hotkey first)
        unsafe {
            let to = GetApplicationEventTarget();
            let pressed = EventType { class: KEYBOARD, kind: HOTKEY_PRESSED };
            let mut handler: Ref = std::ptr::null_mut();
            if InstallEventHandler(to, on_hotkey, 1, &pressed, target as *const Target as *mut c_void, &mut handler) != 0 {
                return Err("The stop hotkey couldn't be set up.".into());
            }
            let mut r = Registered { keys: Vec::new(), handler };
            let mut why = 0;
            for (i, mods) in mac_mods(k.mods).into_iter().enumerate() {
                let mut out: Ref = std::ptr::null_mut();
                match RegisterEventHotKey(key, mods, HotKeyId { signature: u32::from_be_bytes(*b"SEpl"), id: i as u32 }, to, 0, &mut out) {
                    0 => r.keys.push(out),
                    e => why = e,
                }
            }
            match (r.keys.is_empty(), why) {
                (false, _) => Ok(r),
                (_, TAKEN) => Err("The stop hotkey is taken by another app.".into()),
                _ => Err("macOS doesn't allow this stop hotkey.".into()),
            }
        }
    }
}

impl Drop for Registered {
    fn drop(&mut self) {
        // SAFETY: what `new` registered, once
        unsafe {
            for k in &self.keys {
                UnregisterEventHotKey(*k);
            }
            RemoveEventHandler(self.handler);
        }
    }
}

extern "C" fn on_hotkey(_next: Ref, _event: Ref, data: *mut c_void) -> i32 {
    // SAFETY: the target `Registered::new` passed, still held by the pill; Carbon calls on the main thread
    match unsafe { data.cast::<Target>().as_ref() } {
        Some(t) => {
            t.press();
            0
        }
        None => NOT_OURS,
    }
}

/// `Hotkey.mods` as Carbon's. "Ctrl" is Command in this app's shortcuts and Control stays usable: both work.
fn mac_mods(m: u32) -> Vec<u32> {
    const COMMAND: u32 = 0x100;
    let mut base = 0;
    for (win, mac) in [(0x4, 0x200), (0x1, 0x800), (0x8, COMMAND)] {
        if m & win != 0 {
            base |= mac;
        }
    }
    if m & 0x2 == 0 {
        vec![base]
    } else if base & COMMAND != 0 {
        vec![base | 0x1000] // "Ctrl+Cmd": the real Control
    } else {
        vec![base | COMMAND, base | 0x1000]
    }
}

/// A Windows key code (A-Z, 0-9, F1-F24) as a Mac one.
/// ponytail: letters by their place on a US keyboard; other layouts would need UCKeyTranslate.
fn mac_key(vk: u32) -> Option<u32> {
    const LETTERS: [u32; 26] = [0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16, 6];
    const DIGITS: [u32; 10] = [29, 18, 19, 20, 21, 23, 22, 26, 28, 25];
    const F: [u32; 20] = [122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90];
    match vk {
        0x41..=0x5A => Some(LETTERS[(vk - 0x41) as usize]),
        0x30..=0x39 => Some(DIGITS[(vk - 0x30) as usize]),
        0x70..=0x83 => Some(F[(vk - 0x70) as usize]),
        _ => None,
    }
}

#[cfg(test)]
pub mod tests {
    use super::super::parse_hotkey;
    use super::*;
    use objc2::Message;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn hotkeys_become_carbon_keys() {
        let k = |s| parse_hotkey(s).unwrap();
        assert_eq!((mac_key(k("Ctrl+Shift+F9").vk), mac_mods(k("Ctrl+Shift+F9").mods)), (Some(101), vec![0x300, 0x1200]));
        assert_eq!((mac_key(k("Cmd+Shift+9").vk), mac_mods(k("Cmd+Shift+9").mods)), (Some(25), vec![0x300]));
        assert_eq!((mac_key(k("Option+r").vk), mac_mods(k("Option+r").mods)), (Some(15), vec![0x800]));
        assert_eq!(mac_mods(k("Ctrl+Cmd+1").mods), [0x1100]);
        assert_eq!(mac_key(k("Ctrl+F24").vk), None);
    }

    #[test]
    fn the_pill_works_on_a_real_main_thread() {
        let o = crate::mac::main_test::child("pill").env("SE_BACKGROUND", "1").output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }

    fn run(secs: f64) {
        NSRunLoop::currentRunLoop().runUntilDate(&objc2_foundation::NSDate::dateWithTimeIntervalSinceNow(secs));
    }

    #[link(name = "Carbon", kind = "framework")]
    extern "C" {
        fn CreateEvent(a: *const c_void, class: u32, kind: u32, when: f64, flags: u32, out: *mut Ref) -> i32;
        fn SendEventToEventTarget(event: Ref, target: Ref) -> i32;
        fn ReleaseEvent(event: Ref);
    }

    /// The child: hotkey, Stop, Pause and the timer of a pill whose panel is made but not shown.
    pub fn pill(mtm: MainThreadMarker) {
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        static WOKE: AtomicU32 = AtomicU32::new(0);
        let start = |hotkey: &str, hide: Vec<isize>| {
            let wake = || {
                WOKE.fetch_add(1, Ordering::SeqCst);
            };
            Pill::start(wake, parse_hotkey(hotkey), hide)
        };
        // the hotkey alone: no panel. `[NSApp run]` hands Carbon's event to its application target; so does this
        let p = start("Ctrl+Shift+F19", Vec::new());
        assert_eq!(p.hotkey_error, None);
        assert!(p.panel.is_none() && !p.stop_requested());
        // SAFETY: a made-up event of the kind the system sends, to our own handlers only
        unsafe {
            let mut e: Ref = std::ptr::null_mut();
            assert_eq!(CreateEvent(std::ptr::null(), KEYBOARD, HOTKEY_PRESSED, 0.0, 0, &mut e), 0);
            assert_eq!(SendEventToEventTarget(e, GetApplicationEventTarget()), 0);
            ReleaseEvent(e);
        }
        assert!(p.stop_requested());
        assert_eq!(WOKE.load(Ordering::SeqCst), 1);
        // taken while the first pill has it, free again after
        assert_eq!(start("Ctrl+Shift+F19", Vec::new()).hotkey_error.as_deref(), Some("The stop hotkey is taken by another app."));
        assert_eq!(start("Ctrl+F24", Vec::new()).hotkey_error.as_deref(), Some("The stop hotkey's key isn't on a Mac keyboard."));
        drop(p);
        assert_eq!(start("Ctrl+Shift+F19", Vec::new()).hotkey_error, None);

        // with the panel (99999: a window that isn't there)
        let p = start("Ctrl+Shift+F19", vec![99_999]);
        let panel = p.panel.clone().unwrap();
        let n = panel.windowNumber() as u32;
        assert!(crate::mac::capturekit::kept_out().contains(&n), "never in the recording");
        assert!(panel.styleMask().contains(NSWindowStyleMask::NonactivatingPanel) && !panel.canBecomeMainWindow());
        let t = p.target.clone().unwrap();
        let text = || t.ivars().label.get().unwrap().stringValue().to_string();
        assert!(text().starts_with("REC 0:0"), "{}", text());
        let pause = t.ivars().pause.get().unwrap().clone();
        assert!(!pause.isEnabled(), "nothing to pause yet");
        let (pauses, progress) = (Arc::new(Pauses::default()), Progress::new());
        *t.ivars().recording.borrow_mut() = Some((pauses.clone(), progress.clone()));
        run(0.6); // the timer
        assert!(pause.isEnabled());
        // SAFETY: a click as AppKit does it
        unsafe { pause.performClick(None) };
        assert!(pauses.paused() && text().starts_with("PAUSED") && pause.title().to_string() == "Resume");
        unsafe { pause.performClick(None) };
        assert!(!pauses.paused() && pause.title().to_string() == "Pause");
        assert!(!p.stop_requested());
        // the recording ended by itself: the pill lets go
        progress.finish(None);
        run(0.7);
        assert!(p.stop_requested());
        drop(p);
        assert!(!crate::mac::capturekit::kept_out().contains(&n));
        println!("pill ok");
    }

    /// `SE_PILL_PNG=/tmp/pill.png cargo test the_pill_is_shown -- --ignored`: the pill on the screen for two
    /// seconds, photographed; a real window goes to the Dock and comes back.
    #[test]
    #[ignore = "shows the pill and a window for a moment"]
    fn the_pill_is_shown() {
        let o = crate::mac::main_test::child("pill-shown").env("SE_BACKGROUND", "1").output().unwrap();
        println!("{}", String::from_utf8_lossy(&o.stdout));
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }

    pub fn pill_shown(mtm: MainThreadMarker) {
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        let at = NSRect::new(NSPoint::new(60.0, 60.0), NSSize::new(300.0, 200.0));
        let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Miniaturizable;
        // SAFETY: a plain window we keep
        let win = unsafe {
            let w = NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), at, style, NSBackingStoreType::Buffered, false);
            w.setReleasedWhenClosed(false);
            w
        };
        win.orderBack(None);
        let p = Pill::start(|| {}, None, vec![win.windowNumber()]);
        let panel = p.panel.clone().unwrap();
        panel.orderFrontRegardless(); // SE_BACKGROUND keeps it away otherwise
        *p.target.as_ref().unwrap().ivars().recording.borrow_mut() = Some((Arc::default(), Progress::new()));
        run(1.3);
        assert!(win.isMiniaturized());
        assert!(!app.isActive() && !panel.isKeyWindow());
        if let (Some(out), true) = (std::env::var_os("SE_PILL_PNG"), crate::engine::wgc::tests::allowed()) {
            panel.setSharingType(NSWindowSharingType::ReadOnly); // black otherwise, as it should be
            run(0.2);
            crate::mac::capturekit::tests::photo(panel.windowNumber() as u32, std::path::Path::new(&out));
        }
        fn stop_button(v: &NSView) -> Option<Retained<NSButton>> {
            v.subviews().iter().find_map(|s| {
                let is = s.downcast_ref::<NSButton>().filter(|b| b.title().to_string() == "Stop").map(|b| b.retain());
                is.or_else(|| stop_button(&s))
            })
        }
        let stop = stop_button(&panel.contentView().unwrap()).unwrap();
        // SAFETY: a click as AppKit does it
        unsafe { stop.performClick(None) };
        assert!(p.stop_requested());
        run(1.0);
        assert!(!win.isMiniaturized(), "back again");
        assert!(!app.isActive());
        win.close();
    }
}
