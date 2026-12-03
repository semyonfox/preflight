//! two things a finished mix shouldn't carry: a DC offset (the whole
//! waveform pushed off zero by a faulty interface or plugin; it wastes
//! headroom and clicks at every cut) and line-up tone left in at the head
//! or tail, the 1 kHz that goes with bars.
//!
//! contract:
//! - dc_offset: each channel's mean sample value, signed and linear
//! - tone: the channels are mixed and cut into 100 ms blocks; a block is
//!   tone when 1 kHz (Goertzel, which lands exactly on a bin at 100 ms)
//!   holds ≥ TONE_SHARE of its power and it's louder than TONE_FLOOR dBFS.
//!   both are taken with the block's mean removed: a DC offset, the other
//!   fault here, adds power the 1 kHz bin can't see
//!   runs of tone blocks lasting ≥ TONE_MIN seconds are reported wherever
//!   they are; the rules decide which ones matter (the head and the tail)
//! - pops: the sync beep of a countdown leader (a 2-pop), a frame or two of
//!   1 kHz alone in silence. the mix is cut into 10 ms blocks (an exact
//!   1 kHz bin at 32, 44.1, 48 and 96 kHz), each quiet (under −60 dBFS),
//!   tone (as above) or other. a run of non-quiet blocks is a pop when it
//!   lasts at most 120 ms, has at least two tone blocks and at most two
//!   others (the part-filled blocks at its edges), and has ≥ 200 ms of
//!   quiet before it and after it (or the end of the file)

use serde::Serialize;

use crate::types::TimeRange;

const TONE_HZ: f64 = 1000.0;
const BLOCK_SECONDS: f64 = 0.1;
/// share of a block's power at 1 kHz for it to be a test tone; music and
/// speech never get close
const TONE_SHARE: f64 = 0.9;
/// line-up tone sits at -18 or -20 dBFS; quieter than this is something else
const TONE_FLOOR_DBFS: f64 = -40.0;
/// shorter than this is a beep (the 2-pop, a censor bleep), not line-up tone
const TONE_MIN: f64 = 2.0;
const POP_BLOCK_SECONDS: f64 = 0.01;
const POP_QUIET_DBFS: f64 = -60.0;
const POP_MAX_BLOCKS: u32 = 12;
const POP_MIN_TONE_BLOCKS: u32 = 2;
const POP_MAX_OTHER_BLOCKS: u32 = 2;
const POP_QUIET_BLOCKS: u32 = 20;
/// a film full of beeps is a soundtrack, not a leader
const POP_KEEP: usize = 20;

#[derive(Debug, Clone, Serialize)]
pub struct SignalsResult {
    pub dc_offset: Vec<f64>,
    pub tone: Vec<TimeRange>,
    /// 1 kHz beeps alone in silence, the first few
    #[serde(default)]
    pub pops: Vec<TimeRange>,
}

/// a short goertzel at 1 kHz over one block, with what a share needs
struct Goertzel {
    block: usize,
    coeff: f64,
    s1: f64,
    s2: f64,
    energy: f64,
    sum: f64,
    filled: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Block {
    Quiet,
    Tone,
    Other,
}

impl Goertzel {
    fn new(rate: f64, seconds: f64) -> Self {
        let block = (rate * seconds).round().max(1.0) as usize;
        let k = (TONE_HZ * block as f64 / rate).round();
        Self {
            block,
            coeff: 2.0 * (2.0 * std::f64::consts::PI * k / block as f64).cos(),
            s1: 0.0,
            s2: 0.0,
            energy: 0.0,
            sum: 0.0,
            filled: 0,
        }
    }

