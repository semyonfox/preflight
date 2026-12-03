//! clipped samples: flat tops at full scale, and flat tops below full scale
//! left behind when something clipped at record and was turned down later

use serde::Serialize;

use crate::types::TimeRange;

/// |x| at or above this counts as pinned at full scale
const FULL_SCALE: f32 = 0.999;
/// shortest same-sign full-scale run that counts as a clip
const FULL_SCALE_MIN_RUN: u64 = 3;
/// flat tops quieter than −12 dBFS are left alone
const FLAT_MIN_LEVEL: f32 = 0.25;
/// largest step between neighbours that still counts as flat
const FLAT_MAX_STEP: f32 = 1e-5;
/// shortest flat run at 48 kHz, scaled with the sample rate
const FLAT_MIN_RUN_AT_48K: f64 = 6.0;
/// floor for very low sample rates so a pair of equal samples never counts
const FLAT_MIN_RUN_FLOOR: u64 = 3;
/// runs within this of each other share a level
const FLAT_LEVEL_TOLERANCE: f64 = 1e-4;
/// runs needed at one level before it reads as upstream clipping
const FLAT_MIN_REPEATS: usize = 3;
/// the steps into and out of a flat run must be at least this: clipping
/// leaves a corner, the slow top of a low tone (or its 16-bit steps) doesn't
const FLAT_CORNER_STEP: f32 = 1e-4;
/// a lossy codec ripples a clipped top by a few ten-thousandths and lands a
/// full-scale clip around −0.5 dBFS, so its flat test is looser: steps up
/// to this, the run staying within LOSSY_BAND of where it started
const LOSSY_MAX_STEP: f32 = 2e-3;
const LOSSY_BAND: f32 = 0.01;
/// twice the step that still counts as flat, so a smooth curve can't step
/// from one to the other
const LOSSY_CORNER_STEP: f32 = 4e-3;
const LOSSY_MIN_RUN_AT_48K: f64 = 12.0;
const LOSSY_LEVEL_TOLERANCE: f64 = 5e-3;
/// a lossy plateau at or above −1 dBFS was a full-scale clip before the
/// encode
const LOSSY_FULL_SCALE: f64 = 0.89;
/// runs closer than this merge into one region
const MERGE_GAP_SECONDS: f64 = 0.05;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClipKind {
    /// consecutive samples pinned at digital full scale
    FullScale,
    /// consecutive identical samples well below full scale, at a level that
    /// repeats across the file: clipped upstream, then attenuated
    FlatTop,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClipRegion {
    pub range: TimeRange,
    pub channel: usize,
    pub kind: ClipKind,
    /// samples inside clip runs within this region
    pub samples: u32,
    /// level the waveform flattened at, dBFS (≈0 for full scale)
    pub level_dbfs: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClippingResult {
    /// merged and sorted by start
    pub regions: Vec<ClipRegion>,
    /// samples inside clip runs, all channels
    pub clipped_samples: u64,
}

/// a finished run, in frames
#[derive(Debug, Clone, Copy)]
struct Run {
    start: u64,
    len: u64,
    /// mean |x| over the run
    level: f64,
}

/// a run being built; len 0 means idle
#[derive(Debug, Default)]
struct Tracker {
    start: u64,
    len: u64,
    sum: f64,
    first: f32,
    last: f32,
    /// the step from the sample before the run into it
    entry: f32,
}

impl Tracker {
    fn begin(&mut self, frame: u64, x: f32, entry: f32) {
        *self = Tracker {
            start: frame,
            len: 1,
            sum: f64::from(x.abs()),
            first: x,
            last: x,
            entry,
        };
    }

    fn extend(&mut self, x: f32) {
        self.len += 1;
        self.sum += f64::from(x.abs());
        self.last = x;
    }

    /// ends a flat run, keeping it when it's long enough and has a corner
    /// at each end. `exit` is the step out of it
    fn close_flat(&mut self, rule: &FlatRule, exit: f32, out: &mut Vec<Run>) {
        if self.entry < rule.corner || exit < rule.corner {
            self.len = 0;
            return;
        }
        self.close(rule.min_run, out);
    }

    /// ends the run, keeping it when it is long enough
    fn close(&mut self, min_len: u64, out: &mut Vec<Run>) {
        if self.len >= min_len {
            out.push(Run {
                start: self.start,
                len: self.len,
                level: self.sum / self.len as f64,
            });
        }
        self.len = 0;
    }
}

#[derive(Debug, Default)]
struct ChannelState {
    full: Tracker,
    flat: Tracker,
    full_runs: Vec<Run>,
    flat_runs: Vec<Run>,
    prev: f32,
}

/// what counts as flat, exact for lossless sound and looser for lossy
#[derive(Debug, Clone, Copy)]
struct FlatRule {
    min_run: u64,
    max_step: f32,
    band: f32,
    corner: f32,
    level_tolerance: f64,
    lossy: bool,
}

impl FlatRule {
    fn new(sample_rate: u32, lossy: bool) -> Self {
        let at_48k = if lossy {
            LOSSY_MIN_RUN_AT_48K
        } else {
            FLAT_MIN_RUN_AT_48K
        };
        let scaled = (at_48k * f64::from(sample_rate) / 48_000.0).ceil() as u64;
        let min_run = scaled.max(FLAT_MIN_RUN_FLOOR);
        if lossy {
            Self {
                min_run,
                max_step: LOSSY_MAX_STEP,
                band: LOSSY_BAND,
                corner: LOSSY_CORNER_STEP,
                level_tolerance: LOSSY_LEVEL_TOLERANCE,
                lossy,
            }
        } else {
            Self {
                min_run,
                max_step: FLAT_MAX_STEP,
                band: f32::INFINITY,
                corner: FLAT_CORNER_STEP,
                level_tolerance: FLAT_LEVEL_TOLERANCE,
                lossy,
            }
        }
    }
}

/// lossless codecs give back the exact samples; anything else may have
/// smeared a clip
pub fn lossy_codec(codec: &str) -> bool {
    let lossless = codec.starts_with("pcm_")
        || matches!(
            codec,
            "flac" | "alac" | "truehd" | "mlp" | "wavpack" | "tta" | "s302m"
        );
    !lossless
}

/// contract:
/// - works per channel on the interleaved stream, carrying state across
///   feed() calls so runs that straddle a chunk boundary still count
/// - FullScale run: ≥ 3 consecutive samples with |x| ≥ 0.999 and the same
///   sign (a single sample touching 0 dBFS is a hot peak, not a clip)
/// - FlatTop run: ≥ 6 × (sample_rate / 48000) consecutive samples with
///   |x| ≥ 0.25 (−12 dBFS) whose neighbours differ by ≤ 1e-5, not already a
///   FullScale run, entered and left by a step of ≥ 1e-4 (clipping makes a
///   corner, the slow top of a low tone doesn't). a level is only reported
///   when ≥ 3 runs land on it (within 1e-4) in the same channel: hard
///   clipping flattens many peaks at exactly one level
/// - those are exact tests for lossless sound. a lossy codec (lossy_codec)
///   ripples a clipped top and lands a full-scale clip a little under full
///   scale, so for it a flat run is ≥ 12 × (rate / 48000) samples with
///   steps ≤ 2e-3, staying within 0.01 of its first sample, with corners
///   of ≥ 4e-3. a run at ≥ −1 dBFS is a FullScale clip on its own; a lower
///   one needs ≥ 3 runs within 5e-3 like the exact test
/// - runs in the same channel closer than 50 ms merge into one ClipRegion;
///   the region's level is the run level, samples sums the runs
/// - level_dbfs = 20·log10(level)
/// - unit tests must cover: sine hard-clipped at 1.0 → FullScale; sine
///   hard-clipped at 0.5 then left alone → FlatTop at ≈ −6 dBFS; clean sine
///   at 0.95 → nothing; 15–40 Hz sines at 0.25–0.7, float and 16-bit, in
///   both modes → nothing; white noise at −6 dBFS → nothing; a run split
///   across two feed() calls → one region; a clipped tone through AAC →
///   caught in lossy mode
pub struct ClippingDetector {
    channels: Vec<ChannelState>,
    sample_rate: u32,
    flat: FlatRule,
    /// samples seen so far across all channels, so a chunk that ends mid
    /// frame still lines up with the next one
    position: u64,
}

impl ClippingDetector {
    pub fn new(channels: usize, sample_rate: u32, lossy: bool) -> Self {
        let sample_rate = sample_rate.max(1);
        Self {
            channels: (0..channels).map(|_| ChannelState::default()).collect(),
            sample_rate,
            flat: FlatRule::new(sample_rate, lossy),
            position: 0,
        }
    }

    pub fn feed(&mut self, interleaved: &[f32]) {
        let n = self.channels.len() as u64;
        if n == 0 {
            return;
        }
        let rule = self.flat;
        for &x in interleaved {
            let frame = self.position / n;
            let channel = (self.position % n) as usize;
            self.position += 1;
            let st = &mut self.channels[channel];
            let a = x.abs();
            let exit = (x - st.flat.last).abs();

            if a >= FULL_SCALE {
                // a full-scale sample ends any flat run, so a FlatTop is
                // never also a FullScale
                if st.flat.len > 0 {
                    st.flat.close_flat(&rule, exit, &mut st.flat_runs);
                }
                let same_sign = (x > 0.0) == (st.full.last > 0.0);
                if st.full.len > 0 && same_sign {
                    st.full.extend(x);
                } else {
                    st.full.close(FULL_SCALE_MIN_RUN, &mut st.full_runs);
                    st.full.begin(frame, x, 0.0);
                }
                st.prev = x;
                continue;
            }

            st.full.close(FULL_SCALE_MIN_RUN, &mut st.full_runs);
            let flat = st.flat.len > 0
                && (x - st.flat.last).abs() <= rule.max_step
                && (x - st.flat.first).abs() <= rule.band;
            if a >= FLAT_MIN_LEVEL && flat {
                st.flat.extend(x);
            } else {
                if st.flat.len > 0 {
                    st.flat.close_flat(&rule, exit, &mut st.flat_runs);
                }
                if a >= FLAT_MIN_LEVEL {
                    st.flat.begin(frame, x, (x - st.prev).abs());
                }
            }
            st.prev = x;
        }
    }

    pub fn finish(mut self) -> ClippingResult {
        let gap = (MERGE_GAP_SECONDS * f64::from(self.sample_rate)).round() as u64;
        let rate = f64::from(self.sample_rate);
        let mut regions = Vec::new();
        let mut clipped_samples = 0u64;

        let rule = self.flat;
        for (channel, st) in self.channels.iter_mut().enumerate() {
            st.full.close(FULL_SCALE_MIN_RUN, &mut st.full_runs);
            // the stream ending counts as a way out
            if st.flat.len > 0 {
                st.flat.close_flat(&rule, f32::INFINITY, &mut st.flat_runs);
            }

            let (near_full, below): (Vec<Run>, Vec<Run>) = st
                .flat_runs
                .iter()
                .partition(|r| rule.lossy && r.level >= LOSSY_FULL_SCALE);
            let mut full = std::mem::take(&mut st.full_runs);
            full.extend(near_full);
            full.sort_by_key(|r| r.start);
            let flat = repeated_levels(&below, rule.level_tolerance);
            for (kind, runs) in [
                (ClipKind::FullScale, full.as_slice()),
                (ClipKind::FlatTop, flat.as_slice()),
            ] {
                clipped_samples += runs.iter().map(|r| r.len).sum::<u64>();
                regions.extend(merge(runs, gap, rate, channel, kind));
            }
        }

        regions.sort_by(|a, b| {
            a.range
                .start
                .total_cmp(&b.range.start)
                .then(a.channel.cmp(&b.channel))
        });
        ClippingResult {
            regions,
            clipped_samples,
        }
    }
}

/// keeps the flat runs whose level is shared by enough runs in the channel
fn repeated_levels(runs: &[Run], tolerance: f64) -> Vec<Run> {
    let mut levels: Vec<f64> = runs.iter().map(|r| r.level).collect();
    levels.sort_by(f64::total_cmp);
    runs.iter()
        .filter(|r| {
            let lo = levels.partition_point(|&l| l < r.level - tolerance);
            let hi = levels.partition_point(|&l| l <= r.level + tolerance);
            hi - lo >= FLAT_MIN_REPEATS
        })
        .copied()
        .collect()
}

/// merges runs (already in start order) whose gap is under `gap` frames
fn merge(runs: &[Run], gap: u64, rate: f64, channel: usize, kind: ClipKind) -> Vec<ClipRegion> {
    // (start, end, samples, level) in frames until the end
    let mut spans: Vec<(u64, u64, u64, f64)> = Vec::new();
    for r in runs {
        let end = r.start + r.len;
        match spans.last_mut() {
            Some(last) if r.start.saturating_sub(last.1) < gap => {
                last.1 = last.1.max(end);
                last.2 += r.len;
                last.3 = last.3.max(r.level);
            }
            _ => spans.push((r.start, end, r.len, r.level)),
        }
    }
    spans
        .into_iter()
        .map(|(start, end, samples, level)| ClipRegion {
            range: TimeRange::new(start as f64 / rate, end as f64 / rate),
            channel,
            kind,
            samples: u32::try_from(samples).unwrap_or(u32::MAX),
            level_dbfs: 20.0 * level.log10(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    const SR: u32 = 48_000;

    fn sine(freq: f32, amp: f32, seconds: f32) -> Vec<f32> {
        let n = (seconds * SR as f32) as usize;
        (0..n)
            .map(|i| amp * (TAU * freq * i as f32 / SR as f32).sin())
            .collect()
    }

    fn clamp(v: Vec<f32>, limit: f32) -> Vec<f32> {
        v.into_iter().map(|x| x.clamp(-limit, limit)).collect()
    }

    fn run_mono(samples: &[f32]) -> ClippingResult {
        let mut d = ClippingDetector::new(1, SR, false);
        d.feed(samples);
        d.finish()
    }

    #[test]
    fn sine_hard_clipped_at_full_scale() {
        let r = run_mono(&clamp(sine(440.0, 1.5, 1.0), 1.0));
        assert!(!r.regions.is_empty());
        assert!(r.clipped_samples > 0);
        for reg in &r.regions {
            assert_eq!(reg.kind, ClipKind::FullScale);
            assert!(reg.level_dbfs.abs() < 0.01, "{}", reg.level_dbfs);
        }
        // every peak is far closer than 50 ms to the next, so one region
        assert_eq!(r.regions.len(), 1);
        let sum: u64 = r.regions.iter().map(|g| u64::from(g.samples)).sum();
        assert_eq!(sum, r.clipped_samples);
    }

    #[test]
    fn sine_clipped_at_half_scale_is_flat_top() {
        let r = run_mono(&clamp(sine(440.0, 1.0, 1.0), 0.5));
        assert_eq!(r.regions.len(), 1);
        let reg = &r.regions[0];
        assert_eq!(reg.kind, ClipKind::FlatTop);
        assert!((reg.level_dbfs + 6.02).abs() < 0.01, "{}", reg.level_dbfs);
        assert!(r.clipped_samples > 0);
    }

    #[test]
    fn clean_sine_below_full_scale_is_clean() {
        let r = run_mono(&sine(440.0, 0.95, 1.0));
        assert!(r.regions.is_empty());
        assert_eq!(r.clipped_samples, 0);
    }

    #[test]
    fn loud_low_tone_is_not_a_flat_top() {
        let r = run_mono(&sine(30.0, 0.5, 2.0));
        assert!(r.regions.is_empty(), "{:?}", r.regions);
        assert_eq!(r.clipped_samples, 0);
    }

    #[test]
    fn white_noise_is_clean() {
        // xorshift so the test needs no rng crate and stays deterministic
        let mut s: u32 = 0x9e37_79b9;
        let noise: Vec<f32> = (0..SR * 2)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                // peak 0.5, −6 dBFS
                s as f32 / u32::MAX as f32 - 0.5
            })
            .collect();
        let r = run_mono(&noise);
        assert!(r.regions.is_empty(), "{:?}", r.regions);
    }

    #[test]
    fn run_split_across_feeds_is_one_region() {
        let mut a = vec![0.0f32; 1000];
        a.extend([1.0; 2]);
        let mut b = vec![1.0f32; 3];
        b.extend(vec![0.0; 1000]);

        let mut d = ClippingDetector::new(1, SR, false);
        d.feed(&a);
        d.feed(&b);
        let r = d.finish();
        assert_eq!(r.regions.len(), 1);
        assert_eq!(r.regions[0].samples, 5);
        assert_eq!(r.clipped_samples, 5);
        assert!((r.regions[0].range.start - 1000.0 / SR as f64).abs() < 1e-12);
        assert!((r.regions[0].range.end - 1005.0 / SR as f64).abs() < 1e-12);
    }

    #[test]
    fn chunk_ending_mid_frame_keeps_channels_aligned() {
        // stereo, only the right channel clips; split at an odd offset
        let mut v = Vec::new();
        for i in 0..2000 {
            let right = if (500..510).contains(&i) { -1.0 } else { 0.1 };
            v.extend([0.1, right]);
        }
        let mut d = ClippingDetector::new(2, SR, false);
        d.feed(&v[..1001]);
        d.feed(&v[1001..]);
        let r = d.finish();
        assert_eq!(r.regions.len(), 1);
        assert_eq!(r.regions[0].channel, 1);
        assert_eq!(r.regions[0].samples, 10);
    }

    #[test]
    fn hot_peaks_and_sign_flips_are_not_clips() {
        let mut v = vec![0.0f32; 100];
        v.push(1.0);
        v.extend([0.0; 100]);
        v.extend([1.0, 1.0]);
        v.extend([0.0; 100]);
        v.extend([1.0, -1.0, 1.0, -1.0, 1.0, -1.0]);
        v.extend([1.0, 1.0, -1.0, -1.0]);
        v.extend([0.0; 100]);
        let r = run_mono(&v);
        assert!(r.regions.is_empty(), "{:?}", r.regions);
    }

    #[test]
    fn flat_level_needs_three_runs() {
        let flat_run = |v: &mut Vec<f32>| {
            v.extend([0.0; 5000]);
            v.extend([0.4; 10]);
        };
        let mut two = Vec::new();
        flat_run(&mut two);
        flat_run(&mut two);
        two.extend([0.0; 10]);
        assert!(run_mono(&two).regions.is_empty());

        let mut three = two.clone();
        flat_run(&mut three);
        three.extend([0.0; 10]);
        let r = run_mono(&three);
        // 5000 samples apart is over 50 ms, so three separate regions
        assert_eq!(r.regions.len(), 3);
        assert!(r.regions.iter().all(|g| g.kind == ClipKind::FlatTop));
        assert_eq!(r.clipped_samples, 30);
    }

    #[test]
    fn short_flat_runs_are_ignored() {
        let mut v = Vec::new();
        for _ in 0..10 {
            v.extend([0.0; 100]);
            v.extend([0.4; 5]);
        }
        assert!(run_mono(&v).regions.is_empty());
    }

    #[test]
    fn runs_merge_under_50ms_and_split_over() {
        let mut v = vec![0.0f32; 1000];
        v.extend([1.0; 4]);
        // 2000 frames ≈ 41.7 ms: merges
        v.extend(vec![0.0; 2000]);
        v.extend([1.0; 4]);
        // 3000 frames = 62.5 ms: separate
        v.extend(vec![0.0; 3000]);
        v.extend([-1.0; 3]);
        v.extend([0.0; 10]);
        let r = run_mono(&v);
        assert_eq!(r.regions.len(), 2);
        assert_eq!(r.regions[0].samples, 8);
        assert_eq!(r.regions[1].samples, 3);
        assert!(r.regions[0].range.start < r.regions[1].range.start);
        assert_eq!(r.clipped_samples, 11);
    }

    #[test]
    fn run_open_at_end_of_stream_is_closed_by_finish() {
        let mut v = vec![0.0f32; 100];
        v.extend([1.0; 5]);
        let r = run_mono(&v);
        assert_eq!(r.regions.len(), 1);
        assert_eq!(r.regions[0].samples, 5);
    }

    #[test]
    fn regions_sorted_by_start_across_channels() {
        let mut v = Vec::new();
        for i in 0..10_000 {
            let left = if (8000..8004).contains(&i) { 1.0 } else { 0.0 };
            let right = if (100..104).contains(&i) { 1.0 } else { 0.0 };
            v.extend([left, right]);
        }
        let mut d = ClippingDetector::new(2, SR, false);
        d.feed(&v);
        let r = d.finish();
        assert_eq!(r.regions.len(), 2);
        assert_eq!(r.regions[0].channel, 1);
        assert_eq!(r.regions[1].channel, 0);
    }

    #[test]
    fn flat_min_run_scales_with_rate() {
        let run = |rate, lossy| ClippingDetector::new(1, rate, lossy).flat.min_run;
        assert_eq!(run(48_000, false), 6);
        assert_eq!(run(96_000, false), 12);
        assert_eq!(run(44_100, false), 6);
        assert_eq!(run(8_000, false), 3);
        assert_eq!(run(48_000, true), 12);
    }

    #[test]
    fn low_tones_are_never_flat_tops() {
        for lossy in [false, true] {
            for freq in [15.0, 20.0, 25.0, 30.0, 35.0, 40.0] {
                for amp in [0.25, 0.4, 0.55, 0.7] {
                    let float = sine(freq, amp, 1.0);
                    let sixteen: Vec<f32> = float
                        .iter()
                        .map(|x| (x * 32767.0).round() / 32767.0)
                        .collect();
                    for (depth, v) in [("float", &float), ("16-bit", &sixteen)] {
                        let mut d = ClippingDetector::new(1, SR, lossy);
                        d.feed(v);
                        let r = d.finish();
                        assert!(
                            r.regions.is_empty(),
                            "{freq} Hz at {amp} ({depth}, lossy {lossy}): {:?}",
                            r.regions
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn exact_flat_tops_still_count_in_lossy_mode() {
        let mut d = ClippingDetector::new(1, SR, true);
        d.feed(&clamp(sine(440.0, 1.0, 1.0), 0.5));
        let r = d.finish();
        assert_eq!(r.regions.len(), 1, "{:?}", r.regions);
        assert_eq!(r.regions[0].kind, ClipKind::FlatTop);
    }

    #[test]
    fn lossless_codecs_get_the_exact_test() {
        assert!(!lossy_codec("pcm_s24le") && !lossy_codec("flac") && !lossy_codec("alac"));
        assert!(lossy_codec("aac") && lossy_codec("mp3") && lossy_codec("opus"));
    }

    /// a tone clipped at `ceiling` and turned down by `gain`, through
    /// ffmpeg's AAC at 128k and back
    fn through_aac(name: &str, ceiling: f64, gain: f64) -> Option<Vec<f32>> {
        let tools = crate::tools::Tools::locate()
            .map_err(|e| eprintln!("skipping: {e}"))
            .ok()?;
        let dir = crate::tools::test_scratch(name);
        let m4a = dir.join("clip.m4a");
        let expr = format!(
            "aevalsrc='{gain}*clip(1.6*sin(2*PI*220*t)*(0.6+0.4*sin(2*PI*0.5*t)),-{ceiling},{ceiling})':s=48000:d=4"
        );
        let ok = |status: std::io::Result<std::process::ExitStatus>| {
            status.map(|s| s.success()).unwrap_or(false)
        };
        let made = crate::tools::command(&tools.ffmpeg)
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                &expr,
            ])
            .args(["-c:a", "aac", "-b:a", "128k"])
            .arg(&m4a)
            .status();
        assert!(ok(made), "ffmpeg couldn't make the AAC clip");
        let out = crate::tools::command(&tools.ffmpeg)
            .args(["-nostdin", "-loglevel", "error", "-i"])
            .arg(&m4a)
            .args(["-f", "f32le", "-c:a", "pcm_f32le", "-"])
            .output()
            .expect("ffmpeg decodes the clip");
        let _ = std::fs::remove_dir_all(&dir);
        Some(
            out.stdout
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect(),
        )
    }

    #[test]
    fn clipping_through_aac_is_caught_in_lossy_mode() {
        let Some(full) = through_aac("aac-full", 1.0, 1.0) else {
            return;
        };
        let exact = {
            let mut d = ClippingDetector::new(1, SR, false);
            d.feed(&full);
            d.finish()
        };
        let mut d = ClippingDetector::new(1, SR, true);
        d.feed(&full);
        let r = d.finish();
        // AAC puts a full-scale clip's tops around −0.5 dBFS with ripple,
        // so the exact test only sees the encoder's overshoot at the start
        assert!(
            exact.clipped_samples * 10 < r.clipped_samples,
            "exact {} lossy {}",
            exact.clipped_samples,
            r.clipped_samples
        );
        assert!(
            r.regions.iter().all(|g| g.kind == ClipKind::FullScale),
            "{:?}",
            r.regions
        );

        // clipped, then turned down 6 dB before the encode
        let Some(half) = through_aac("aac-half", 1.0, 0.5) else {
            return;
        };
        let mut d = ClippingDetector::new(1, SR, true);
        d.feed(&half);
        let r = d.finish();
        assert!(!r.regions.is_empty());
        assert!(
            r.regions.iter().all(|g| g.kind == ClipKind::FlatTop),
            "{:?}",
            r.regions
        );
        assert!(
            (r.regions[0].level_dbfs + 6.0).abs() < 0.5,
            "{:?}",
            r.regions[0]
        );
    }

    #[test]
    fn zero_channels_does_not_panic() {
        let mut d = ClippingDetector::new(0, SR, false);
        d.feed(&[1.0; 10]);
        assert!(d.finish().regions.is_empty());
    }
}
