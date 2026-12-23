//! The speakers. The players' own output stream on macOS, with the few calls of cpal they use (so
//! `use crate::mac::audio_out as cpal` is all that differs there).
//!
//! Not cpal's own: that sets the output device itself to the stream's format before it plays - the user's
//! sample rate in Audio MIDI Setup, for every program - and plays nothing when the device can't do it (AirPods
//! while their microphone is on: 24 kHz). Here the system's default output unit converts instead, follows
//! the default device (headphones in, out, another one picked) and is started again when the device changes its
//! format under it. The buffer size is the device's own, which all programs share.
//!
//! `OutputCallbackInfo` says when a buffer will be heard with everything the device declares in it, Bluetooth's
//! long way to the ear included.

pub use cpal::{BufferSize, Error, ErrorKind, OutputCallbackInfo, StreamConfig};
use cpal::{OutputStreamTimestamp, StreamInstant};
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2_core_audio::*;
use objc2_core_audio_types::{kAudioFormatFlagIsFloat, kAudioFormatFlagIsPacked, kAudioFormatLinearPCM, AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Unit = *mut c_void;

#[repr(C)]
struct ComponentDescription {
    kind: u32,
    sub: u32,
    maker: u32,
    flags: u32,
    mask: u32,
}
#[repr(C)]
struct RenderCallback {
    f: extern "C" fn(*mut c_void, *mut u32, *const AudioTimeStamp, u32, u32, *mut AudioBufferList) -> i32,
    ctx: *mut c_void,
}
const STREAM_FORMAT: u32 = 8; // kAudioUnitProperty_...
const SET_RENDER_CALLBACK: u32 = 23;
const SCOPE_INPUT: u32 = 1; // what we hand the unit

#[link(name = "AudioToolbox", kind = "framework")]
extern "C" {
    fn AudioComponentFindNext(after: *const c_void, d: *const ComponentDescription) -> *mut c_void;
    fn AudioComponentInstanceNew(c: *mut c_void, out: *mut Unit) -> i32;
    fn AudioComponentInstanceDispose(u: Unit) -> i32;
    fn AudioUnitSetProperty(u: Unit, id: u32, scope: u32, element: u32, data: *const c_void, size: u32) -> i32;
    fn AudioUnitInitialize(u: Unit) -> i32;
    fn AudioUnitUninitialize(u: Unit) -> i32;
    fn AudioOutputUnitStart(u: Unit) -> i32;
    fn AudioOutputUnitStop(u: Unit) -> i32;
}

fn err(kind: ErrorKind, what: &str, os: i32) -> Error {
    Error::with_message(kind, format!("{what} ({os})"))
}

const fn addr(selector: AudioObjectPropertySelector, scope: AudioObjectPropertyScope) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress { mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain }
}

/// One plain value from an audio object; None when it has no such property.
fn read<T: Copy + Default>(object: AudioObjectID, a: AudioObjectPropertyAddress) -> Option<T> {
    let (mut v, mut size) = (T::default(), std::mem::size_of::<T>() as u32);
    // SAFETY: `size` is `v`'s true size; the system writes at most that much
    let r = unsafe {
        AudioObjectGetPropertyData(object, NonNull::from(&a), 0, std::ptr::null(), NonNull::from(&mut size), NonNull::from(&mut v).cast())
    };
    (r == 0 && size as usize == std::mem::size_of::<T>()).then_some(v)
}

fn default_output() -> Option<AudioObjectID> {
    read::<u32>(kAudioObjectSystemObject as u32, addr(kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyScopeGlobal)).filter(|d| *d != 0)
}

