//! holes in the audio: digital silence and abrupt deep level drops that
//! recover just as abruptly (wireless hits, missing clips, render gaps)

use std::collections::VecDeque;

use serde::Serialize;

use crate::types::TimeRange;

/// analysis block length
const BLOCK_SECONDS: f64 = 0.005;
/// |x| below this is digital silence, −100 dBFS
const SILENCE_THRESHOLD: f32 = 1e-5;
/// shortest silent run that counts
const SILENCE_MIN_SECONDS: f64 = 0.02;
/// blocks before a silence that say what it fell from, 20 ms
const FELL_FROM_BLOCKS: usize = 4;
/// stand-in level for a block whose rms is exactly zero
const ZERO_LEVEL_DB: f64 = -200.0;
/// blocks averaged into the reference, 500 ms
const REFERENCE_BLOCKS: usize = 100;
/// how far below the reference a block must fall to start a candidate
const DROP_DB: f64 = 40.0;
/// the block before the fall must sit this close to the reference
const NEAR_REFERENCE_DB: f64 = 10.0;
/// a block this close below the reference counts as recovered
const RECOVERED_DB: f64 = 6.0;
/// candidates longer than this are fades or scene changes, 500 ms
const MAX_DROP_BLOCKS: u64 = 100;
/// block edges rarely line up with the hole, so one part-deep block is
/// allowed between the last deep block and the recovered one
const RECOVERY_MAX_TRANSITION_BLOCKS: u64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DropoutKind {
    /// every channel at |x| < 1e-5 (−100 dBFS)
    DigitalSilence,
    /// level fell ≥ 40 dB within one block and came back within one block
    LevelDrop,
}

