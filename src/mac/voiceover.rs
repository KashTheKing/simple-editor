//! A voiceover take: the microphone through CoreAudio (cpal) into a 16-bit WAV. Windows does this with ffmpeg's
//! dshow input; ffmpeg's avfoundation twin keeps only the newest buffer, so a busy moment loses sound, and it
//! can't open a device with a colon in its name.
//!
//! The header is rewritten with every flush: a take cut off by a crash is as readable as a finished one, and the
//! Voiceover pane's meter reads its tail while it grows.

use crate::engine::audio_tap::gap_frames;
use crate::engine::capture::VoiceoverOptions;
use crate::engine::export::Progress;
use crate::mac::access;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Record until `stop` hangs up. `lead` gets the µs from `start` to the first sample.
pub fn run(o: &VoiceoverOptions, start: Instant, lead: &AtomicU64, stop: &Receiver<()>, p: &Progress) -> Result<(), String> {
    access::need(access::Kind::Mic)?;
    let host = cpal::default_host();
    let name = o.device.trim();
    let device = host
        .input_devices()
        .ok()
        .and_then(|mut it| it.find(|d| d.description().is_ok_and(|x| x.name() == name)))
        .ok_or_else(|| format!("{name} isn't connected."))?;
    let cfg = device.default_input_config().map_err(|e| format!("Microphone: {e}"))?;
    let (rate, from) = (cfg.sample_rate().max(1), cfg.channels().max(1) as usize);
    let take = Arc::new(Mutex::new(Take { from, to: o.channels.clamp(1, 2) as usize, rate, ..Default::default() }));
    let broken: Arc<Mutex<Option<String>>> = Arc::default();
    let config = cfg.config();
    macro_rules! stream {
        ($t:ty) => {{
            let (t, b) = (take.clone(), broken.clone());
            device.build_input_stream(
                config,
                move |data: &[$t], info: &cpal::InputCallbackInfo| {
                    let ts = info.timestamp();
                    let mut g = t.lock().unwrap_or_else(|e| e.into_inner());
                    let first = *g.first.get_or_insert_with(|| {
                        let late = ts.callback.saturating_duration_since(ts.capture);
                        (ts.capture, start.elapsed().saturating_sub(late).as_micros() as u64)
                    });
                    let at = ts.capture.saturating_duration_since(first.0).as_secs_f64();
                    g.push(at, data.iter().map(|&s| <f32 as cpal::Sample>::from_sample(s)));
                },
                move |e| {
                    if let Some(why) = trouble(e.kind(), &e) {
                        b.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(why);
                    }
                },
                None,
            )
        }};
    }
    let stream = match cfg.sample_format() {
        cpal::SampleFormat::F32 => stream!(f32),
        cpal::SampleFormat::I16 => stream!(i16),
        cpal::SampleFormat::I32 => stream!(i32),
        cpal::SampleFormat::U16 => stream!(u16),
        f => return Err(format!("Microphone sample format {f:?} isn't supported")),
    }
    .map_err(|e| format!("Microphone: {e}"))?;
    stream.play().map_err(|e| format!("Microphone: {e}"))?;
    let mut wav = Wav::create(&o.out, rate, o.channels.clamp(1, 2))?;
    loop {
        let stopped = !matches!(stop.recv_timeout(Duration::from_millis(50)), Err(RecvTimeoutError::Timeout));
        let (samples, first) = {
            let mut g = take.lock().unwrap_or_else(|e| e.into_inner());
            (std::mem::take(&mut g.samples), g.first)
        };
        if let Some((_, us)) = first {
            lead.store(us, Ordering::Relaxed);
        }
        let full = wav.add(&samples).err();
        p.set(0.0, format!("Recording {:.1} s", wav.seconds()));
        let broken = full.or_else(|| broken.lock().unwrap_or_else(|e| e.into_inner()).clone());
        if stopped || broken.is_some() {
            drop(stream);
            return ended(broken, wav.seconds(), p);
        }
    }
}

/// What a stream's error means for the take. None: it goes on (a late buffer's gap is filled).
fn trouble(kind: cpal::ErrorKind, e: impl std::fmt::Display) -> Option<String> {
    use cpal::ErrorKind::*;
    match kind {
        Xrun | DeviceChanged | RealtimeDenied => None,
        DeviceNotAvailable => Some("The microphone was disconnected".into()),
        StreamInvalidated => Some("The microphone changed its settings".into()),
        _ => Some(format!("Microphone: {e}")),
    }
}

