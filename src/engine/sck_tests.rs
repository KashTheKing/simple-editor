use super::*;
use crate::mac::capturekit::tests::picture_sample;
use crate::mac::pixels::tests::{nv12, RED};
use objc2_screen_capture_kit::SCFrameStatus;

/// May this process record the screen? A test that needs it skips without (and never asks).
pub fn allowed() -> bool {
    let ok = crate::mac::access::of(crate::mac::access::Kind::Screen) == crate::mac::access::Access::Allowed;
    if !ok {
        println!("skipped: no Screen Recording permission");
    }
    ok
}

/// Synthetic pictures handed to the same receiver ScreenCaptureKit and the camera call:
/// `moving`: red with a white bar that walks right 4 px a picture; `still`: one picture, then "nothing changed";
/// `camera`: left half white, right half black; `ends`: ten pictures, then the user stops the sharing.
pub struct Pattern {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct SendReceiver(objc2::rc::Retained<Receiver>);
// SAFETY: its ivars are Send + Sync and the object is only called
unsafe impl Send for SendReceiver {}

impl Pattern {
    pub fn start(what: &str, (w, h): (usize, usize), fps: u32, to: objc2::rc::Retained<Receiver>) -> Pattern {
        let stop = Arc::new(AtomicBool::new(false));
        let (s, what, to) = (stop.clone(), what.to_string(), SendReceiver(to));
        let thread = std::thread::spawn(move || {
            let to = to; // the wrapper, not its field, moves in
            for i in 0.. {
                if s.load(Ordering::SeqCst) {
                    return;
                }
                let bar = i * 4 % w;
                let p = nv12(w, h, |x, _| match what.as_str() {
                    "camera" => if x < w / 2 { (235, 128, 128) } else { (16, 128, 128) },
                    "moving" if (bar..bar + 16).contains(&x) => (235, 128, 128),
                    _ => RED,
                });
                let status = match what.as_str() {
                    "camera" => None,
                    "still" if i > 0 => Some(SCFrameStatus::Idle),
                    _ => Some(SCFrameStatus::Complete),
                };
                to.0.handler().sample(&picture_sample(&p, status), false);
                if what == "ends" && i == 10 {
                    to.0.handler().stopped("Screen sharing was stopped from the menu bar.".into());
                    return;
                }
                std::thread::sleep(Duration::from_secs_f64(1.0 / fps as f64));
            }
        });
        Pattern { stop, thread: Some(thread) }
    }
}

impl Drop for Pattern {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.thread.take().map(|t| t.join());
    }
}

/// The list never offers our own windows (recording the recorder is never what you want).
#[test]
fn app_list_skips_our_own_windows() {
    let me = std::process::id();
    assert!(app_windows().iter().all(|w| w.pid != me && !w.title.is_empty()));
    assert!(exe_name(me).starts_with("simple"), "{}", exe_name(me));
    assert_eq!(exe_name(u32::MAX), "");
    assert!(!window_alive(0));
}

/// Whatever windows are open now have an owner and their app's icon.
#[test]
fn listed_windows_have_icons() {
    for w in app_windows().iter().filter(|w| window_alive(w.hwnd)) {
        let Some(f) = window_icon(w.hwnd) else { panic!("no icon for {w:?}") };
        assert_eq!((f.size, f.rgba.len()), ([32, 32], 32 * 32 * 4));
        assert!(f.rgba.chunks_exact(4).any(|p| p[3] > 0), "a blank icon for {w:?}");
    }
}

#[test]
fn the_frame_pipe_carries_bytes_and_ends() {
    use std::io::{Read, Write};
    let (mut r, mut w) = frame_pipe().unwrap();
    w.write_all(b"frame").unwrap();
    drop(w);
    let mut got = Vec::new();
    r.read_to_end(&mut got).unwrap();
    assert_eq!(got, b"frame");
}