#[derive(Debug, Clone, Serialize)]
pub struct Dropout {
    pub range: TimeRange,
    pub kind: DropoutKind,
    /// how far the level fell against the preceding half second, dB
    /// (+inf for digital silence after signal)
    pub depth_db: f64,
    /// the level it fell from, dBFS: for a level drop the reference, for
    /// digital silence the 20 ms just before it, so silence after a fade
    /// reads as quiet. −inf when nothing came before. lets rules ignore
    /// holes nobody could hear
    pub reference_db: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DropoutsResult {
    /// sorted by start; head and tail silence are included, rules.rs
    /// decides whether they matter
    pub events: Vec<Dropout>,
}

/// a finished analysis block, positions in frames
#[derive(Debug, Clone, Copy)]
struct Block {
    start: u64,
    end: u64,
    level: f64,
    silent: bool,
}

/// digital silence being followed, in frames
#[derive(Debug)]
struct SilentRun {
    start: u64,
    after_signal: bool,
    fell_from: Option<f64>,
}

/// a possible level drop waiting to see whether it comes back
#[derive(Debug)]
struct Candidate {
    start: u64,
    /// reference frozen at the fall, since candidate blocks never feed it
    reference: f64,
    min_level: f64,
    blocks: u64,
    /// non-silent levels inside, handed back to the reference if this turns
    /// out to be a fade rather than a dropout
    levels: Vec<f64>,
    blocks_since_deep: u64,
}

/// contract:
/// - analysis block of 5 ms; per block, the RMS across all channels mixed
///   (sqrt of mean of all samples squared) in dB, carried across feed()
/// - DigitalSilence: ≥ 20 ms of consecutive frames where every channel has
///   |x| < 1e-5, counted in frames so a gap needn't line up with the
///   blocks; the event spans the whole run, however long; depth_db = +inf
///   if signal preceded it, else 0; reference_db is the mean level of the
///   last 4 blocks with sound before it
/// - LevelDrop: reference = mean block level over the preceding 500 ms
///   (100 blocks) that were not themselves inside an event. a block ≥ 40 dB
///   below the reference where the previous block was within 10 dB of the
///   reference starts a candidate (or the block before that, when the
///   previous one is the part-deep edge of the hole and the candidate
///   starts there); it ends at the first block that climbs back to within
///   6 dB of the reference in a single step, again allowing one part-deep
///   edge block after the last deep one. candidates
///   longer than 500 ms, or that never recover, are dropped (fades and
///   scene changes, not dropouts). depth_db = reference − min level inside
/// - a hole that overlaps a DigitalSilence is never also a LevelDrop
/// - unit tests must cover: white noise at −20 dBFS with 100 ms of zeros at
///   3.0 s → one DigitalSilence ≈ 3.00–3.10; same noise with 100 ms at
///   −70 dBFS instead → one LevelDrop with depth ≈ 50; a 2 s linear fade
///   to silence at the end → no LevelDrop; speech-like bursts: 300 ms of
///   noise at −20 then 400 ms at −50 repeating → nothing (speech pauses
///   are shallower than 40 dB); an event split across two feed() calls →
///   one event
pub struct DropoutDetector {
    channels: usize,
    sample_rate: u32,
    block_frames: u64,
    silence_min_frames: u64,
    /// block being filled: sum of squares, samples so far, all silent so far
    sum_sq: f64,
    samples: u64,
    all_silent: bool,
    block_start: u64,
    /// the frame being filled: channels so far, all silent so far
    frame: u64,
    frame_channels: usize,
    frame_silent: bool,
    seen_signal: bool,
    /// levels of the latest blocks with sound, for what a silence fell from
    recent: VecDeque<f64>,
    /// the latest digital silence that counted, in frames
    last_silence: Option<(u64, u64)>,
    /// levels of the latest non-silent blocks outside any event
    reference: VecDeque<f64>,
    prev: Option<Block>,
    /// level of the block before `prev`
    before_prev_level: Option<f64>,
    /// whether `prev` went into the reference
    prev_in_reference: bool,
    silent_run: Option<SilentRun>,
    candidate: Option<Candidate>,
    events: Vec<Dropout>,
}

impl DropoutDetector {
    pub fn new(channels: usize, sample_rate: u32) -> Self {
        let sample_rate = sample_rate.max(1);
        let block_frames = ((BLOCK_SECONDS * f64::from(sample_rate)).round() as u64).max(1);
        Self {
            channels,
            sample_rate,
            block_frames,
            silence_min_frames: (SILENCE_MIN_SECONDS * f64::from(sample_rate)).round() as u64,
            sum_sq: 0.0,
            samples: 0,
            all_silent: true,
            block_start: 0,
            frame: 0,
            frame_channels: 0,
            frame_silent: true,
            seen_signal: false,
            recent: VecDeque::with_capacity(FELL_FROM_BLOCKS),
            last_silence: None,
            reference: VecDeque::with_capacity(REFERENCE_BLOCKS),
            prev: None,
            before_prev_level: None,
            prev_in_reference: false,
            silent_run: None,
            candidate: None,
            events: Vec::new(),
        }
    }

    pub fn feed(&mut self, interleaved: &[f32]) {
        if self.channels == 0 {
            return;
        }
        let block_samples = self.block_frames * self.channels as u64;
        for &x in interleaved {
            let silent = x.abs() < SILENCE_THRESHOLD;
            self.sum_sq += f64::from(x) * f64::from(x);
            self.all_silent &= silent;
            self.frame_silent &= silent;
            self.samples += 1;
            self.frame_channels += 1;
            if self.frame_channels == self.channels {
                self.close_frame();
            }
            if self.samples == block_samples {
                self.close_block();
            }
        }
    }

    fn close_frame(&mut self) {
        let f = self.frame;
        self.frame += 1;
        if self.frame_silent {
            if self.silent_run.is_none() {
                let fell_from = (!self.recent.is_empty())
                    .then(|| self.recent.iter().sum::<f64>() / self.recent.len() as f64);
                self.silent_run = Some(SilentRun {
                    start: f,
                    after_signal: self.seen_signal,
                    fell_from,
                });
            }
        } else {
            self.close_silent_run(f);
            self.seen_signal = true;
        }
        self.frame_channels = 0;
        self.frame_silent = true;
    }

