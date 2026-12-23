//! Pause / resume of a screen recording (macOS; the Windows recorder has none).
//!
//! Frames carry the wall clock, so a pause is a stretch in which no frame is written: the MKV has a hole there and
//! the audio pieces run on. The stretches are noted here and in the recording's sidecar, and `finalize` closes
//! them: the packets after a hole move back by its length (`setts`, the video is still only copied) and the same
//! stretches are cut out of the sound. A crash in between loses nothing: the sidecar has them.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Shorter than this is a slip of the finger: the hole would be hard to tell from an uneven frame.
const SHORTEST_US: u64 = 200_000;

/// The recording's pauses, shared by the pump that writes frames, the pill and the pane.
#[derive(Default)]
pub struct Pauses {
    /// (from, to) in µs since the Unix epoch; `to` is 0 while it is paused.
    spans: Mutex<Vec<(u64, u64)>>,
    changes: AtomicU64,
}

pub fn now_us() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros() as u64
}

impl Pauses {
    fn spans_mut(&self) -> std::sync::MutexGuard<'_, Vec<(u64, u64)>> {
        self.spans.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn paused(&self) -> bool {
        self.spans_mut().last().is_some_and(|s| s.1 == 0)
    }
    pub fn set(&self, on: bool) {
        self.set_at(on, now_us());
    }
    fn set_at(&self, on: bool, now: u64) {
        let mut g = self.spans_mut();
        match (g.last().copied(), on) {
            (Some((_, 0)), true) => return,
            (_, true) => g.push((now, 0)),
            (Some((from, 0)), false) => {
                g.pop();
                if now.saturating_sub(from) >= SHORTEST_US {
                    g.push((from, now));
                }
            }
            _ => return,
        }
        self.changes.fetch_add(1, Ordering::Release);
    }
    /// Bumped by every pause and resume.
    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::Acquire)
    }
    /// The pauses so far, an open one ending now.
    pub fn spans(&self) -> Vec<(u64, u64)> {
        let now = now_us();
        self.spans_mut().iter().map(|&(a, b)| (a, if b == 0 { now.max(a) } else { b })).collect()
    }
    /// How long it has been paused altogether.
    pub fn total(&self) -> Duration {
        Duration::from_micros(self.spans().iter().map(|(a, b)| b - a).sum())
    }
}

/// `spans` in seconds of a recording whose first frame was at `t0` (µs) and that runs `length` seconds with its
/// holes; what lies outside it is left out.
pub fn holes(spans: &[(u64, u64)], t0: u64, length: f64) -> Vec<(f64, f64)> {
    if t0 == 0 {
        return Vec::new(); // when it started is unknown: the holes stay, nothing gets out of step
    }
    let at = |us: u64| ((us as i64 - t0 as i64) as f64 / 1e6).clamp(0.0, length);
    spans.iter().map(|&(a, b)| (at(a), at(b))).filter(|(a, b)| b - a > 0.001).collect()
}

/// The bitstream filter that closes `holes` in a copied video stream.
pub fn close_video(holes: &[(f64, f64)]) -> String {
    // the middle of a hole tells the packets after it from those before, however uneven the frames around it are
    let shift: Vec<String> = holes.iter().map(|(a, b)| format!("gte(TS*TB,{:.6})*{:.6}", (a + b) / 2.0, b - a)).collect();
    format!("setts=ts='TS-({})/TB'", shift.join("+"))
}

/// The audio filters that cut `holes` out of 48 kHz sound that is in step with the video.
pub fn close_audio(holes: &[(f64, f64)]) -> String {
    let cut: Vec<String> = holes.iter().map(|(a, b)| format!("gte(t,{a:.6})*lt(t,{b:.6})")).collect();
    // in 1 ms blocks: `aselect` keeps or drops whole blocks
    format!("asetnsamples=n=48:p=0,aselect='not({})',asetpts=N/SR/TB", cut.join("+"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_are_noted_and_slips_are_not() {
        let p = Pauses::default();
        p.set_at(false, 5);
        assert_eq!((p.changes(), p.paused()), (0, false));
        p.set_at(true, 1_000_000);
        p.set_at(true, 1_500_000);
        assert!(p.paused());
        p.set_at(false, 3_000_000);
        p.set_at(true, 4_000_000);
        p.set_at(false, 4_100_000); // 0.1 s
        assert_eq!(p.spans(), [(1_000_000, 3_000_000)]);
        assert_eq!((p.total(), p.changes()), (Duration::from_secs(2), 4));
        let now = now_us();
        p.set_at(true, now - 1_000_000);
        assert!((1.0..1.5).contains(&(p.total().as_secs_f64() - 2.0)), "an open pause runs until now");
    }

    #[test]
    fn holes_are_relative_and_clipped() {
        let t0 = 10_000_000;
        let s = [(9_000_000, 9_500_000), (12_000_000, 15_000_000), (18_000_000, 30_000_000)];
        assert_eq!(holes(&s, t0, 9.0), [(2.0, 5.0), (8.0, 9.0)]);
        assert!(holes(&s, 0, 9.0).is_empty());
        assert_eq!(close_video(&[(2.0, 5.0)]), "setts=ts='TS-(gte(TS*TB,3.500000)*3.000000)/TB'");
        assert_eq!(
            close_audio(&[(2.0, 5.0), (8.0, 9.0)]),
            "asetnsamples=n=48:p=0,aselect='not(gte(t,2.000000)*lt(t,5.000000)+gte(t,8.000000)*lt(t,9.000000))',asetpts=N/SR/TB"
        );
    }
}
