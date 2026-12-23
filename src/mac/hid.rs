//! Reading one maker's HID devices (a jog / shuttle controller) through IOKit's HID manager, on the calling
//! thread: `watch` runs until told to stop, sleeping in the thread's run loop while nothing is plugged in or
//! turned. Only that maker's devices are opened: asking for keyboards would bring up a privacy prompt.

use objc2_core_foundation::{kCFRunLoopDefaultMode, CFDictionary, CFNumber, CFRunLoop, CFRunLoopRunResult, CFString, CFType};
use std::ffi::{c_void, CStr};
use std::ptr::NonNull;

type ManagerRef = *mut c_void;
type DeviceRef = *mut c_void;
/// kIOHIDOptionsTypeNone: shared, as the Windows reader opens it.
const SHARED: u32 = 0;

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOHIDManagerCreate(allocator: *const c_void, options: u32) -> ManagerRef;
    fn IOHIDManagerSetDeviceMatching(m: ManagerRef, matching: *const c_void);
    fn IOHIDManagerRegisterDeviceMatchingCallback(m: ManagerRef, f: DeviceCallback, ctx: *mut c_void);
    fn IOHIDManagerRegisterDeviceRemovalCallback(m: ManagerRef, f: DeviceCallback, ctx: *mut c_void);
    fn IOHIDManagerScheduleWithRunLoop(m: ManagerRef, rl: *const c_void, mode: *const c_void);
    fn IOHIDManagerUnscheduleFromRunLoop(m: ManagerRef, rl: *const c_void, mode: *const c_void);
    fn IOHIDDeviceOpen(d: DeviceRef, options: u32) -> i32;
    fn IOHIDDeviceClose(d: DeviceRef, options: u32) -> i32;
    fn IOHIDDeviceGetProperty(d: DeviceRef, key: *const c_void) -> *const c_void;
    fn IOHIDDeviceScheduleWithRunLoop(d: DeviceRef, rl: *const c_void, mode: *const c_void);
    fn IOHIDDeviceUnscheduleFromRunLoop(d: DeviceRef, rl: *const c_void, mode: *const c_void);
    fn IOHIDDeviceRegisterInputReportCallback(d: DeviceRef, buf: *mut u8, len: isize, f: Option<ReportCallback>, ctx: *mut c_void);
    fn CFRelease(o: *const c_void);
}

type DeviceCallback = extern "C" fn(ctx: *mut c_void, result: i32, sender: *mut c_void, device: DeviceRef);
type ReportCallback = extern "C" fn(ctx: *mut c_void, result: i32, sender: *mut c_void, kind: u32, id: u32, report: *mut u8, len: isize);

/// What `watch` hears.
#[derive(Debug, PartialEq)]
pub enum Event<'a> {
    /// A device is open: its product id.
    Opened(u16),
    /// One input report (without a report id in front, for a device that has none).
    Report(&'a [u8]),
    /// The open device went away; the next one there, if any, is opened.
    Closed,
}

struct Watch<'a> {
    on: &'a dyn Fn(Event),
    /// Plugged in, in order of arrival; the first that opens is the one read.
    present: Vec<DeviceRef>,
    open: Option<DeviceRef>,
    buf: [u8; 64],
}

fn product(d: DeviceRef) -> u16 {
    let k = CFString::from_static_str("ProductID");
    // SAFETY: "Get" rule: a borrowed CFNumber (or null), alive as long as the device
    let v = unsafe { IOHIDDeviceGetProperty(d, (&*k as *const CFString).cast()).cast::<CFType>().as_ref() };
    v.and_then(|v| v.downcast_ref::<CFNumber>()).and_then(|n| n.as_i64()).unwrap_or(0) as u16
}

fn run_loop() -> *const c_void {
    CFRunLoop::current().map_or(std::ptr::null(), |r| (&*r as *const CFRunLoop).cast())
}
fn mode() -> *const c_void {
    // SAFETY: a constant of CoreFoundation's, set before any code of ours runs
    unsafe { kCFRunLoopDefaultMode }.map_or(std::ptr::null(), |m| (m as *const CFString).cast())
}

impl Watch<'_> {
    /// Open the first device that lets us (another program may hold one exclusively).
    fn open_next(&mut self) {
        if self.open.is_some() {
            return;
        }
        let ctx: *mut c_void = (self as *mut Self).cast();
        for d in self.present.clone() {
            // SAFETY: a device the manager reported and has not taken away; `buf` and `self` outlive the callback,
            // which `close` (and the end of `watch`) takes off before they go
            unsafe {
                if IOHIDDeviceOpen(d, SHARED) != 0 {
                    continue;
                }
                IOHIDDeviceRegisterInputReportCallback(d, self.buf.as_mut_ptr(), self.buf.len() as isize, Some(on_report), ctx);
                IOHIDDeviceScheduleWithRunLoop(d, run_loop(), mode());
            }
            self.open = Some(d);
            (self.on)(Event::Opened(product(d)));
            return;
        }
    }
    fn close(&mut self) {
        let Some(d) = self.open.take() else { return };
        // SAFETY: opened by `open_next`; still a valid object inside its removal callback
        unsafe {
            IOHIDDeviceRegisterInputReportCallback(d, self.buf.as_mut_ptr(), self.buf.len() as isize, None, std::ptr::null_mut());
            IOHIDDeviceUnscheduleFromRunLoop(d, run_loop(), mode());
            IOHIDDeviceClose(d, SHARED);
        }
        (self.on)(Event::Closed);
    }
}