    pub fn finish(mut self) -> DropoutsResult {
        // the decoder's last chunk may end mid block, so the tail still counts
        if self.samples > 0 {
            self.close_block();
        }
        self.close_silent_run(self.frame);
        // a candidate still open never recovered: a fade out, not a hole
        self.candidate = None;
        self.events
            .sort_by(|a, b| a.range.start.total_cmp(&b.range.start));
        DropoutsResult {
            events: self.events,
        }
    }

    fn close_block(&mut self) {
        let frames = self.samples.div_ceil(self.channels as u64);
        let mean_sq = self.sum_sq / self.samples as f64;
        let level = if mean_sq > 0.0 {
            10.0 * mean_sq.log10()
        } else {
            ZERO_LEVEL_DB
        };
        let block = Block {
            start: self.block_start,
            end: self.block_start + frames,
            level,
            silent: self.all_silent,
        };
        self.sum_sq = 0.0;
        self.samples = 0;
        self.all_silent = true;
        self.block_start = block.end;
        self.on_block(block);
    }

    fn on_block(&mut self, b: Block) {
        if !b.silent {
            if self.recent.len() == FELL_FROM_BLOCKS {
                self.recent.pop_front();
            }
            self.recent.push_back(b.level);
        }

        if let Some(mut c) = self.candidate.take() {
            if b.level >= c.reference - RECOVERED_DB {
                if self.silence_overlaps(c.start, b.start) {
                    // the silence event already covers this hole
                } else if c.blocks_since_deep <= RECOVERY_MAX_TRANSITION_BLOCKS {
                    self.events.push(Dropout {
                        range: self.range(c.start, b.start),
                        kind: DropoutKind::LevelDrop,
                        depth_db: c.reference - c.min_level,
                        reference_db: c.reference,
                    });
                } else {
                    // crept back up: a fade in, so those blocks were normal
                    self.extend_reference(c.levels);
                }
            } else if c.blocks >= MAX_DROP_BLOCKS {
                // too long for a dropout, the quieter level is the new normal
                self.extend_reference(c.levels);
            } else {
                c.blocks += 1;
                c.min_level = c.min_level.min(b.level);
                if !b.silent {
                    c.levels.push(b.level);
                }
                if b.level <= c.reference - DROP_DB {
                    c.blocks_since_deep = 0;
                } else {
                    c.blocks_since_deep += 1;
                }
                self.candidate = Some(c);
                self.advance(b, false);
                return;
            }
        }

        if let Some(c) = self.start_candidate(&b) {
            self.candidate = Some(c);
            self.advance(b, false);
        } else if !b.silent {
            // silent blocks never feed the reference, so a long stretch of
            // digital silence cannot drag it down
            self.push_reference(b.level);
            self.advance(b, true);
        } else {
            self.advance(b, false);
        }
    }

    /// a deep block right after one near the reference starts a candidate.
    /// like on the way back up, the hole rarely starts on a block edge: when
    /// it starts a few frames into the previous block, that block is neither
    /// near nor deep, so the one before it stands in and the candidate
    /// starts at the part-deep block
    fn start_candidate(&mut self, b: &Block) -> Option<Candidate> {
        let reference = self.reference_level()?;
        let prev = self.prev?;
        if b.level > reference - DROP_DB {
            return None;
        }
        let near = |level: f64| (level - reference).abs() <= NEAR_REFERENCE_DB;
        let mut levels = Vec::new();
        let (start, reference, blocks) = if near(prev.level) {
            (b.start, reference, 1)
        } else if prev.level > reference - DROP_DB && self.before_prev_level.is_some_and(near) {
            // the edge block belongs to the hole, so take it back out of
            // the reference it was averaged into
            if self.prev_in_reference {
                self.reference.pop_back();
            }
            levels.push(prev.level);
            (prev.start, self.reference_level().unwrap_or(reference), 2)
        } else {
            return None;
        };
        if !b.silent {
            levels.push(b.level);
        }
        Some(Candidate {
            start,
            reference,
            min_level: b.level,
            blocks,
            levels,
            blocks_since_deep: 0,
        })
    }

