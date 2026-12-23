//! Displays and the windows on screen (CoreGraphics, a little AppKit).
//!
//! Every rectangle and point here is in **desktop points**: CoreGraphics' global space, origin at the
//! top-left of the main display, y down. Not pixels - displays of different scales only line up in points
//! (a Retina display's pixels are its points times its scale). AppKit's own coordinates (`NSScreen`) start
//! at the main display's bottom-left with y up; they are flipped before they leave this file.

use crate::engine::screen_grab::Frame;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationOptions, NSRunningApplication, NSScreen, NSWindowSharingType};
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize};
use objc2_core_graphics::*;
use objc2_foundation::{NSNumber, NSString};

/// One display.
pub struct Display {
    pub id: u32,
    /// Stays the same over a replug and a restart (display ids don't): `display-<vendor>-<model>-<serial>`.
    pub name: String,
    /// `[x, y, w, h]`.
    pub rect: [i32; 4],
    /// `rect` without the menu bar and the Dock.
    pub work: [i32; 4],
    pub main: bool,
}

fn ints(r: CGRect) -> [i32; 4] {
    [r.origin.x as i32, r.origin.y as i32, r.size.width as i32, r.size.height as i32]
}

/// Is a display dark? The arrangement is then no news: some drop out of every list until they wake.
pub fn asleep() -> bool {
    displays().iter().any(|d| CGDisplayIsAsleep(d.id))
}

/// The displays connected now, dark ones included (the "active" list drops those); one that mirrors another is
/// not counted. `work` needs the main thread (AppKit); elsewhere it is the whole display.
pub fn displays() -> Vec<Display> {
    let (mut ids, mut n) = ([0u32; 16], 0u32);
    // SAFETY: the buffer holds the 16 ids it is told about.
    if unsafe { CGGetOnlineDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut n) } != CGError::Success {
        return Vec::new();
    }
    let work = work_areas();
    let main = CGMainDisplayID();
    let mut out: Vec<Display> = Vec::new();
    for &id in ids[..n as usize].iter().filter(|&&id| CGDisplayMirrorsDisplay(id) == 0) {
        let rect = ints(CGDisplayBounds(id));
        let (v, m, s) = (CGDisplayVendorNumber(id), CGDisplayModelNumber(id), CGDisplaySerialNumber(id));
        let mut name = format!("display-{v:x}-{m:x}-{s:x}");
        // two of the same model without serial numbers
        let twins = out.iter().filter(|d| d.name.starts_with(&name)).count();
        if twins > 0 {
            name = format!("{name}-{}", twins + 1);
        }
        let work = work.iter().find(|(w, _)| *w == id).map_or(rect, |(_, r)| *r);
        out.push(Display { id, name, rect, work, main: id == main });
    }
    out
}

/// (display id, `NSScreen.visibleFrame` flipped to y down) per screen; empty off the main thread.
fn work_areas() -> Vec<(u32, [i32; 4])> {
    let Some(mtm) = MainThreadMarker::new() else { return Vec::new() };
    let screens = NSScreen::screens(mtm);
    // the first screen is the one whose bottom-left is AppKit's origin
    let Some(height) = screens.firstObject().map(|s| s.frame().size.height) else { return Vec::new() };
    screens
        .iter()
        .filter_map(|s| {
            let id = s.deviceDescription().objectForKey(&NSString::from_str("NSScreenNumber"))?;
            let id = id.downcast_ref::<NSNumber>()?.as_u32();
            let v = s.visibleFrame();
            let y = height - (v.origin.y + v.size.height);
            Some((id, ints(CGRect::new(CGPoint::new(v.origin.x, y), v.size))))
        })
        .collect()
}

/// The display that shows most of `[x, y, w, h]` and the part of it that display shows, relative to the
/// display's corner. None when it is on no display.
pub fn display_under([x, y, w, h]: [i32; 4]) -> Option<(u32, [u32; 4])> {
    displays()
        .into_iter()
        .filter_map(|d| {
            let [dx, dy, dw, dh] = d.rect;
            let (l, t) = (x.max(dx), y.max(dy));
            let (cw, ch) = ((x + w).min(dx + dw) - l, (y + h).min(dy + dh) - t);
            (cw > 0 && ch > 0).then(|| (d.id, [(l - dx) as u32, (t - dy) as u32, cw as u32, ch as u32]))
        })
        .max_by_key(|(_, c)| c[2] as u64 * c[3] as u64)
}

/// A window on screen.
pub struct Window {
    /// `CGWindowID` (an `NSWindow`'s `windowNumber`).
    pub id: u32,
    pub pid: i32,
    pub title: String,
}

/// The ordinary windows on screen (not minimised, not on another Space), frontmost first. macOS hides other
/// apps' titles until the user allows Screen Recording; the app's name stands in for a missing one.
pub fn windows() -> Vec<Window> {
    let opts = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    window_info(opts, 0)
        .iter()
        .filter_map(|d| {
            // layer 0 = app windows; menus, the Dock, panels and overlays are above or below it
            if number(d, unsafe { kCGWindowLayer })? != 0 {
                return None;
            }
            let title = text(d, unsafe { kCGWindowName }).unwrap_or_default();
            let title = if title.trim().is_empty() {
                // helper windows are untitled too, but small
                let b = value(d, unsafe { kCGWindowBounds })?.downcast::<CFDictionary>().ok()?;
                let mut r = CGRect::ZERO;
                // SAFETY: the dictionary is the list's own rectangle, `r` a valid out pointer.
                let ok = unsafe { CGRectMakeWithDictionaryRepresentation(Some(&b), &mut r) };
                if !ok || r.size.width < 120.0 || r.size.height < 90.0 {
                    return None;
                }
                text(d, unsafe { kCGWindowOwnerName })?
            } else {
                title
            };
            Some(Window {
                id: number(d, unsafe { kCGWindowNumber })? as u32,
                pid: number(d, unsafe { kCGWindowOwnerPID })? as i32,
                title,
            })
        })
        .collect()
}

