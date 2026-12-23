//! Windows and screens for `winpos`: AppKit's (points, y up from the primary screen's bottom left) in the
//! shape the Win32 code uses (whole numbers, y down from its top left - also what winit reports and takes).
//! AppKit is main-thread only: off it (a test) every query answers `None`.

use eframe::egui;
use objc2::ffi;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{sel, ClassType, MainThreadMarker};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication, NSColor, NSEvent,
    NSEventMask, NSEventModifierFlags, NSEventType, NSScreen, NSView, NSWindow, NSWindowButton, NSWindowCollectionBehavior,
    NSWindowLevel, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, NSUserDefaults};
use raw_window_handle::RawWindowHandle;
use std::cell::{Cell, RefCell};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct POINT {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

pub type HWND = Retained<NSWindow>;

pub fn window_of(handle: RawWindowHandle) -> Option<HWND> {
    let RawWindowHandle::AppKit(h) = handle else { return None };
    MainThreadMarker::new()?;
    // SAFETY: the live NSView winit made for this window, on the main thread
    unsafe { h.ns_view.cast::<NSView>().as_ref() }.window()
}

/// The primary screen's height: what turns y-up into y-down.
fn flip(mtm: MainThreadMarker) -> Option<f64> {
    NSScreen::screens(mtm).firstObject().map(|s| s.frame().size.height)
}

fn rect(r: NSRect, h: f64) -> RECT {
    let top = h - (r.origin.y + r.size.height);
    RECT {
        left: r.origin.x.round() as i32,
        top: top.round() as i32,
        right: (r.origin.x + r.size.width).round() as i32,
        bottom: (top + r.size.height).round() as i32,
    }
}

/// The screen containing `p` (else the nearest one) without its menu bar and Dock.
pub fn work_area(p: POINT) -> Option<RECT> {
    let mtm = MainThreadMarker::new()?;
    let h = flip(mtm)?;
    let far = |r: RECT| {
        let (dx, dy) = ((r.left - p.x).max(p.x + 1 - r.right).max(0) as i64, (r.top - p.y).max(p.y + 1 - r.bottom).max(0) as i64);
        dx * dx + dy * dy
    };
    let s = NSScreen::screens(mtm).into_iter().min_by_key(|s| far(rect(s.frame(), h)))?;
    Some(rect(s.visibleFrame(), h))
}

pub fn window_rect(w: &NSWindow) -> Option<RECT> {
    Some(rect(w.frame(), flip(MainThreadMarker::new()?)?))
}

/// The app's window titled `title`.
pub fn titled(title: &str) -> Option<HWND> {
    let app = NSApplication::sharedApplication(MainThreadMarker::new()?);
    app.windows().into_iter().find(|w| w.title().to_string() == title)
}

// ---- the frame: one title row, the system's traffic lights in it ----

/// What every Simple Editor window is on macOS: a titled window whose content runs under a transparent title
/// bar. The app draws the title row; the traffic lights, corners, shadow, edges, zoom, tiling and full screen
/// are the system's.
pub fn builder(vb: egui::ViewportBuilder) -> egui::ViewportBuilder {
    vb.with_decorations(true)
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false)
        // "none": eframe would put its own logo in the Dock (ours comes from the bundle or `dock_icon`)
        .with_icon(egui::IconData::default())
}

fn is_fullscreen(w: &NSWindow) -> bool {
    w.styleMask().contains(NSWindowStyleMask::FullScreen)
}

/// The traffic lights, left to right, and the view that holds the title bar.
fn lights(w: &NSWindow) -> Option<([Retained<objc2_app_kit::NSButton>; 3], Retained<NSView>)> {
    let b = |k| w.standardWindowButton(k);
    let all = [b(NSWindowButton::CloseButton)?, b(NSWindowButton::MiniaturizeButton)?, b(NSWindowButton::ZoomButton)?];
    // SAFETY: plain getters on live views
    let bar = unsafe { all[0].superview()?.superview()? };
    Some((all, bar))
}