/// How long after its time stamp a buffer of `device` reaches the ear: the device's own delay and its stream's
/// (the time stamp already counts the buffer and the safety offset).
fn latency(device: AudioObjectID) -> Duration {
    let out = |s| addr(s, kAudioObjectPropertyScopeOutput);
    let of_device = read::<u32>(device, out(kAudioDevicePropertyLatency)).unwrap_or(0);
    let mut streams = [0u32; 8];
    let mut size = std::mem::size_of_val(&streams) as u32;
    let a = out(kAudioDevicePropertyStreams);
    // SAFETY: the array and its size in bytes (a longer list is refused, and then read as none)
    let r = unsafe { AudioObjectGetPropertyData(device, NonNull::from(&a), 0, std::ptr::null(), NonNull::from(&mut size), NonNull::from(&mut streams).cast()) };
    let first = streams[0];
    let of_stream = if r == 0 && size >= 4 { read::<u32>(first, addr(kAudioStreamPropertyLatency, kAudioObjectPropertyScopeGlobal)).unwrap_or(0) } else { 0 };
    let rate = read::<f64>(device, addr(kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal)).filter(|r| *r > 0.0).unwrap_or(48_000.0);
    // (a broken driver's nonsense must not stop the picture)
    Duration::from_secs_f64(((of_device + of_stream) as f64 / rate).min(2.0))
}

/// A host clock reading (`AudioTimeStamp::mHostTime`) as a time.
fn host_time(ticks: u64) -> Duration {
    // SAFETY: arithmetic on the clock's own scale
    Duration::from_nanos(unsafe { AudioConvertHostTimeToNanos(ticks) })
}

type Fill = dyn FnMut(&mut [f32], &OutputCallbackInfo) + Send;

/// What the audio thread works with (it holds a raw pointer: boxed, and freed only after the unit is gone).
struct Render {
    fill: Box<Fill>,
    latency_ns: Arc<AtomicU64>,
    /// A test or an automation run: everything as always, but the user hears nothing.
    mute: bool,
    /// The last `playback` handed out: a new device's shorter delay must not turn time back.
    last: Duration,
}

extern "C" fn render(ctx: *mut c_void, _: *mut u32, at: *const AudioTimeStamp, _: u32, _: u32, data: *mut AudioBufferList) -> i32 {
    // SAFETY: `ctx` is this unit's own `Render`, used by its one audio thread only; the buffer list and the time
    // stamp are the unit's for this call. One interleaved buffer: that is the format we set.
    let (r, buf, stamp) = unsafe {
        let b = &(*data).mBuffers[0];
        if b.mData.is_null() {
            return 0;
        }
        (&mut *ctx.cast::<Render>(), std::slice::from_raw_parts_mut(b.mData.cast::<f32>(), b.mDataByteSize as usize / 4), (*at).mHostTime)
    };
    // SAFETY: reads the clock
    let now = host_time(unsafe { AudioGetCurrentHostTime() });
    let heard = host_time(stamp).max(now) + Duration::from_nanos(r.latency_ns.load(Ordering::Relaxed));
    r.last = r.last.max(heard);
    let at = |d: Duration| StreamInstant::new(d.as_secs(), d.subsec_nanos());
    let info = OutputCallbackInfo::new(OutputStreamTimestamp { callback: at(now), playback: at(r.last) });
    // a panic must not unwind into the system's thread: a silent buffer instead
    let fill = std::panic::AssertUnwindSafe(|| (r.fill)(buf, &info));
    if std::panic::catch_unwind(fill).is_err() || r.mute {
        buf.fill(0.0);
    }
    0
}

struct Inner {
    /// Null once the stream is dropped: a change that was waiting for the lock meanwhile finds nothing to do.
    unit: Unit,
    playing: bool,
    /// The default device's own listeners (its rate, its end), re-made when another becomes the default.
    device: Option<(AudioObjectID, Listener)>,
    latency_ns: Arc<AtomicU64>,
    on_error: Box<dyn FnMut(Error) + Send>,
}
// SAFETY: an audio unit may be driven from any thread, one at a time: `Inner` sits behind a mutex.
unsafe impl Send for Inner {}

