//! what happens from one frame to the next, from a tiny grey copy of every
//! frame: a single stray frame left in the edit, frames repeated because
//! footage at another frame rate was stretched to fit the timeline, and
//! flashing fast enough to matter for photosensitive viewers.
//!
//! contract:
//! - fed once per frame, in order, with its time, its mean luma (8-bit
//!   video range, black at 16) and its mean absolute difference from the frame before
//!   (signalstats YDIF on the 64x36 copy the picture pass makes)
//! - stray frames: frame i jumps away from frame i-1 and frame i+1 jumps
//!   again, both by a cut-sized step (≥ SPIKE_FLOOR, and ≥ SPIKE_RATIO
//!   times the steps just before and after the pair and the typical motion
//!   around it). a normal cut is one such step; a frame left behind by a
//!   trim, or a single black frame between shots, makes two
//! - repeats: in stretches with steady motion (the motion step ≥ MOVING), a
//!   frame whose step is nearly nothing (≤ REPEAT_ABS and ≤ REPEAT_RATIO of
//!   the motion step) repeats the one before, as long as the nearest frames
//!   either side that aren't repeats move (so runs of two repeats count,
//!   as 24 on a 60 fps timeline and animation on threes make). the motion
//!   step is the median of the steps that move, not of all of them:
//!   footage that repeats most of its frames would otherwise look still.
//!   the share of repeats among moving frames, and the most common
//!   distance between them, tell a conversion (1 in 5 for 24 into 30, 1 in
//!   25 for 24 into 25) from a held frame here and there
//! - flashing: broadcast guidelines count a flash as the screen getting
//!   brighter by ≥ 20 cd/m² and back, and more than three a second as
//!   harmful. the frame's mean luma is turned into screen brightness for a
//!   100-nit display (BT.1886, gamma 2.4) and a swing of ≥ FLASH_NITS and
//!   back is one flash. the mean stands in for the whole screen, so only
//!   flashes over most of the picture count
//! - "typical" is the median step over WINDOW frames either side

use serde::Serialize;

use crate::types::{Seconds, TimeRange};

/// a step at least this big (8-bit video range) could be a cut
const SPIKE_FLOOR: f64 = 10.0;
/// and it has to stand this far above the motion around it
const SPIKE_RATIO: f64 = 4.0;
/// frames either side used for the typical step
const WINDOW: usize = 12;
/// typical step for a stretch to count as moving
const MOVING: f64 = 1.3;
/// a repeated frame differs from the one before by almost nothing
const REPEAT_ABS: f64 = 0.25;
const REPEAT_RATIO: f64 = 0.12;
/// seconds either side of a flashing stretch that belong to it
const STROBE_MARGIN: f64 = 0.5;
/// a change of screen brightness this big, in cd/m², is one half of a flash
const FLASH_NITS: f64 = 20.0;
/// the display the brightness is worked out for
const PEAK_NITS: f64 = 100.0;
/// more than three flashes a second
const FLASH_LIMIT: usize = 3;
/// stray frames reported by time; past this they're counted, not listed
const KEEP: usize = 50;

#[derive(Debug, Clone, Serialize)]
pub struct MotionStats {
    pub frames: u64,
    /// when each single stray frame shows
    pub stray_frames: Vec<Seconds>,
    pub stray_count: usize,
    /// frames in stretches with steady motion
    pub moving_frames: u64,
    /// of those, how many repeat the frame before
    pub repeated_frames: u64,
    /// most common number of frames between repeats, when there's a pattern
    pub repeat_every: Option<u32>,
    /// a few of the repeats, for the timecodes on the card
    pub repeat_examples: Vec<Seconds>,
    /// stretches with more than three flashes a second
    pub flashing: Vec<TimeRange>,
}

impl MotionStats {
    pub fn repeat_ratio(&self) -> Option<f64> {
        (self.moving_frames > 0).then(|| self.repeated_frames as f64 / self.moving_frames as f64)
    }
}

#[derive(Debug, Default)]
pub struct MotionAnalyser {
    times: Vec<f32>,
    luma: Vec<f32>,
    steps: Vec<f32>,
}

impl MotionAnalyser {
    pub fn feed(&mut self, t: Seconds, mean_luma: f64, step: f64) {
        // f32 keeps a two-hour film at 24 fps to about 2 MB
        self.times.push(t as f32);
        self.luma.push(mean_luma as f32);
        self.steps.push(step as f32);
    }