/// Centre the traffic lights in the app's title row (`height` points tall, `opacity` for one that fades with
/// the player's controls; None: no row on screen, no lights). Returns the width they take at the left, 0 in
/// full screen, where the system shows its own title bar when the pointer goes to the top. AppKit puts them
/// back on a resize or a title change, so this runs once a frame; it writes only what differs.
pub fn place_lights(w: &NSWindow, row: Option<(f64, f64)>) -> f64 {
    let Some((all, bar)) = lights(w) else { return 0.0 };
    let show = |on: bool, alpha: f64| {
        if bar.isHidden() == on {
            bar.setHidden(!on);
        }
        if (bar.alphaValue() - alpha).abs() > 0.004 {
            bar.setAlphaValue(alpha);
        }
    };
    if is_fullscreen(w) {
        show(true, 1.0);
        return 0.0;
    }
    let Some((height, opacity)) = row.filter(|(_, o)| *o > 0.01) else {
        show(false, 1.0);
        return 0.0;
    };
    show(true, opacity);
    let frame = w.frame().size;
    let want = NSRect::new(NSPoint::new(0.0, frame.height - height), NSSize::new(frame.width, height));
    if bar.frame() != want {
        bar.setFrame(want);
    }
    let mut right: f64 = 0.0;
    for b in &all {
        let f = b.frame();
        let y = ((height - f.size.height) / 2.0).round();
        if f.origin.y != y {
            b.setFrameOrigin(NSPoint::new(f.origin.x, y));
        }
        right = right.max(f.origin.x + f.size.width);
    }
    right + LIGHTS_GAP
}

/// Between the last traffic light and the app's own first button.
const LIGHTS_GAP: f64 = 10.0;

/// The window behind the picture: the theme's colour, so a resize or a first frame never shows white, and
/// light or dark traffic lights to match a theme that differs from the system's.
pub fn tint(w: &NSWindow, bg: [u8; 3], dark: bool) {
    let c = |v: u8| v as f64 / 255.0;
    w.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(c(bg[0]), c(bg[1]), c(bg[2]), 1.0)));
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    let is_dark = |a: &NSAppearance| a.name().to_string().contains("Dark");
    // None = follow the system: winit reports the system's changes only for a window without its own look
    let own = is_dark(&app.effectiveAppearance()) != dark;
    // SAFETY: constant names
    let name = unsafe { if dark { NSAppearanceNameDarkAqua } else { NSAppearanceNameAqua } };
    let look = own.then(|| NSAppearance::appearanceNamed(name)).flatten();
    if look.is_some() != w.appearance().is_some() || look.is_some() {
        w.setAppearance(look.as_deref());
    }
}

// ---- dragging, double-click ----

thread_local! {
    /// The last press of the left button in one of our windows: what a window drag starts from.
    static PRESS: RefCell<Option<Retained<NSEvent>>> = const { RefCell::new(None) };
    static MONITOR: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
}

/// Move the window under the pointer, from the press that began the drag. False: no such press (a test).
/// The window server takes the mouse from here, and its button-up never reaches the window: winit is told of
/// one now, or egui would think the button is still down.
pub fn start_drag() -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    let Some(press) = PRESS.with(|p| p.borrow_mut().take()) else { return false };
    let Some(w) = press.window(mtm).filter(|w| !is_fullscreen(w)) else { return false };
    w.performWindowDragWithEvent(&press);
    let up = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::LeftMouseUp,
        press.locationInWindow(),
        NSEventModifierFlags::empty(),
        press.timestamp(),
        w.windowNumber(),
        None,
        0,
        1,
        0.0,
    );
    if let (Some(v), Some(up)) = (w.contentView(), up) {
        v.mouseUp(&up);
    }
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleClick {
    Zoom,
    Minimize,
    Nothing,
}

/// System Settings > Desktop & Dock > "Double-click a window's title bar to".
pub fn title_double_click() -> TitleClick {
    if cfg!(test) {
        return TitleClick::Zoom; // not whatever this Mac is set to
    }
    let v = NSUserDefaults::standardUserDefaults().stringForKey(&NSString::from_str("AppleActionOnDoubleClick"));
    title_click(v.map(|v| v.to_string()).as_deref())
}

/// "Fill" (macOS 15) and "Maximize" are the same here: a zoomed window of ours fills the screen.
fn title_click(v: Option<&str>) -> TitleClick {
    match v {
        Some("Minimize") => TitleClick::Minimize,
        Some("None") => TitleClick::Nothing,
        _ => TitleClick::Zoom,
    }
}

// ---- what the system did to a window, for egui ----

/// egui-winit asks a macOS window for its zoomed / minimised state at creation only; the green button, tiling
/// and the Window menu change both. This tells egui the truth at the start of every pass.
pub struct State;

