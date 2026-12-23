//! ScreenCaptureKit: what can be captured, the filter for one window / display / app, and a running stream whose
//! pictures land in a `Latest` and whose sound goes to a closure. AVFoundation's camera output uses the same
//! receiver (`Receiver`), so everything behind a callback is one path for screen, camera and tests.
//!
//! Callbacks arrive on ScreenCaptureKit's own queue. They only keep the newest picture / hand the samples on;
//! nothing there waits or panics.

use crate::mac::access;
use crate::mac::pixels::Pixels;
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, sel, AllocAnyThread, DefinedClass};
use objc2_av_foundation::{AVCaptureConnection, AVCaptureOutput, AVCaptureVideoDataOutputSampleBufferDelegate};
use objc2_core_audio_types::{kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved, AudioBuffer, AudioBufferList};
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize};
use objc2_core_graphics::*;
use objc2_core_media::*;
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::*;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

/// The newest picture of a stream.
#[derive(Default)]
pub struct Latest {
    pic: Mutex<Option<Pixels>>,
    count: AtomicU64,
    ended: Mutex<Option<String>>,
}

impl Latest {
    pub fn put(&self, p: Pixels) {
        *self.pic.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
        self.count.fetch_add(1, Ordering::Release);
    }
    /// The newest picture and its number (1 = the first).
    pub fn get(&self) -> Option<(Pixels, u64)> {
        let g = self.pic.lock().unwrap_or_else(|e| e.into_inner());
        g.clone().map(|p| (p, self.count.load(Ordering::Acquire)))
    }
    pub fn end(&self, why: String) {
        self.ended.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(why);
    }
    /// Why no more pictures will come (the user stopped the sharing, the display is gone).
    pub fn ended(&self) -> Option<String> {
        self.ended.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// Interleaved samples as they arrive.
pub struct Sound {
    pub samples: Vec<f32>,
    pub channels: u32,
    pub rate: u32,
    /// When the first of them was played, in seconds of `host_now`.
    pub at: f64,
}

type OnSound = Box<dyn Fn(Sound) + Send + Sync>;

pub struct Handler {
    pictures: Arc<Latest>,
    sound: Option<OnSound>,
}

impl Handler {
    /// A stream's sample: everything after the callback starts here (the tests' synthetic samples too).
    pub fn sample(&self, b: &CMSampleBuffer, sound: bool) {
        if sound {
            if let (Some(f), Some(s)) = (&self.sound, sound_of(b)) {
                f(s);
            }
        } else if let Some(p) = picture_of(b) {
            self.pictures.put(p);
        }
    }
    /// The stream ended by itself.
    pub fn stopped(&self, why: String) {
        self.pictures.end(why);
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; the class has no Drop and its ivars are Send + Sync
    #[unsafe(super(NSObject))]
    #[name = "SimpleEditorSampleReceiver"]
    #[ivars = Handler]
    pub struct Receiver;

    unsafe impl NSObjectProtocol for Receiver {}

    unsafe impl SCStreamOutput for Receiver {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        unsafe fn stream_sample(&self, _stream: &SCStream, b: &CMSampleBuffer, kind: SCStreamOutputType) {
            self.ivars().sample(b, kind == SCStreamOutputType::Audio);
        }
    }

    unsafe impl SCStreamDelegate for Receiver {
        #[unsafe(method(stream:didStopWithError:))]
        unsafe fn stream_stopped(&self, _stream: &SCStream, e: &NSError) {
            self.ivars().stopped(plain(e));
        }
    }

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Receiver {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        unsafe fn camera_sample(&self, _out: &AVCaptureOutput, b: &CMSampleBuffer, _c: &AVCaptureConnection) {
            self.ivars().sample(b, false);
        }
    }
);

impl Receiver {
    pub fn new(pictures: Arc<Latest>, sound: Option<OnSound>) -> Retained<Receiver> {
        let this = Receiver::alloc().set_ivars(Handler { pictures, sound });
        // SAFETY: NSObject's init
        unsafe { msg_send![super(this), init] }
    }
    #[cfg(test)]
    pub fn handler(&self) -> &Handler {
        self.ivars()
    }
}

/// The picture in a screen or camera sample. ScreenCaptureKit also reports "nothing changed" and "no longer on
/// screen" with samples that have none.
fn picture_of(b: &CMSampleBuffer) -> Option<Pixels> {
    // SAFETY: getters of a live sample; the attachments are documented as an array of dictionaries with string keys
    unsafe {
        if let Some(list) = b.sample_attachments_array(false) {
            if list.count() > 0 {
                let d = NonNull::new(list.value_at_index(0) as *mut CFDictionary<CFString, CFType>)?;
                let key: &CFString = (&*SCStreamFrameInfoStatus as *const objc2_foundation::NSString).cast::<CFString>().as_ref()?;
                let status = d.as_ref().get(key).and_then(|v| v.downcast_ref::<CFNumber>()?.as_i64());
                if status.is_some_and(|s| s != SCFrameStatus::Complete.0 as i64) {
                    return None;
                }
            }
        }
        b.image_buffer().map(Pixels)
    }
}

/// The sound in an audio sample, interleaved. None for anything but float samples.
fn sound_of(b: &CMSampleBuffer) -> Option<Sound> {
    // SAFETY: a live sample; the list has room for the two buffers its real size is checked against, and the block
    // buffer that owns the bytes is kept until they are copied
    unsafe {
        let desc = b.format_description()?;
        let asbd = CMAudioFormatDescriptionGetStreamBasicDescription(&desc).as_ref()?;
        if asbd.mFormatFlags & kAudioFormatFlagIsFloat == 0 || asbd.mBitsPerChannel != 32 {
            return None;
        }
        let planar = asbd.mFormatFlags & kAudioFormatFlagIsNonInterleaved != 0;
        let channels = asbd.mChannelsPerFrame.max(1) as usize;
        let frames = b.num_samples().max(0) as usize;
        let mut need = 0usize;
        b.audio_buffer_list_with_retained_block_buffer(&mut need, std::ptr::null_mut(), 0, None, None, 0, std::ptr::null_mut());
        if need < std::mem::size_of::<AudioBufferList>() || need > 4096 {
            return None;
        }
        // u64s: the list holds pointers
        let mut room = vec![0u64; need.div_ceil(8)];
        let list = room.as_mut_ptr().cast::<AudioBufferList>();
        let mut block: *mut CMBlockBuffer = std::ptr::null_mut();
        if b.audio_buffer_list_with_retained_block_buffer(std::ptr::null_mut(), list, need, None, None, 0, &mut block) != 0 {
            return None;
        }
        let _owner = NonNull::new(block).map(|p| CFRetained::from_raw(p));
        let n = (*list).mNumberBuffers as usize;
        let bufs = std::slice::from_raw_parts(std::ptr::addr_of!((*list).mBuffers).cast::<AudioBuffer>(), n);
        let data = |b: &AudioBuffer| {
            if b.mData.is_null() {
                &[][..]
            } else {
                std::slice::from_raw_parts(b.mData.cast::<f32>(), b.mDataByteSize as usize / 4)
            }
        };
        let samples = if planar && n > 1 {
            let planes: Vec<&[f32]> = bufs.iter().map(data).collect();
            let frames = planes.iter().map(|p| p.len()).min().unwrap_or(0).min(frames);
            let mut v = Vec::with_capacity(frames * n);
            for i in 0..frames {
                v.extend(planes.iter().map(|p| p[i]));
            }
            v
        } else {
            data(bufs.first()?).to_vec()
        };
        Some(Sound { samples, channels: if planar { n.max(1) } else { channels } as u32, rate: asbd.mSampleRate as u32, at: b.presentation_time_stamp().seconds() })
    }
}

/// The clock ScreenCaptureKit stamps samples with, in seconds.
pub fn host_now() -> f64 {
    // SAFETY: the system's own clock
    unsafe { CMClock::host_time_clock().time().seconds() }
}

/// ScreenCaptureKit's errors in our words.
fn plain(e: &NSError) -> String {
    let code = SCStreamErrorCode(e.code());
    if code == SCStreamErrorCode::UserDeclined || code == SCStreamErrorCode::MissingEntitlements {
        access::SCREEN_OFF.into()
    } else if code == SCStreamErrorCode::UserStopped {
        "Screen sharing was stopped from the menu bar.".into()
    } else {
        format!("Screen capture: {}", e.localizedDescription())
    }
}

/// An object handed from a completion handler to the thread that waits for it.
struct Handed<T>(Retained<T>);
// SAFETY: ScreenCaptureKit's content objects are immutable snapshots; one thread lets go before the other starts
unsafe impl<T> Send for Handed<T> {}

/// Everything that can be captured right now: displays, windows (minimised ones too), apps. Never asks for
/// the permission: without it this says how to get it.
pub fn content() -> Result<Retained<SCShareableContent>, String> {
    if access::of(access::Kind::Screen) != access::Access::Allowed {
        return Err(access::SCREEN_OFF.into());
    }
    let _ = CGMainDisplayID(); // a process without a window yet (a test) isn't connected to the window server
    let (tx, rx) = mpsc::channel::<Result<Handed<SCShareableContent>, String>>();
    let done = RcBlock::new(move |c: *mut SCShareableContent, e: *mut NSError| {
        // SAFETY: the handler's two arguments: an object or null, an error or null
        let r = unsafe {
            match (Retained::retain(c), e.as_ref()) {
                (Some(c), _) => Ok(Handed(c)),
                (None, Some(e)) => Err(plain(e)),
                _ => Err("Screen capture: macOS listed nothing".to_string()),
            }
        };
        let _ = tx.send(r);
    });
    // SAFETY: the block is copied; its arguments are as declared
    unsafe { SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(false, false, &done) };
    // the first call of a session starts macOS's capture service: that can take seconds on a busy Mac
    match rx.recv_timeout(Duration::from_secs(15)) {
        Ok(r) => r.map(|h| h.0),
        Err(_) => Err("macOS's screen capture service doesn't answer.".into()),
    }
}

/// Our own windows that no capture of a display may show: what Hide on Record hides, and the Stop pill.
/// (`NSWindow.sharingType` says the same, but ScreenCaptureKit stopped listening to it in macOS 15.)
static KEEP_OUT: Mutex<Vec<u32>> = Mutex::new(Vec::new());

pub fn keep_out(window: isize, on: bool) {
    let mut g = KEEP_OUT.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|w| *w != window as u32);
    if on {
        g.push(window as u32);
    }
}

pub fn kept_out() -> Vec<u32> {
    KEEP_OUT.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// One window by itself, covered or not: (filter, size in points, pixels per point).
pub fn window_filter(c: &SCShareableContent, id: u32) -> Option<(Retained<SCContentFilter>, (f64, f64), f64)> {
    // SAFETY: getters and initialisers of live ScreenCaptureKit objects
    unsafe {
        let w = c.windows().iter().find(|w| w.windowID() == id)?;
        let r = w.frame();
        let f = SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &w);
        // macOS 14 says it; before that it is the scale of the display the window is mostly on
        let scale = if f.respondsToSelector(sel!(pointPixelScale)) {
            f.pointPixelScale() as f64
        } else {
            let at = [r.origin.x as i32, r.origin.y as i32, r.size.width as i32, r.size.height as i32];
            crate::mac::screen::display_under(at).map_or(1.0, |(d, _)| display_scale(d))
        };
        // (a window that has only just opened is listed without a size)
        let size = (r.size.width, r.size.height);
        (size.0 >= 1.0 && size.1 >= 1.0).then_some((f, size, scale.max(1.0)))
    }
}

/// A whole display without the windows `keep_out` names.
pub fn display_filter(c: &SCShareableContent, id: u32) -> Option<Retained<SCContentFilter>> {
    let out = kept_out();
    // SAFETY: as above
    unsafe {
        let d = c.displays().iter().find(|d| d.displayID() == id)?;
        let hide: Vec<Retained<SCWindow>> = c.windows().iter().filter(|w| out.contains(&w.windowID())).collect();
        Some(SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &d, &NSArray::from_retained_slice(&hide)))
    }
}

/// For sound: the whole system's, or only the app of process `pid` and the processes it started.
pub fn sound_filter(c: &SCShareableContent, pid: Option<i32>) -> Result<Retained<SCContentFilter>, String> {
    // SAFETY: as above
    unsafe {
        let d = c.displays().firstObject().ok_or("System audio needs a display.")?;
        let none = NSArray::<SCWindow>::new();
        let Some(pid) = pid else {
            return Ok(SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &d, &none));
        };
        let apps: Vec<Retained<SCRunningApplication>> =
            c.applications().iter().filter(|a| crate::mac::proc::is_or_descends_from(a.processID(), pid)).collect();
        if apps.is_empty() {
            return Err("App audio: the application isn't running any more.".into());
        }
        Ok(SCContentFilter::initWithDisplay_includingApplications_exceptingWindows(
            SCContentFilter::alloc(),
            &d,
            &NSArray::from_retained_slice(&apps),
            &none,
        ))
    }
}

