//! `app_audio` on macOS: one application's sound (and its child processes'), or everything the Mac plays, written
//! raw like the other taps. Both are an SCStream with `capturesAudio` (macOS 13+): the same switch in System
//! Settings as the picture, no virtual device, and the app keeps playing through the speakers.
//! (cpal's loopback would need macOS 14.6 and a permission of its own.)

use super::{gap_frames, TapState};
use crate::mac::capturekit::{self as kit, Receiver, Sound, Stream};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver as Inbox, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// What the stream's callback leaves for the tap's thread.
#[derive(Default)]
struct Pending {
    samples: Vec<f32>,
    /// (rate, channels) of the first samples; the stream is asked for one format and keeps it.
    format: Option<(u32, u32)>,
    /// When the first sample was played, on the stream's clock, and the same moment in µs since the Unix epoch.
    first: Option<(f64, u64)>,
    /// Frames handed out so far (samples + silence).
    frames: u64,
}

impl Pending {
    fn push(&mut self, s: Sound) {
        let (rate, ch) = *self.format.get_or_insert((s.rate.max(1), s.channels.max(1)));
        if (rate, ch) != (s.rate, s.channels) || s.samples.is_empty() {
            return;
        }
        let (first, _) = *self.first.get_or_insert_with(|| {
            let ago = Duration::from_secs_f64((kit::host_now() - s.at).clamp(0.0, 10.0));
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
            (s.at, now.saturating_sub(ago).as_micros().max(1) as u64)
        });
        let gap = gap_frames(s.at - first, rate, self.frames);
        let len = self.samples.len();
        self.samples.resize(len + (gap * ch as u64) as usize, 0.0);
        self.frames += gap + s.samples.len() as u64 / ch as u64;
        self.samples.extend(s.samples);
    }
}

/// The sound of process `pid` and the ones it started.
pub(super) fn run(pid: u32, out: Option<PathBuf>, st: &TapState, stop: &Inbox<()>) -> Result<(), String> {
    tap(Some(pid as i32), out, st, stop)
}

/// Everything the Mac plays, whichever output it plays on.
pub(super) fn run_system(out: Option<PathBuf>, st: &TapState, stop: &Inbox<()>) -> Result<(), String> {
    tap(None, out, st, stop)
}

