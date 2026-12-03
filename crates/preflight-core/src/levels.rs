//! brightness levels from small luma samples of the picture: shots that go
//! past video black or white, files whose levels look like full range while
//! tagged as video range, and the washed-out look of levels squeezed twice.
//! works on 8-bit Y planes; the picture pass scales and converts for us

use serde::Serialize;

use crate::types::{Seconds, TimeRange};

/// 8-bit video range is 16..235; a little overshoot is normal from
/// sharpening and grading, so only clearly outside counts
const BELOW: u8 = 10;
const ABOVE: u8 = 240;
/// share of a frame's pixels outside the range before the frame counts
const FRAME_SHARE: f64 = 0.01;
/// robust frame min/max ignore the most extreme 0.5% of pixels
const ROBUST: f64 = 0.005;
/// frames within this of each other merge into one range
const MERGE_GAP: Seconds = 1.0;
/// a mostly-black frame (fades, titles) says nothing about the grade
const DARK_FRAME_MEAN: f64 = 24.0;

#[derive(Debug, Clone, Serialize)]
pub struct LevelsStats {
    /// frames sampled, black ones included
    pub frames: u32,
    /// frames that carried picture, not black
    pub picture_frames: u32,
    /// share of picture frames with ≥ 1% of pixels under 8-bit 10
    pub below_ratio: f64,
    /// share of picture frames with ≥ 1% of pixels over 8-bit 240
    pub above_ratio: f64,
    /// where the picture goes outside the range on either side, merged
    pub out_of_range: Vec<TimeRange>,
    /// the same, below black only and above white only, so a finding about
    /// one side lists only that side's shots
    #[serde(default)]
    pub below_ranges: Vec<TimeRange>,
    #[serde(default)]
    pub above_ranges: Vec<TimeRange>,
    /// darkest robust frame minimum across the film (1st percentile)
    pub darkest: u8,
    /// brightest robust frame maximum across the film (99th percentile)
    pub brightest: u8,
}

pub struct LevelsAnalyser {
    interval: Seconds,
    frames: u32,
    picture: u32,
    below: u32,
    above: u32,
    mins: Vec<u8>,
    maxs: Vec<u8>,
    ranges: Vec<TimeRange>,
    below_ranges: Vec<TimeRange>,
    above_ranges: Vec<TimeRange>,
}

/// adds a flagged sample's span, joining it to the last one when close
fn extend(ranges: &mut Vec<TimeRange>, r: TimeRange) {
    match ranges.last_mut() {
        Some(last) if r.start - last.end <= MERGE_GAP => last.end = r.end,
        _ => ranges.push(r),
    }
}

impl LevelsAnalyser {
    /// `interval` is the time between samples, used to give each flagged
    /// sample a width
    pub fn new(interval: Seconds) -> Self {
        Self {
            interval: interval.max(0.001),
            frames: 0,
            picture: 0,
            below: 0,
            above: 0,
            mins: Vec::new(),
            maxs: Vec::new(),
            ranges: Vec::new(),
            below_ranges: Vec::new(),
            above_ranges: Vec::new(),
        }
    }

    /// one sample: the Y plane and when it was taken
    pub fn feed(&mut self, luma: &[u8], t: Seconds) {
        if luma.is_empty() {
            return;
        }
        self.frames += 1;
        let mut hist = [0u32; 256];
        let mut sum = 0u64;
        for &y in luma {
            hist[usize::from(y)] += 1;
            sum += u64::from(y);
        }
        let n = luma.len() as f64;
        if (sum as f64 / n) < DARK_FRAME_MEAN {
            return;
        }
        self.picture += 1;
        let under: u32 = hist[..usize::from(BELOW)].iter().sum();
        let over: u32 = hist[usize::from(ABOVE) + 1..].iter().sum();
        let is_below = f64::from(under) / n >= FRAME_SHARE;
        let is_above = f64::from(over) / n >= FRAME_SHARE;
        self.below += u32::from(is_below);
        self.above += u32::from(is_above);
        self.mins.push(percentile_of(&hist, n, ROBUST));
        self.maxs.push(percentile_of(&hist, n, 1.0 - ROBUST));
        let r = TimeRange::new(t, t + self.interval);
        if is_below || is_above {
            extend(&mut self.ranges, r);
        }
        if is_below {
            extend(&mut self.below_ranges, r);
        }
        if is_above {
            extend(&mut self.above_ranges, r);
        }
    }