impl Inner {
    fn start(&mut self, on: bool) -> Result<(), Error> {
        if on == self.playing || self.unit.is_null() {
            return Ok(());
        }
        // SAFETY: a live unit
        let r = unsafe { if on { AudioOutputUnitStart(self.unit) } else { AudioOutputUnitStop(self.unit) } };
        if r != 0 && on {
            return Err(err(ErrorKind::DeviceNotAvailable, "the audio device does not start", r));
        }
        self.playing = on;
        Ok(())
    }
    /// The default device is another one, or its format changed: take the unit through it.
    fn device_changed(&mut self) {
        if self.unit.is_null() {
            return;
        }
        // SAFETY: a live unit; un-initializing lets it take on the new device's format
        let r = unsafe {
            if self.playing {
                AudioOutputUnitStop(self.unit);
            }
            AudioUnitUninitialize(self.unit);
            let r = AudioUnitInitialize(self.unit);
            if r == 0 && self.playing { AudioOutputUnitStart(self.unit) } else { r }
        };
        match default_output() {
            Some(d) => self.latency_ns.store(latency(d).as_nanos() as u64, Ordering::Relaxed),
            None => self.playing = false,
        }
        if r != 0 {
            self.playing = false;
            (self.on_error)(err(ErrorKind::DeviceNotAvailable, "the audio device went away", r));
        }
    }
}

type ListenerBlock = block2::RcBlock<dyn Fn(u32, NonNull<AudioObjectPropertyAddress>)>;

/// Property listeners of one audio object, all calling the same block on our queue; gone when dropped.
struct Listener {
    object: AudioObjectID,
    what: Vec<AudioObjectPropertyAddress>,
    queue: DispatchRetained<DispatchQueue>,
    block: ListenerBlock,
}
impl Listener {
    fn new(object: AudioObjectID, what: &[AudioObjectPropertySelector], queue: &DispatchRetained<DispatchQueue>, f: impl Fn() + 'static) -> Self {
        let block: ListenerBlock = block2::RcBlock::new(move |_, _| f());
        let what: Vec<_> = what.iter().map(|s| addr(*s, kAudioObjectPropertyScopeGlobal)).collect();
        for a in &what {
            // SAFETY: the system copies the block; `drop` takes it off again with the same arguments
            unsafe { AudioObjectAddPropertyListenerBlock(object, NonNull::from(a), Some(queue), block2::RcBlock::as_ptr(&block)) };
        }
        Listener { object, what, queue: queue.clone(), block }
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        for a in &self.what {
            // SAFETY: as added
            unsafe { AudioObjectRemovePropertyListenerBlock(self.object, NonNull::from(a), Some(&self.queue), block2::RcBlock::as_ptr(&self.block)) };
        }
    }
}

/// The open output. Dropped, it stops.
pub struct Stream {
    inner: Arc<Mutex<Inner>>,
    render: *mut Render,
    queue: DispatchRetained<DispatchQueue>,
    system: Option<Listener>,
}
// SAFETY: `render` is only freed here, after the unit that uses it is gone; the rest is Send or behind a mutex
// (a block may be released from any thread).
unsafe impl Send for Stream {}

fn lock(m: &Mutex<Inner>) -> std::sync::MutexGuard<'_, Inner> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Watch the device that is the default now (again after every change).
fn watch_device(inner: &Arc<Mutex<Inner>>, queue: &DispatchRetained<DispatchQueue>) {
    let now = default_output();
    let mut g = lock(inner);
    if g.unit.is_null() || g.device.as_ref().map(|d| d.0) == now {
        return;
    }
    let (weak, q) = (Arc::downgrade(inner), queue.clone());
    let changed = move || {
        if let Some(i) = weak.upgrade() {
            lock(&i).device_changed();
            watch_device(&i, &q);
        }
    };
    g.device = now.map(|d| (d, Listener::new(d, &[kAudioDevicePropertyNominalSampleRate, kAudioDevicePropertyDeviceIsAlive], queue, changed)));
}