    fn advance(&mut self, b: Block, in_reference: bool) {
        self.before_prev_level = self.prev.map(|p| p.level);
        self.prev = Some(b);
        self.prev_in_reference = in_reference;
    }

    /// ends the silence being followed at frame `end`
    fn close_silent_run(&mut self, end: u64) {
        let Some(run) = self.silent_run.take() else {
            return;
        };
        if end - run.start >= self.silence_min_frames.max(1) {
            self.events.push(Dropout {
                range: self.range(run.start, end),
                kind: DropoutKind::DigitalSilence,
                depth_db: if run.after_signal { f64::INFINITY } else { 0.0 },
                reference_db: run.fell_from.unwrap_or(f64::NEG_INFINITY),
            });
            self.last_silence = Some((run.start, end));
        }
    }

    /// whether a digital silence that counts, finished or still going,
    /// overlaps frames start..end
    fn silence_overlaps(&self, start: u64, end: u64) -> bool {
        let open = self
            .silent_run
            .as_ref()
            .filter(|r| self.frame - r.start >= self.silence_min_frames.max(1))
            .map(|r| (r.start, self.frame));
        [self.last_silence, open]
            .into_iter()
            .flatten()
            .any(|(s, e)| s < end && e > start)
    }

    fn reference_level(&self) -> Option<f64> {
        if self.reference.is_empty() {
            return None;
        }
        Some(self.reference.iter().sum::<f64>() / self.reference.len() as f64)
    }

    fn push_reference(&mut self, level: f64) {
        if self.reference.len() == REFERENCE_BLOCKS {
            self.reference.pop_front();
        }
        self.reference.push_back(level);
    }

    fn extend_reference(&mut self, levels: Vec<f64>) {
        for level in levels {
            self.push_reference(level);
        }
    }