    pub fn finish(mut self) -> LevelsStats {
        self.mins.sort_unstable();
        self.maxs.sort_unstable();
        let pick = |v: &[u8], q: f64, empty: u8| -> u8 {
            if v.is_empty() {
                return empty;
            }
            let i = ((v.len() - 1) as f64 * q).round() as usize;
            v[i.min(v.len() - 1)]
        };
        let picture = f64::from(self.picture.max(1));
        LevelsStats {
            frames: self.frames,
            picture_frames: self.picture,
            below_ratio: f64::from(self.below) / picture,
            above_ratio: f64::from(self.above) / picture,
            out_of_range: self.ranges,
            below_ranges: self.below_ranges,
            above_ranges: self.above_ranges,
            darkest: pick(&self.mins, 0.01, 16),
            brightest: pick(&self.maxs, 0.99, 235),
        }
    }
}

/// the 8-bit value below which `q` of the pixels fall
fn percentile_of(hist: &[u32; 256], n: f64, q: f64) -> u8 {
    let target = (n * q).max(1.0);
    let mut acc = 0.0;
    for (v, &count) in hist.iter().enumerate() {
        acc += f64::from(count);
        if acc >= target {
            return v as u8;
        }
    }
    255
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a ramp from lo to hi, the shape of an ordinary graded frame
    fn ramp(lo: u8, hi: u8, n: usize) -> Vec<u8> {
        (0..n)
            .map(|i| {
                (f64::from(lo) + (f64::from(hi) - f64::from(lo)) * i as f64 / (n - 1) as f64)
                    .round() as u8
            })
            .collect()
    }

    fn run(frames: &[Vec<u8>]) -> LevelsStats {
        let mut a = LevelsAnalyser::new(0.5);
        for (i, f) in frames.iter().enumerate() {
            a.feed(f, i as f64 * 0.5);
        }
        a.finish()
    }

    #[test]
    fn legal_video_range_is_clean() {
        let s = run(&vec![ramp(16, 235, 5000); 20]);
        assert_eq!(s.picture_frames, 20);
        assert_eq!(s.below_ratio, 0.0);
        assert_eq!(s.above_ratio, 0.0);
        assert!(s.out_of_range.is_empty());
        assert!(s.darkest <= 18 && s.brightest >= 233, "{s:?}");
    }

    #[test]
    fn full_range_content_trips_both_sides() {
        let s = run(&vec![ramp(0, 255, 5000); 20]);
        assert_eq!(s.below_ratio, 1.0);
        assert_eq!(s.above_ratio, 1.0);
        assert_eq!(s.out_of_range.len(), 1, "consecutive samples merge");
        assert!((s.out_of_range[0].end - 10.0).abs() < 1e-9);
    }

    #[test]
    fn levels_squeezed_twice_look_washed_out() {
        // 16..235 mapped into 16..235 again: black sits near 30, white near 220
        let s = run(&vec![ramp(30, 220, 5000); 20]);
        assert!(s.darkest >= 28 && s.brightest <= 224, "{s:?}");
    }

    #[test]
    fn one_hot_shot_is_a_range_not_a_film() {
        let mut frames = vec![ramp(16, 235, 5000); 20];
        for f in frames.iter_mut().skip(8).take(3) {
            *f = ramp(16, 255, 5000);
        }
        let s = run(&frames);
        assert!(s.above_ratio > 0.1 && s.above_ratio < 0.2, "{s:?}");
        assert_eq!(s.out_of_range.len(), 1);
        assert!((s.out_of_range[0].start - 4.0).abs() < 1e-9);
    }

    #[test]
    fn black_frames_are_left_out() {
        let mut frames = vec![vec![16u8; 5000]; 10];
        frames.push(ramp(16, 235, 5000));
        let s = run(&frames);
        assert_eq!(s.frames, 11);
        assert_eq!(s.picture_frames, 1);
    }

    #[test]
    fn nothing_sampled_reports_neutral_values() {
        let s = LevelsAnalyser::new(0.5).finish();
        assert_eq!(s.frames, 0);
        assert_eq!((s.darkest, s.brightest), (16, 235));
    }
}