    pub fn frames(&self) -> u64 {
        self.times.len() as u64
    }

    pub fn last_time(&self) -> Option<Seconds> {
        self.times.last().map(|&t| f64::from(t))
    }

    pub fn finish(self) -> MotionStats {
        let n = self.steps.len();
        let typical = typical_steps(&self.steps);
        let step = |i: usize| f64::from(self.steps[i]);

        let mut stray = Vec::new();
        let mut stray_count = 0;
        // the very first step compares with nothing, so start at 2
        let mut i = 2;
        while i + 2 < n {
            // both jumps of the pair stand out from the frames right before
            // and after it, not just from the stretch: fast motion straight
            // after a cut is one jump and then more motion
            let pair = step(i).min(step(i + 1));
            let around = step(i - 1).max(step(i + 2)).max(typical[i]);
            if pair >= SPIKE_FLOOR && pair >= SPIKE_RATIO * around {
                stray_count += 1;
                if stray.len() < KEEP {
                    stray.push(f64::from(self.times[i]));
                }
                i += 2;
            } else {
                i += 1;
            }
        }

        let flashing = flashing(&self.times, &self.luma);
        // a strobe holds each flash for a frame or two, which isn't a
        // repeat from a frame rate conversion; stray frames skip it too
        let in_strobe = |i: usize| {
            let t = f64::from(self.times[i]);
            flashing
                .iter()
                .any(|f| t >= f.start - STROBE_MARGIN && t <= f.end + STROBE_MARGIN)
        };
        let motion = motion_steps(&self.steps);
        let mut moving = 0u64;
        let mut repeats: Vec<usize> = Vec::new();
        for (i, &typ) in motion.iter().enumerate().skip(1) {
            if typ < MOVING {
                continue;
            }
            moving += 1;
            let s = step(i);
            // a repeat sits between frames that move; the first frames of
            // a held shot don't. the nearest frame each side that isn't a
            // repeat itself has to move, so a run of two counts
            let moves = |mut near: Box<dyn Iterator<Item = usize>>| {
                near.find(|&j| step(j) > REPEAT_ABS)
                    .is_some_and(|j| step(j) >= 0.5 * typ)
            };
            let before = Box::new((i.saturating_sub(2).max(1)..i).rev());
            let after = Box::new(i + 1..(i + 3).min(n));
            if s <= REPEAT_ABS
                && s <= REPEAT_RATIO * typ
                && i > 1
                && moves(before)
                && moves(after)
                && !in_strobe(i)
            {
                repeats.push(i);
            }
        }
        let repeat_every = common_gap(&repeats);
        let repeat_examples = repeats
            .iter()
            .step_by((repeats.len() / 8).max(1))
            .take(8)
            .map(|&i| f64::from(self.times[i]))
            .collect();

        MotionStats {
            frames: n as u64,
            stray_frames: stray,
            stray_count,
            moving_frames: moving,
            repeated_frames: repeats.len() as u64,
            repeat_every,
            repeat_examples,
            flashing,
        }
    }
}

/// median step over WINDOW frames either side of each frame, leaving the
/// frame itself out so a cut doesn't raise its own bar
fn typical_steps(steps: &[f32]) -> Vec<f64> {
    let n = steps.len();
    let mut out = Vec::with_capacity(n);
    let mut window: Vec<f32> = Vec::with_capacity(2 * WINDOW);
    for i in 0..n {
        window.clear();
        let lo = i.saturating_sub(WINDOW).max(1);
        let hi = (i + WINDOW + 1).min(n);
        window.extend((lo..hi).filter(|&j| j != i).map(|j| steps[j]));
        if window.is_empty() {
            out.push(0.0);
            continue;
        }
        let mid = window.len() / 2;
        let (_, m, _) = window.select_nth_unstable_by(mid, f32::total_cmp);
        out.push(f64::from(*m));
    }
    out
}