fn tap(pid: Option<i32>, out: Option<PathBuf>, st: &TapState, stop: &Inbox<()>) -> Result<(), String> {
    let pending: Arc<Mutex<Pending>> = Arc::default();
    let p = pending.clone();
    let ended: Arc<kit::Latest> = Arc::default();
    let to = Receiver::new(ended.clone(), Some(Box::new(move |s| p.lock().unwrap_or_else(|e| e.into_inner()).push(s))));
    let stream = objc2::rc::autoreleasepool(|_| {
        #[cfg(test)]
        if pid == Some(tests::TONE as i32) {
            tests::tone(to);
            return Ok::<_, String>(None);
        }
        let content = kit::content()?;
        let filter = kit::sound_filter(&content, pid)?;
        Stream::start(&filter, &kit::sound_config(), to).map(Some)
    })?;
    let mut file = match &out {
        Some(p) => Some(std::io::BufWriter::new(std::fs::File::create(p).map_err(|e| format!("{}: {e}", p.display()))?)),
        None => None,
    };
    let mut bytes = Vec::new();
    loop {
        let stopped = !matches!(stop.recv_timeout(Duration::from_millis(100)), Err(RecvTimeoutError::Timeout));
        let samples = {
            let mut g = pending.lock().unwrap_or_else(|e| e.into_inner());
            if let (Some((rate, ch)), Some((_, t0))) = (g.format, g.first) {
                st.rate.store(rate, Ordering::SeqCst);
                st.channels.store(ch, Ordering::SeqCst);
                st.t0_us.store(t0, Ordering::SeqCst);
            }
            std::mem::take(&mut g.samples)
        };
        let peak = samples.iter().fold(0f32, |m, s| m.max(s.abs()));
        st.peak.store(peak.min(1.0).to_bits(), Ordering::Relaxed);
        if let Some(f) = file.as_mut() {
            bytes.clear();
            bytes.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
            f.write_all(&bytes).and_then(|_| f.flush()).map_err(|e| format!("Writing audio: {e}"))?;
        }
        if stopped {
            break;
        }
        if let Some(why) = ended.ended() {
            return Err(why);
        }
    }
    drop(stream);
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::engine::audio_tap::{AudioTap, TapSource};
    use crate::mac::capturekit::tests::sound_sample;

    /// The process id that stands for a synthetic app: a 440 Hz tone at half level that goes silent (no samples at
    /// all) between 0.5 s and 1 s of every second.
    pub const TONE: u32 = i32::MAX as u32;

    struct SendReceiver(objc2::rc::Retained<Receiver>);
    // SAFETY: its ivars are Send + Sync and the object is only called
    unsafe impl Send for SendReceiver {}

    pub fn tone(to: objc2::rc::Retained<Receiver>) {
        let to = SendReceiver(to);
        std::thread::spawn(move || {
            let to = to;
            let t0 = kit::host_now();
            for i in 0..1500u64 {
                let at = i * 960;
                if at % 48_000 < 24_000 {
                    let s: Vec<f32> = (at..at + 960).map(|n| (n as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5).collect();
                    to.0.handler().sample(&sound_sample(&s, &s, t0 + at as f64 / 48_000.0), true);
                }
                let due = t0 + (at + 960) as f64 / 48_000.0 - kit::host_now();
                std::thread::sleep(Duration::from_secs_f64(due.max(0.0)));
            }
        });
    }

    /// Everything behind the stream's callback: the file is interleaved stereo with the silent half seconds in it,
    /// the start time is the wall clock's, and the meter follows.
    #[test]
    fn a_tone_is_written_with_its_gaps_and_its_start() {
        let out = std::env::temp_dir().join(format!("se-tone-{}.f32", std::process::id()));
        let before = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_micros() as u64;
        let tap = AudioTap::start(TapSource::App(TONE), Some(out.clone()));
        let t = std::time::Instant::now();
        let mut peak = 0f32;
        while t.elapsed() < Duration::from_millis(2300) {
            peak = peak.max(tap.state.peak());
            std::thread::sleep(Duration::from_millis(20));
        }
        let st = tap.state.clone();
        tap.stop();
        assert_eq!(st.error(), None);
        assert_eq!((st.rate.load(Ordering::SeqCst), st.channels.load(Ordering::SeqCst)), (48_000, 2));
        assert!((peak - 0.5).abs() < 0.01, "{peak}");
        let t0 = st.t0_us.load(Ordering::SeqCst);
        assert!((0..1_500_000).contains(&(t0 as i64 - before as i64)), "{t0} {before}");
        let s: Vec<f32> = std::fs::read(&out).unwrap().chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
        let _ = std::fs::remove_file(&out);
        let level = |from: f64, to: f64| s[(from * 96_000.0) as usize..(to * 96_000.0) as usize].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(s.len() >= 2 * 96_000, "{}", s.len());
        assert!(level(0.02, 0.48) > 0.49 && level(1.02, 1.48) > 0.49);
        assert_eq!(level(0.55, 0.95), 0.0, "the gap is silence, not missing");
        assert_eq!(s[20], s[21], "left and right of one frame");
    }

    #[test]
    fn an_app_that_is_gone_or_a_missing_permission_says_so() {
        let tap = AudioTap::start(TapSource::App(u32::MAX - 5), None);
        let t = std::time::Instant::now();
        while tap.state.error().is_none() && t.elapsed().as_secs() < 20 {
            std::thread::sleep(Duration::from_millis(20));
        }
        let e = tap.state.error().unwrap();
        assert!(e.contains("isn't running any more") || e.contains("System Settings"), "{e}");
    }
}