/// Pixels per point of a display (2 on Retina, whatever resolution is picked).
pub fn display_scale(id: u32) -> f64 {
    let Some(m) = CGDisplayCopyDisplayMode(id) else { return 1.0 };
    let (px, pt) = (CGDisplayMode::pixel_width(Some(&m)), CGDisplayMode::width(Some(&m)));
    if pt == 0 {
        1.0
    } else {
        px as f64 / pt as f64
    }
}

/// Small pictures of `windows`, one after the other as they are ready (macOS 14; nothing before that, or without
/// the permission). Blocks: for a thread of its own.
pub fn thumbnails(windows: &[isize], (w, h): (usize, usize), mut each: impl FnMut(isize, crate::engine::screen_grab::Frame)) {
    use crate::mac::pixels::{Fit, Scaler, BGRA};
    if objc2::runtime::AnyClass::get(c"SCScreenshotManager").is_none() {
        return;
    }
    let Ok(c) = content() else { return };
    let mut scaler = Scaler::new(Fit::Letterbox);
    for &id in windows {
        autoreleasepool(|_| {
            let Some((filter, (pw, ph), _)) = window_filter(&c, id as u32) else { return };
            let k = (w as f64 / pw).min(h as f64 / ph).min(1.0);
            let size = (((pw * k) as usize & !1).max(2), ((ph * k) as usize & !1).max(2));
            let config = video_config(&Video { size, part: None, cursor: false, fps: 30 });
            let (tx, rx) = mpsc::channel();
            let done = RcBlock::new(move |b: *mut CMSampleBuffer, _: *mut NSError| {
                // SAFETY: the handler's arguments: a sample or null, an error or null
                let _ = tx.send(unsafe { b.as_ref() }.and_then(picture_of));
            });
            // SAFETY: live objects; the block is copied
            unsafe { SCScreenshotManager::captureSampleBufferWithFilter_configuration_completionHandler(&filter, &config, Some(&done)) };
            let Ok(Some(p)) = rx.recv_timeout(Duration::from_secs(3)) else { return };
            let to = Pixels::new(w, h, BGRA).and_then(|mut to| scaler.as_mut()?.draw(&p, &mut to).then_some(to));
            if let Some(f) = to.and_then(|t| t.to_rgba()) {
                each(id, f);
            }
        });
    }
}

