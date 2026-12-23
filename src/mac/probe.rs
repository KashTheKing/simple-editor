//! Debug builds only: `SE_MAC_PROBE=<steps>` drives the app's own windows from inside and writes what AppKit
//! says about them to `SE_MAC_PROBE_OUT`. It needs no Screen Recording or Accessibility permission and never
//! touches the user's mouse or keyboard: events go to our own window. With `SE_BACKGROUND=1`:
//!
//! `SE_MAC_PROBE='wait 1000; dump start; dblclick 400 16; wait 500; dump zoomed; quit' simple-editor`
//!
//! Steps (points, y down): `wait <ms>`, `dump <label>`, `ui <file.png>` (what the app drew), `shot <file.png>` (the title bar's picture),
//! `click|dblclick <x> <y>`, `drag <x> <y> <dx> <dy>`, `menu <title>` (a native menu item), `zoom`, `full`,
//! `saidfull on|off` (the notifications of a full screen change alone), `close`, `quit`, `stop` (at once), `logout` (a quit event as the log-out sends it), `open <file>` (what AppKit calls for a document from Finder),
//! `panel <file.png>` (a save panel's format pop-up, never shown), `front <title>` (the window the next steps are about),
//! and the ones by what is painted, `tap Import media...`, `see Done`, `type`, `key`: `mac::walk`. A copy of the app this one starts runs `SE_MAC_PROBE_NEXT`.
//! `SE_MAC_PROBE=@<file>` reads the steps from a file, one per line, `#` in front of a comment.

use eframe::egui;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{msg_send, sel, MainThreadMarker};
use objc2_app_kit::*;
use objc2_foundation::*;
use super::app::later;
use std::cell::RefCell;
use std::io::Write;
use std::time::{Duration, Instant};

struct Run {
    steps: std::collections::VecDeque<String>,
    until: Instant,
    front: Option<String>,
    /// `mac::walk`: how long a step may wait for its text, and since when this one does.
    patience: Duration,
    since: Option<Instant>,
}

thread_local!(static RUN: RefCell<Option<Run>> = RefCell::new(std::env::var("SE_MAC_PROBE").ok().map(|s| Run {
    steps: match s.strip_prefix('@') {
        Some(f) => std::fs::read_to_string(f).unwrap_or_default().lines().map(|s| s.trim().to_string()).filter(|s| !s.is_empty() && !s.starts_with('#')).collect(),
        None => s.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
    },
    until: Instant::now(),
    front: None,
    patience: Duration::from_secs(10),
    since: None,
})));

struct UiShot(String);

/// Saves the pictures `ui` asked for, whichever window they are of.
struct Pictures;

impl egui::Plugin for Pictures {
    fn debug_name(&self) -> &'static str {
        "se-mac-probe"
    }

    fn output_hook(&mut self, output: &mut egui::FullOutput) {
        super::walk::output(output);
    }

    fn input_hook(&mut self, input: &mut egui::RawInput) {
        super::walk::input(input);
        for e in &input.events {
            let egui::Event::Screenshot { image, user_data, .. } = e else { continue };
            let Some(out) = user_data.data.as_ref().and_then(|d| d.downcast_ref::<UiShot>()) else { continue };
            let rgba = image.pixels.iter().flat_map(|c| c.to_array()).collect();
            let f = crate::media::Frame { width: image.size[0] as u32, height: image.size[1] as u32, rgba, ..Default::default() };
            say(&format!("ui {}: {}", out.0, std::fs::write(&out.0, crate::mcp::png_encode(&f)).is_ok()));
        }
    }
}

/// Before the first frame, on the window's context (again is harmless: egui keeps the first of a type).
pub fn install(ctx: &egui::Context) {
    if RUN.with(|r| r.borrow().is_some()) {
        ctx.add_plugin(Pictures);
    }
}