fn open(config: StreamConfig, fill: Box<Fill>, on_error: Box<dyn FnMut(Error) + Send>) -> Result<Stream, Error> {
    let device = default_output().ok_or_else(|| err(ErrorKind::DeviceNotAvailable, "no audio output", 0))?;
    let latency_ns = Arc::new(AtomicU64::new(latency(device).as_nanos() as u64));
    let fmt = AudioStreamBasicDescription {
        mSampleRate: config.sample_rate as f64,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
        mBytesPerPacket: 4 * config.channels as u32,
        mFramesPerPacket: 1,
        mBytesPerFrame: 4 * config.channels as u32,
        mChannelsPerFrame: config.channels as u32,
        mBitsPerChannel: 32,
        mReserved: 0,
    };
    let d = ComponentDescription { kind: u32::from_be_bytes(*b"auou"), sub: u32::from_be_bytes(*b"def "), maker: u32::from_be_bytes(*b"appl"), flags: 0, mask: 0 };
    let render_box = Box::into_raw(Box::new(Render { fill, latency_ns: latency_ns.clone(), mute: cfg!(test) || crate::winpos::background(), last: Duration::ZERO }));
    let cb = RenderCallback { f: render, ctx: render_box.cast() };
    let mut unit: Unit = std::ptr::null_mut();
    // SAFETY: every struct is passed with its true size and copied by the call; the unit and the render box are
    // freed again on failure, and by `Stream::drop` otherwise
    let r = unsafe {
        let c = AudioComponentFindNext(std::ptr::null(), &d);
        let mut r = if c.is_null() { -1 } else { AudioComponentInstanceNew(c, &mut unit) };
        if r == 0 {
            r = AudioUnitSetProperty(unit, STREAM_FORMAT, SCOPE_INPUT, 0, (&fmt as *const AudioStreamBasicDescription).cast(), std::mem::size_of_val(&fmt) as u32);
        }
        if r == 0 {
            r = AudioUnitSetProperty(unit, SET_RENDER_CALLBACK, SCOPE_INPUT, 0, (&cb as *const RenderCallback).cast(), std::mem::size_of_val(&cb) as u32);
        }
        if r == 0 {
            r = AudioUnitInitialize(unit);
        }
        r
    };
    if r != 0 {
        // SAFETY: nothing runs yet
        unsafe {
            if !unit.is_null() {
                AudioComponentInstanceDispose(unit);
            }
            drop(Box::from_raw(render_box));
        }
        return Err(err(ErrorKind::DeviceNotAvailable, "no audio output", r));
    }
    let inner = Arc::new(Mutex::new(Inner { unit, playing: false, device: None, latency_ns, on_error }));
    let queue = DispatchQueue::new("simple-editor.audio-out", None);
    watch_device(&inner, &queue);
    let (weak, q) = (Arc::downgrade(&inner), queue.clone());
    let system = Listener::new(kAudioObjectSystemObject as u32, &[kAudioHardwarePropertyDefaultOutputDevice], &queue, move || {
        if let Some(i) = weak.upgrade() {
            lock(&i).device_changed();
            watch_device(&i, &q);
        }
    });
    Ok(Stream { inner, render: render_box, queue, system: Some(system) })
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.system = None;
        let device = lock(&self.inner).device.take();
        drop(device);
        self.queue.exec_sync(|| {}); // a change being handled right now ends first
        let mut g = lock(&self.inner);
        g.device = None; // (it may have watched another meanwhile)
        // SAFETY: stopping waits for the audio thread to leave `render`; then nothing uses the unit or the box
        unsafe {
            AudioOutputUnitStop(g.unit);
            AudioUnitUninitialize(g.unit);
            AudioComponentInstanceDispose(g.unit);
            drop(Box::from_raw(self.render));
        }
        g.unit = std::ptr::null_mut();
    }
}

/// The default output, as cpal's device.
pub struct Device;
pub struct Host;

pub fn default_host() -> Host {
    Host
}