/// The process that owns window `id`; None once the window is gone.
pub fn window_owner(id: u32) -> Option<i32> {
    let info = window_info(CGWindowListOption::OptionIncludingWindow, id);
    let d = info.iter().find(|d| number(d, unsafe { kCGWindowNumber }) == Some(id as i64))?;
    number(d, unsafe { kCGWindowOwnerPID }).map(|p| p as i32)
}

type Info = CFRetained<CFDictionary<CFString, CFType>>;

fn window_info(opts: CGWindowListOption, id: u32) -> Vec<Info> {
    let Some(list) = CGWindowListCopyWindowInfo(opts, id) else { return Vec::new() };
    // SAFETY: documented as an array of dictionaries with string keys.
    let list = unsafe { CFRetained::cast_unchecked::<objc2_core_foundation::CFArray<CFDictionary<CFString, CFType>>>(list) };
    list.to_vec()
}

fn value(d: &Info, key: &CFString) -> Option<CFRetained<CFType>> {
    d.get(key)
}
fn number(d: &Info, key: &CFString) -> Option<i64> {
    value(d, key)?.downcast_ref::<CFNumber>()?.as_i64()
}
fn text(d: &Info, key: &CFString) -> Option<String> {
    Some(value(d, key)?.downcast_ref::<CFString>()?.to_string())
}

/// An app's icon as `side` x `side` RGBA (not premultiplied).
pub fn app_icon(pid: i32, side: usize) -> Option<Frame> {
    let icon = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)?.icon()?;
    let mut rect = CGRect::new(CGPoint::ZERO, CGSize::new(side as f64, side as f64));
    // SAFETY: a valid rectangle; no context, no hints.
    let image = unsafe { icon.CGImageForProposedRect_context_hints(&mut rect, None, None) }?;
    let mut rgba = vec![0u8; side * side * 4];
    let space = CGColorSpace::new_device_rgb();
    // SAFETY: the buffer outlives the context and holds side rows of side * 4 bytes.
    let ctx = unsafe {
        CGBitmapContextCreate(rgba.as_mut_ptr().cast(), side, side, 8, side * 4, space.as_deref(), CGImageAlphaInfo::PremultipliedLast.0)
    }?;
    CGContext::draw_image(Some(&ctx), CGRect::new(CGPoint::ZERO, CGSize::new(side as f64, side as f64)), Some(&image));
    drop(ctx);
    for p in rgba.chunks_exact_mut(4).filter(|p| p[3] > 0) {
        let a = p[3] as u32;
        for c in &mut p[..3] {
            *c = (*c as u32 * 255 / a).min(255) as u8;
        }
    }
    Some(Frame { size: [side, side], rgba })
}

/// Run `f` on the main thread: now when this is it, else as soon as it is free (AppKit's windows live there).
fn on_main(f: impl FnOnce(MainThreadMarker) + Send + 'static) {
    match MainThreadMarker::new() {
        Some(mtm) => f(mtm),
        None => dispatch2::DispatchQueue::main().exec_async(move || {
            if let Some(mtm) = MainThreadMarker::new() {
                f(mtm)
            }
        }),
    }
}

/// Minimise our own windows `ids` and mark them as not to be captured.
pub fn hide_own(ids: Vec<isize>) {
    ids.iter().for_each(|&id| super::capturekit::keep_out(id, true));
    on_main(move |mtm| {
        let app = NSApplication::sharedApplication(mtm);
        for w in ids.iter().filter_map(|&id| app.windowWithWindowNumber(id)) {
            w.setSharingType(NSWindowSharingType::None); // ScreenCaptureKit goes by `keep_out`, others by this
            w.miniaturize(None);
        }
    });
}

/// Undo `hide_own`; the first window comes to the front.
pub fn restore_own(ids: Vec<isize>) {
    ids.iter().for_each(|&id| super::capturekit::keep_out(id, false));
    on_main(move |mtm| {
        let app = NSApplication::sharedApplication(mtm);
        for w in ids.iter().rev().filter_map(|&id| app.windowWithWindowNumber(id)) {
            w.setSharingType(NSWindowSharingType::ReadOnly);
            if w.isMiniaturized() {
                w.deminiaturize(None);
            }
        }
        if crate::winpos::background() {
            return; // an automation run never takes the user's focus
        }
        if let Some(main) = ids.first().and_then(|&id| app.windowWithWindowNumber(id)) {
            NSRunningApplication::currentApplication().activateWithOptions(NSApplicationActivationOptions::empty());
            main.makeKeyAndOrderFront(None);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rect_maps_into_the_display_that_shows_it() {
        let Some(d) = displays().into_iter().find(|d| d.main) else { return }; // no display (headless)
        assert_eq!(d.rect[..2], [0, 0], "the main display's corner is the origin");
        assert_eq!(display_under([10, 20, 100, 50]), Some((d.id, [10, 20, 100, 50])));
        let [_, _, w, h] = d.rect;
        assert_eq!(display_under([-10_000, -10_000, 5, 5]), None);
        assert_eq!(display_under(d.rect), Some((d.id, [0, 0, w as u32, h as u32])));
    }

    #[test]
    fn listed_windows_are_named_and_id_zero_is_none() {
        assert_eq!(window_owner(0), None);
        assert!(windows().iter().all(|w| w.id != 0 && w.pid > 0 && !w.title.trim().is_empty()));
    }
}