/// Once a frame: the next step, when the last one's wait is over.
pub fn tick(ctx: &egui::Context) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let step = RUN.with(|r| {
        let mut r = r.borrow_mut();
        let run = r.as_mut()?;
        if run.steps.is_empty() {
            return None;
        }
        ctx.request_repaint_after(Duration::from_millis(20));
        if Instant::now() < run.until {
            return None;
        }
        let s = run.steps.pop_front()?;
        run.until = Instant::now() + Duration::from_millis(60);
        let (cmd, rest) = s.split_once(' ').unwrap_or((&s, ""));
        match cmd {
            "wait" => run.until = Instant::now() + Duration::from_millis(rest.parse().unwrap_or(0)),
            "front" => run.front = Some(rest.to_string()),
            "patience" => run.patience = Duration::from_secs(rest.parse().unwrap_or(10)),
            _ => return Some((cmd.to_string(), rest.to_string(), run.front.clone())),
        }
        None
    });
    let Some((cmd, rest, front)) = step else { return };
    if let Some(done) = super::walk::step(&cmd, &rest) {
        return walked(done, format!("{cmd} {rest}"));
    }
    let viewport = ctx.input(|i| i.raw.viewports.iter().find(|(_, v)| front.is_some() && v.title == front).map_or(egui::ViewportId::ROOT, |(id, _)| *id));
    let win = front.and_then(|t| super::window::titled(&t)).or_else(super::app::main_window);
    let Some(w) = win else { return say(&format!("{cmd}: no window")) };
    let app = NSApplication::sharedApplication(mtm);
    let n: Vec<f64> = rest.split_whitespace().filter_map(|v| v.parse().ok()).collect();
    match (cmd.as_str(), n.as_slice()) {
        ("dump", _) => dump(&rest, &app),
        ("ui", _) => ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Screenshot(egui::UserData::new(UiShot(rest)))),
        ("shot", _) => say(&format!("shot {rest}: {}", shot(&w, &rest))),
        // one event a frame, as fingers do it
        ("click", &[x, y]) => next(&[format!("move {x} {y}"), format!("down {x} {y} 1"), format!("up {x} {y} 1")]),
        ("dblclick", &[x, y]) => next(&[
            format!("move {x} {y}"), format!("down {x} {y} 1"), format!("up {x} {y} 1"), format!("down {x} {y} 2"), format!("up {x} {y} 2"),
        ]),
        ("drag", &[x, y, dx, dy]) => {
            next(&[format!("move {x} {y}"), format!("down {x} {y} 1"), format!("held {} {}", x + dx / 2.0, y + dy / 2.0), format!("held {} {}", x + dx, y + dy)])
        }
        ("move", &[x, y]) => post(&app, &w, NSEventType::MouseMoved, (x, y), 0),
        ("held", &[x, y]) => post(&app, &w, NSEventType::LeftMouseDragged, (x, y), 1),
        ("down", &[x, y, c]) => post(&app, &w, NSEventType::LeftMouseDown, (x, y), c as isize),
        ("up", &[x, y, c]) => post(&app, &w, NSEventType::LeftMouseUp, (x, y), c as isize),
        ("panel", _) => say(&format!("panel: {}", super::dialogs::check(mtm, &rest))),
        ("menu", _) => say(&format!("menu {rest}: {}", choose(&app, &rest))),
        ("zoom", _) => w.performZoom(None),
        ("full", _) => w.toggleFullScreen(None),
        // what AppKit tells winit when the green button is used, without taking over the user's screen
        ("saidfull", _) => {
            let (will, did) = if rest == "on" {
                (sel!(windowWillEnterFullScreen:), sel!(windowDidEnterFullScreen:))
            } else {
                (sel!(windowWillExitFullScreen:), sel!(windowDidExitFullScreen:))
            };
            if let Some(d) = w.delegate() {
                let none: Option<&NSNotification> = None;
                // SAFETY: NSWindowDelegate's methods; winit's ignore the notification
                unsafe {
                    let _: *mut AnyObject = msg_send![&*d, performSelector: will, withObject: none];
                    let _: *mut AnyObject = msg_send![&*d, performSelector: did, withObject: none];
                }
            }
        }
        ("close", _) => w.performClose(None),
        ("stop", _) => std::process::exit(0), // (no questions about unsaved work)
        ("quit", _) => later(|mtm| NSApplication::sharedApplication(mtm).terminate(None)),
        ("logout", _) => later(|_| send_event(b"quit", |e| {
            let why = NSAppleEventDescriptor::descriptorWithEnumCode(u32::from_be_bytes(*b"rlgo"));
            // SAFETY: a descriptor and a four-char code (objc2-foundation leaves the method out)
            unsafe { msg_send![e, setAttributeDescriptor: &*why, forKeyword: u32::from_be_bytes(*b"why?")] }
        })),
        // (not a real event: AppKit activates an app that gets one, and this must not take the user's focus)
        ("open", _) => later(move |mtm| {
            let app = NSApplication::sharedApplication(mtm);
            if let Some(d) = app.delegate() {
                d.application_openURLs(&app, &NSArray::from_retained_slice(&[NSURL::fileURLWithPath(&NSString::from_str(&rest))]));
            }
        }),
        _ => say(&format!("{cmd} {rest}: not a step")),
    }
}

