//! Cameras (AVFoundation): their names and formats, and a running one (`Session`) whose pictures land in a
//! `capturekit::Latest` as NV12. Listing needs no permission; opening one does, and `Session::start` never asks
//! for it (`mac::access` does, when the user starts something).

use crate::engine::webcam::CamSpec;
use crate::mac::access::{self, Access, Kind};
use crate::mac::capturekit::{Latest, Receiver};
use crate::mac::pixels::{Fit, Pixels, Scaler, BGRA};
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2_av_foundation::*;
use objc2_core_media::{CMTime, CMVideoFormatDescriptionGetDimensions};
use objc2_core_video::kCVPixelBufferPixelFormatTypeKey;
use objc2_foundation::{NSDictionary, NSNumber, NSString};
use std::sync::Arc;

#[allow(deprecated)] // the discovery session wants every device type spelled out, and the names differ per macOS
fn all() -> Vec<Retained<AVCaptureDevice>> {
    // SAFETY: a constant AVFoundation exports on every macOS we run on, and a plain query.
    unsafe { AVMediaTypeVideo.map(|t| AVCaptureDevice::devicesWithMediaType(t).to_vec()).unwrap_or_default() }
}

/// The cameras' names. Two of the same model are told apart by a number.
pub fn names() -> Vec<String> {
    named().into_iter().map(|(n, _)| n).collect()
}

fn named() -> Vec<(String, Retained<AVCaptureDevice>)> {
    let mut out: Vec<(String, Retained<AVCaptureDevice>)> = Vec::new();
    for d in all() {
        // SAFETY: a getter of a live device
        let name = unsafe { d.localizedName() }.to_string();
        let name = (1..).map(|i| if i == 1 { name.clone() } else { format!("{name} ({i})") }).find(|n| !out.iter().any(|(o, _)| o == n));
        out.extend(name.map(|n| (n, d)));
    }
    out
}

fn device(name: &str) -> Option<Retained<AVCaptureDevice>> {
    named().into_iter().find(|(n, _)| n == name.trim()).map(|(_, d)| d)
}

/// One format of a camera and one of its frame-rate ranges.
struct Format {
    /// ffmpeg's name for how the frames come (`nv12`, `mjpeg`, ...): the settings' word for it.
    kind: String,
    w: u32,
    h: u32,
    format: Retained<AVCaptureDeviceFormat>,
    rates: Retained<AVFrameRateRange>,
}

fn formats_of(dev: &AVCaptureDevice) -> Vec<Format> {
    let mut out = Vec::new();
    // SAFETY: getters of live objects; a video device's formats have video descriptions.
    unsafe {
        for f in dev.formats().iter() {
            let desc = f.formatDescription();
            let size = CMVideoFormatDescriptionGetDimensions(&desc);
            if size.width <= 0 || size.height <= 0 {
                continue;
            }
            let kind = kind_name(desc.media_sub_type());
            for rates in f.videoSupportedFrameRateRanges().iter().filter(|r| r.maxFrameRate() > 0.0) {
                out.push(Format { kind: kind.clone(), w: size.width as u32, h: size.height as u32, format: f.clone(), rates });
            }
        }
    }
    out
}

fn kind_name(fourcc: u32) -> String {
    match &fourcc.to_be_bytes() {
        b"420v" | b"420f" => "nv12".into(),
        b"yuvs" => "yuyv422".into(),
        b"2vuy" => "uyvy422".into(),
        b"BGRA" => "bgr0".into(),
        b"dmb1" | b"jpeg" | b"mjpg" => "mjpeg".into(),
        b"avc1" => "h264".into(),
        b"hvc1" | b"hev1" => "hevc".into(),
        other => String::from_utf8_lossy(other).trim().to_ascii_lowercase().replace(char::is_whitespace, "_"),
    }
}

/// `(kind, width, height, highest fps)` of everything the camera `name` offers.
pub fn formats(name: &str) -> Vec<(String, u32, u32, f64)> {
    let Some(dev) = device(name) else { return Vec::new() };
    // SAFETY: a getter of a live range
    formats_of(&dev).into_iter().map(|f| (f.kind, f.w, f.h, unsafe { f.rates.maxFrameRate() })).collect()
}

/// Which of `list` = (kind, w, h, slowest, fastest rate) to open for `spec` recorded at `fps`, and at which rate.
/// The picked format when the camera still has it, else the largest up to 1080p that is fast enough.
fn choose(list: &[(String, u32, u32, f64, f64)], spec: &CamSpec, fps: f64) -> Option<(usize, f64)> {
    let kind = |f: &crate::engine::webcam::CamFormat| if f.codec.is_empty() { f.pix.clone() } else { f.codec.clone() };
    if let Some(want) = &spec.format {
        let fits = |(_, f): &(usize, &(String, u32, u32, f64, f64))| {
            f.0 == kind(want) && (f.1, f.2) == (want.w, want.h) && want.fps >= f.3 - 0.01 && want.fps <= f.4 + 0.01
        };
        if let Some((i, _)) = list.iter().enumerate().find(fits) {
            return Some((i, want.fps));
        }
    }
    list.iter()
        .enumerate()
        .max_by_key(|(_, f)| {
            let small = f.1 <= 1920 && f.2 <= 1080;
            let area = f.1 as i64 * f.2 as i64;
            // too big ones last and then the smallest of them; a rate short of `fps` only when there is no other
            (small, (f.4.min(fps) * 100.0) as i64, if small { area } else { -area })
        })
        .map(|(i, f)| (i, fps.clamp(f.3, f.4)))
}

