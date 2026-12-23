//! `engine::wgc` on macOS (same public API, see that file): application / game and screen capture, through
//! ScreenCaptureKit instead of Windows Graphics Capture. A "hwnd" is a `CGWindowID`, a monitor a
//! `CGDirectDisplayID`; rectangles are desktop points (`mac::screen`), the encoder's frames are pixels.
//!
//! One thread per capture, as on Windows. It starts the streams (`mac::capturekit`, `mac::camera`), and once per
//! `1/fps` takes the newest picture of each - they only deliver changes - and
//! * recording: puts them together as NV12 (BT.709, TV range) at the output size and writes that to ffmpeg's
//!   stdin. One screen or window needs no work at all: ScreenCaptureKit scaled and converted it already;
//! * preview: VideoToolbox scales the same picture to at most `PREVIEW_MAX` for the pane, while someone looks.
//!
//! What Windows leaves to gdigrab and to ffmpeg's second input is here too, because macOS has neither: several
//! displays (All screens, a region across them) are one stream each, placed side by side, and a camera is a
//! source of its own or the round picture in a corner. So every recording can also pause (`rec_pause`).
//! A resized window is cut off / padded with black at the size it had at the start.

use crate::engine::rec_pause::Pauses;
use crate::engine::screen_grab::{Frame, FrameSlot, PREVIEW_MAX};
use crate::engine::webcam::{Bubble, CamSpec};
use crate::mac::capturekit::{self as kit, Latest, Receiver, Stream, Video};
use crate::mac::pixels::{Fit, Pixels, Scaler, BGRA, NV12};
use crate::mac::{camera, screen};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// A window worth capturing, for the source list.
#[derive(Clone, Debug, PartialEq)]
pub struct AppWindow {
    pub hwnd: isize,
    pub title: String,
    /// The program's file name (`RobloxStudio`).
    pub exe: String,
    pub pid: u32,
}

/// What a capture records.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Window(isize),
    /// A whole display.
    Monitor(isize),
    /// A rectangle of the desktop (points), across displays if it must.
    Area([i32; 4]),
    Camera(CamSpec),
    /// Synthetic samples through the same code: (what, width, height).
    #[cfg(test)]
    Pattern(String, usize, usize),
}

/// A running capture. Dropping it stops it.
pub struct AppCapture {
    stop: Arc<AtomicBool>,
    encoder: Arc<Mutex<Option<std::fs::File>>>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Output size in pixels (even), the window's size when the capture started.
    pub size: (u32, u32),
    /// The recording's pauses: while one runs, no frame is written.
    pub pauses: Arc<Pauses>,
}

/// What `run` needs to know.
struct Job {
    target: Target,
    crop: Option<[u32; 4]>,
    encode: Option<u32>,
    bubble: Option<Bubble>,
    cursor: bool,
    fps: u32,
    slot: Arc<FrameSlot>,
}