/// The end of a take of `secs`, which `broken` stopped. What was recorded before is kept: `p` then says why it is
/// short (`App::poll_voiceover` shows it).
fn ended(broken: Option<String>, secs: f64, p: &Progress) -> Result<(), String> {
    match broken {
        Some(e) if secs <= 0.0 => return Err(e),
        None if secs <= 0.0 => return Err("No sound from the microphone".into()),
        Some(e) => p.set(0.0, format!("{e}: the take ends at {}:{:02}", secs as u64 / 60, secs as u64 % 60)),
        None => {}
    }
    Ok(())
}

#[derive(Default)]
struct Take {
    from: usize,
    to: usize,
    rate: u32,
    first: Option<(cpal::StreamInstant, u64)>,
    frames: u64,
    samples: Vec<i16>,
}

impl Take {
    /// A buffer captured `at` seconds after the first one, `from` channels interleaved, into `to` channels.
    fn push(&mut self, at: f64, data: impl ExactSizeIterator<Item = f32>) {
        let gap = gap_frames(at, self.rate, self.frames);
        let len = self.samples.len();
        self.samples.resize(len + gap as usize * self.to, 0);
        self.frames += gap + (data.len() / self.from) as u64;
        let mut frame = Vec::with_capacity(self.from);
        for s in data {
            frame.push(s);
            if frame.len() == self.from {
                let out = |v: f32| (v.clamp(-1.0, 1.0) * 32767.0) as i16;
                if self.to == 1 {
                    self.samples.push(out(frame.iter().sum::<f32>() / self.from as f32));
                } else {
                    self.samples.extend([out(frame[0]), out(frame[1.min(self.from - 1)])]);
                }
                frame.clear();
            }
        }
    }
}

/// A 16-bit PCM WAV that is complete after every `add`.
struct Wav {
    file: std::fs::File,
    path: String,
    rate: u32,
    channels: u32,
    bytes: u64,
}