/// The calls the players make, under cpal's names.
pub mod traits {
    use super::*;
    pub trait HostTrait {
        fn default_output_device(&self) -> Option<Device>;
    }
    impl HostTrait for Host {
        fn default_output_device(&self) -> Option<Device> {
            default_output().map(|_| Device)
        }
    }
    pub trait DeviceTrait {
        fn build_output_stream<D, E>(&self, config: StreamConfig, data: D, error: E, timeout: Option<Duration>) -> Result<Stream, Error>
        where
            D: FnMut(&mut [f32], &OutputCallbackInfo) + Send + 'static,
            E: FnMut(Error) + Send + 'static;
    }
    impl DeviceTrait for Device {
        fn build_output_stream<D, E>(&self, config: StreamConfig, data: D, error: E, _: Option<Duration>) -> Result<Stream, Error>
        where
            D: FnMut(&mut [f32], &OutputCallbackInfo) + Send + 'static,
            E: FnMut(Error) + Send + 'static,
        {
            open(config, Box::new(data), Box::new(error))
        }
    }
    pub trait StreamTrait {
        fn play(&self) -> Result<(), Error>;
        fn pause(&self) -> Result<(), Error>;
    }
    impl StreamTrait for Stream {
        fn play(&self) -> Result<(), Error> {
            lock(&self.inner).start(true)
        }
        fn pause(&self) -> Result<(), Error> {
            lock(&self.inner).start(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::traits::*;
    use super::*;
    use std::time::Instant;

    /// Silence through the real device: buffers come at the asked rate, start soon, say when they are heard, stop,
    /// survive a device change, and the device keeps its own sample rate. (Skipped without an output device.)
    #[test]
    fn the_default_output_plays_what_it_is_given() {
        let Some(id) = default_output() else { return println!("no audio output: skipped") };
        let rate = || read::<f64>(id, addr(kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal));
        let before = rate();
        // a rate no device runs at: only a converter plays it
        let config = StreamConfig { channels: 2, sample_rate: 37_123, buffer_size: BufferSize::Default };
        let log: Arc<Mutex<Vec<(Instant, usize, Duration)>>> = Default::default();
        let l = log.clone();
        let t0 = Instant::now();
        let s = default_host().default_output_device().unwrap().build_output_stream(
            config,
            move |out: &mut [f32], i: &OutputCallbackInfo| {
                assert!(out.iter().all(|s| *s == 0.0) || !out.is_empty());
                out.fill(0.0);
                let t = i.timestamp();
                l.lock().unwrap().push((Instant::now(), out.len() / 2, t.playback.duration_since(t.callback)));
            },
            |e| panic!("{e}"),
            None,
        );
        let s = s.unwrap();
        let opened = t0.elapsed();
        assert!(log.lock().unwrap().is_empty(), "silent until played");
        let t1 = Instant::now();
        s.play().unwrap();
        std::thread::sleep(Duration::from_millis(700));
        let v = std::mem::take(&mut *log.lock().unwrap());
        let (first, last) = (v[0].0, v.last().unwrap().0);
        println!("open {opened:?}, first buffer after {:?}, heard {:?} later, {} buffers of {}", first - t1, v[v.len() / 2].2, v.len(), v[0].1);
        let frames: usize = v[..v.len() - 1].iter().map(|b| b.1).sum();
        let got = frames as f64 / (last - first).as_secs_f64();
        assert!((got / 37_123.0 - 1.0).abs() < 0.1, "{got} frames a second");
        assert!(v.iter().all(|b| b.2 < Duration::from_secs(1)));
        assert_eq!(rate(), before, "the device keeps its own rate");
        // the device changed under it: it goes on
        lock(&s.inner).device_changed();
        std::thread::sleep(Duration::from_millis(400));
        assert!(log.lock().unwrap().len() > 3, "plays on after a change");
        s.pause().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        log.lock().unwrap().clear();
        std::thread::sleep(Duration::from_millis(150));
        assert!(log.lock().unwrap().is_empty(), "paused");
        lock(&s.inner).device_changed();
        std::thread::sleep(Duration::from_millis(100));
        assert!(log.lock().unwrap().is_empty(), "a change does not start a paused one");
        drop(s);
    }

    /// A change notice that waited for the lock while the stream was dropped leaves the unit alone, watches nothing
    /// and reports no error: the editor would tear down the stream it has opened since.
    #[test]
    fn a_late_change_notice_finds_the_stream_gone() {
        if default_output().is_none() {
            return println!("no audio output: skipped");
        }
        let errors: Arc<Mutex<Vec<String>>> = Default::default();
        let e = errors.clone();
        let config = StreamConfig { channels: 2, sample_rate: 48_000, buffer_size: BufferSize::Default };
        let s = open(config, Box::new(|out, _| out.fill(0.0)), Box::new(move |x| e.lock().unwrap().push(x.to_string()))).unwrap();
        s.play().unwrap();
        let (late, queue) = (s.inner.clone(), s.queue.clone());
        drop(s);
        lock(&late).device_changed();
        watch_device(&late, &queue);
        assert_eq!(*errors.lock().unwrap(), Vec::<String>::new());
        assert!(lock(&late).device.is_none(), "nothing is watched any more");
    }
}