    fn range(&self, start: u64, end: u64) -> TimeRange {
        let rate = f64::from(self.sample_rate);
        TimeRange::new(start as f64 / rate, end as f64 / rate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::CHUNK_FRAMES;

    const SR: u32 = 48_000;

    /// xorshift so the tests need no rng crate and stay deterministic
    struct Rng(u32);

    impl Rng {
        /// uniform in [−1, 1]
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            (self.0 as f64 / u32::MAX as f64 * 2.0 - 1.0) as f32
        }
    }

    fn frames(seconds: f64) -> usize {
        (seconds * f64::from(SR)).round() as usize
    }

    /// appends white noise with the given rms level
    fn noise(v: &mut Vec<f32>, rng: &mut Rng, dbfs: f64, seconds: f64) {
        // uniform noise has rms = peak / sqrt(3)
        let peak = (10f64.powf(dbfs / 20.0) * 3f64.sqrt()) as f32;
        v.extend((0..frames(seconds)).map(|_| peak * rng.next()));
    }

    fn zeros(v: &mut Vec<f32>, seconds: f64) {
        v.extend(std::iter::repeat_n(0.0, frames(seconds)));
    }

    fn run(samples: &[f32], channels: usize, chunk: usize) -> DropoutsResult {
        let mut d = DropoutDetector::new(channels, SR);
        for c in samples.chunks(chunk) {
            d.feed(c);
        }
        d.finish()
    }

    fn mono(samples: &[f32]) -> DropoutsResult {
        run(samples, 1, samples.len().max(1))
    }

    fn summary(r: &DropoutsResult) -> Vec<(DropoutKind, f64, f64, f64)> {
        r.events
            .iter()
            .map(|e| (e.kind, e.range.start, e.range.end, e.depth_db))
            .collect()
    }

    fn near(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    /// −20 dBFS noise with `hole` written over 3.00–3.10
    fn noise_with_hole(hole: impl FnOnce(&mut Vec<f32>, &mut Rng)) -> Vec<f32> {
        let mut rng = Rng(0x9e37_79b9);
        let mut v = Vec::new();
        noise(&mut v, &mut rng, -20.0, 3.0);
        hole(&mut v, &mut rng);
        noise(&mut v, &mut rng, -20.0, 2.0);
        v
    }

    #[test]
    fn zeros_in_noise_are_one_digital_silence() {
        let v = noise_with_hole(|v, _| zeros(v, 0.1));
        let r = mono(&v);
        assert_eq!(r.events.len(), 1, "{:?}", r.events);
        let e = &r.events[0];
        assert_eq!(e.kind, DropoutKind::DigitalSilence);
        assert!(near(e.range.start, 3.0, 0.005), "{:?}", e.range);
        assert!(near(e.range.end, 3.1, 0.005), "{:?}", e.range);
        assert_eq!(e.depth_db, f64::INFINITY);
    }

    #[test]
    fn deep_quiet_patch_is_a_level_drop() {
        let v = noise_with_hole(|v, rng| noise(v, rng, -70.0, 0.1));
        let r = mono(&v);
        assert_eq!(r.events.len(), 1, "{:?}", r.events);
        let e = &r.events[0];
        assert_eq!(e.kind, DropoutKind::LevelDrop);
        assert!(near(e.range.start, 3.0, 0.005), "{:?}", e.range);
        assert!(near(e.range.end, 3.1, 0.005), "{:?}", e.range);
        assert!(near(e.depth_db, 50.0, 2.0), "{}", e.depth_db);
    }

    #[test]
    fn fade_to_silence_is_not_a_drop() {
        let mut rng = Rng(7);
        let mut v = Vec::new();
        noise(&mut v, &mut rng, -20.0, 3.0);
        let mut fade = Vec::new();
        noise(&mut fade, &mut rng, -20.0, 2.0);
        let n = fade.len() as f32;
        v.extend(
            fade.iter()
                .enumerate()
                .map(|(i, x)| x * (1.0 - i as f32 / n)),
        );
        let r = mono(&v);
        assert!(r.events.is_empty(), "{:?}", r.events);
    }

    #[test]
    fn speech_like_bursts_are_not_drops() {
        let mut rng = Rng(42);
        let mut v = Vec::new();
        for _ in 0..15 {
            noise(&mut v, &mut rng, -20.0, 0.3);
            noise(&mut v, &mut rng, -50.0, 0.4);
        }
        let r = mono(&v);
        assert!(r.events.is_empty(), "{:?}", r.events);
    }

    #[test]
    fn events_split_across_feeds_match_one_feed() {
        let drop = noise_with_hole(|v, rng| noise(v, rng, -70.0, 0.1));
        let silence = noise_with_hole(|v, _| zeros(v, 0.1));
        for v in [&drop, &silence] {
            let whole = mono(v);
            assert_eq!(whole.events.len(), 1);
            // 3.0 s and 3.1 s both fall inside the chunk starting at 147456
            // frames, so the hole straddles two feed() calls
            let chunked = run(v, 1, CHUNK_FRAMES);
            assert_eq!(summary(&chunked), summary(&whole));
            let ragged = run(v, 1, 1001);
            assert_eq!(summary(&ragged), summary(&whole));
        }
    }

    #[test]
    fn stereo_split_mid_frame_keeps_blocks_aligned() {
        let left = noise_with_hole(|v, rng| noise(v, rng, -70.0, 0.1));
        let right = noise_with_hole(|v, _| zeros(v, 0.1));
        let stereo: Vec<f32> = left
            .iter()
            .zip(&right)
            .flat_map(|(&l, &r)| [l, r])
            .collect();
        let whole = run(&stereo, 2, stereo.len());
        assert_eq!(whole.events.len(), 1, "{:?}", whole.events);
        assert_eq!(whole.events[0].kind, DropoutKind::LevelDrop);
        let odd = run(&stereo, 2, 2 * CHUNK_FRAMES + 1);
        assert_eq!(summary(&odd), summary(&whole));
    }

    #[test]
    fn head_and_tail_silence_are_reported() {
        let mut rng = Rng(3);
        let mut v = Vec::new();
        zeros(&mut v, 0.5);
        noise(&mut v, &mut rng, -20.0, 2.0);
        // ends mid block, so the partial block closes in finish()
        zeros(&mut v, 0.5013);
        let r = mono(&v);
        assert_eq!(r.events.len(), 2, "{:?}", r.events);
        let (head, tail) = (&r.events[0], &r.events[1]);
        assert_eq!(head.kind, DropoutKind::DigitalSilence);
        assert_eq!(head.depth_db, 0.0);
        assert_eq!(head.range.start, 0.0);
        assert!(near(head.range.end, 0.5, 1e-9));
        assert_eq!(tail.kind, DropoutKind::DigitalSilence);
        assert_eq!(tail.depth_db, f64::INFINITY);
        assert!(near(tail.range.start, 2.5, 1e-9));
        assert_eq!(tail.range.end, v.len() as f64 / f64::from(SR));
    }

    #[test]
    fn silence_needs_twenty_ms() {
        // 15 ms of zeros is too short for digital silence but still a hole
        let r = mono(&noise_with_hole(|v, _| zeros(v, 0.015)));
        assert_eq!(r.events.len(), 1, "{:?}", r.events);
        assert_eq!(r.events[0].kind, DropoutKind::LevelDrop);
        assert!(r.events[0].depth_db > 150.0);

        let r = mono(&noise_with_hole(|v, _| zeros(v, 0.02)));
        assert_eq!(r.events.len(), 1, "{:?}", r.events);
        assert_eq!(r.events[0].kind, DropoutKind::DigitalSilence);
    }

    #[test]
    fn long_quiet_stretch_is_a_scene_change() {
        let r = mono(&noise_with_hole(|v, rng| noise(v, rng, -70.0, 1.0)));
        assert!(r.events.is_empty(), "{:?}", r.events);
    }

    #[test]
    fn drop_that_never_recovers_is_ignored() {
        let mut rng = Rng(11);
        let mut v = Vec::new();
        noise(&mut v, &mut rng, -20.0, 2.0);
        noise(&mut v, &mut rng, -70.0, 0.2);
        let r = mono(&v);
        assert!(r.events.is_empty(), "{:?}", r.events);
    }

    #[test]
    fn gradual_recovery_is_a_fade_in() {
        let v = noise_with_hole(|v, rng| {
            noise(v, rng, -70.0, 0.1);
            // 50 ms ramp from −70 back up towards −20
            let mut ramp = Vec::new();
            noise(&mut ramp, rng, -20.0, 0.05);
            let n = ramp.len() as f32;
            let floor = 10f32.powf(-50.0 / 20.0);
            v.extend(ramp.iter().enumerate().map(|(i, x)| {
                let t = i as f32 / n;
                x * (floor + (1.0 - floor) * t * t)
            }));
        });
        let r = mono(&v);
        assert!(r.events.is_empty(), "{:?}", r.events);
    }

    #[test]
    fn hole_off_the_block_grid_is_still_found() {
        // starts 100 frames into a block and recovers 200 frames into one,
        // so both edges land in part-deep blocks
        let mut rng = Rng(5);
        let mut v = Vec::new();
        noise(&mut v, &mut rng, -20.0, 3.0);
        v.extend(noise_frames(&mut rng, -20.0, 100));
        v.extend(noise_frames(&mut rng, -70.0, 4900));
        noise(&mut v, &mut rng, -20.0, 1.0);
        let r = mono(&v);
        assert_eq!(r.events.len(), 1, "{:?}", r.events);
        let e = &r.events[0];
        assert_eq!(e.kind, DropoutKind::LevelDrop);
        assert!(
            near(e.range.start, 144_100.0 / 48_000.0, 0.005),
            "{:?}",
            e.range
        );
        assert!(
            near(e.range.end, 149_000.0 / 48_000.0, 0.005),
            "{:?}",
            e.range
        );
    }

    #[test]
    fn hole_starting_just_after_a_block_edge_is_found() {
        // only 10 loud frames in the first block of the hole, so that block
        // sits about 14 dB under the reference: neither near it nor deep
        let mut rng = Rng(21);
        let mut v = Vec::new();
        noise(&mut v, &mut rng, -20.0, 3.0);
        v.extend(noise_frames(&mut rng, -20.0, 10));
        v.extend(noise_frames(&mut rng, -70.0, 4790));
        noise(&mut v, &mut rng, -20.0, 1.0);
        let r = mono(&v);
        assert_eq!(r.events.len(), 1, "{:?}", r.events);
        let e = &r.events[0];
        assert_eq!(e.kind, DropoutKind::LevelDrop);
        assert!(near(e.range.start, 3.0, 0.005), "{:?}", e.range);
        assert!(near(e.range.end, 3.1, 0.005), "{:?}", e.range);
        assert!(near(e.depth_db, 50.0, 2.0), "{}", e.depth_db);
    }

    #[test]
    fn hole_is_found_wherever_it_falls_in_a_block() {
        // a 100 ms, 50 dB hole starting at every 8th frame of a 240-frame block
        for offset in (0..240).step_by(8) {
            let mut rng = Rng(31 + offset as u32);
            let mut v = Vec::new();
            noise(&mut v, &mut rng, -20.0, 3.0);
            v.extend(noise_frames(&mut rng, -20.0, offset));
            v.extend(noise_frames(&mut rng, -70.0, 4800));
            noise(&mut v, &mut rng, -20.0, 1.0);
            let r = mono(&v);
            assert_eq!(r.events.len(), 1, "offset {offset}: {:?}", r.events);
            let start = (144_000 + offset) as f64 / f64::from(SR);
            assert!(
                near(r.events[0].range.start, start, 0.005),
                "offset {offset}: {:?}",
                r.events[0]
            );
        }
    }

    fn noise_frames(rng: &mut Rng, dbfs: f64, n: usize) -> Vec<f32> {
        let peak = (10f64.powf(dbfs / 20.0) * 3f64.sqrt()) as f32;
        (0..n).map(|_| peak * rng.next()).collect()
    }

    #[test]
    fn long_silence_does_not_drag_the_reference_down() {
        let mut rng = Rng(9);
        let mut v = Vec::new();
        noise(&mut v, &mut rng, -20.0, 2.0);
        zeros(&mut v, 3.0);
        // only 100 ms of signal back, so a reference over the last 500 ms
        // of wall-clock would be mostly silence
        noise(&mut v, &mut rng, -20.0, 0.1);
        noise(&mut v, &mut rng, -70.0, 0.05);
        noise(&mut v, &mut rng, -20.0, 1.0);
        let r = mono(&v);
        assert_eq!(r.events.len(), 2, "{:?}", r.events);
        assert_eq!(r.events[0].kind, DropoutKind::DigitalSilence);
        assert!(near(r.events[0].range.duration(), 3.0, 1e-9));
        assert_eq!(r.events[1].kind, DropoutKind::LevelDrop);
        assert!(
            near(r.events[1].depth_db, 50.0, 2.0),
            "{}",
            r.events[1].depth_db
        );
    }

    #[test]
    fn reference_follows_a_quieter_scene() {
        let mut rng = Rng(13);
        let mut v = Vec::new();
        noise(&mut v, &mut rng, -10.0, 2.0);
        // a cut to a much quieter scene starts a candidate that runs out
        noise(&mut v, &mut rng, -55.0, 2.0);
        // only found if the reference has caught up with the quiet scene
        noise(&mut v, &mut rng, -100.0, 0.1);
        noise(&mut v, &mut rng, -55.0, 1.0);
        noise(&mut v, &mut rng, -10.0, 2.0);
        noise(&mut v, &mut rng, -60.0, 0.1);
        noise(&mut v, &mut rng, -10.0, 1.0);
        let r = mono(&v);
        assert_eq!(r.events.len(), 2, "{:?}", r.events);
        assert!(r.events.iter().all(|e| e.kind == DropoutKind::LevelDrop));
        assert!(
            near(r.events[0].range.start, 4.0, 0.005),
            "{:?}",
            r.events[0]
        );
        assert!(
            near(r.events[0].depth_db, 45.0, 2.0),
            "{}",
            r.events[0].depth_db
        );
        assert!(
            near(r.events[1].range.start, 7.1, 0.005),
            "{:?}",
            r.events[1]
        );
        assert!(
            near(r.events[1].depth_db, 50.0, 2.0),
            "{}",
            r.events[1].depth_db
        );
    }

    #[test]
    fn one_silent_channel_is_not_digital_silence() {
        let mut rng = Rng(17);
        let mut right = Vec::new();
        noise(&mut right, &mut rng, -20.0, 1.0);
        let stereo: Vec<f32> = right.iter().flat_map(|&r| [0.0, r]).collect();
        let r = run(&stereo, 2, CHUNK_FRAMES * 2);
        assert!(r.events.is_empty(), "{:?}", r.events);
    }

    #[test]
    fn block_length_follows_the_sample_rate() {
        assert_eq!(DropoutDetector::new(1, 48_000).block_frames, 240);
        assert_eq!(DropoutDetector::new(1, 96_000).block_frames, 480);
        assert_eq!(DropoutDetector::new(1, 44_100).block_frames, 221);
        assert_eq!(DropoutDetector::new(1, 0).block_frames, 1);
    }

    #[test]
    fn zero_channels_and_empty_input_do_not_panic() {
        let mut d = DropoutDetector::new(0, SR);
        d.feed(&[0.0; 10]);
        assert!(d.finish().events.is_empty());
        assert!(DropoutDetector::new(2, SR).finish().events.is_empty());
    }

    #[test]
    fn twenty_ms_of_silence_counts_at_44_1_khz() {
        // 882 frames is exactly 20 ms but more than four 221-frame blocks
        let rate = 44_100;
        let mut rng = Rng(41);
        let peak = (0.1f64 * 3f64.sqrt()) as f32;
        let mut v: Vec<f32> = (0..3 * rate).map(|_| peak * rng.next()).collect();
        // off the block grid too
        v.extend((0..37).map(|_| peak * rng.next()));
        v.extend(std::iter::repeat_n(0.0, 882));
        v.extend((0..rate).map(|_| peak * rng.next()));
        let mut d = DropoutDetector::new(1, rate as u32);
        d.feed(&v);
        let r = d.finish();
        assert_eq!(r.events.len(), 1, "{:?}", r.events);
        let e = &r.events[0];
        assert_eq!(e.kind, DropoutKind::DigitalSilence);
        let start = f64::from(3 * rate as u32 + 37) / 44_100.0;
        assert!(near(e.range.start, start, 1e-9), "{:?}", e.range);
        assert!(near(e.range.duration(), 0.02, 1e-9), "{:?}", e.range);
    }

    #[test]
    fn silence_after_a_fade_reads_as_quiet() {
        // a 1 s fade from −20 to −80 dBFS, then 100 ms of digital zero
        let mut rng = Rng(43);
        let mut v = Vec::new();
        noise(&mut v, &mut rng, -20.0, 3.0);
        let n = frames(1.0);
        for i in 0..n {
            let db = -20.0 - 60.0 * i as f64 / n as f64;
            let peak = (10f64.powf(db / 20.0) * 3f64.sqrt()) as f32;
            v.push(peak * rng.next());
        }
        zeros(&mut v, 0.1);
        noise(&mut v, &mut rng, -20.0, 1.0);
        let r = mono(&v);
        let silence = r
            .events
            .iter()
            .find(|e| e.kind == DropoutKind::DigitalSilence)
            .expect("the zeros are a silence");
        assert!(silence.reference_db < -70.0, "{silence:?}");
    }
}