/// A `mac::walk` step was done, or waits for its text: again next time, until the patience is over.
fn walked(done: Result<(), String>, step: String) {
    let fail = RUN.with(|r| {
        let mut r = r.borrow_mut();
        let run = r.as_mut()?;
        let Err(why) = done else {
            run.since = None;
            // a second press in the same place soon after is a double click
            run.until = Instant::now() + Duration::from_millis(if step.contains("tap ") || step.starts_with("beside") { 400 } else { 100 });
            return None;
        };
        if run.since.get_or_insert_with(Instant::now).elapsed() < run.patience {
            run.steps.push_front(step);
            return None;
        }
        run.steps = ["ui FAIL.png", "wait 500", "texts FAIL.txt", "wait 500", "stop"].map(String::from).into();
        Some(format!("FAIL {step}: {why}"))
    });
    if let Some(f) = fail {
        say(&f);
    }
}

/// A core Apple event to this very process, through the queue every one comes in by.
fn send_event(id: &[u8; 4], fill: impl FnOnce(&NSAppleEventDescriptor)) {
    let me = NSAppleEventDescriptor::currentProcessDescriptor();
    let (class, id) = (u32::from_be_bytes(*b"aevt"), u32::from_be_bytes(*id));
    // SAFETY: AppKit's own constructor; kAutoGenerateReturnID, kAnyTransactionID
    let e: Retained<NSAppleEventDescriptor> = unsafe {
        msg_send![objc2::class!(NSAppleEventDescriptor), appleEventWithEventClass: class, eventID: id, targetDescriptor: &*me, returnID: -1i16, transactionID: 0i32]
    };
    fill(&e);
    if let Err(e) = e.sendEventWithOptions_timeout_error(NSAppleEventSendOptions::NoReply, 5.0) {
        say(&format!("event: {}", e.localizedDescription()));
    }
}

fn say(line: &str) {
    let Some(out) = std::env::var_os("SE_MAC_PROBE_OUT") else { return eprintln!("probe: {line}") };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(out) {
        let _ = writeln!(f, "{line}");
    }
}

fn post(app: &NSApplication, w: &NSWindow, kind: NSEventType, (x, y): (f64, f64), clicks: isize) {
    let at = NSPoint::new(x, w.frame().size.height - y);
    let e = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind, at, NSEventModifierFlags::empty(), NSProcessInfo::processInfo().systemUptime(), w.windowNumber(), None, 0, clicks, 1.0,
    );
    if let Some(e) = e {
        app.postEvent_atStart(&e, false);
    }
}

fn next(steps: &[String]) {
    RUN.with(|r| {
        if let Some(run) = r.borrow_mut().as_mut() {
            steps.iter().rev().for_each(|s| run.steps.push_front(s.clone()));
        }
    });
}

fn choose(app: &NSApplication, title: &str) -> String {
    let Some(bar) = app.mainMenu() else { return "no menu bar".into() };
    for top in bar.itemArray() {
        let Some(m) = top.submenu() else { continue };
        m.update();
        for (i, item) in m.itemArray().iter().enumerate() {
            if item.title().to_string() == title {
                let on = item.isEnabled();
                if on {
                    m.performActionForItemAtIndex(i as isize);
                }
                return if on { "chosen".into() } else { "greyed out".into() };
            }
        }
    }
    "not there".into()
}

