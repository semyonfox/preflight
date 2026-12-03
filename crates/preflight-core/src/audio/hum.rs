//! mains hum: a steady narrow peak at 50 or 60 Hz with its harmonics, the
//! buzz a location recording picks up from lights and cables. a bass note can
//! sit on 50 Hz for a moment; hum sits there for most of the film

use std::f64::consts::PI;

use serde::Serialize;

/// everything above this goes before decimating, hum lives below 200 Hz
const LOWPASS_HZ: f64 = 400.0;
/// analysis rate after decimation
const TARGET_RATE: f64 = 3000.0;
/// window length; 0.5 s gives 2 Hz resolution, finer than mains drift
const WINDOW_SECONDS: f64 = 0.5;
/// mains frequencies and the harmonics we look at
const MAINS: [f64; 2] = [50.0, 60.0];
const HARMONICS: usize = 3;
/// neighbouring bins either side of each harmonic, for the local floor
const SIDE_HZ: f64 = 7.0;
/// the fundamental must stand this far above its neighbours (power ratio)
const PEAK_DB: f64 = 10.0;
/// and at least one more harmonic this far
const HARMONIC_DB: f64 = 6.0;
/// windows quieter than this say nothing
const QUIET_DBFS: f64 = -70.0;
/// hum this far below full scale is inaudible under anything
const HUM_FLOOR_DBFS: f64 = -85.0;

#[derive(Debug, Clone, Serialize)]
pub struct HumResult {
    /// 50 or 60 when either shows up in at least one window
    pub mains_hz: Option<u32>,
    /// share of the film's windows where that hum stood out; quiet ones
    /// count as film without hum
    pub presence: f64,
    /// median peak-over-neighbours of the fundamental in those windows, dB
    pub strength_db: f64,
    /// level of the fundamental, dBFS (median over those windows)
    pub level_dbfs: f64,
}

/// contract:
/// - mixes all channels to mono, low-passes at 400 Hz (two biquads) and
///   keeps every Nth sample to land near 3 kHz
/// - per 0.5 s Hann-weighted window, Goertzel power at h·f0 (h = 1..3) and at
///   h·f0 ± 7 Hz for f0 = 50 and 60; a window has hum when the fundamental
///   is ≥ 10 dB over its neighbours, ≥ −85 dBFS, and one more harmonic is
///   ≥ 6 dB over its own
/// - windows under −70 dBFS RMS can't show hum but still count towards
///   presence, which is a share of the film
/// - the mains frequency reported is the one present in more windows
/// - unit tests: noise alone → presence ≈ 0; noise plus 50 Hz hum with
///   harmonics at −40 dBFS → mains 50, presence > 0.9; the same at 60;
///   notes that move around (including one on 49 Hz) → presence < 0.3;
///   chunked feeding gives the same answer as one feed
pub struct HumDetector {
    channels: usize,
    step: usize,
    rate: f64,
    lp: [Biquad; 2],
    phase: usize,
    window: Vec<f64>,
    hann: Vec<f64>,
    pending: f64,
    pending_n: usize,
    windows: u32,
    hits: [u32; 2],
    strength: [Vec<f64>; 2],
    level: [Vec<f64>; 2],
}