#[test]
fn sizes_and_places_are_even_and_meet() {
    assert_eq!(preview_size((1280, 720)), (320, 180));
    assert_eq!(preview_size((3456, 2234)), (432, 278));
    assert_eq!(preview_size((480, 270)), (480, 270));
    // a region across two displays side by side, the right one starting at an odd point
    let d = [(1, [0, 0, 1001, 800]), (2, [1001, 100, 1920, 1080])];
    assert_eq!(area_parts([900, 50, 300, 200], &d), [(1, [900, 50, 101, 200]), (2, [1001, 100, 199, 150])]);
    assert!(area_parts([-500, 0, 100, 100], &d).is_empty());
    let (a, b) = (place([0.0, 0.0, 101.0, 200.0], (300, 200)), place([101.0, 50.0, 199.0, 150.0], (300, 200)));
    assert_eq!((a, b), ([0, 0, 102, 200], [102, 50, 198, 150]), "no gap, no overlap");
    assert_eq!(place([298.7, 0.0, 9.0, 9.0], (300, 200)), [298, 0, 2, 10]);
}

fn part(p: &Pixels, at: [usize; 4], kind: Kind) -> Part {
    let pictures = Arc::new(Latest::default());
    pictures.put(p.clone());
    Part { pictures, at, kind }
}

/// Luma at (x, y).
fn y(p: &Pixels, x: usize, r: usize) -> i32 {
    p.read(|pl| pl[0].0[r * pl[0].1 + x] as i32).unwrap()
}

#[test]
fn one_screen_passes_through_untouched_and_a_scaled_one_is_scaled() {
    let p = nv12(320, 180, |_, _| RED);
    let mut m = Mixer::new((320, 180), vec![part(&p, [0, 0, 320, 180], Kind::Screen)]);
    let (a, n) = m.picture().unwrap();
    assert!(std::ptr::eq(&*a.0, &*p.0), "the capture's own buffer, no copy");
    assert_eq!(m.picture().unwrap().1, n, "the same picture keeps its number");
    m.parts[0].0.pictures.put(p.clone());
    assert_eq!(m.picture().unwrap().1, n + 1);
    let mut m = Mixer::new((160, 90), vec![part(&p, [0, 0, 160, 90], Kind::Screen)]);
    let (a, _) = m.picture().unwrap();
    assert_eq!(a.size(), (160, 90));
    assert!((y(&a, 80, 45) - 80).abs() <= 1);
}

/// Two displays next to each other, one of them lower; where neither is stays black. Then the bubble on top: the
/// middle of a mirrored camera in a circle, the screen around it.
#[test]
fn displays_are_placed_and_the_bubble_is_round() {
    let left = nv12(100, 100, |_, _| (200, 90, 200));
    let right = nv12(100, 60, |_, _| (120, 200, 90));
    let cam = nv12(200, 100, |x, _| if x < 100 { (235, 128, 128) } else { (16, 128, 128) });
    let screens = || vec![part(&left, [0, 0, 100, 100], Kind::Screen), part(&right, [100, 40, 100, 60], Kind::Screen)];
    let (a, _) = Mixer::new((200, 100), screens()).picture().unwrap();
    assert_eq!((y(&a, 50, 50), y(&a, 150, 70), y(&a, 150, 10)), (200, 120, 16));
    let uv = a.read(|p| p[1].0[20 * p[1].1 + 50..][..2].to_vec()).unwrap();
    assert_eq!(uv, [90, 200], "colours too");

    let mut parts = screens();
    parts.push(part(&cam, [10, 10, 60, 60], Kind::Bubble { mirror: true }));
    let mut m = Mixer::new((200, 100), parts);
    for _ in 0..2 {
        let (a, _) = m.picture().unwrap();
        assert_eq!(y(&a, 11, 11), 200, "the corner of its square shows the screen");
        assert!(y(&a, 20, 40) < 40 && y(&a, 60, 40) > 210, "mirrored: {} {}", y(&a, 20, 40), y(&a, 60, 40));
        assert_eq!(y(&a, 90, 90), 200);
        m.parts[2].0.pictures.put(cam.clone()); // a new camera picture over the same screen
    }
    // the camera is on before the screen has a picture: nothing to show yet
    let empty = Part { pictures: Arc::default(), at: [0, 0, 200, 100], kind: Kind::Screen };
    assert!(Mixer::new((200, 100), vec![empty, part(&cam, [10, 10, 60, 60], Kind::Bubble { mirror: false })]).picture().is_none());
}