/// A running camera; dropping it turns it off.
pub struct Session {
    session: Retained<AVCaptureSession>,
    device: Retained<AVCaptureDevice>,
    pictures: Arc<Latest>,
    _to: Retained<Receiver>,
    _queue: DispatchRetained<DispatchQueue>,
}

impl Session {
    /// Open the camera `spec` names, in its format or the best one for `fps`; pictures arrive as NV12.
    pub fn start(spec: &CamSpec, fps: u32, pictures: Arc<Latest>) -> Result<Session, String> {
        if access::of(Kind::Camera) != Access::Allowed {
            return Err(access::CAMERA_OFF.into());
        }
        let name = spec.device.trim();
        let dev = device(name).ok_or_else(|| format!("The camera {name} isn't connected."))?;
        let formats = formats_of(&dev);
        // SAFETY: AVFoundation as documented, on one thread: what a session or device could refuse with an
        // exception (an input it can't take, a rate outside the range) is asked first
        unsafe {
            let list: Vec<_> =
                formats.iter().map(|f| (f.kind.clone(), f.w, f.h, f.rates.minFrameRate(), f.rates.maxFrameRate())).collect();
            let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&dev).map_err(|e| format!("{name}: {}", e.localizedDescription()))?;
            let session = AVCaptureSession::new();
            if !session.canAddInput(&input) {
                return Err(format!("{name} can't be opened."));
            }
            session.addInput(&input);
            let out = AVCaptureVideoDataOutput::new();
            let nv12 = NSNumber::new_u32(crate::mac::pixels::NV12);
            let key: &NSString = (kCVPixelBufferPixelFormatTypeKey as *const objc2_core_foundation::CFString).cast::<NSString>().as_ref().unwrap();
            let nv12: &AnyObject = &nv12;
            out.setVideoSettings(Some(&NSDictionary::from_slices(&[key], &[nv12])));
            out.setAlwaysDiscardsLateVideoFrames(true);
            let to = Receiver::new(pictures.clone(), None);
            let queue = DispatchQueue::new("simple-editor.camera", None);
            out.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*to)), Some(&queue));
            if !session.canAddOutput(&out) {
                return Err(format!("{name} can't be opened."));
            }
            session.addOutput(&out);
            // the format sticks only when the device stays locked until the session runs
            let locked = dev.lockForConfiguration().is_ok();
            if let (true, Some((i, rate))) = (locked, choose(&list, spec, fps as f64)) {
                let f = &formats[i];
                dev.setActiveFormat(&f.format);
                let step = frame_time(&f.rates, rate);
                dev.setActiveVideoMinFrameDuration(step);
                dev.setActiveVideoMaxFrameDuration(step);
            }
            session.startRunning();
            if locked {
                dev.unlockForConfiguration();
            }
            if !session.isRunning() {
                return Err(format!("{name} doesn't start. Is another app using it?"));
            }
            Ok(Session { session, device: dev, pictures, _to: to, _queue: queue })
        }
    }

    /// Notice an unplugged camera (called now and then by the thread that uses the pictures).
    pub fn look(&self) {
        // SAFETY: a getter
        if !unsafe { self.device.isConnected() } {
            self.pictures.end("The camera was unplugged.".into());
        }
    }
}

/// One picture of the camera as a PNG at `out`, taken a second after it opened (exposure and white balance have
/// settled by then), flipped when the camera is mirrored.
pub fn photo(spec: &CamSpec, out: &std::path::Path) -> Result<(), String> {
    let pictures: Arc<Latest> = Arc::default();
    let camera = Session::start(spec, 30, pictures.clone())?;
    let t = std::time::Instant::now();
    while pictures.get().is_none() && t.elapsed().as_secs() < 8 {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_secs(1));
    let (p, _) = pictures.get().ok_or("The camera sends no picture. Is another app using it?")?;
    drop(camera);
    save_png(&p, spec.mirror, out)
}

fn save_png(p: &Pixels, mirror: bool, out: &std::path::Path) -> Result<(), String> {
    let bad = |e: String| format!("{}: {e}", out.display());
    let (w, h) = p.size();
    let frame = Pixels::new(w, h, BGRA).and_then(|mut to| Scaler::new(Fit::Stretch)?.draw(p, &mut to).then_some(to)?.to_rgba());
    let mut rgba = frame.ok_or_else(|| bad("the camera's picture can't be read".into()))?.rgba;
    if mirror {
        for row in rgba.chunks_exact_mut(w * 4) {
            for x in 0..w / 2 {
                for c in 0..4 {
                    row.swap(x * 4 + c, (w - 1 - x) * 4 + c);
                }
            }
        }
    }
    let file = std::fs::File::create(out).map_err(|e| bad(e.to_string()))?;
    let mut e = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().and_then(|mut w| w.write_image_data(&rgba)).map_err(|e| bad(e.to_string()))
}

