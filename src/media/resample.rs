//! A sound of any rate read at 48 kHz, sample by sample (`avf`): a windowed sinc evaluated where each output frame
//! falls. No state is carried from one frame to the next - output frame `m` lies at input time `m * rate / 48000`,
//! whole numbers until the last step - so a read after a seek gives exactly the samples a read from the start gives.
//!
//! Why not AVFoundation's own converter: it runs one input sample late, loses the last 17 samples of a stream, and
//! once (in some tens of readings of a 44.1 kHz mp4, never caught again) lost as many in the middle.

use super::SAMPLE_RATE;

/// Kernel phases tabulated between two input frames (lerped between neighbours).
const PHASES: usize = 128;
/// Zero crossings on each side of an output frame.
const CROSSINGS: usize = 16;

pub struct Resampler {
    rate: u32,
    /// Input frames under the kernel on each side of an output frame.
    half: usize,
    /// `PHASES + 1` rows of `2 * half` taps, each row summing to 1.
    kernel: Vec<f32>,
}

impl Resampler {
    pub fn new(rate: u32) -> Resampler {
        // a higher rate is low-passed at 24 kHz on the way: the kernel stretches
        let cut = (SAMPLE_RATE as f64 / rate as f64).min(1.0);
        let half = (CROSSINGS as f64 / cut).ceil() as usize;
        let mut kernel = Vec::with_capacity((PHASES + 1) * 2 * half);
        for p in 0..=PHASES {
            // tap i sits on input frame floor(pos) + i - (half - 1); x = its distance from pos
            let tap = |i: usize| {
                let x = i as f64 - (half - 1) as f64 - p as f64 / PHASES as f64;
                let s = std::f64::consts::PI * x * cut;
                let sinc = if s == 0.0 { 1.0 } else { s.sin() / s };
                sinc * (0.5 + 0.5 * (std::f64::consts::PI * x / half as f64).cos()).max(0.0)
            };
            let sum: f64 = (0..2 * half).map(tap).sum();
            kernel.extend((0..2 * half).map(|i| (tap(i) / sum) as f32));
        }
        Resampler { rate, half, kernel }
    }

    /// The input frames (first, one past the last) output frames `m` to `m + n` are made of.
    pub fn span(&self, m: i64, n: i64) -> (i64, i64) {
        if self.rate == SAMPLE_RATE {
            return (m, m + n);
        }
        let at = |m: i64| (m * self.rate as i64).div_euclid(SAMPLE_RATE as i64);
        (at(m) + 1 - self.half as i64, at(m + n - 1) + 1 + self.half as i64)
    }

    /// Output frames from `m` on into `out` (stereo), from `src`: stereo input frames, the first one being number
    /// `first`. What `src` does not hold counts as silence.
    pub fn run(&self, src: &[f32], first: i64, m: i64, out: &mut [f32]) {
        let have = (src.len() / 2) as i64;
        let frame = |k: i64| {
            let k = k - first;
            if (0..have).contains(&k) {
                [src[k as usize * 2], src[k as usize * 2 + 1]]
            } else {
                [0.0; 2]
            }
        };
        let taps = 2 * self.half;
        for (j, o) in out.chunks_exact_mut(2).enumerate() {
            let at = m + j as i64;
            if self.rate == SAMPLE_RATE {
                o.copy_from_slice(&frame(at));
                continue;
            }
            let pos = at * self.rate as i64;
            let (k, rest) = (pos.div_euclid(SAMPLE_RATE as i64), pos.rem_euclid(SAMPLE_RATE as i64));
            let phase = rest as f32 * PHASES as f32 / SAMPLE_RATE as f32;
            let (p, f) = (phase as usize, phase.fract());
            let (a, b) = (&self.kernel[p * taps..][..taps], &self.kernel[(p + 1).min(PHASES) * taps..][..taps]);
            let from = k + 1 - self.half as i64 - first;
            let (mut l, mut r) = (0f32, 0f32);
            if from >= 0 && from + taps as i64 <= have {
                // the usual case: every tap is there
                let s = &src[from as usize * 2..][..taps * 2];
                for i in 0..taps {
                    let c = a[i] + (b[i] - a[i]) * f;
                    l += s[2 * i] * c;
                    r += s[2 * i + 1] * c;
                }
            } else {
                for i in 0..taps {
                    let c = a[i] + (b[i] - a[i]) * f;
                    let s = frame(from + first + i as i64);
                    l += s[0] * c;
                    r += s[1] * c;
                }
            }
            (o[0], o[1]) = (l, r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, rate: u32, n: usize) -> Vec<f32> {
        let v = |i: usize| (std::f64::consts::TAU * hz * i as f64 / rate as f64).sin() as f32 * 0.5;
        (0..n).flat_map(|i| [v(i), -v(i)]).collect()
    }

    /// A tone stays that tone, in phase and level, from rates below and above; what 48 kHz cannot carry is gone
    /// instead of folded back.
    #[test]
    fn tones_come_through_in_phase_and_level() {
        for (rate, hz, tol) in
            [(44100, 1000.0, 0.002), (44100, 17000.0, 0.02), (22050, 5000.0, 0.005), (96000, 1000.0, 0.002), (96000, 15000.0, 0.02)]
        {
            let src = tone(hz, rate, rate as usize / 2);
            let r = Resampler::new(rate);
            let mut out = vec![0f32; 9600];
            r.run(&src, 0, 4800, &mut out);
            let want = tone(hz, 48000, 9600);
            let err = out.iter().zip(&want[9600..]).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(err < tol, "{rate} Hz, {hz} Hz tone: off by up to {err}");
        }
        let r = Resampler::new(96000);
        let mut out = vec![0f32; 9600];
        r.run(&tone(33000.0, 96000, 48000), 0, 4800, &mut out);
        assert!(out.iter().all(|v| v.abs() < 0.01), "33 kHz folds back");
    }

    #[test]
    fn any_block_gives_the_same_samples() {
        let src = tone(3000.0, 44100, 20000);
        let r = Resampler::new(44100);
        let mut whole = vec![0f32; 8000];
        r.run(&src, 0, 1000, &mut whole);
        // in blocks, and from only the input each block says it needs
        for (at, n) in [(0i64, 512i64), (512, 1024), (3000, 1000)] {
            let (a, b) = r.span(1000 + at, n);
            let mut part = vec![0f32; n as usize * 2];
            r.run(&src[a as usize * 2..b as usize * 2], a, 1000 + at, &mut part);
            assert_eq!(part, whole[at as usize * 2..][..n as usize * 2]);
        }
        let mut same = vec![0f32; 4];
        Resampler::new(48000).run(&[1.0, 2.0, 3.0, 4.0], 10, 11, &mut same);
        assert_eq!(same, [3.0, 4.0, 0.0, 0.0]);
    }
}