    /// one sample in; the block's verdict when that filled it
    fn push(&mut self, x: f64, quiet_dbfs: f64) -> Option<Block> {
        let s0 = x + self.coeff * self.s1 - self.s2;
        self.s2 = self.s1;
        self.s1 = s0;
        self.energy += x * x;
        self.sum += x;
        self.filled += 1;
        if self.filled < self.block {
            return None;
        }
        let n = self.block as f64;
        let power = self.s1 * self.s1 + self.s2 * self.s2 - self.coeff * self.s1 * self.s2;
        // the bin ignores the mean, so the share and the level leave it out
        // too
        let ac = (self.energy - self.sum * self.sum / n).max(0.0);
        // a pure tone on the bin gives power = energy * n / 2
        let share = if ac > 0.0 {
            2.0 * power / (n * ac)
        } else {
            0.0
        };
        let rms = (ac / n).sqrt();
        let level = if rms > 0.0 {
            20.0 * rms.log10()
        } else {
            f64::NEG_INFINITY
        };
        self.s1 = 0.0;
        self.s2 = 0.0;
        self.energy = 0.0;
        self.sum = 0.0;
        self.filled = 0;
        Some(if level < quiet_dbfs {
            Block::Quiet
        } else if share >= TONE_SHARE && level >= TONE_FLOOR_DBFS {
            Block::Tone
        } else {
            Block::Other
        })
    }
}

/// a run of non-quiet 10 ms blocks that might be a pop
#[derive(Debug, Clone, Copy)]
struct PopRun {
    start: u64,
    len: u32,
    tone: u32,
    other: u32,
    quiet_before: u32,
}

pub struct SignalsAnalyser {
    channels: usize,
    sums: Vec<f64>,
    frames: u64,
    tone_block: Goertzel,
    blocks: u64,
    run_start: Option<u64>,
    tone: Vec<TimeRange>,
    pop_block: Goertzel,
    pop_blocks: u64,
    quiet: u32,
    pop_run: Option<PopRun>,
    /// a pop's blocks, waiting for the quiet after it
    pending: Option<(u64, u64)>,
    pops: Vec<TimeRange>,
}

impl SignalsAnalyser {
    pub fn new(channels: usize, sample_rate: u32) -> Self {
        let rate = f64::from(sample_rate.max(1));
        Self {
            channels: channels.max(1),
            sums: vec![0.0; channels.max(1)],
            frames: 0,
            tone_block: Goertzel::new(rate, BLOCK_SECONDS),
            blocks: 0,
            run_start: None,
            tone: Vec::new(),
            pop_block: Goertzel::new(rate, POP_BLOCK_SECONDS),
            pop_blocks: 0,
            quiet: 0,
            pop_run: None,
            pending: None,
            pops: Vec::new(),
        }
    }

    /// interleaved samples, whole frames
    pub fn feed(&mut self, chunk: &[f32]) {
        let ch = self.channels;
        let scale = 1.0 / ch as f64;
        for frame in chunk.chunks_exact(ch) {
            let mut mix = 0.0;
            for (sum, &x) in self.sums.iter_mut().zip(frame) {
                let x = f64::from(x);
                *sum += x;
                mix += x;
            }
            self.frames += 1;
            let x = mix * scale;
            // quiet counts as not-tone here, as it always has
            if let Some(b) = self.tone_block.push(x, f64::NEG_INFINITY) {
                if b == Block::Tone {
                    self.run_start.get_or_insert(self.blocks);
                } else {
                    self.close_run();
                }
                self.blocks += 1;
            }
            if let Some(b) = self.pop_block.push(x, POP_QUIET_DBFS) {
                self.pop(b);
                self.pop_blocks += 1;
            }
        }
    }

    fn pop(&mut self, b: Block) {
        let at = self.pop_blocks;
        if b == Block::Quiet {
            if let Some(r) = self.pop_run.take()
                && r.len <= POP_MAX_BLOCKS
                && r.tone >= POP_MIN_TONE_BLOCKS
                && r.other <= POP_MAX_OTHER_BLOCKS
                && r.quiet_before >= POP_QUIET_BLOCKS
            {
                self.pending = Some((r.start, at));
            }
            self.quiet += 1;
            if let Some((start, end)) = self.pending
                && at - end + 1 >= u64::from(POP_QUIET_BLOCKS)
            {
                self.keep_pop(start, end);
            }
            return;
        }
        // sound again before the quiet after it: not alone, so not a pop
        self.pending = None;
        let r = self.pop_run.get_or_insert(PopRun {
            start: at,
            len: 0,
            tone: 0,
            other: 0,
            quiet_before: self.quiet,
        });
        r.len = r.len.saturating_add(1);
        if b == Block::Tone {
            r.tone += 1;
        } else {
            r.other += 1;
        }
        self.quiet = 0;
    }

    fn keep_pop(&mut self, start: u64, end: u64) {
        self.pending = None;
        if self.pops.len() < POP_KEEP {
            self.pops.push(TimeRange::new(
                start as f64 * POP_BLOCK_SECONDS,
                end as f64 * POP_BLOCK_SECONDS,
            ));
        }
    }

    fn close_run(&mut self) {
        if let Some(start) = self.run_start.take() {
            let r = TimeRange::new(
                start as f64 * BLOCK_SECONDS,
                self.blocks as f64 * BLOCK_SECONDS,
            );
            if r.duration() >= TONE_MIN - 1e-9 {
                self.tone.push(r);
            }
        }
    }