#[test]
fn a_mirrored_camera_is_flipped_and_letterboxed() {
    let cam = nv12(200, 100, |x, _| if x < 100 { (235, 90, 128) } else { (16, 128, 128) });
    let (a, _) = Mixer::new((200, 200), vec![part(&cam, [0, 0, 200, 200], Kind::Camera { mirror: true })]).picture().unwrap();
    assert!(y(&a, 20, 100) < 30 && y(&a, 180, 100) > 220, "{} {}", y(&a, 20, 100), y(&a, 180, 100));
    assert!(y(&a, 180, 20) < 20, "bars above and below");
    let (a, _) = Mixer::new((200, 200), vec![part(&cam, [0, 0, 200, 200], Kind::Camera { mirror: false })]).picture().unwrap();
    assert!(y(&a, 20, 100) > 220 && y(&a, 180, 100) < 30);
}

/// The preview of a source that sends one picture and then nothing: it still ticks at its rate, stops while
/// nobody looks, and `stop` ends it.
#[test]
fn a_still_source_previews_and_pauses() {
    let slot = FrameSlot::new(true);
    let a = AppCapture::preview(Target::Pattern("still".into(), 1280, 720), None, true, 30, slot.clone()).unwrap();
    let wait = |n: u64| {
        let t = Instant::now();
        while slot.generation() < n && t.elapsed().as_secs() < 20 {
            std::thread::sleep(Duration::from_millis(5));
        }
        slot.generation() >= n
    };
    assert!(wait(10), "{}", slot.generation());
    let (f, _) = slot.frame().unwrap();
    assert_eq!(f.size, [320, 180]);
    for (got, want) in f.rgba[..4].iter().zip([200, 40, 40, 255]) {
        assert!((*got as i32 - want).abs() <= 3, "{:?}", &f.rgba[..4]);
    }
    slot.wanted.store(false, Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(200));
    let g = slot.generation();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(slot.generation(), g);
    slot.wanted.store(true, Ordering::Relaxed);
    assert!(wait(g + 3));
    drop(a);
}

#[test]
fn what_is_nowhere_is_refused_in_plain_words() {
    let err = |t| AppCapture::record(t, None, Some(100), None, false, 30, FrameSlot::new(false)).err().unwrap();
    let area = err(Target::Area([-90_000, 0, 100, 100]));
    assert!(area.contains("on no screen"), "{area}");
    if allowed() {
        assert!(err(Target::Window(0)).contains("may have closed"));
        assert!(err(Target::Monitor(0)).contains("screen can't be captured"));
    } else {
        assert!(err(Target::Window(0)).contains("System Settings"));
    }
}

/// A small window of another app to record: a child of `Helper` runs this on its main thread (`mac::main_test`),
/// behind every other window and without a Dock icon. Red with a blue square in its corner; a character on
/// stdin makes it bigger, smaller, back (`b`, `s`, `n`) gone (`x`), or tiny
/// and in front (`f`).
pub fn helper_window(mtm: objc2::MainThreadMarker) {
    use objc2::{AllocAnyThread, MainThreadOnly};
    use objc2_app_kit::*;
    use objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString};
    let title = std::env::var_os("SE_HELPER_WINDOW").unwrap_or_default();
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let at = |w: f64, h: f64| NSRect::new(NSPoint::new(60.0, 60.0), NSSize::new(w, h));
    // SAFETY: plain AppKit on the main thread; the window is kept until the process ends
    let w = unsafe {
        let w = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            at(320.0, 200.0),
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        );
        w.setReleasedWhenClosed(false);
        w
    };
    w.setTitle(&NSString::from_str(&title.to_string_lossy()));
    w.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(200.0 / 255.0, 40.0 / 255.0, 40.0 / 255.0, 1.0)));
    let square = NSBox::initWithFrame(NSBox::alloc(mtm), NSRect::new(NSPoint::new(0.0, 150.0), NSSize::new(50.0, 50.0)));
    square.setBoxType(NSBoxType::Custom);
    square.setBorderWidth(0.0);
    square.setFillColor(&NSColor::colorWithSRGBRed_green_blue_alpha(30.0 / 255.0, 120.0 / 255.0, 220.0 / 255.0, 1.0));
    square.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinYMargin); // sticks to the top
    if let Some(v) = w.contentView() {
        v.addSubview(&square);
    }
    w.setAnimationBehavior(NSWindowAnimationBehavior::None); // it would grow into place under the capture
    w.orderBack(None);
    println!("\nwindow {}", w.windowNumber());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        use std::io::Read;
        for b in std::io::stdin().bytes().map_while(Result::ok) {
            let _ = tx.send(b);
        }
    });
    loop {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.05));
        match rx.try_recv() {
            Ok(b'b') => w.setFrame_display(at(480.0, 300.0), true),
            Ok(b's') => w.setFrame_display(at(200.0, 120.0), true),
            Ok(b'n') => w.setFrame_display(at(320.0, 200.0), true),
            Ok(b'x') => w.close(),
            // a flash and a sound at the same moment
            Ok(b'p') => {
                let file = NSString::from_str(&std::env::var("SE_HELPER_SOUND").unwrap_or_default());
                let sound = NSSound::initWithContentsOfFile_byReference(NSSound::alloc(), &file, true).expect("the sound file");
                sound.setVolume(0.05);
                sound.play();
                w.setBackgroundColor(Some(&NSColor::whiteColor()));
                std::mem::forget(sound); // plays on until the process ends
            }
            Ok(b'f') => {
                w.setFrame_display(at(40.0, 30.0), true);
                w.setLevel(NSStatusWindowLevel);
                w.orderFrontRegardless();
            }
            Err(mpsc::TryRecvError::Disconnected) => return, // the test is over
            _ => {}
        }
    }
}

