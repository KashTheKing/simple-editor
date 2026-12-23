//! What macOS lets us record (System Settings > Privacy & Security): the screen, the microphone, a camera.
//!
//! Looking never asks: `screen` / `device` only report. The question macOS shows is ours to trigger - from the
//! Allow button and from Record, never because a pane opened - and it is shown once: after a No (or for the
//! screen, always) the way in is System Settings, which `open_settings` opens at the right page.

use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaType, AVMediaTypeAudio, AVMediaTypeVideo};
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use std::sync::atomic::{AtomicBool, Ordering};

/// A thing macOS guards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The screen, other apps' windows and the sound they make (one switch since macOS 15).
    Screen,
    Mic,
    Camera,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Access {
    #[default]
    Allowed,
    /// Never asked: asking shows macOS's question.
    NotAsked,
    /// Turned off (or by a policy): only System Settings can turn it on.
    Denied,
    /// The screen only: asked in this run. macOS applies the answer when the app starts again.
    Restart,
}

/// What an error says when the screen can't be recorded.
pub const SCREEN_OFF: &str = "Simple Editor isn't allowed to record the screen. Turn it on in System Settings, \
                              Privacy & Security, Screen & System Audio Recording, then restart Simple Editor.";
pub const MIC_OFF: &str = "Simple Editor isn't allowed to use the microphone. Turn it on in System Settings, Privacy & Security, Microphone.";
pub const CAMERA_OFF: &str = "Simple Editor isn't allowed to use the camera. Turn it on in System Settings, Privacy & Security, Camera.";

static SCREEN_ASKED: AtomicBool = AtomicBool::new(false);

pub fn of(kind: Kind) -> Access {
    match kind {
        // "never asked" and "off" look the same from here; asking again is harmless (macOS stays quiet)
        Kind::Screen if CGPreflightScreenCaptureAccess() => Access::Allowed,
        Kind::Screen if SCREEN_ASKED.load(Ordering::Relaxed) => Access::Restart,
        Kind::Screen => Access::NotAsked,
        Kind::Mic | Kind::Camera => {
            let Some(t) = media(kind) else { return Access::Allowed };
            // SAFETY: a query with one of AVFoundation's own media types
            match unsafe { AVCaptureDevice::authorizationStatusForMediaType(t) } {
                AVAuthorizationStatus::Authorized => Access::Allowed,
                AVAuthorizationStatus::NotDetermined => Access::NotAsked,
                _ => Access::Denied,
            }
        }
    }
}

fn media(kind: Kind) -> Option<&'static AVMediaType> {
    // SAFETY: constants AVFoundation exports on every macOS we run on
    unsafe {
        match kind {
            Kind::Mic => AVMediaTypeAudio,
            _ => AVMediaTypeVideo,
        }
    }
}

/// Show macOS's question (the user pressed Allow or Record). `answered` runs when they have replied, on any thread -
/// at once when there is nothing left to ask. For the screen the reply only counts after a restart.
pub fn ask(kind: Kind, answered: impl Fn(bool) + 'static) {
    if of(kind) == Access::Allowed {
        return answered(true);
    }
    match (kind, media(kind)) {
        (Kind::Screen, _) => {
            SCREEN_ASKED.store(true, Ordering::Relaxed);
            answered(CGRequestScreenCaptureAccess());
        }
        (_, Some(t)) => {
            let done = RcBlock::new(move |ok: Bool| answered(ok.as_bool()));
            // SAFETY: one of AVFoundation's media types; the block is copied by the callee
            unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(t, &done) };
        }
        _ => answered(true),
    }
}

/// `ask` for a background thread that can't go on without the answer (a voiceover take, dictation): waits up to
/// two minutes. The error says what to do.
pub fn need(kind: Kind) -> Result<(), String> {
    let off = || {
        match kind {
            Kind::Screen => SCREEN_OFF,
            Kind::Mic => MIC_OFF,
            Kind::Camera => CAMERA_OFF,
        }
        .to_string()
    };
    match of(kind) {
        Access::Allowed => return Ok(()),
        Access::NotAsked if kind != Kind::Screen => {}
        _ => return Err(off()),
    }
    let (tx, rx) = std::sync::mpsc::channel();
    ask(kind, move |ok| {
        let _ = tx.send(ok);
    });
    match rx.recv_timeout(std::time::Duration::from_secs(120)) {
        Ok(true) => Ok(()),
        _ => Err(off()),
    }
}