/// What a video stream delivers.
pub struct Video {
    /// Pixels, even.
    pub size: (usize, usize),
    /// The part of the window / display, in points from its corner. None = all of it, fitted in `size`.
    pub part: Option<[f64; 4]>,
    pub cursor: bool,
    pub fps: u32,
}

/// NV12 (BT.709, video range, sRGB values as they are drawn) at `v.size`.
pub fn video_config(v: &Video) -> Retained<SCStreamConfiguration> {
    // SAFETY: setters with values of the documented types; what came after macOS 13 is asked for first
    unsafe {
        let c = SCStreamConfiguration::new();
        c.setWidth(v.size.0);
        c.setHeight(v.size.1);
        c.setPixelFormat(crate::mac::pixels::NV12);
        c.setColorMatrix(kCGDisplayStreamYCbCrMatrix_ITU_R_709_2);
        // the display's own profile otherwise: a P3 screen's numbers read as BT.709 are too vivid
        c.setColorSpaceName(kCGColorSpaceSRGB);
        c.setMinimumFrameInterval(CMTime::new(1, v.fps.max(1) as i32));
        c.setQueueDepth(6);
        c.setShowsCursor(v.cursor);
        if let Some([x, y, w, h]) = v.part {
            c.setSourceRect(CGRect::new(CGPoint::new(x, y), CGSize::new(w, h)));
        }
        if c.respondsToSelector(sel!(setIgnoreShadowsSingleWindow:)) {
            c.setIgnoreShadowsSingleWindow(true);
        }
        c
    }
}