fn dump(label: &str, app: &NSApplication) {
    say(&format!("== {label} (pid {}): active {} policy {} icon {:?}", std::process::id(), app.isActive(), app.activationPolicy().0,
        app.applicationIconImage().map(|i| (i.size().width, i.representations().iter().map(|r| r.pixelsWide()).max()))));
    for w in app.windows() {
        let (f, m) = (w.frame(), w.styleMask());
        say(&format!(
            "window {:?} id {} visible {} key {} main {} at {},{} {}x{} zoomed {} minimized {} full {} level {} alpha {} edited {} titled {} fullsize {} behavior {} shadow {} scale {} look {:?}",
            w.title().to_string(), w.windowNumber(), w.isVisible(), w.isKeyWindow(), w.isMainWindow(), f.origin.x, f.origin.y, f.size.width, f.size.height,
            w.isZoomed(), w.isMiniaturized(), m.contains(NSWindowStyleMask::FullScreen), w.level(), w.alphaValue(), w.isDocumentEdited(),
            m.contains(NSWindowStyleMask::Titled), m.contains(NSWindowStyleMask::FullSizeContentView), w.collectionBehavior().0, w.hasShadow(), w.backingScaleFactor(),
            w.appearance().map(|a| a.name().to_string()),
        ));
        for k in [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton] {
            if let Some(b) = w.standardWindowButton(k) {
                // SAFETY: getters on live views
                let r = b.convertRect_toView(b.bounds(), None);
                say(&format!("  button {} at x {} y {} (down) {}x{} hidden {} enabled {}", k.0, r.origin.x, f.size.height - r.origin.y - r.size.height,
                    r.size.width, r.size.height, b.isHiddenOrHasHiddenAncestor(), b.isEnabled()));
            }
        }
        // who gets a press in the title row, away from the buttons
        if let Some(v) = unsafe { w.contentView().and_then(|c| c.superview()) } {
            let hit = v.hitTest(NSPoint::new(f.size.width / 2.0, f.size.height - 16.0));
            say(&format!("  title row press goes to {}, moves the window by itself: {}", hit.as_ref().map_or("nothing".into(), |h| h.class().name().to_string_lossy().into_owned()),
                hit.is_some_and(|h| h.mouseDownCanMoveWindow())));
        }
    }
    if let Some(bar) = app.mainMenu() {
        for top in bar.itemArray() {
            let Some(m) = top.submenu() else { continue };
            m.update();
            let items: Vec<String> = m.itemArray().iter().map(|i| if i.isSeparatorItem() { "-".into() } else {
                format!("{}{}{}", i.title(), if i.keyEquivalent().is_empty() { String::new() } else { format!(" [{} {:x}]", i.keyEquivalent(), i.keyEquivalentModifierMask().0 >> 17) }, if i.isEnabled() { "" } else { " (off)" })
            }).collect();
            say(&format!("menu {:?}: {}", m.title().to_string(), items.join(" | ")));
        }
    }
}

/// The title bar as AppKit draws it over our content, clear where our content shows. (Not a screen capture, so
/// no permission; put it over a `--screenshot` of the same size to see the two together.)
fn shot(w: &NSWindow, out: &str) -> &'static str {
    // SAFETY: getters on live views
    let bar = w.standardWindowButton(NSWindowButton::CloseButton).and_then(|b| unsafe { b.superview()?.superview() });
    let Some(bar) = bar else { return "no title bar" };
    let Some(rep) = bar.bitmapImageRepForCachingDisplayInRect(bar.bounds()) else { return "no picture" };
    bar.cacheDisplayInRect_toBitmapImageRep(bar.bounds(), &rep);
    // SAFETY: no properties
    let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) };
    png.filter(|p| std::fs::write(out, p.to_vec()).is_ok()).map_or("not written", |_| "written")
}