impl egui::Plugin for State {
    fn debug_name(&self) -> &'static str {
        "se-mac-window-state"
    }

    fn input_hook(&mut self, input: &mut egui::RawInput) {
        let Some(info) = input.viewports.get_mut(&input.viewport_id) else { return };
        let Some(w) = info.title.as_deref().and_then(titled) else { return };
        info.maximized = Some(!is_fullscreen(&w) && w.isZoomed());
        info.minimized = Some(w.isMiniaturized());
    }
}

/// Fill the screen now, without the animation (`zoom:` animates only a window that is on screen), keeping the
/// frame it has to come back to.
pub fn zoom_hidden(w: &NSWindow) {
    if !w.isZoomed() {
        w.zoom(None);
    }
}

// ---- winit's classes, adjusted ----

/// Give `class` its own method for `sel` (typed as its superclass' one), replacing any it has.
///
/// # Safety
/// `imp` must be a function with the signature AppKit documents for `sel`.
pub(super) unsafe fn set_method(class: &AnyClass, sel: Sel, imp: Imp, types: &std::ffi::CStr) {
    let known = class.instance_method(sel).map(|m| {
        // SAFETY: a live method; its type string is static data
        unsafe { ffi::method_getTypeEncoding(m) }
    });
    let types = known.filter(|t| !t.is_null()).unwrap_or(types.as_ptr());
    // SAFETY: a registered class; the caller vouches for the function
    unsafe { ffi::class_replaceMethod((class as *const AnyClass).cast_mut(), sel, imp, types) };
}

extern "C-unwind" fn no(_: &AnyObject, _: Sel) -> Bool {
    Bool::NO
}

extern "C-unwind" fn all_of_it(v: &NSView, _: Sel) -> NSRect {
    v.bounds()
}

extern "C-unwind" fn order_back(w: &NSWindow, _: Sel, _: *mut AnyObject) {
    w.orderBack(None);
}

/// Once, when the first window exists (winit's classes come with it).
/// - The strip under the transparent title bar is ours: AppKit would drag the window from the page tabs and
///   sliders in it. Views say so with `mouseDownCanMoveWindow`; for the title bar AppKit asks another question.
/// - A background run's windows are shown behind everything and never take the keyboard.
/// - No window tabs ("Prefer tabs: always" would merge the player into the editor).
pub fn install() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    NSWindow::setAllowsAutomaticWindowTabbing(false, mtm);
    if let Some(view) = AnyClass::get(c"WinitView") {
        // SAFETY: `BOOL f(self, _cmd)` and `NSRect f(self, _cmd)`, as AppKit's own
        unsafe {
            set_method(view, sel!(mouseDownCanMoveWindow), std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel) -> Bool, Imp>(no), c"B@:");
            let opaque = sel!(_opaqueRectForWindowMoveWhenInTitlebar);
            if NSView::class().instance_method(opaque).is_some() {
                let f: extern "C-unwind" fn(&NSView, Sel) -> NSRect = all_of_it;
                set_method(view, opaque, std::mem::transmute::<extern "C-unwind" fn(&NSView, Sel) -> NSRect, Imp>(f), c"");
            }
        }
    }
    if crate::winpos::background() {
        if let Some(win) = AnyClass::get(c"WinitWindow") {
            // SAFETY: `BOOL f(self, _cmd)` / `void f(self, _cmd, id)`, as AppKit's own
            unsafe {
                let never = std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel) -> Bool, Imp>(no);
                set_method(win, sel!(canBecomeKeyWindow), never, c"B@:");
                set_method(win, sel!(canBecomeMainWindow), never, c"B@:");
                let back = std::mem::transmute::<extern "C-unwind" fn(&NSWindow, Sel, *mut AnyObject), Imp>(order_back);
                set_method(win, sel!(makeKeyAndOrderFront:), back, c"v@:@");
                set_method(win, sel!(orderFront:), back, c"v@:@");
            }
        }
    }
    MONITOR.with(|m| {
        let mut m = m.borrow_mut();
        if m.is_none() {
            let keep = block2::RcBlock::new(|e: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
                // SAFETY: AppKit's event, alive for the call; it goes on to the window unchanged
                PRESS.with(|p| *p.borrow_mut() = unsafe { Retained::retain(e.as_ptr()) });
                e.as_ptr()
            });
            // SAFETY: the block returns the event it was given
            *m = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::LeftMouseDown, &keep) };
        }
    });
}

// ---- the mini player ----