/// 48 kHz stereo sound, and as little picture as a stream can have.
pub fn sound_config() -> Retained<SCStreamConfiguration> {
    // SAFETY: as above
    unsafe {
        let c = SCStreamConfiguration::new();
        c.setCapturesAudio(true);
        c.setSampleRate(48_000);
        c.setChannelCount(2);
        // Windows' loopback has our own playback in it too
        c.setExcludesCurrentProcessAudio(false);
        c.setWidth(2);
        c.setHeight(2);
        c.setMinimumFrameInterval(CMTime::new(1, 1));
        c.setShowsCursor(false);
        c
    }
}

/// A running stream; dropping it stops it.
pub struct Stream {
    stream: Retained<SCStream>,
    _to: Retained<Receiver>,
    _queue: DispatchRetained<DispatchQueue>,
}

impl Stream {
    pub fn start(filter: &SCContentFilter, config: &SCStreamConfiguration, to: Retained<Receiver>) -> Result<Stream, String> {
        autoreleasepool(|_| {
            let queue = DispatchQueue::new("simple-editor.capture", None);
            // SAFETY: live objects; the stream keeps the receiver through the output, we keep both
            unsafe {
                let stream = SCStream::initWithFilter_configuration_delegate(
                    SCStream::alloc(),
                    filter,
                    config,
                    Some(ProtocolObject::from_ref(&*to)),
                );
                let add = |kind| {
                    stream
                        .addStreamOutput_type_sampleHandlerQueue_error(ProtocolObject::from_ref(&*to), kind, Some(&queue))
                        .map_err(|e| plain(&e))
                };
                add(SCStreamOutputType::Screen)?;
                if config.capturesAudio() {
                    add(SCStreamOutputType::Audio)?;
                }
                let (tx, rx) = mpsc::channel();
                let done = RcBlock::new(move |e: *mut NSError| {
                    let _ = tx.send(e.as_ref().map(plain));
                });
                stream.startCaptureWithCompletionHandler(Some(&done));
                let s = Stream { stream, _to: to, _queue: queue };
                match rx.recv_timeout(Duration::from_secs(10)) {
                    Ok(None) => Ok(s),
                    Ok(Some(e)) => Err(e),
                    Err(_) => Err("Screen capture didn't start.".into()),
                }
            }
        })
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let (tx, rx) = mpsc::channel();
        let keep = self.stream.clone(); // alive until macOS has stopped it
        let done = RcBlock::new(move |_: *mut NSError| {
            let _ = &keep;
            let _ = tx.send(());
        });
        // SAFETY: a stream that already ended answers with an error, which is fine
        unsafe { self.stream.stopCaptureWithCompletionHandler(Some(&done)) };
        let _ = rx.recv_timeout(Duration::from_secs(2));
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use objc2_core_audio_types::{kAudioFormatFlagIsPacked, kAudioFormatLinearPCM, AudioStreamBasicDescription};

    /// A picture as ScreenCaptureKit delivers it. `status`: SCFrameStatus, None = a camera's sample.
    pub fn picture_sample(p: &Pixels, status: Option<SCFrameStatus>) -> CFRetained<CMSampleBuffer> {
        // SAFETY: documented constructors; every out pointer is valid and checked
        unsafe {
            let mut desc: *const CMVideoFormatDescription = std::ptr::null();
            assert_eq!(CMVideoFormatDescriptionCreateForImageBuffer(None, &p.0, NonNull::from(&mut desc)), 0);
            let desc = CFRetained::from_raw(NonNull::new(desc.cast_mut()).unwrap());
            let now = CMClock::host_time_clock().time();
            let mut t = CMSampleTimingInfo { duration: kCMTimeInvalid, presentationTimeStamp: now, decodeTimeStamp: kCMTimeInvalid };
            let mut out: *mut CMSampleBuffer = std::ptr::null_mut();
            assert_eq!(CMSampleBuffer::create_ready_with_image_buffer(None, &p.0, &desc, NonNull::from(&mut t), NonNull::from(&mut out)), 0);
            let b = CFRetained::from_raw(NonNull::new(out).unwrap());
            if let Some(s) = status {
                let list = b.sample_attachments_array(true).unwrap();
                let d = list.value_at_index(0) as *mut objc2_core_foundation::CFMutableDictionary;
                let v = CFNumber::new_i64(s.0 as i64);
                let k: *const objc2_foundation::NSString = &*SCStreamFrameInfoStatus;
                objc2_core_foundation::CFMutableDictionary::set_value(d.as_ref(), k.cast(), (&*v as *const CFNumber).cast());
            }
            b
        }
    }

    /// Stereo 48 kHz float sound the way ScreenCaptureKit delivers it: one buffer per channel.
    pub fn sound_sample(left: &[f32], right: &[f32], at: f64) -> CFRetained<CMSampleBuffer> {
        let n = left.len();
        // SAFETY: documented constructors; the bytes are copied into a block buffer CoreMedia allocates
        unsafe {
            let mut asbd = AudioStreamBasicDescription {
                mSampleRate: 48_000.0,
                mFormatID: kAudioFormatLinearPCM,
                mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked | kAudioFormatFlagIsNonInterleaved,
                mBytesPerPacket: 4,
                mFramesPerPacket: 1,
                mBytesPerFrame: 4,
                mChannelsPerFrame: 2,
                mBitsPerChannel: 32,
                mReserved: 0,
            };
            let mut desc: *const CMAudioFormatDescription = std::ptr::null();
            assert_eq!(
                CMAudioFormatDescriptionCreate(None, NonNull::from(&mut asbd), 0, std::ptr::null(), 0, std::ptr::null(), None, NonNull::from(&mut desc)),
                0
            );
            let desc = CFRetained::from_raw(NonNull::new(desc.cast_mut()).unwrap());
            let mut block: *mut CMBlockBuffer = std::ptr::null_mut();
            let bytes = n * 8;
            assert_eq!(
                CMBlockBuffer::create_with_memory_block(None, std::ptr::null_mut(), bytes, None, std::ptr::null(), 0, bytes, 1, NonNull::from(&mut block)),
                0
            );
            let block = CFRetained::from_raw(NonNull::new(block).unwrap());
            for (i, side) in [left, right].into_iter().enumerate() {
                let src = NonNull::new(side.as_ptr() as *mut std::ffi::c_void).unwrap();
                assert_eq!(CMBlockBuffer::replace_data_bytes(src, &block, i * n * 4, n * 4), 0);
            }
            let mut out: *mut CMSampleBuffer = std::ptr::null_mut();
            let t = CMTime::with_seconds(at, 1_000_000_000);
            assert_eq!(
                CMAudioSampleBufferCreateReadyWithPacketDescriptions(None, &block, &desc, n as isize, t, std::ptr::null(), NonNull::from(&mut out)),
                0
            );
            CFRetained::from_raw(NonNull::new(out).unwrap())
        }
    }

    /// One window as a PNG.
    pub fn photo(window: u32, out: &std::path::Path) {
        use crate::mac::pixels::{Fit, Scaler, BGRA};
        let c = content().unwrap();
        let (f, (w, h), k) = window_filter(&c, window).unwrap();
        let size = ((w * k) as usize & !1, (h * k) as usize & !1);
        let l: Arc<Latest> = Arc::default();
        let s = Stream::start(&f, &video_config(&Video { size, part: None, cursor: false, fps: 30 }), Receiver::new(l.clone(), None)).unwrap();
        let t = std::time::Instant::now();
        while l.get().is_none() && t.elapsed().as_secs() < 5 {
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(s);
        let mut to = Pixels::new(size.0, size.1, BGRA).unwrap();
        assert!(Scaler::new(Fit::Stretch).unwrap().draw(&l.get().unwrap().0, &mut to));
        let f = to.to_rgba().unwrap();
        let mut e = png::Encoder::new(std::fs::File::create(out).unwrap(), size.0 as u32, size.1 as u32);
        e.set_color(png::ColorType::Rgba);
        e.write_header().unwrap().write_image_data(&f.rgba).unwrap();
    }

    #[test]
    fn pictures_count_only_when_they_changed() {
        let l = Arc::new(Latest::default());
        let r = Receiver::new(l.clone(), None);
        let p = crate::mac::pixels::tests::nv12(64, 48, |_, _| (80, 128, 128));
        r.handler().sample(&picture_sample(&p, Some(SCFrameStatus::Idle)), false);
        assert!(l.get().is_none(), "an unchanged screen has no picture");
        r.handler().sample(&picture_sample(&p, Some(SCFrameStatus::Complete)), false);
        r.handler().sample(&picture_sample(&p, None), false);
        let (got, n) = l.get().unwrap();
        assert_eq!((got.size(), n), ((64, 48), 2));
        l.end("a".into());
        l.end("b".into());
        assert_eq!(l.ended().as_deref(), Some("a"), "the first reason stays");
    }

    #[test]
    fn planar_sound_is_interleaved_with_its_time() {
        let got = Arc::new(Mutex::new(Vec::new()));
        let g = got.clone();
        let r = Receiver::new(Arc::default(), Some(Box::new(move |s| g.lock().unwrap().push(s))));
        r.handler().sample(&sound_sample(&[0.1, 0.2, 0.3], &[-0.1, -0.2, -0.3], 12.5), true);
        let g = got.lock().unwrap();
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].samples, [0.1, -0.1, 0.2, -0.2, 0.3, -0.3]);
        assert_eq!((g[0].channels, g[0].rate, g[0].at), (2, 48_000, 12.5));
    }

    #[test]
    fn windows_are_kept_out_and_let_in() {
        keep_out(900_001, true);
        keep_out(900_001, true);
        assert_eq!(kept_out().iter().filter(|w| **w == 900_001).count(), 1);
        keep_out(900_001, false);
        assert!(!kept_out().contains(&900_001));
    }
}