impl AppCapture {
    /// Preview-only capture of a window or a display (`crop` = `[x, y, w, h]` inside a display, in points).
    /// Doesn't wait for the first picture: starting takes ScreenCaptureKit a moment, and this is the UI thread.
    pub fn preview(target: Target, crop: Option<[u32; 4]>, cursor: bool, fps: u32, slot: Arc<FrameSlot>) -> Result<AppCapture, String> {
        let mut a = Self::spawn(Job { target, crop, encode: None, bubble: None, cursor, fps, slot })?.0;
        a.thread = None; // nor for the end: nothing is at stake in a preview
        Ok(a)
    }
    /// Start recording a window, a display (`crop` = `[x, y, w, h]` inside it, in points), an area or a camera;
    /// frames go to `slot` for the preview. `encode` = the output scale in percent: NV12 frames (BT.709, TV range)
    /// of `size` then go to `attach_encoder`'s pipe. `bubble`: a round camera picture in a corner. Fails when
    /// the source is gone or isn't allowed for this app, and says which.
    pub fn record(
        target: Target,
        crop: Option<[u32; 4]>,
        encode: Option<u32>,
        bubble: Option<Bubble>,
        cursor: bool,
        fps: u32,
        slot: Arc<FrameSlot>,
    ) -> Result<AppCapture, String> {
        let (mut a, ready) = Self::spawn(Job { target, crop, encode, bubble, cursor, fps, slot })?;
        // longer than Windows' 5 s: the first capture of a session starts a macOS service, a camera warms up
        match ready.recv_timeout(Duration::from_secs(30)) {
            Ok(Ok(size)) => {
                a.size = size;
                Ok(a)
            }
            Ok(Err(e)) => Err(e),
            Err(_) => {
                a.thread = None;
                Err("The capture didn't start.".into())
            }
        }
    }
    #[allow(clippy::type_complexity)]
    fn spawn(job: Job) -> Result<(AppCapture, mpsc::Receiver<Result<(u32, u32), String>>), String> {
        let stop = Arc::new(AtomicBool::new(false));
        let encoder: Arc<Mutex<Option<std::fs::File>>> = Arc::default();
        let pauses: Arc<Pauses> = Arc::default();
        let (tx, rx) = mpsc::channel();
        let (s, e, p) = (stop.clone(), encoder.clone(), pauses.clone());
        let thread = std::thread::Builder::new()
            .name("app-capture".into())
            .spawn(move || {
                if let Err(err) = run(&job, &s, &e, &p, &tx) {
                    let _ = tx.send(Err(err));
                }
                e.lock().unwrap_or_else(|p| p.into_inner()).take(); // EOF: ffmpeg finishes the file
            })
            .map_err(|e| e.to_string())?;
        Ok((AppCapture { stop, encoder, thread: Some(thread), size: (0, 0), pauses }, rx))
    }
    /// Feed the recording: every frame from now on is written to this ffmpeg stdin.
    pub fn attach_encoder(&self, stdin: std::fs::File) {
        *self.encoder.lock().unwrap_or_else(|p| p.into_inner()) = Some(stdin);
    }
    /// Ask the thread to stop (returns at once; ffmpeg sees EOF when the thread lets go of stdin).
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Drop for AppCapture {
    fn drop(&mut self) {
        self.stop();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A stream's place in the output.
struct Part {
    pictures: Arc<Latest>,
    /// `[x, y, w, h]` in output pixels, even.
    at: [usize; 4],
    kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// Drawn as it comes, scaled when it has another size.
    Screen,
    /// Fitted into its place, flipped left-right when mirrored.
    Camera { mirror: bool },
    /// A round picture cut out of the middle.
    Bubble { mirror: bool },
}

/// Holds what must live as long as the capture.
#[allow(dead_code)] // held, never read
enum Alive {
    Screen(Stream),
    Camera(camera::Session),
    #[cfg(test)]
    Pattern(tests::Pattern),
}

fn run(
    job: &Job,
    stop: &AtomicBool,
    encoder: &Mutex<Option<std::fs::File>>,
    pauses: &Pauses,
    ready: &mpsc::Sender<Result<(u32, u32), String>>,
) -> Result<(), String> {
    let fps = job.fps.clamp(1, 120);
    let (size, parts, alive) = objc2::rc::autoreleasepool(|_| open(job, fps))?;
    let mut mix = Mixer::new(size, parts);
    let _ = ready.send(Ok((size.0 as u32, size.1 as u32)));

    let small = preview_size(size);
    let mut preview = (Scaler::new(Fit::Stretch), Pixels::new(small.0, small.1, BGRA));
    let mut shown: Option<Frame> = None;
    let mut shown_of = 0;
    let mut packed: Vec<u8> = Vec::new();
    let mut packed_of = 0;
    let period = Duration::from_secs_f64(1.0 / fps as f64);
    let mut next = Instant::now();
    let mut looked = next;
    while !stop.load(Ordering::SeqCst) {
        objc2::rc::autoreleasepool(|_| {
            let Some((pic, n)) = mix.picture() else { return };
            let feeding = encoder.lock().map(|g| g.is_some()).unwrap_or(false);
            if feeding && !pauses.paused() {
                if packed_of != n && pic.pack_nv12(&mut packed) {
                    packed_of = n;
                }
                if !packed.is_empty() {
                    let mut g = encoder.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(si) = g.as_mut() {
                        if si.write_all(&packed).is_err() {
                            *g = None; // ffmpeg is gone; keep previewing
                        }
                    }
                }
            }
            if job.slot.wanted.load(Ordering::Relaxed) {
                if shown_of != n {
                    if let (Some(s), Some(out)) = &mut preview {
                        if s.draw(&pic, out) {
                            shown = out.to_rgba();
                            shown_of = n;
                        }
                    }
                }
                if let Some(f) = &shown {
                    job.slot.put(f.clone());
                }
            }
        });
        if looked.elapsed() > Duration::from_secs(1) {
            looked = Instant::now();
            alive.iter().for_each(|a| if let Alive::Camera(c) = a { c.look() });
        }
        // the user stopped the sharing in the menu bar, or every display / camera of it is gone: the recording ends here
        if mix.ended() {
            break;
        }
        next += period;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            next = now; // fell behind: don't burst to catch up
        }
    }
    encoder.lock().unwrap_or_else(|p| p.into_inner()).take(); // EOF first: stopping a stream takes a moment
    drop(alive);
    Ok(())
}

/// `size` halved until it fits the preview (even).
fn preview_size((w, h): (usize, usize)) -> (usize, usize) {
    let mut level = 0;
    while (w >> level).max(h >> level) > PREVIEW_MAX as usize && level < 10 {
        level += 1;
    }
    (((w >> level) & !1).max(2), ((h >> level) & !1).max(2))
}

type Opened = ((usize, usize), Vec<Part>, Vec<Alive>);

/// Start every stream of a job.
fn open(job: &Job, fps: u32) -> Result<Opened, String> {
    // what the encoder gets: `scale` % of the source. A preview takes the small size straight from the source
    let output = |w: f64, h: f64| -> (usize, usize) {
        let px = ((w.round() as u32).max(2) & !1, (h.round() as u32).max(2) & !1);
        match job.encode {
            Some(s) => {
                let (w, h) = scaled_size(px, s);
                (w as usize, h as usize)
            }
            None => preview_size((px.0 as usize, px.1 as usize)),
        }
    };
    let mut parts = Vec::new();
    let mut alive = Vec::new();
    let mut screen_part = |filter: &objc2_screen_capture_kit::SCContentFilter, video: &Video, at: [usize; 4], alive: &mut Vec<Alive>| {
        let pictures: Arc<Latest> = Arc::default();
        let s = Stream::start(filter, &kit::video_config(video), Receiver::new(pictures.clone(), None))?;
        alive.push(Alive::Screen(s));
        parts.push(Part { pictures, at, kind: Kind::Screen });
        Ok::<(), String>(())
    };
    let mut retina = 1.0; // pixels per point of the source
    let size = match &job.target {
        Target::Window(id) => {
            // a window that has only just opened is not listed yet, or without a size: a second look finds it
            // (recorded at once, it was a video of 2 x 2 pixels)
            let end = Instant::now() + Duration::from_secs(2);
            let (filter, (w, h), scale) = loop {
                let c = kit::content()?;
                match kit::window_filter(&c, *id as u32) {
                    Some(f) => break f,
                    None if Instant::now() > end => return Err("This window can't be captured (it may have closed).".into()),
                    None => std::thread::sleep(Duration::from_millis(100)),
                }
            };
            retina = scale;
            let size = output(w * scale, h * scale);
            // recording: the picture 1:1 from the window's corner, so a resized window keeps its scale; a smaller
            // output is scaled down from that here. The preview shows the window as it is, fitted.
            let video = match job.encode {
                Some(_) => {
                    let px = ((w * scale) as usize & !1, (h * scale) as usize & !1);
                    let part = [0.0, 0.0, px.0 as f64 / scale, px.1 as f64 / scale];
                    Video { size: (px.0.max(2), px.1.max(2)), part: Some(part), cursor: job.cursor, fps }
                }
                None => Video { size, part: None, cursor: job.cursor, fps },
            };
            screen_part(&filter, &video, [0, 0, size.0, size.1], &mut alive)?;
            size
        }
        Target::Monitor(id) => {
            let c = kit::content()?;
            let filter = kit::display_filter(&c, *id as u32).ok_or("This screen can't be captured.")?;
            let [_, _, w, h] = screen::displays().into_iter().find(|d| d.id == *id as u32).map(|d| d.rect).unwrap_or_default();
            let part = job.crop.unwrap_or([0, 0, w.max(2) as u32, h.max(2) as u32]).map(f64::from);
            let scale = kit::display_scale(*id as u32);
            retina = scale;
            let size = output(part[2] * scale, part[3] * scale);
            let video = Video { size, part: Some(part), cursor: job.cursor, fps };
            screen_part(&filter, &video, [0, 0, size.0, size.1], &mut alive)?;
            size
        }
        Target::Area(area) => {
            let shown = area_parts(*area, &screen::displays().iter().map(|d| (d.id, d.rect)).collect::<Vec<_>>());
            if shown.is_empty() {
                return Err("This region is on no screen.".into());
            }
            let c = kit::content()?;
            // the sharpest display decides, so nothing is scaled down that needn't be
            let scale = shown.iter().map(|(d, _)| kit::display_scale(*d)).fold(1.0, f64::max);
            retina = scale;
            let size = output(area[2] as f64 * scale, area[3] as f64 * scale);
            let k = (size.0 as f64 / area[2] as f64, size.1 as f64 / area[3] as f64);
            for (id, [x, y, w, h]) in shown {
                let filter = kit::display_filter(&c, id).ok_or("This screen can't be captured.")?;
                let d = screen::displays().into_iter().find(|d| d.id == id).map(|d| d.rect).unwrap_or_default();
                let at = place([(x - area[0]) as f64 * k.0, (y - area[1]) as f64 * k.1, w as f64 * k.0, h as f64 * k.1], size);
                let part = [(x - d[0]) as f64, (y - d[1]) as f64, w as f64, h as f64];
                screen_part(&filter, &Video { size: (at[2], at[3]), part: Some(part), cursor: job.cursor, fps }, at, &mut alive)?;
            }
            size
        }
        Target::Camera(cam) => {
            let pictures: Arc<Latest> = Arc::default();
            alive.push(Alive::Camera(camera::Session::start(cam, fps, pictures.clone())?));
            let (w, h) = first_picture(&pictures).ok_or("The camera sends no picture. Is another app using it?")?.size();
            let size = output(w as f64, h as f64);
            parts.push(Part { pictures, at: [0, 0, size.0, size.1], kind: Kind::Camera { mirror: cam.mirror } });
            size
        }
        #[cfg(test)]
        Target::Pattern(what, w, h) => {
            let pictures: Arc<Latest> = Arc::default();
            let size = output(*w as f64, *h as f64);
            let (kind, src) = match what.as_str() {
                "camera" => (Kind::Camera { mirror: true }, (*w, *h)),
                _ => (Kind::Screen, if job.encode.is_some() { (*w, *h) } else { size }),
            };
            alive.push(Alive::Pattern(tests::Pattern::start(what, src, fps, Receiver::new(pictures.clone(), None))));
            parts.push(Part { pictures, at: [0, 0, size.0, size.1], kind });
            size
        }
    };
    if let Some(b) = &job.bubble {
        let pictures: Arc<Latest> = Arc::default();
        // its size is in points, which is how a Mac counts its screen
        let at = bubble_at(&Bubble { size: (b.size as f64 * retina) as u32, ..b.clone() }, job.encode.unwrap_or(100), size);
        let start = || camera::Session::start(&b.cam, fps, pictures.clone()).map(Alive::Camera);
        #[cfg(test)]
        let start = || match &job.target {
            Target::Pattern(..) => {
                Ok(Alive::Pattern(tests::Pattern::start("camera", (320, 180), fps, Receiver::new(pictures.clone(), None))))
            }
            _ => start(),
        };
        alive.push(start()?);
        parts.push(Part { pictures, at, kind: Kind::Bubble { mirror: b.cam.mirror } });
    }
    Ok((size, parts, alive))
}

fn first_picture(p: &Latest) -> Option<Pixels> {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(8) && p.ended().is_none() {
        if let Some((p, _)) = p.get() {
            return Some(p);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

/// The displays (id, rect) an area touches, and the part of the area on each, in desktop points.
fn area_parts([x, y, w, h]: [i32; 4], displays: &[(u32, [i32; 4])]) -> Vec<(u32, [i32; 4])> {
    displays
        .iter()
        .filter_map(|&(id, [dx, dy, dw, dh])| {
            let (l, t) = (x.max(dx), y.max(dy));
            let (r, b) = ((x + w).min(dx + dw), (y + h).min(dy + dh));
            (r - l >= 2 && b - t >= 2).then_some((id, [l, t, r - l, b - t]))
        })
        .collect()
}

/// A rectangle in output pixels on even numbers (NV12 has one colour per 2x2), inside the output. Neighbours
/// share their edge: both ends are rounded, not the width.
fn place([x, y, w, h]: [f64; 4], (ow, oh): (usize, usize)) -> [usize; 4] {
    let even = |v: f64, max: usize| ((v / 2.0).round().max(0.0) as usize * 2).min(max);
    let (l, t) = (even(x, ow - 2), even(y, oh - 2));
    [l, t, even(x + w, ow).max(l + 2) - l, even(y + h, oh).max(t + 2) - t]
}

/// The bubble's place in an output that is `percent` of the captured pixels.
fn bubble_at(b: &Bubble, percent: u32, (w, h): (usize, usize)) -> [usize; 4] {
    use crate::engine::webcam::Corner;
    let (d, m) = crate::engine::webcam::bubble_px(b.size, percent);
    let d = (d as usize).min(w).min(h) & !1;
    let m = m as usize;
    let x = match b.corner {
        Corner::TopLeft | Corner::BottomLeft => m.min(w - d),
        _ => w.saturating_sub(d + m) & !1,
    };
    let y = match b.corner {
        Corner::TopLeft | Corner::TopRight => m.min(h - d),
        _ => h.saturating_sub(d + m) & !1,
    };
    [x & !1, y & !1, d, d]
}

/// Puts the parts' newest pictures together.
struct Mixer {
    size: (usize, usize),
    parts: Vec<(Part, Option<Scaler>, Option<Pixels>, u64)>,
    canvas: Option<Pixels>,
    out: Option<Pixels>,
    count: u64,
    /// The bubble's edge: how much of the camera shows, 0-255, per pixel.
    mask: Vec<u8>,
}

impl Mixer {
    fn new(size: (usize, usize), parts: Vec<Part>) -> Mixer {
        let d = parts.iter().find(|p| matches!(p.kind, Kind::Bubble { .. })).map_or(0, |p| p.at[2]);
        Mixer {
            size,
            parts: parts
                .into_iter()
                .map(|p| {
                    let fit = match p.kind {
                        Kind::Screen => Fit::Stretch,
                        Kind::Camera { .. } => Fit::Letterbox,
                        Kind::Bubble { .. } => Fit::Trim,
                    };
                    (p, Scaler::new(fit), None, 0)
                })
                .collect(),
            canvas: None,
            out: None,
            count: 0,
            mask: round_mask(d),
        }
    }

    /// No source sends anything any more.
    fn ended(&self) -> bool {
        self.parts.iter().filter(|(p, ..)| !matches!(p.kind, Kind::Bubble { .. })).all(|(p, ..)| p.pictures.ended().is_some())
    }

    /// The output as it looks now and its number (another number = another picture). None before the first one.
    fn picture(&mut self) -> Option<(Pixels, u64)> {
        let mut changed = false;
        for (part, scaler, last, seen) in &mut self.parts {
            let Some((p, n)) = part.pictures.get() else { continue };
            if n == *seen {
                continue;
            }
            let want = (part.at[2], part.at[3]);
            // a camera's colours may be tagged anything: the scaler makes them BT.709, whatever the size
            let as_is = part.kind == Kind::Screen && p.size() == want && p.format() == NV12;
            if as_is {
                *last = Some(p);
            } else {
                let Some(mut to) = Pixels::new(want.0, want.1, NV12) else { continue };
                if !scaler.as_mut().is_some_and(|s| s.draw(&p, &mut to)) {
                    continue;
                }
                *last = Some(to);
            }
            *seen = n;
            changed = true;
        }
        // the bubble alone is no picture: wait for the screen
        if !self.parts.iter().any(|(p, _, l, _)| l.is_some() && !matches!(p.kind, Kind::Bubble { .. })) {
            return None;
        }
        if changed || self.out.is_none() {
            self.count += 1;
            let whole = match &self.parts[..] {
                [(p, _, last, _)] if (p.at[2], p.at[3]) == self.size && p.kind != (Kind::Camera { mirror: true }) => last.clone(),
                _ => None,
            };
            self.out = whole.or_else(|| self.draw());
        }
        self.out.clone().map(|p| (p, self.count))
    }

    fn draw(&mut self) -> Option<Pixels> {
        let (w, h) = self.size;
        if self.canvas.is_none() {
            let mut c = Pixels::new(w, h, NV12)?;
            c.write(|p| {
                p[0].0.fill(16); // black where no display is
                p[1].0.fill(128);
            })?;
            self.canvas = Some(c);
        }
        let mask = &self.mask;
        let canvas = self.canvas.as_mut()?;
        canvas.write(|to| {
            for (part, _, last, _) in &self.parts {
                let Some(p) = last else { continue };
                let [x, y, pw, ph] = part.at;
                let (mirror, round) = match part.kind {
                    Kind::Screen => (false, false),
                    Kind::Camera { mirror } => (mirror, false),
                    Kind::Bubble { mirror } => (mirror, true),
                };
                p.read(|from| {
                    // the colour plane is half as high, and its pairs are one colour per two pixels
                    for (plane, unit) in [(0, 1), (1, 2)] {
                        let (src, ss) = from[plane];
                        let (dst, ds) = &mut to[plane];
                        for r in 0..ph / unit {
                            let s = &src[r * ss..][..pw];
                            let d = &mut dst[(y / unit + r) * *ds + x..][..pw];
                            match (mirror, round) {
                                (false, false) => d.copy_from_slice(s),
                                _ => {
                                    for (i, d) in d.chunks_exact_mut(unit).enumerate() {
                                        let from = if mirror { pw / unit - 1 - i } else { i } * unit;
                                        let m = if round { mask[r * unit * pw + i * unit] as u32 } else { 255 };
                                        for (k, d) in d.iter_mut().enumerate() {
                                            *d = ((s[from + k] as u32 * m + *d as u32 * (255 - m) + 127) / 255) as u8;
                                        }
                                    }
                                }
                            }
                        }
                    }
                });
            }
        })?;
        // drawn in place every time: the parts cover their whole place, only the bubble needs what is under it
        self.canvas.clone()
    }
}

/// A `d` x `d` circle with a one-pixel soft edge.
fn round_mask(d: usize) -> Vec<u8> {
    let (r, c) = (d as f64 / 2.0, (d as f64 - 1.0) / 2.0);
    (0..d * d)
        .map(|i| {
            let (x, y) = ((i % d) as f64, (i / d) as f64);
            (255.0 * (r - (x - c).hypot(y - c) + 0.5).clamp(0.0, 1.0)) as u8
        })
        .collect()
}

/// ffmpeg's stdin for the GPU path: an anonymous pipe, both ends close-on-exec (the child gets its end as
/// stdin). Returns (the read end, for the child; the write end).
pub fn frame_pipe() -> Result<(std::fs::File, std::fs::File), String> {
    // a macOS pipe holds 64 KB and can't grow like the Windows one; that is enough: 3024x1964 at 60 fps (530 MB/s)
    // goes through with ffmpeg and us under 20 % of a core each (`record_bench`, M1 Pro)
    let (r, w) = std::io::pipe().map_err(|e| format!("pipe: {e}"))?;
    Ok((std::fs::File::from(std::os::fd::OwnedFd::from(r)), std::fs::File::from(std::os::fd::OwnedFd::from(w))))
}

/// The output size of a `scale` % recording of a `w x h` picture (even, at least 2x2).
pub fn scaled_size((w, h): (u32, u32), scale: u32) -> (u32, u32) {
    let s = scale.clamp(10, 100);
    (((w * s / 100) & !1).max(2), ((h * s / 100) & !1).max(2))
}

/// The display that holds all of `[x, y, w, h]` (as a `CGDirectDisplayID`) and the rectangle relative to it,
/// both in desktop points.
pub fn monitor_holding(rect: [i32; 4]) -> Option<(isize, [u32; 4])> {
    if rect[2] < 2 || rect[3] < 2 {
        return None;
    }
    let (id, part) = screen::display_under(rect)?;
    (part[2] == rect[2] as u32 && part[3] == rect[3] as u32).then_some((id as isize, part))
}

/// Windows that can be captured as an application, with their program names (Roblox, Studio, games...).
pub fn app_windows() -> Vec<AppWindow> {
    screen::windows()
        .into_iter()
        .filter(|w| w.pid as u32 != std::process::id())
        .map(|w| AppWindow { hwnd: w.id as isize, title: w.title.trim_end().to_string(), exe: exe_name(w.pid as u32), pid: w.pid as u32 })
        .collect()
}

/// The process that owns a window (0 when the window is gone).
pub fn window_pid(hwnd: isize) -> u32 {
    screen::window_owner(hwnd as u32).unwrap_or(0) as u32
}

/// True while `hwnd` is still a window.
pub fn window_alive(hwnd: isize) -> bool {
    screen::window_owner(hwnd as u32).is_some()
}

/// A process's file name, "" when it can't be read.
pub fn exe_name(pid: u32) -> String {
    let mut buf = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer is as big as the call is told.
    let n = unsafe { libc::proc_pidpath(pid as i32, buf.as_mut_ptr().cast(), buf.len() as u32) };
    let path = String::from_utf8_lossy(&buf[..n.max(0) as usize]).into_owned();
    path.rsplit('/').next().unwrap_or("").to_string()
}

/// A window's icon - its app's, macOS windows have none - as 32x32 RGBA.
pub fn window_icon(hwnd: isize) -> Option<Frame> {
    screen::app_icon(screen::window_owner(hwnd as u32)?, 32)
}


#[cfg(test)]
#[path = "sck_tests.rs"]
pub mod tests;