/// the median of the steps that move, over WINDOW frames either side, or 0
/// where fewer than a quarter of them move. repeats are left out, or a
/// stretch that repeats most of its frames would look still
fn motion_steps(steps: &[f32]) -> Vec<f64> {
    let n = steps.len();
    let mut out = Vec::with_capacity(n);
    let mut window: Vec<f32> = Vec::with_capacity(2 * WINDOW);
    for i in 0..n {
        let lo = i.saturating_sub(WINDOW).max(1);
        let hi = (i + WINDOW + 1).min(n);
        let all = (lo..hi).filter(|&j| j != i).count();
        window.clear();
        window.extend(
            (lo..hi)
                .filter(|&j| j != i)
                .map(|j| steps[j])
                .filter(|&s| f64::from(s) > REPEAT_ABS),
        );
        if window.is_empty() || window.len() * 4 < all {
            out.push(0.0);
            continue;
        }
        let mid = window.len() / 2;
        let (_, m, _) = window.select_nth_unstable_by(mid, f32::total_cmp);
        out.push(f64::from(*m));
    }
    out
}

/// the gap between repeats that covers at least half of them, if any does
fn common_gap(at: &[usize]) -> Option<u32> {
    if at.len() < 4 {
        return None;
    }
    let mut counts = std::collections::BTreeMap::<usize, usize>::new();
    for w in at.windows(2) {
        *counts.entry(w[1] - w[0]).or_default() += 1;
    }
    let (&gap, &count) = counts.iter().max_by_key(|&(_, c)| *c)?;
    (count * 2 >= at.len() - 1).then_some(gap as u32)
}

/// 8-bit video-range luma to cd/m² on a 100-nit display
fn nits(luma: f64) -> f64 {
    PEAK_NITS * ((luma - 16.0) / 219.0).clamp(0.0, 1.0).powf(2.4)
}