extern "C" fn on_added(ctx: *mut c_void, _: i32, _: *mut c_void, d: DeviceRef) {
    // SAFETY: `ctx` is `watch`'s own `Watch`; the run loop calls back on its thread, one call at a time
    let w = unsafe { &mut *ctx.cast::<Watch>() };
    w.present.push(d);
    w.open_next();
}
extern "C" fn on_removed(ctx: *mut c_void, _: i32, _: *mut c_void, d: DeviceRef) {
    // SAFETY: as above
    let w = unsafe { &mut *ctx.cast::<Watch>() };
    w.present.retain(|p| *p != d);
    if w.open == Some(d) {
        w.close();
        w.open_next();
    }
}
extern "C" fn on_report(ctx: *mut c_void, result: i32, _: *mut c_void, _: u32, _: u32, report: *mut u8, len: isize) {
    let Some(p) = NonNull::new(report).filter(|_| result == 0 && len > 0) else { return };
    // SAFETY: as above, and the system's own pointer and length for this report
    let (w, r) = unsafe { (&*ctx.cast::<Watch>(), std::slice::from_raw_parts(p.as_ptr(), len as usize)) };
    (w.on)(Event::Report(r));
}

/// Read devices of `vendor` until `stop` says so (asked every other second, and after each event).
pub fn watch(vendor: u16, stop: &dyn Fn() -> bool, on: &dyn Fn(Event)) {
    watch_matching(c"VendorID", vendor, stop, on)
}

fn watch_matching(property: &CStr, value: u16, stop: &dyn Fn() -> bool, on: &dyn Fn(Event)) {
    let key = CFString::from_str(&property.to_string_lossy());
    let matching = CFDictionary::from_slices(&[&*key], &[&*CFNumber::new_i32(value as i32)]);
    let mut w = Box::new(Watch { on, present: Vec::new(), open: None, buf: [0; 64] });
    let ctx: *mut c_void = (&mut *w as *mut Watch).cast();
    // SAFETY: the manager lives and is scheduled on this thread only; every callback is gone before `w` is
    unsafe {
        let m = IOHIDManagerCreate(std::ptr::null(), SHARED);
        if m.is_null() {
            return;
        }
        IOHIDManagerSetDeviceMatching(m, (&*matching as *const CFDictionary<CFString, CFNumber>).cast());
        IOHIDManagerRegisterDeviceMatchingCallback(m, on_added, ctx);
        IOHIDManagerRegisterDeviceRemovalCallback(m, on_removed, ctx);
        IOHIDManagerScheduleWithRunLoop(m, run_loop(), mode());
        while !stop() {
            let r = CFRunLoop::run_in_mode(kCFRunLoopDefaultMode, 2.0, true);
            if r == CFRunLoopRunResult::Finished {
                break; // no source left to wait for: never spin
            }
            (*ctx.cast::<Watch>()).open_next(); // one another program held a moment ago
        }
        (*ctx.cast::<Watch>()).close();
        IOHIDManagerUnscheduleFromRunLoop(m, run_loop(), mode());
        CFRelease(m);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn reports_reach_the_listener_and_errors_do_not() {
        let got = RefCell::new(Vec::new());
        let on = |e: Event| {
            if let Event::Report(r) = e {
                got.borrow_mut().push(r.to_vec());
            }
        };
        let mut w = Watch { on: &on, present: Vec::new(), open: None, buf: [0; 64] };
        let ctx: *mut c_void = (&mut w as *mut Watch).cast();
        let mut r = [0xFDu8, 200, 0, 5, 1];
        on_report(ctx, 0, std::ptr::null_mut(), 0, 0, r.as_mut_ptr(), 5);
        on_report(ctx, -1, std::ptr::null_mut(), 0, 0, r.as_mut_ptr(), 5);
        on_report(ctx, 0, std::ptr::null_mut(), 0, 0, std::ptr::null_mut(), 0);
        assert_eq!(*got.borrow(), [vec![0xFD, 200, 0, 5, 1]]);
    }

    /// Nothing plugged in: it waits asleep and stops when told (a vendor no device has).
    #[test]
    fn it_waits_without_a_device_and_stops() {
        let n = std::cell::Cell::new(0);
        let t = std::time::Instant::now();
        watch(0xFFFE, &|| n.replace(n.get() + 1) >= 1, &|e| panic!("{e:?}"));
        assert!((1.5..10.0).contains(&t.elapsed().as_secs_f64()), "one two-second wait, not a spin: {:?}", t.elapsed());
    }
}
