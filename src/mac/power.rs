//! What the app tells macOS about its work: "somebody is watching this" or "finish this", so the app is not
//! napped (timers held back, on the efficiency cores) in the background and the Mac does not fall asleep in the
//! middle of an export; and what macOS tells the app: memory is short.

use dispatch2::{DispatchObject, DispatchRetained, DispatchSource};
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};

/// Work in progress, until dropped. Any number at a time.
pub struct Hold(Retained<ProtocolObject<dyn NSObjectProtocol>>);
// SAFETY: an opaque token; NSProcessInfo takes and gives it back on any thread.
unsafe impl Send for Hold {}

impl Drop for Hold {
    fn drop(&mut self) {
        // SAFETY: the token `begin` got, ended once
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}

fn begin(o: NSActivityOptions, reason: &str) -> Hold {
    Hold(NSProcessInfo::processInfo().beginActivityWithOptions_reason(o, &NSString::from_str(reason)))
}

/// A job that has to finish (an export, a burn): the Mac stays awake, its display may go dark.
pub fn work(reason: &str) -> Hold {
    begin(NSActivityOptions::UserInitiated, reason)
}

/// Playback or a recording: exact timers, and the display stays on.
pub fn media(reason: &str) -> Hold {
    begin(NSActivityOptions::UserInteractive | NSActivityOptions::IdleDisplaySleepDisabled, reason)
}

/// Is something playing or being recorded? Called every frame; does something only when that changes.
pub fn keep_media(on: bool) {
    static HELD: Mutex<Option<Hold>> = Mutex::new(None);
    let mut h = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if on != h.is_some() {
        *h = on.then(|| media("Playing or recording"));
    }
}

static PRESSURE: AtomicU8 = AtomicU8::new(0);
static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// How short memory is: 0 fine, 1 getting short, 2 very short.
pub fn memory_pressure() -> u8 {
    PRESSURE.load(Ordering::Relaxed)
}

fn pressure_now(flags: usize) {
    let level = match flags {
        f if f & 4 != 0 => 2, // DISPATCH_MEMORYPRESSURE_CRITICAL
        f if f & 2 != 0 => 1, // _WARN
        _ => 0,
    };
    if PRESSURE.swap(level, Ordering::Relaxed) != level {
        if let Some(w) = WAKE.get() {
            w();
        }
    }
}

#[cfg(test)]
pub fn set_memory_pressure(level: u8) {
    PRESSURE.store(level, Ordering::Relaxed);
}

/// Follow the system's memory pressure from here on (once); `wake` runs on a system thread at each change.
pub fn watch_memory(wake: impl Fn() + Send + Sync + 'static) {
    static SOURCE: OnceLock<DispatchRetained<DispatchSource>> = OnceLock::new();
    if WAKE.set(Box::new(wake)).is_err() {
        return;
    }
    extern "C" fn changed(_: *mut c_void) {
        if let Some(s) = SOURCE.get() {
            pressure_now(s.data());
        }
    }
    // SAFETY: a memory pressure source has no handle; its mask is the three levels; no queue = a global one. The
    // handler reads statics only. It is never released, so it cannot be freed while suspended.
    unsafe {
        let kind = &dispatch2::_dispatch_source_type_memorypressure as *const _ as *mut _;
        let s = SOURCE.get_or_init(|| DispatchSource::new(kind, 0, 1 | 2 | 4, None));
        s.set_event_handler_f(changed);
        s.resume();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the system holds for this process, by reason (`pmset -g assertions` names each).
    fn held(reason: &str) -> String {
        let o = std::process::Command::new("/usr/bin/pmset").args(["-g", "assertions"]).output().unwrap();
        let mine = format!("pid {}(", std::process::id());
        String::from_utf8_lossy(&o.stdout).lines().filter(|l| l.contains(&mine) && l.contains(reason)).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn the_mac_stays_awake_for_exactly_as_long_as_the_work() {
        assert!(held("se-test-export").is_empty());
        let w = std::thread::spawn(|| work("se-test-export")).join().unwrap();
        let v = held("se-test-export");
        assert!(v.contains("PreventUserIdleSystemSleep") && !v.contains("Display"), "{v}");
        drop(w);
        assert!(held("se-test-export").is_empty());
        let m = media("se-test-play");
        assert!(held("se-test-play").contains("PreventUserIdleDisplaySleep"), "{}", held("se-test-play"));
        drop(m);
        assert!(held("se-test-play").is_empty());
    }

    #[test]
    fn memory_pressure_wakes_once_per_change() {
        static WOKEN: AtomicU8 = AtomicU8::new(0);
        watch_memory(|| drop(WOKEN.fetch_add(1, Ordering::Relaxed)));
        assert!(watch_source_is_live());
        pressure_now(1);
        let n = WOKEN.load(Ordering::Relaxed);
        pressure_now(2);
        pressure_now(2);
        assert_eq!((memory_pressure(), WOKEN.load(Ordering::Relaxed) - n), (1, 1));
        pressure_now(4);
        assert_eq!(memory_pressure(), 2);
        pressure_now(1);
        assert_eq!((memory_pressure(), WOKEN.load(Ordering::Relaxed) - n), (0, 3));
    }
    fn watch_source_is_live() -> bool {
        WAKE.get().is_some()
    }
}