/// swings of screen brightness, then any one-second window holding more
/// than FLASH_LIMIT flashes, merged into stretches
fn flashing(times: &[f32], luma: &[f32]) -> Vec<TimeRange> {
    // each completed swing of FLASH_NITS from the last turning point
    let mut swings: Vec<f64> = Vec::new();
    let Some(&first) = luma.first() else {
        return Vec::new();
    };
    let first = nits(f64::from(first));
    let (mut lo, mut hi, mut extreme) = (first, first, first);
    let mut rising: Option<bool> = None;
    for (&t, &l) in times.iter().zip(luma) {
        let l = nits(f64::from(l));
        match rising {
            // no swing yet: the first one can start from the darkest or the
            // brightest point so far
            None => {
                lo = lo.min(l);
                hi = hi.max(l);
                if l - lo >= FLASH_NITS || hi - l >= FLASH_NITS {
                    rising = Some(l - lo >= FLASH_NITS);
                    swings.push(f64::from(t));
                    extreme = l;
                }
            }
            Some(up) => {
                if (up && l > extreme) || (!up && l < extreme) {
                    extreme = l;
                } else if (extreme - l).abs() >= FLASH_NITS {
                    rising = Some(!up);
                    swings.push(f64::from(t));
                    extreme = l;
                }
            }
        }
    }
    // a flash is a pair of opposing swings, so more than three flashes is
    // more than six swings
    let need = 2 * FLASH_LIMIT + 1;
    let mut out: Vec<TimeRange> = Vec::new();
    for (k, &start) in swings.iter().enumerate() {
        let Some(&end) = swings.get(k + need - 1) else {
            break;
        };
        if end - start <= 1.0 {
            let r = TimeRange::new(start, end);
            match out.last_mut() {
                Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
                _ => out.push(r),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FPS: f64 = 24.0;

    /// a film from per-frame (luma, step) pairs
    fn run(frames: &[(f64, f64)]) -> MotionStats {
        let mut m = MotionAnalyser::default();
        for (i, &(l, s)) in frames.iter().enumerate() {
            m.feed(i as f64 / FPS, l, s);
        }
        m.finish()
    }

    /// gentle motion with a little variation, like a handheld shot
    fn shot(len: usize) -> Vec<(f64, f64)> {
        (0..len)
            .map(|i| (100.0, 3.0 + (i % 3) as f64 * 0.5))
            .collect()
    }

    /// motion where `pattern` marks which frames move (true) and which
    /// repeat the one before (false)
    fn cadence(pattern: &[bool], len: usize) -> Vec<(f64, f64)> {
        (0..len)
            .map(|i| {
                (
                    100.0,
                    if pattern[i % pattern.len()] {
                        3.0
                    } else {
                        0.05
                    },
                )
            })
            .collect()
    }

    #[test]
    fn mostly_repeated_frames_still_count_as_moving_shots() {
        // 24 fps on a 60 fps timeline: move, repeat, move, repeat, repeat
        let s = run(&cadence(&[true, false, true, false, false], 600));
        let r = s.repeat_ratio().unwrap_or_default();
        assert!(s.moving_frames > 500, "{s:?}");
        assert!((r - 0.6).abs() < 0.05, "{r}");
        // animation on threes: one new drawing every third frame
        let s = run(&cadence(&[true, false, false], 600));
        let r = s.repeat_ratio().unwrap_or_default();
        assert!((r - 2.0 / 3.0).abs() < 0.05, "{r}");
        // and a held shot is still a held shot, not a stutter
        let s = run(&cadence(&[false], 600));
        assert_eq!(s.repeated_frames, 0);
    }

    #[test]
    fn a_cut_is_not_a_stray_frame_but_a_frame_between_shots_is() {
        let mut f = shot(100);
        f[50].1 = 40.0;
        let s = run(&f);
        assert_eq!(s.stray_count, 0);

        let mut f = shot(100);
        f[50].1 = 40.0;
        f[51].1 = 38.0;
        let s = run(&f);
        assert_eq!(s.stray_count, 1);
        assert!((s.stray_frames[0] - 50.0 / FPS).abs() < 1e-6);
    }

    #[test]
    fn fast_motion_right_after_a_cut_is_not_a_stray_frame() {
        // what Sintel does at 96.9 s: a cut, then a hand sweeping past
        let mut f = shot(100);
        for (k, s) in [35.2, 13.4, 13.4, 12.6, 11.2, 9.7, 8.0, 6.4, 4.9]
            .iter()
            .enumerate()
        {
            f[50 + k].1 = *s;
        }
        assert_eq!(run(&f).stray_count, 0);
    }

    #[test]
    fn busy_action_raises_the_bar_for_a_cut() {
        // every step is big; two big ones in a row are nothing special
        let mut f: Vec<(f64, f64)> = (0..100).map(|i| (100.0, 14.0 + (i % 4) as f64)).collect();
        f[50].1 = 20.0;
        f[51].1 = 20.0;
        assert_eq!(run(&f).stray_count, 0);
    }

    #[test]
    fn a_frame_rate_conversion_repeats_one_frame_in_five() {
        // 24 into 30: every fifth frame is a copy of the one before
        let f: Vec<(f64, f64)> = (0..600)
            .map(|i| (100.0, if i % 5 == 4 { 0.0 } else { 3.0 }))
            .collect();
        let s = run(&f);
        let ratio = s.repeat_ratio().unwrap();
        assert!((ratio - 0.2).abs() < 0.02, "{ratio}");
        assert_eq!(s.repeat_every, Some(5));
    }

    #[test]
    fn a_still_shot_is_not_a_run_of_repeats() {
        let mut f = shot(200);
        for x in &mut f[60..140] {
            x.1 = 0.0;
        }
        let s = run(&f);
        assert_eq!(s.repeated_frames, 0, "{s:?}");
    }

    #[test]
    fn strobing_counts_as_flashing_and_a_single_flash_does_not() {
        // light and dark every 3 frames: 4 flashes a second at 24 fps
        let f: Vec<(f64, f64)> = (0..96)
            .map(|i| (if (i / 3) % 2 == 0 { 40.0 } else { 200.0 }, 30.0))
            .collect();
        let s = run(&f);
        assert_eq!(s.flashing.len(), 1, "{:?}", s.flashing);
        assert!(s.flashing[0].duration() > 2.0);

        let mut f = shot(96);
        f[40].0 = 220.0;
        assert!(run(&f).flashing.is_empty());
    }

    #[test]
    fn slow_light_changes_are_not_flashes() {
        // a sunrise: dark to bright over four seconds and back
        let f: Vec<(f64, f64)> = (0..192)
            .map(|i| {
                let x = i as f64 / 96.0;
                (30.0 + 150.0 * if x < 1.0 { x } else { 2.0 - x }, 2.0)
            })
            .collect();
        assert!(run(&f).flashing.is_empty());
    }

    #[test]
    fn frames_held_inside_a_strobe_are_not_repeats() {
        // each flash held for three frames: one change, then two still
        let f: Vec<(f64, f64)> = (0..120)
            .map(|i| {
                let luma = if (i / 3) % 2 == 0 { 40.0 } else { 200.0 };
                (luma, if i % 3 == 0 { 30.0 } else { 0.05 })
            })
            .collect();
        let s = run(&f);
        assert!(!s.flashing.is_empty(), "{s:?}");
        assert_eq!(s.repeated_frames, 0, "{s:?}");
    }
}