    pub fn finish(mut self) -> SignalsResult {
        self.close_run();
        // the file ending is as good as the quiet after a pop
        if let Some((start, end)) = self.pending {
            self.keep_pop(start, end);
        }
        let n = self.frames.max(1) as f64;
        SignalsResult {
            dc_offset: self.sums.iter().map(|s| s / n).collect(),
            tone: self.tone,
            pops: self.pops,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn run(seconds: f64, f: impl Fn(f64) -> [f32; 2]) -> SignalsResult {
        let mut a = SignalsAnalyser::new(2, RATE);
        let n = (seconds * f64::from(RATE)) as usize;
        let mut chunk = Vec::with_capacity(8192);
        for i in 0..n {
            let s = f(i as f64 / f64::from(RATE));
            chunk.extend_from_slice(&s);
            if chunk.len() >= 8192 {
                a.feed(&chunk);
                chunk.clear();
            }
        }
        a.feed(&chunk);
        a.finish()
    }

    fn sine(t: f64, hz: f64, amp: f64) -> f32 {
        (amp * (2.0 * std::f64::consts::PI * hz * t).sin()) as f32
    }

    /// something busy, nothing like a tone
    fn music(t: f64) -> f32 {
        sine(t, 220.0, 0.2) + sine(t, 330.0, 0.15) + sine(t, 1210.0, 0.05) + sine(t, 87.0, 0.2)
    }

    #[test]
    fn line_up_tone_at_the_head_is_found() {
        let r = run(12.0, |t| {
            let s = if t < 5.0 {
                sine(t, 1000.0, 0.1)
            } else {
                music(t)
            };
            [s, s]
        });
        assert_eq!(r.tone.len(), 1, "{:?}", r.tone);
        assert!(r.tone[0].start < 0.05 && (r.tone[0].end - 5.0).abs() < 0.15);
    }

    #[test]
    fn music_and_a_short_beep_are_not_tone() {
        let r = run(10.0, |t| {
            let s = if (4.0..4.5).contains(&t) {
                sine(t, 1000.0, 0.3)
            } else {
                music(t)
            };
            [s, s]
        });
        assert!(r.tone.is_empty(), "{:?}", r.tone);
    }

    #[test]
    fn a_shifted_channel_shows_its_offset() {
        let r = run(3.0, |t| [music(t) + 0.03, music(t)]);
        assert!((r.dc_offset[0] - 0.03).abs() < 0.002, "{:?}", r.dc_offset);
        assert!(r.dc_offset[1].abs() < 0.002);
    }

    #[test]
    fn tone_over_a_dc_offset_is_still_tone() {
        let r = run(8.0, |t| {
            let s = if t < 5.0 {
                sine(t, 1000.0, 0.1) + 0.03
            } else {
                music(t) + 0.03
            };
            [s, s]
        });
        assert_eq!(r.tone.len(), 1, "{:?}", r.tone);
        assert!((r.dc_offset[0] - 0.03).abs() < 0.005, "{:?}", r.dc_offset);
    }

    /// a countdown leader: silence, one frame of 1 kHz at 24 fps, silence
    fn leader(t: f64) -> f32 {
        if (2.0..2.0 + 1.0 / 24.0).contains(&t) {
            sine(t, 1000.0, 0.1)
        } else if t < 4.0 {
            0.0
        } else {
            music(t)
        }
    }

    #[test]
    fn a_two_pop_is_found_and_music_is_not() {
        let r = run(10.0, |t| [leader(t), leader(t)]);
        assert_eq!(r.pops.len(), 1, "{:?}", r.pops);
        let p = r.pops[0];
        assert!(
            (p.start - 2.0).abs() < 0.02 && (p.end - 2.042).abs() < 0.02,
            "{p:?}"
        );
        assert!(r.tone.is_empty());

        // a beep with sound right after it is part of the film
        let r = run(10.0, |t| {
            let s = if (2.0..2.05).contains(&t) {
                sine(t, 1000.0, 0.1)
            } else if t < 2.0 {
                0.0
            } else {
                music(t)
            };
            [s, s]
        });
        assert!(r.pops.is_empty(), "{:?}", r.pops);
        // and so is a longer one
        let r = run(10.0, |t| {
            let s = if (2.0..2.5).contains(&t) {
                sine(t, 1000.0, 0.1)
            } else {
                0.0
            };
            [s, s]
        });
        assert!(r.pops.is_empty(), "{:?}", r.pops);
    }
}