thread_local! {
    /// A frame waiting for the window to leave full screen (the change is animated).
    static MINI: Cell<Option<NSSize>> = const { Cell::new(None) };
}

/// `kCGFloatingWindowLevel`: above ordinary windows, below menus.
const FLOATING: NSWindowLevel = 3;

/// The mini player's place: `size` points in the bottom right corner of its screen, clear of the Dock.
pub fn mini_rect(area: RECT, size: (f64, f64)) -> RECT {
    let (w, h) = (size.0.round() as i32, size.1.round() as i32);
    let (right, bottom) = (area.right - 24, area.bottom - 24);
    RECT { left: (right - w).max(area.left), top: (bottom - h).max(area.top), right, bottom }
}

/// Small, in the corner, above other windows and on every Space, other apps' full screen ones too.
pub fn mini(w: &NSWindow, size: (f64, f64)) {
    if is_fullscreen(w) {
        return MINI.with(|m| m.set(Some(NSSize::new(size.0, size.1))));
    }
    let Some(r) = window_rect(w) else { return };
    let Some(area) = work_area(POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 }) else { return };
    set_rect(w, mini_rect(area, size));
    w.setLevel(FLOATING);
    w.setCollectionBehavior(NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary);
}

/// `mini` asked for while the window was still leaving full screen: call once a frame. True: still waiting.
pub fn mini_waiting(w: &NSWindow) -> bool {
    let Some(size) = MINI.with(|m| m.get()) else { return false };
    if is_fullscreen(w) {
        return true;
    }
    MINI.with(|m| m.set(None));
    mini(w, (size.width, size.height));
    false
}

/// Back to an ordinary window.
pub fn unmini(w: &NSWindow, rect: Option<RECT>) {
    MINI.with(|m| m.set(None));
    w.setLevel(0);
    w.setCollectionBehavior(NSWindowCollectionBehavior::FullScreenPrimary);
    if let Some(r) = rect {
        set_rect(w, r);
    }
}

pub fn set_rect(w: &NSWindow, r: RECT) {
    if let Some(h) = MainThreadMarker::new().and_then(flip) {
        let size = NSSize::new((r.right - r.left) as f64, (r.bottom - r.top) as f64);
        w.setFrame_display(NSRect::new(NSPoint::new(r.left as f64, h - r.bottom as f64), size), true);
    }
}

/// `rect` made to fit a screen's `area`: no bigger, and moved inside. None: it covers all of it (a zoomed
/// window's frame), so the window should open zoomed.
pub fn fit(area: RECT, [x, y, w, h]: [i32; 4]) -> Option<[i32; 4]> {
    let (aw, ah) = (area.right - area.left, area.bottom - area.top);
    if w >= aw && h >= ah {
        return None;
    }
    let (w, h) = (w.min(aw), h.min(ah));
    Some([x.clamp(area.left, area.right - w), y.clamp(area.top, area.bottom - h), w, h])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_rect_is_kept_on_a_screen() {
        let area = RECT { left: 0, top: 33, right: 1512, bottom: 900 };
        assert_eq!(fit(area, [100, 100, 900, 600]), Some([100, 100, 900, 600]), "inside: as it was");
        assert_eq!(fit(area, [756, 33, 756, 867]), Some([756, 33, 756, 867]), "tiled to a half: still that half");
        assert_eq!(fit(area, [-400, 700, 900, 600]), Some([0, 300, 900, 600]), "half off: moved in");
        assert_eq!(fit(area, [0, 0, 1200, 2000]), Some([0, 33, 1200, 867]), "from a taller screen");
        assert_eq!(fit(area, [0, 33, 1512, 867]), None, "a zoomed window opens zoomed");
    }

    #[test]
    fn the_mini_player_sits_clear_of_the_dock() {
        let area = RECT { left: 1512, top: 33, right: 3000, bottom: 800 }; // a second screen, Dock at the bottom
        assert_eq!(mini_rect(area, (400.0, 225.0)), RECT { left: 2576, top: 551, right: 2976, bottom: 776 });
    }

    #[test]
    fn the_double_click_setting_is_read() {
        assert_eq!(title_click(None), TitleClick::Zoom, "never set");
        assert_eq!(title_click(Some("Maximize")), TitleClick::Zoom);
        assert_eq!(title_click(Some("Fill")), TitleClick::Zoom);
        assert_eq!(title_click(Some("Minimize")), TitleClick::Minimize);
        assert_eq!(title_click(Some("None")), TitleClick::Nothing);
    }
}