impl Wav {
    fn create(path: &Path, rate: u32, channels: u32) -> Result<Wav, String> {
        let name = path.display().to_string();
        let file = std::fs::File::create(path).map_err(|e| format!("{name}: {e}"))?;
        let mut w = Wav { file, path: name, rate, channels, bytes: 0 };
        w.add(&[])?;
        Ok(w)
    }
    fn add(&mut self, samples: &[i16]) -> Result<(), String> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let (at, before) = (44 + self.bytes, self.bytes);
        self.bytes += data.len() as u64;
        let size = self.bytes.min(u32::MAX as u64 - 36) as u32;
        let align = self.channels as u16 * 2;
        let mut h = Vec::with_capacity(44);
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&(36 + size).to_le_bytes());
        h.extend_from_slice(b"WAVEfmt ");
        h.extend_from_slice(&16u32.to_le_bytes());
        h.extend_from_slice(&1u16.to_le_bytes()); // PCM
        h.extend_from_slice(&(self.channels as u16).to_le_bytes());
        h.extend_from_slice(&self.rate.to_le_bytes());
        h.extend_from_slice(&(self.rate * align as u32).to_le_bytes());
        h.extend_from_slice(&align.to_le_bytes());
        h.extend_from_slice(&16u16.to_le_bytes());
        h.extend_from_slice(b"data");
        h.extend_from_slice(&size.to_le_bytes());
        let mut write = || {
            self.file.seek(SeekFrom::Start(at))?;
            self.file.write_all(&data)?;
            self.file.seek(SeekFrom::Start(0))?;
            self.file.write_all(&h)
        };
        let r = write();
        if r.is_err() {
            self.bytes = before; // (the header still says so)
        }
        r.map_err(|e| format!("{}: {e}", self.path))
    }
    fn seconds(&self) -> f64 {
        self.bytes as f64 / (self.rate * self.channels * 2) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::capture::start_voiceover;

    #[test]
    fn a_take_fills_its_gaps_and_mixes_its_channels() {
        let mut t = Take { from: 2, to: 1, rate: 1000, ..Default::default() };
        t.push(0.0, [1.0, 0.0, 0.5, 0.5].into_iter());
        t.push(0.1, [0.0, 0.0].into_iter());
        assert_eq!((t.samples.len(), t.frames), (101, 101), "98 ms were lost: silence");
        assert_eq!(t.samples[..3], [16383, 16383, 0]);
        let mut t = Take { from: 1, to: 2, rate: 1000, ..Default::default() };
        t.push(0.0, [1.0].into_iter());
        assert_eq!(t.samples, [32767, 32767], "a mono microphone on both sides");
    }

    /// What was recorded before the microphone went is kept, with the reason; nothing recorded is an error.
    #[test]
    fn a_broken_take_says_where_it_ends() {
        let p = Progress::new();
        assert_eq!(ended(Some("The microphone was disconnected".into()), 62.4, &p), Ok(()));
        assert_eq!(p.status(), "The microphone was disconnected: the take ends at 1:02");
        assert_eq!(ended(Some("Off".into()), 0.0, &p), Err("Off".into()));
        assert!(ended(None, 0.0, &p).is_err() && ended(None, 1.0, &p).is_ok());
        assert!(trouble(cpal::ErrorKind::DeviceNotAvailable, "x").is_some());
        for kind in [cpal::ErrorKind::Xrun, cpal::ErrorKind::DeviceChanged, cpal::ErrorKind::RealtimeDenied] {
            assert_eq!(trouble(kind, "x"), None, "the stream goes on");
        }
    }

    #[test]
    fn the_wav_is_whole_at_any_moment() {
        let p = std::env::temp_dir().join(format!("se-wav-{}.wav", std::process::id()));
        let mut w = Wav::create(&p, 48_000, 1).unwrap();
        w.add(&[100; 4800]).unwrap();
        w.add(&[-16384; 4800]).unwrap();
        assert!((w.seconds() - 0.2).abs() < 1e-9);
        // still open, as after a crash
        assert_eq!(std::fs::metadata(&p).unwrap().len(), 44 + 19_200);
        assert_eq!(crate::ui::voiceover_ui::wav_tail_peak(&p), Some(0.5));
        if crate::media::ffpipe::ffprobe_exe().is_some() {
            let a = crate::media::ffpipe::probe(&p.to_string_lossy()).unwrap();
            assert!((a.duration - 0.2).abs() < 0.01, "{}", a.duration);
        }
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn a_missing_microphone_is_named() {
        if access::of(access::Kind::Mic) == access::Access::NotAsked {
            return; // it would ask
        }
        let out = std::env::temp_dir().join(format!("se-vo-none-{}.wav", std::process::id()));
        let c = start_voiceover(VoiceoverOptions { out, device: "No Such Mic: 7".into(), ..Default::default() }).unwrap();
        let p = c.progress();
        let t = Instant::now();
        while !p.is_done() && t.elapsed().as_secs() < 10 {
            std::thread::sleep(Duration::from_millis(20));
        }
        let e = p.error().unwrap();
        assert!(e == "No Such Mic: 7 isn't connected." || e == access::MIC_OFF, "{e}");
    }

    /// The microphone for real: a second and a half, its length and its lead-in.
    #[test]
    #[ignore = "records the microphone for a second and a half (needs the permission)"]
    fn a_take_is_recorded() {
        if access::of(access::Kind::Mic) != access::Access::Allowed {
            return println!("skipped: no microphone permission");
        }
        let name = cpal::default_host().default_input_device().unwrap().description().unwrap().name().to_string();
        let out = std::env::temp_dir().join(format!("se-vo-{}.wav", std::process::id()));
        let c = start_voiceover(VoiceoverOptions { out: out.clone(), device: name.clone(), ..Default::default() }).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        let (p, lead, ran) = (c.progress(), c.lead_in(), c.elapsed());
        c.stop();
        while !p.is_done() {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(p.error(), None);
        let a = crate::media::ffpipe::probe(&out.to_string_lossy()).unwrap();
        println!("{name}: {:.2} s, lead-in {lead:.3} s of {ran:.2} s, peak {:?}", a.duration, crate::ui::voiceover_ui::wav_tail_peak(&out));
        let _ = std::fs::remove_file(&out);
        assert!((a.duration + lead - ran).abs() < 0.2);
    }
}