impl HumDetector {
    pub fn new(channels: usize, sample_rate: u32) -> Self {
        let fs = f64::from(sample_rate.max(1));
        let step = (fs / TARGET_RATE).floor().max(1.0) as usize;
        let rate = fs / step as f64;
        let n = (WINDOW_SECONDS * rate).round().max(16.0) as usize;
        let hann = (0..n)
            .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / (n - 1) as f64).cos())
            .collect();
        Self {
            channels,
            step,
            rate,
            lp: [
                Biquad::lowpass(LOWPASS_HZ, fs),
                Biquad::lowpass(LOWPASS_HZ, fs),
            ],
            phase: 0,
            window: Vec::with_capacity(n),
            hann,
            pending: 0.0,
            pending_n: 0,
            windows: 0,
            hits: [0; 2],
            strength: [Vec::new(), Vec::new()],
            level: [Vec::new(), Vec::new()],
        }
    }

    pub fn feed(&mut self, interleaved: &[f32]) {
        if self.channels == 0 {
            return;
        }
        let inv = 1.0 / self.channels as f64;
        for &x in interleaved {
            self.pending += f64::from(x);
            self.pending_n += 1;
            if self.pending_n < self.channels {
                continue;
            }
            let mono = self.pending * inv;
            self.pending = 0.0;
            self.pending_n = 0;
            let first = self.lp[0].run(mono);
            let y = self.lp[1].run(first);
            self.phase += 1;
            if self.phase == self.step {
                self.phase = 0;
                self.window.push(y);
                if self.window.len() == self.hann.len() {
                    self.close_window();
                    self.window.clear();
                }
            }
        }
    }

    pub fn finish(self) -> HumResult {
        let best = if self.hits[1] > self.hits[0] { 1 } else { 0 };
        let hits = self.hits[best];
        let presence = if self.windows == 0 {
            0.0
        } else {
            f64::from(hits) / f64::from(self.windows)
        };
        HumResult {
            mains_hz: (hits > 0).then_some(MAINS[best] as u32),
            presence,
            strength_db: median(&self.strength[best]).unwrap_or(0.0),
            level_dbfs: median(&self.level[best]).unwrap_or(f64::NEG_INFINITY),
        }
    }

    fn close_window(&mut self) {
        let n = self.window.len() as f64;
        let rms = (self.window.iter().map(|v| v * v).sum::<f64>() / n).sqrt();
        self.windows += 1;
        if db(rms * rms) < QUIET_DBFS {
            return;
        }
        for (i, f0) in MAINS.iter().enumerate() {
            let mut ratios = [0.0; HARMONICS];
            let mut fundamental = 0.0;
            for (h, ratio) in ratios.iter_mut().enumerate() {
                let f = f0 * (h + 1) as f64;
                let peak = self.power(f);
                let floor = (self.power(f - SIDE_HZ) + self.power(f + SIDE_HZ)) / 2.0;
                *ratio = db(peak / floor.max(1e-30));
                if h == 0 {
                    fundamental = peak;
                }
            }
            let level = db(fundamental);
            let harmonic = ratios[1..].iter().any(|r| *r >= HARMONIC_DB);
            if ratios[0] >= PEAK_DB && harmonic && level >= HUM_FLOOR_DBFS {
                self.hits[i] += 1;
                self.strength[i].push(ratios[0]);
                self.level[i].push(level);
            }
        }
    }

    /// Goertzel power at `f`, scaled so a full-scale sine reads 0 dB
    fn power(&self, f: f64) -> f64 {
        let w = 2.0 * PI * f / self.rate;
        let coeff = 2.0 * w.cos();
        let (mut s1, mut s2) = (0.0, 0.0);
        for (x, h) in self.window.iter().zip(&self.hann) {
            let s = x * h + coeff * s1 - s2;
            s2 = s1;
            s1 = s;
        }
        let p = s1 * s1 + s2 * s2 - coeff * s1 * s2;
        // a sine of amplitude A lands in its bin at A·Σw/2 = A·N/4 under a
        // Hann window, so this reads A²: dB of it is the peak level in dBFS
        let n = self.hann.len() as f64;
        16.0 * p / (n * n)
    }
}

fn db(power: f64) -> f64 {
    if power > 0.0 {
        10.0 * power.log10()
    } else {
        -300.0
    }
}