/// The helper window's process.
pub struct Helper {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    pub window: isize,
}

impl Helper {
    pub fn start(title: &str) -> Option<Helper> {
        use std::io::BufRead;
        let mut c = crate::mac::main_test::child("helper-window");
        c.env("SE_HELPER_WINDOW", title).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped());
        let mut child = c.spawn().ok()?;
        let out = std::io::BufReader::new(child.stdout.take()?);
        let window = out.lines().map_while(Result::ok).find_map(|l| l.strip_prefix("window ")?.trim().parse().ok());
        let stdin = child.stdin.take()?;
        let Some(window) = window else {
            let _ = child.wait();
            return None;
        };
        Some(Helper { child, stdin, window })
    }
    pub fn pid(&self) -> u32 {
        self.child.id()
    }
    pub fn tell(&mut self, b: u8) {
        let _ = self.stdin.write_all(&[b]);
        std::thread::sleep(Duration::from_millis(700));
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Frames of a recording, read off the encoder's pipe.
struct Frames(Arc<Mutex<Vec<u8>>>, (usize, usize));

impl Frames {
    fn of(a: &AppCapture) -> Frames {
        use std::io::Read;
        let (mut r, w) = frame_pipe().unwrap();
        a.attach_encoder(w);
        let (w, h) = (a.size.0 as usize, a.size.1 as usize);
        let last: Arc<Mutex<Vec<u8>>> = Arc::default();
        let l = last.clone();
        std::thread::spawn(move || {
            let mut b = vec![0u8; w * h * 3 / 2];
            while r.read_exact(&mut b).is_ok() {
                *l.lock().unwrap() = b.clone();
            }
            l.lock().unwrap().clear(); // the capture let go
        });
        // (a busy machine takes a while to the first one)
        let end = Instant::now() + Duration::from_secs(8);
        while last.lock().unwrap().is_empty() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(500));
        Frames(last, (w, h))
    }
    /// The newest frame's (Y, U, V) at a pixel.
    fn at(&self, x: usize, y: usize) -> [i32; 3] {
        let (b, (w, h)) = (self.0.lock().unwrap(), self.1);
        let c = w * h + y / 2 * w + (x & !1);
        [b[y * w + x] as i32, b[c] as i32, b[c + 1] as i32]
    }
    fn ended(&self) -> bool {
        self.0.lock().unwrap().is_empty()
    }
}

fn close(a: [i32; 3], b: (u8, u8, u8)) -> bool {
    a.iter().zip([b.0, b.1, b.2]).all(|(a, b)| (a - b as i32).abs() <= 3)
}