/// The page of System Settings with the switch.
pub fn settings_url(kind: Kind) -> &'static str {
    match kind {
        Kind::Screen => "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
        Kind::Mic => "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
        Kind::Camera => "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera",
    }
}

pub fn open_settings(kind: Kind) -> bool {
    crate::mac::workspace::open(settings_url(kind))
}

/// Start the app again, with `project`, as soon as this process has ended.
pub fn reopen_after_exit(project: Option<&std::path::Path>) {
    let Ok(exe) = std::env::current_exe() else { return };
    let _ = reopen_command(&exe, project).spawn();
}

fn reopen_command(exe: &std::path::Path, project: Option<&std::path::Path>) -> std::process::Command {
    let bundle = exe.ancestors().nth(3).filter(|p| p.extension().is_some_and(|e| e == "app"));
    // a shell waits for us, and -n: `open` on a running app only brings that to the front, also when it is one of our
    // player windows
    let mut c = std::process::Command::new("/bin/sh");
    c.args(["-c", "while /bin/kill -0 $0 2>/dev/null; do sleep 0.1; done; exec \"$@\""]).arg(std::process::id().to_string());
    match bundle {
        Some(b) => c.arg("/usr/bin/open").arg("-n").arg(b).args(project.map(|_| "--args")),
        None => c.arg(exe),
    };
    c.args(project).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    use std::os::unix::process::CommandExt;
    c.process_group(0);
    c
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Restart: the next copy starts only when this one is gone, with the project it had open.
    #[test]
    fn the_app_opens_again_after_it_has_ended() {
        let note = std::env::temp_dir().join(format!("se-reopen-{}", std::process::id()));
        let mut c = crate::mac::main_test::child("reopen").env("SE_REOPEN_NOTE", &note).spawn().unwrap();
        let first = c.id();
        c.wait().unwrap();
        let t = std::time::Instant::now();
        let read = || std::fs::read_to_string(&note).unwrap_or_default();
        while read().lines().count() < 2 && t.elapsed().as_secs() < 20 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let got = read();
        let _ = std::fs::remove_file(&note);
        assert_eq!(got, format!("{first}\n/p/My Film.sedit false\n"));
    }

    /// With a player window of ours still open, `open` without -n would only bring that one to the front.
    #[test]
    fn restart_opens_a_copy_of_its_own() {
        let c = reopen_command(std::path::Path::new("/A/Simple Editor.app/Contents/MacOS/simple-editor"), Some(std::path::Path::new("/p/a.sedit")));
        let args: Vec<_> = c.get_args().skip(3).map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["/usr/bin/open", "-n", "/A/Simple Editor.app", "--args", "/p/a.sedit"]);
        let c = reopen_command(std::path::Path::new("/t/debug/simple-editor"), None);
        assert_eq!(c.get_args().last().unwrap(), "/t/debug/simple-editor");
    }

    /// The child: the first copy asks for the second; the second notes what it was given.
    pub fn reopen() {
        let note = std::path::PathBuf::from(std::env::var_os("SE_REOPEN_NOTE").unwrap());
        match std::env::args().nth(1) {
            None => {
                std::fs::write(&note, format!("{}\n", std::process::id())).unwrap();
                reopen_after_exit(Some(std::path::Path::new("/p/My Film.sedit")));
                std::thread::sleep(std::time::Duration::from_millis(400)); // still closing
            }
            Some(project) => {
                let first = std::fs::read_to_string(&note).unwrap();
                let alive = crate::mac::proc::alive(first.trim().parse().unwrap());
                std::fs::write(&note, format!("{first}{project} {alive}\n")).unwrap();
            }
        }
    }

    /// Whatever this machine allows, looking answers (and shows nothing), and an allowed kind is never asked for.
    #[test]
    fn looking_never_asks() {
        for k in [Kind::Screen, Kind::Mic, Kind::Camera] {
            let a = of(k);
            assert_ne!(a, Access::Restart, "nobody asked in this run");
            if a == Access::Allowed {
                assert_eq!(need(k), Ok(()));
                let (tx, rx) = std::sync::mpsc::channel();
                ask(k, move |ok| tx.send(ok).unwrap());
                assert_eq!(rx.try_recv(), Ok(true), "answered at once");
            } else if a == Access::Denied || k == Kind::Screen {
                assert!(need(k).unwrap_err().contains("System Settings"));
            }
            assert!(settings_url(k).starts_with("x-apple.systempreferences:"));
        }
    }
}