/// 1 / `rate` as the range spells it: a duration outside a range is an exception.
unsafe fn frame_time(r: &AVFrameRateRange, rate: f64) -> CMTime {
    // SAFETY: getters of a live range
    unsafe {
        if rate >= r.maxFrameRate() - 0.01 {
            r.minFrameDuration()
        } else if rate <= r.minFrameRate() + 0.01 {
            r.maxFrameDuration()
        } else {
            CMTime::new(1000, (rate * 1000.0).round() as i32)
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: stops the session; it returns when the camera is off
        unsafe { self.session.stopRunning() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::webcam::CamFormat;

    #[test]
    fn the_format_is_the_picked_one_or_the_best_up_to_1080p() {
        let f = |k: &str, w, h, lo, hi| (k.to_string(), w, h, lo, hi);
        let list = [f("nv12", 3840, 2160, 1.0, 30.0), f("nv12", 1920, 1080, 15.0, 30.0), f("mjpeg", 1280, 720, 5.0, 60.0), f("nv12", 640, 480, 15.0, 30.0)];
        let spec = |k: &str| CamSpec { device: "C".into(), format: CamFormat::from_key(k), mirror: false };
        assert_eq!(choose(&list, &spec(""), 30.0), Some((1, 30.0)));
        assert_eq!(choose(&list, &spec(""), 60.0), Some((2, 60.0)), "fast enough beats large");
        assert_eq!(choose(&list, &spec(""), 5.0), Some((1, 15.0)), "never below what the camera can");
        assert_eq!(choose(&list, &spec("nv12 3840x2160 30"), 60.0), Some((0, 30.0)));
        assert_eq!(choose(&list, &spec("mjpeg 1280x720 60"), 30.0), Some((2, 60.0)));
        assert_eq!(choose(&list, &spec("nv12 800x600 30"), 30.0), Some((1, 30.0)), "a format it hasn't got: the default");
        assert_eq!(choose(&list[..1], &spec(""), 30.0), Some((0, 30.0)), "only a big one");
        assert_eq!(choose(&[], &spec(""), 30.0), None);
        assert_eq!((kind_name(u32::from_be_bytes(*b"420v")), kind_name(u32::from_be_bytes(*b"dmb1"))), ("nv12".into(), "mjpeg".into()));
    }

    /// Without the permission a camera is refused with the way to allow it; nothing asks. With it, pictures come.
    #[test]
    #[ignore = "turns the camera on (needs one, and the permission)"]
    fn a_camera_sends_pictures() {
        if access::of(Kind::Camera) != Access::Allowed {
            return println!("skipped: no camera permission");
        }
        let Some(device) = names().into_iter().next() else { return println!("skipped: no camera") };
        let p: Arc<Latest> = Arc::default();
        let s = Session::start(&CamSpec { device, format: CamFormat::from_key("nv12 1280x720 30"), mirror: false }, 30, p.clone()).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(3));
        let (pic, n) = p.get().expect("pictures");
        println!("{:?}, {n} pictures in 3 s", pic.size());
        assert_eq!(pic.size(), (1280, 720));
        assert!(n > 45);
        drop(s);
    }

    /// A camera picture saved as a photo: its colours, flipped like a mirror when asked.
    #[test]
    fn a_photo_is_a_png_like_the_picture() {
        let red = crate::mac::pixels::tests::RED;
        let p = crate::mac::pixels::tests::nv12(64, 48, |x, _| if x < 32 { red } else { (16, 128, 128) });
        let out = std::env::temp_dir().join(format!("se-photo-{}.png", std::process::id()));
        for mirror in [false, true] {
            save_png(&p, mirror, &out).unwrap();
            let (px, w, h) = crate::mac::image::decode_scaled(&out.to_string_lossy(), 48).unwrap();
            assert_eq!((w, h), (64, 48));
            let at = |x: usize| px[(20 * 64 + x) * 4] as i32;
            let (l, r) = (at(8), at(56));
            assert!(if mirror { l < 10 && r > 190 } else { l > 190 && r < 10 }, "{mirror}: {l} {r}");
        }
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn a_missing_or_forbidden_camera_is_an_error_that_helps() {
        let e = Session::start(&CamSpec { device: "No Such Cam".into(), ..Default::default() }, 30, Arc::default()).err().unwrap();
        match access::of(Kind::Camera) {
            Access::Allowed => assert!(e.contains("isn't connected"), "{e}"),
            _ => assert!(e.contains("System Settings"), "{e}"),
        }
    }
}