fn median(v: &[f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    Some(s[s.len() / 2])
}

/// RBJ cookbook low-pass, Q = 1/√2
#[derive(Debug, Clone, Copy)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn lowpass(f: f64, fs: f64) -> Self {
        let w = 2.0 * PI * (f / fs).min(0.49);
        let alpha = w.sin() / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        let cos = w.cos();
        let a0 = 1.0 + alpha;
        Self {
            b0: (1.0 - cos) / 2.0 / a0,
            b1: (1.0 - cos) / a0,
            b2: (1.0 - cos) / 2.0 / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn run(&mut self, x: f64) -> f64 {
        // transposed direct form II
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FS: u32 = 48_000;

    /// xorshift noise in -1..1
    struct Noise(u64);
    impl Noise {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
        }
    }

    fn amp(dbfs: f64) -> f64 {
        10f64.powf(dbfs / 20.0)
    }

    /// stereo noise at -30 dBFS-ish plus whatever `extra(t)` adds
    fn signal(seconds: f64, extra: impl Fn(f64) -> f64) -> Vec<f32> {
        let mut n = Noise(0x9E37_79B9_7F4A_7C15);
        let frames = (seconds * f64::from(FS)) as usize;
        let mut out = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let t = i as f64 / f64::from(FS);
            let s = n.next() * amp(-30.0) + extra(t);
            out.push(s as f32);
            out.push(s as f32);
        }
        out
    }

    fn hum(f0: f64, level: f64) -> impl Fn(f64) -> f64 {
        move |t| {
            let a = amp(level);
            a * (2.0 * PI * f0 * t).sin()
                + a * 0.5 * (2.0 * PI * 2.0 * f0 * t).sin()
                + a * 0.3 * (2.0 * PI * 3.0 * f0 * t).sin()
        }
    }

    fn run(x: &[f32]) -> HumResult {
        let mut d = HumDetector::new(2, FS);
        d.feed(x);
        d.finish()
    }

    #[test]
    fn noise_alone_has_no_hum() {
        let r = run(&signal(10.0, |_| 0.0));
        assert!(r.presence < 0.05, "{r:?}");
    }

    #[test]
    fn fifty_hz_hum_under_noise_is_found() {
        let r = run(&signal(10.0, hum(50.0, -40.0)));
        assert_eq!(r.mains_hz, Some(50), "{r:?}");
        assert!(r.presence > 0.9, "{r:?}");
        assert!(r.strength_db > 15.0, "{r:?}");
        assert!((r.level_dbfs + 40.0).abs() < 4.0, "{r:?}");
    }

    #[test]
    fn sixty_hz_hum_is_told_apart() {
        let r = run(&signal(10.0, hum(60.0, -40.0)));
        assert_eq!(r.mains_hz, Some(60), "{r:?}");
        assert!(r.presence > 0.9, "{r:?}");
    }

    #[test]
    fn moving_bass_notes_are_not_hum() {
        // a bass line: a new note every half second, one of them on 49 Hz
        let notes = [41.2, 49.0, 55.0, 61.7, 65.4, 73.4, 82.4, 98.0];
        let r = run(&signal(16.0, move |t| {
            let f = notes[((t / 0.5) as usize) % notes.len()];
            amp(-20.0) * (2.0 * PI * f * t).sin() + amp(-26.0) * (2.0 * PI * 2.0 * f * t).sin()
        }));
        assert!(r.presence < 0.3, "{r:?}");
    }

    #[test]
    fn chunking_does_not_change_the_answer() {
        let x = signal(6.0, hum(50.0, -45.0));
        let whole = run(&x);
        let mut d = HumDetector::new(2, FS);
        for c in x.chunks(4096 * 2 + 3) {
            d.feed(c);
        }
        let parts = d.finish();
        assert_eq!(whole.mains_hz, parts.mains_hz);
        assert!((whole.presence - parts.presence).abs() < 1e-9);
    }

    #[test]
    fn silence_and_no_channels_are_safe() {
        let r = run(&vec![0.0; 48_000 * 2]);
        assert_eq!(r.mains_hz, None);
        assert_eq!(r.presence, 0.0);
        let mut d = HumDetector::new(0, FS);
        d.feed(&[0.1, 0.2]);
        assert_eq!(d.finish().mains_hz, None);
    }

    #[test]
    fn hum_in_one_scene_is_a_share_of_the_film() {
        // 4 s of humming scene, then 16 s of silence
        let mut x = signal(4.0, hum(50.0, -40.0));
        x.extend(std::iter::repeat_n(0.0, x.len() * 4));
        let r = run(&x);
        assert_eq!(r.mains_hz, Some(50));
        assert!(r.presence > 0.15 && r.presence < 0.25, "{r:?}");
    }
}