/// A real window through ScreenCaptureKit, at full and at half size: its own colours, 1:1 from its corner
/// whatever size it takes meanwhile, black where it no longer is, and its last picture once it has closed.
#[test]
fn a_window_is_recorded_through_its_resizes() {
    if !allowed() || crate::mac::sys::virtual_machine() {
        return;
    }
    const BLUE: (u8, u8, u8) = (109, 181, 84); // sRGB (30, 120, 220)
    const BLACK: (u8, u8, u8) = (16, 128, 128);
    for percent in [100, 50] {
        let Some(mut win) = Helper::start("se-helper-resize") else { return println!("skipped: no window server") };
        let a = AppCapture::record(Target::Window(win.window), None, Some(percent), None, false, 30, FrameSlot::new(false)).unwrap();
        let w = a.size.0 as usize;
        assert!(w >= 160, "{:?}", a.size);
        // pixels per point of the output
        let k = |v: f64| (v * w as f64 / 320.0) as usize;
        assert_eq!(a.size.1 as usize, k(200.0));
        let f = Frames::of(&a);
        let (blue, red, far) = ((k(25.0), k(25.0)), (k(100.0), k(25.0)), (k(300.0), k(180.0)));
        let look = |what: &str, far_is: (u8, u8, u8)| {
            assert!(close(f.at(blue.0, blue.1), BLUE), "{what} {percent}: {:?}", f.at(blue.0, blue.1));
            assert!(close(f.at(red.0, red.1), RED), "{what} {percent}: {:?}", f.at(red.0, red.1));
            // the square's edge is where it was: the scale never changes
            assert!(close(f.at(k(47.0), k(25.0)), BLUE) && close(f.at(k(53.0), k(25.0)), RED), "{what} {percent}: the scale moved");
            assert!(close(f.at(far.0, far.1), far_is), "{what} {percent}: {:?}", f.at(far.0, far.1));
        };
        look("as opened", RED);
        win.tell(b'b');
        look("bigger", RED);
        win.tell(b's');
        look("smaller", BLACK);
        win.tell(b'n');
        look("back", RED);
        win.tell(b'x');
        look("closed", RED);
        a.stop();
        std::thread::sleep(Duration::from_millis(600));
        assert!(f.ended(), "stop closes the pipe");
    }
}

/// What `keep_out` names is in no picture of a display, though it is on the screen.
#[test]
#[ignore = "shows a 40 x 30 window in front of everything for two seconds"]
fn a_kept_out_window_is_not_in_the_picture() {
    if !allowed() {
        return;
    }
    let Some(mut win) = Helper::start("se-helper-out") else { return println!("skipped: no window server") };
    win.tell(b'f');
    let h = screen::displays().into_iter().find(|d| d.main).unwrap().rect[3];
    let seen = || {
        let a = AppCapture::record(Target::Area([60, h - 90, 40, 30]), None, Some(100), None, false, 30, FrameSlot::new(false)).unwrap();
        let f = Frames::of(&a);
        let (x, y) = (a.size.0 as usize - 4, a.size.1 as usize - 4);
        close(f.at(x, y), (109, 181, 84)) // its blue square is all that fits
    };
    assert!(seen(), "on the screen, and recorded");
    kit::keep_out(win.window, true);
    let kept = !seen();
    kit::keep_out(win.window, false);
    assert!(kept);
}

/// The list's small picture of a window: its colours, in the size asked for.
#[test]
fn a_listed_window_has_a_thumbnail() {
    if !allowed() {
        return;
    }
    if crate::mac::sys::virtual_machine() {
        return; // its display has colours of its own, when it answers at all
    }
    let Some(win) = Helper::start("se-helper-thumb") else { return };
    let mut got = Vec::new();
    kit::thumbnails(&[0, win.window], (112, 70), |id, f| got.push((id, f)));
    if objc2::runtime::AnyClass::get(c"SCScreenshotManager").is_none() {
        return; // macOS 13
    }
    let [(id, f)] = &got[..] else { panic!("{} pictures", got.len()) };
    assert_eq!((*id, f.size), (win.window, [112, 70]));
    let red = &f.rgba[(35 * 112 + 80) * 4..][..3];
    assert!(red.iter().zip([200, 40, 40]).all(|(a, b)| (*a as i32 - b).abs() < 5), "{red:?}");
}
