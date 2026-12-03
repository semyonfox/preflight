//! EBU R128 / ITU-R BS.1770-4 loudness and true peak, via the `ebur128`
//! crate (a port of libebur128)

use std::sync::Arc;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::{self, JoinHandle};

use ebur128::{Channel, EbuR128, Mode};
use serde::Serialize;

use crate::layout::ChannelRole;
use crate::types::Seconds;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct LoudnessPoint {
    pub t: Seconds,
    /// short-term (3 s) loudness; None when under the absolute gate
    pub lufs: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoudnessResult {
    /// integrated loudness; None when the whole file sat under the −70 LUFS
    /// absolute gate (silence)
    pub integrated_lufs: Option<f64>,
    /// loudness range, LU; None when there was nothing to range over
    pub range_lu: Option<f64>,
    /// highest true peak across channels, dBTP (oversampled per BS.1770);
    /// −inf for digital silence
    pub true_peak_dbtp: f64,
    pub true_peak_per_channel_dbtp: Vec<f64>,
    /// highest raw sample across channels, dBFS
    pub sample_peak_dbfs: f64,
    /// short-term loudness sampled once a second, for the report timeline
    pub short_term: Vec<LoudnessPoint>,
}

/// contract:
/// - new(): EbuR128 configured with I, LRA, SAMPLE_PEAK and S modes;
///   for_level(): I and SAMPLE_PEAK only, for the fix's measuring rounds,
///   which never read the range or the timeline. channels mapped from
///   roles: Left/Right/Center/LeftSurround/RightSurround to their ebur128
///   channels, Mono to Center (BS.1770 weights a lone channel like centre),
///   LeftBack/RightBack to the surround channels, Lfe and Other to Unused
///   so they're excluded from the measurement
/// - true peak is over half the work, so it runs on a thread of its own:
///   a second EbuR128 in TRUE_PEAK mode, fed the same chunks, with every
///   channel mapped Unused so it skips the loudness filter. one thread for
///   all channels: the crate's oversampler handles a 5.1 frame at once, and
///   splitting the channels over three threads measured slower (2.3 s
///   against 2.9 s for 10 minutes of 5.1)
/// - feed() hands the interleaved chunk straight to add_frames_f32 and, each
///   time another whole second of audio has gone in, records a
///   LoudnessPoint from loudness_shortterm. the crate fills its 3 s window
///   with silence to start with rather than saying it isn't full, so the
///   points at 1 s and 2 s are None
/// - finish(): integrated/range become None when the crate reports −inf
///   (nothing above the gate) or errors; peaks convert from linear with
///   20·log10, giving −inf for 0
/// - unit tests must cover: a 1 kHz sine at −23 dBFS peak in both channels
///   of a stereo pair measures −23.0 LUFS ± 0.1 (EBU Tech 3341 test case 1;
///   the same sine in one channel only reads −26.0), true peak within
///   0.1 dB of −23 dBTP; digital silence gives None/−inf; LFE channel
///   content does not change the integrated value of a 5.1 layout versus
///   the same fronts alone
pub struct LoudnessMeter {
    // None when the crate refused the configuration (no channels, a sample
    // rate it can't filter); finish() then reports silence
    meter: Option<EbuR128>,
    peaks: Option<PeakWorker>,
    channels: usize,
    sample_rate: u32,
    frames_fed: u64,
    timeline: bool,
    short_term: Vec<LoudnessPoint>,
}

/// chunks queued for the true-peak thread before feed() waits
const PEAK_QUEUE: usize = 8;

/// the true-peak thread: takes chunks, gives back each channel's true
/// peak, linear
struct PeakWorker {
    tx: SyncSender<Arc<[f32]>>,
    handle: JoinHandle<Vec<f64>>,
}

impl PeakWorker {
    fn spawn(channels: usize, sample_rate: u32) -> Option<Self> {
        let n = u32::try_from(channels).ok()?;
        let mut tp = EbuR128::new(n, sample_rate, Mode::TRUE_PEAK).ok()?;
        tp.set_channel_map(&vec![Channel::Unused; channels]).ok()?;
        let (tx, rx) = sync_channel::<Arc<[f32]>>(PEAK_QUEUE);
        let handle = thread::spawn(move || {
            for chunk in rx {
                if tp.add_frames_f32(&chunk).is_err() {
                    break;
                }
            }
            (0..n).map(|c| tp.true_peak(c).unwrap_or(0.0)).collect()
        });
        Some(Self { tx, handle })
    }
}

/// BS.1770 absolute gate, applied to the short-term timeline too so a quiet
/// passage reads as a gap rather than −90 LUFS
const ABSOLUTE_GATE_LUFS: f64 = -70.0;
/// the short-term window
const SHORT_TERM_SECONDS: u64 = 3;

fn ebur_channel(role: ChannelRole) -> Channel {
    match role {
        ChannelRole::Left => Channel::Left,
        ChannelRole::Right => Channel::Right,
        ChannelRole::Center | ChannelRole::Mono => Channel::Center,
        ChannelRole::LeftSurround | ChannelRole::LeftBack => Channel::LeftSurround,
        ChannelRole::RightSurround | ChannelRole::RightBack => Channel::RightSurround,
        ChannelRole::Lfe | ChannelRole::Other => Channel::Unused,
    }
}

fn to_db(linear: f64) -> f64 {
    if linear > 0.0 {
        20.0 * linear.log10()
    } else {
        f64::NEG_INFINITY
    }
}

/// −inf, NaN and errors all mean there was nothing above the gate to report
fn gated(value: Result<f64, ebur128::Error>) -> Option<f64> {
    value.ok().filter(|v| v.is_finite())
}

impl LoudnessMeter {
    /// everything a check reports
    pub fn new(roles: &[ChannelRole], sample_rate: u32) -> Self {
        Self::with(roles, sample_rate, Mode::I | Mode::LRA | Mode::S, true)
    }

    /// integrated loudness and peaks only
    pub fn for_level(roles: &[ChannelRole], sample_rate: u32) -> Self {
        Self::with(roles, sample_rate, Mode::I, false)
    }

    fn with(roles: &[ChannelRole], sample_rate: u32, mode: Mode, timeline: bool) -> Self {
        let mode = mode | Mode::SAMPLE_PEAK;
        let meter = u32::try_from(roles.len())
            .ok()
            .and_then(|n| EbuR128::new(n, sample_rate, mode).ok())
            .and_then(|mut m| {
                let map: Vec<Channel> = roles.iter().copied().map(ebur_channel).collect();
                m.set_channel_map(&map).ok()?;
                Some(m)
            });
        let peaks = meter
            .as_ref()
            .and_then(|_| PeakWorker::spawn(roles.len(), sample_rate));
        Self {
            meter,
            peaks,
            channels: roles.len(),
            sample_rate,
            frames_fed: 0,
            timeline,
            short_term: Vec::new(),
        }
    }

    pub fn feed(&mut self, chunk: Arc<[f32]>) {
        let Some(meter) = self.meter.as_mut() else {
            return;
        };
        if let Some(p) = &self.peaks {
            // the thread only hangs up by panicking, which finish passes on
            let _ = p.tx.send(chunk.clone());
        }
        let rate = u64::from(self.sample_rate);
        let mut rest: &[f32] = &chunk;
        // split the chunk at each whole-second boundary so the timeline point
        // reads the window ending exactly on the second, not up to a chunk late
        while !rest.is_empty() {
            let to_boundary = rate - self.frames_fed % rate;
            let frames_left = (rest.len() / self.channels) as u64;
            let take = to_boundary.min(frames_left);
            if take == 0 {
                // a trailing partial frame; the decoder never sends one
                break;
            }
            let (now, next) = rest.split_at(take as usize * self.channels);
            if meter.add_frames_f32(now).is_err() {
                return;
            }
            self.frames_fed += take;
            rest = next;
            if self.timeline && self.frames_fed.is_multiple_of(rate) {
                let full = self.frames_fed >= SHORT_TERM_SECONDS * rate;
                let lufs =
                    gated(meter.loudness_shortterm()).filter(|l| full && *l >= ABSOLUTE_GATE_LUFS);
                self.short_term.push(LoudnessPoint {
                    t: (self.frames_fed / rate) as Seconds,
                    lufs,
                });
            }
        }
    }

    pub fn finish(self) -> LoudnessResult {
        let oversampled = self.peaks.map(|p| {
            drop(p.tx);
            p.handle
                .join()
                .unwrap_or_else(|e| std::panic::resume_unwind(e))
        });
        let Some(meter) = self.meter else {
            return LoudnessResult {
                integrated_lufs: None,
                range_lu: None,
                true_peak_dbtp: f64::NEG_INFINITY,
                true_peak_per_channel_dbtp: vec![f64::NEG_INFINITY; self.channels],
                sample_peak_dbfs: f64::NEG_INFINITY,
                short_term: self.short_term,
            };
        };
        let integrated_lufs = gated(meter.loudness_global());
        // the crate reports 0 LU for silence; with nothing above the gate
        // there is no range to speak of
        let range_lu = integrated_lufs.and(gated(meter.loudness_range()));
        let per_channel = |peak: fn(&EbuR128, u32) -> Result<f64, ebur128::Error>| {
            (0..meter.channels())
                .map(|ch| to_db(peak(&meter, ch).unwrap_or(0.0)))
                .collect::<Vec<f64>>()
        };
        let sample_peaks = per_channel(EbuR128::sample_peak);
        let true_peak_per_channel_dbtp: Vec<f64> = match oversampled {
            Some(tp) => tp.into_iter().map(to_db).collect(),
            None => sample_peaks.clone(),
        };
        let max = |v: &[f64]| v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        LoudnessResult {
            integrated_lufs,
            range_lu,
            true_peak_dbtp: max(&true_peak_per_channel_dbtp),
            sample_peak_dbfs: max(&sample_peaks),
            true_peak_per_channel_dbtp,
            short_term: self.short_term,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ChannelRole::*;

    const RATE: u32 = 48_000;

    /// `secs` of a 1 kHz sine at `peak_dbfs`, written into the channels whose
    /// flag is set, interleaved
    fn tone(peak_dbfs: f64, secs: f64, active: &[bool]) -> Vec<f32> {
        let amp = 10f64.powf(peak_dbfs / 20.0);
        let frames = (secs * f64::from(RATE)) as usize;
        let mut out = Vec::with_capacity(frames * active.len());
        for i in 0..frames {
            let s = amp * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / f64::from(RATE)).sin();
            for &on in active {
                out.push(if on { s as f32 } else { 0.0 });
            }
        }
        out
    }

    /// feeds in decoder-sized chunks so the second-boundary splitting runs
    fn measure(roles: &[ChannelRole], samples: &[f32]) -> LoudnessResult {
        let mut m = LoudnessMeter::new(roles, RATE);
        for chunk in samples.chunks(4096 * roles.len()) {
            m.feed(Arc::from(chunk));
        }
        m.finish()
    }

    fn integrated(r: &LoudnessResult) -> f64 {
        r.integrated_lufs.unwrap_or(f64::NAN)
    }

    #[test]
    fn tech_3341_case_1_stereo_sine_reads_minus_23() {
        let r = measure(&[Left, Right], &tone(-23.0, 20.0, &[true, true]));
        assert!(
            (integrated(&r) + 23.0).abs() < 0.1,
            "{:?}",
            r.integrated_lufs
        );
        assert!(
            (r.true_peak_dbtp + 23.0).abs() < 0.1,
            "{}",
            r.true_peak_dbtp
        );
        assert!(
            (r.sample_peak_dbfs + 23.0).abs() < 0.1,
            "{}",
            r.sample_peak_dbfs
        );
        assert_eq!(r.true_peak_per_channel_dbtp.len(), 2);
        // a steady tone has no loudness range
        assert!(
            r.range_lu.is_some_and(|lra| lra.abs() < 0.1),
            "{:?}",
            r.range_lu
        );
    }

    #[test]
    fn sine_in_one_channel_reads_minus_26() {
        let r = measure(&[Left, Right], &tone(-23.0, 20.0, &[true, false]));
        assert!(
            (integrated(&r) + 26.0).abs() < 0.1,
            "{:?}",
            r.integrated_lufs
        );
        assert!((r.true_peak_per_channel_dbtp[0] + 23.0).abs() < 0.1);
        assert_eq!(r.true_peak_per_channel_dbtp[1], f64::NEG_INFINITY);
    }

    #[test]
    fn mono_is_weighted_like_centre() {
        let r = measure(&[Mono], &tone(-23.0, 10.0, &[true]));
        assert!(
            (integrated(&r) + 26.0).abs() < 0.1,
            "{:?}",
            r.integrated_lufs
        );
    }

    #[test]
    fn digital_silence_is_none_and_minus_inf() {
        let r = measure(&[Left, Right], &vec![0.0; RATE as usize * 2 * 5]);
        assert_eq!(r.integrated_lufs, None);
        assert_eq!(r.range_lu, None);
        assert_eq!(r.true_peak_dbtp, f64::NEG_INFINITY);
        assert_eq!(r.sample_peak_dbfs, f64::NEG_INFINITY);
        assert!(
            r.true_peak_per_channel_dbtp
                .iter()
                .all(|p| *p == f64::NEG_INFINITY)
        );
        assert_eq!(r.short_term.len(), 5);
        assert!(r.short_term.iter().all(|p| p.lufs.is_none()));
    }

    #[test]
    fn lfe_is_excluded_from_integrated() {
        let roles = [Left, Right, Center, Lfe, LeftSurround, RightSurround];
        let fronts = measure(
            &roles,
            &tone(-23.0, 10.0, &[true, true, false, false, false, false]),
        );
        let with_lfe = measure(
            &roles,
            &tone(-23.0, 10.0, &[true, true, false, true, false, false]),
        );
        assert!((integrated(&fronts) + 23.0).abs() < 0.1);
        assert!((integrated(&fronts) - integrated(&with_lfe)).abs() < 1e-9);
        // its peak still counts though
        assert!((with_lfe.true_peak_per_channel_dbtp[3] + 23.0).abs() < 0.1);
    }

    #[test]
    fn back_channels_count_as_surrounds() {
        let quad = [Left, Right, LeftBack, RightBack];
        let surround = [Left, Right, LeftSurround, RightSurround];
        let samples = tone(-23.0, 10.0, &[false, false, true, true]);
        let a = integrated(&measure(&quad, &samples));
        let b = integrated(&measure(&surround, &samples));
        assert!(a.is_finite());
        assert!((a - b).abs() < 1e-9);
    }

    #[test]
    fn short_term_once_per_second_regardless_of_chunking() {
        let samples = tone(-23.0, 6.5, &[true, true]);
        let chunked = measure(&[Left, Right], &samples);
        let mut whole = LoudnessMeter::new(&[Left, Right], RATE);
        whole.feed(Arc::from(samples.as_slice()));
        let whole = whole.finish();

        let times: Vec<f64> = chunked.short_term.iter().map(|p| p.t).collect();
        assert_eq!(times, vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        for (a, b) in chunked.short_term.iter().zip(&whole.short_term) {
            assert_eq!(a.t, b.t);
            assert_eq!(a.lufs, b.lufs);
        }
        // the window isn't full for the first two seconds, then it reads
        // the tone's loudness
        assert_eq!(chunked.short_term[0].lufs, None);
        assert_eq!(chunked.short_term[1].lufs, None);
        let full = chunked.short_term[2].lufs.unwrap_or(f64::NAN);
        assert!((full + 23.0).abs() < 0.1, "{full}");
    }

    #[test]
    fn unusable_config_reports_silence_instead_of_panicking() {
        let mut m = LoudnessMeter::new(&[], RATE);
        m.feed(Arc::from([0.5f32; 16].as_slice()));
        let r = m.finish();
        assert_eq!(r.integrated_lufs, None);
        assert_eq!(r.true_peak_dbtp, f64::NEG_INFINITY);
        assert!(r.true_peak_per_channel_dbtp.is_empty());

        let r = LoudnessMeter::new(&[Left, Right], 0).finish();
        assert_eq!(r.true_peak_per_channel_dbtp.len(), 2);
    }

    #[test]
    fn the_level_meter_agrees_with_the_full_one() {
        let samples = tone(-18.0, 8.0, &[true, true]);
        let full = measure(&[Left, Right], &samples);
        let mut m = LoudnessMeter::for_level(&[Left, Right], RATE);
        for chunk in samples.chunks(4096 * 2) {
            m.feed(Arc::from(chunk));
        }
        let level = m.finish();
        // the same sums, chunked differently
        let (a, b) = (integrated(&level), integrated(&full));
        assert!((a - b).abs() < 1e-9, "{a} {b}");
        assert_eq!(level.true_peak_dbtp, full.true_peak_dbtp);
        assert!(level.short_term.is_empty());
    }

    #[test]
    fn true_peak_catches_an_intersample_peak() {
        // a sine at a quarter of the rate, sampled 45° off its peaks: every
        // sample is at 0.707 of the real peak, 3 dB under it
        let samples: Vec<f32> = (0..RATE as usize)
            .flat_map(|i| {
                let s = (std::f64::consts::FRAC_PI_2 * i as f64 + std::f64::consts::FRAC_PI_4)
                    .sin()
                    * 0.5;
                [s as f32, s as f32]
            })
            .collect();
        let r = measure(&[Left, Right], &samples);
        assert!(
            (r.sample_peak_dbfs - (-9.03)).abs() < 0.1,
            "{}",
            r.sample_peak_dbfs
        );
        assert!(
            r.true_peak_dbtp > r.sample_peak_dbfs + 2.5,
            "{}",
            r.true_peak_dbtp
        );
    }

    #[test]
    fn each_channel_keeps_its_own_true_peak() {
        // a different level in each of six channels, so a mix-up between
        // the pairs would show
        let levels = [-20.0, -14.0, -9.0, -30.0, -6.0, -24.0];
        let frames = RATE as usize * 2;
        let mut samples = Vec::with_capacity(frames * 6);
        for i in 0..frames {
            for db in levels {
                let amp = 10f64.powf(db / 20.0);
                samples.push(
                    (amp * (2.0 * std::f64::consts::PI * 997.0 * i as f64 / f64::from(RATE)).sin())
                        as f32,
                );
            }
        }
        let r = measure(
            &[Left, Right, Center, Lfe, LeftSurround, RightSurround],
            &samples,
        );
        for (got, want) in r.true_peak_per_channel_dbtp.iter().zip(levels) {
            assert!(
                (got - want).abs() < 0.2,
                "{:?}",
                r.true_peak_per_channel_dbtp
            );
        }
    }
}
