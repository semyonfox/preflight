//! per-channel level, silent channels, stereo correlation and balance,
//! stretches where one side is much quieter, and 5.1 sanity: the "something
//! is wrong with the mics or the layout" checks

use serde::Serialize;

use crate::layout::{self, ChannelRole};
use crate::types::TimeRange;

#[derive(Debug, Clone, Serialize)]
pub struct ChannelStats {
    pub channel: usize,
    pub role: ChannelRole,
    /// whole-file RMS, dBFS (−inf for silence)
    pub rms_dbfs: f64,
    pub peak_dbfs: f64,
    /// fraction of 400 ms windows with RMS above −60 dBFS
    pub active_ratio: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SilentRange {
    pub channel: usize,
    pub range: TimeRange,
    /// what's left on the channel: power mean over the stretch, dBFS, with
    /// digital silence at the −120 floor
    pub level_dbfs: f64,
    /// 90th minus 10th percentile of its window levels, dB
    pub spread_db: f64,
}

/// a stretch where one side of the front pair is much quieter than the
/// other but not silent
#[derive(Debug, Clone, Serialize)]
pub struct OneSidedRange {
    /// the quieter channel
    pub channel: usize,
    pub range: TimeRange,
    /// power mean over the stretch, dBFS
    pub loud_dbfs: f64,
    pub quiet_dbfs: f64,
    /// how far the quiet side's window levels move over the stretch: the
    /// 90th minus the 10th percentile, dB. steady room tone barely moves,
    /// speech and music swing by 15 dB or more
    pub quiet_spread_db: f64,
}

/// a stretch where left and right pull against each other, so a mono
/// speaker loses the sound
#[derive(Debug, Clone, Serialize)]
pub struct PhaseRange {
    pub range: TimeRange,
    /// mean correlation of the windows that cancel
    pub correlation: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StereoKind {
    Stereo,
    /// both channels carry the same signal
    DualMono,
    /// channels are polarity-inverted copies: cancels when summed to mono
    PhaseInverted,
}

#[derive(Debug, Clone, Serialize)]
pub struct StereoStats {
    pub left: usize,
    pub right: usize,
    /// mean Pearson correlation over windows where both channels are active
    pub correlation: f64,
    /// rms_dbfs(left) − rms_dbfs(right) over windows where either is active
    pub balance_db: f64,
    /// 20·log10(rms(L+R) / (rms(L) + rms(R))): 0 dB for identical channels,
    /// ≈ −3 dB for uncorrelated, strongly negative when summing cancels.
    /// clamped at −60
    pub mono_sum_loss_db: f64,
    pub kind: StereoKind,
}

#[derive(Debug, Clone, Serialize)]
pub struct SurroundStats {
    pub center_active_ratio: f64,
    /// share of LFE energy above 120 Hz (2nd-order Butterworth high-pass);
    /// None when there's no LFE or it's silent. a proper LFE is near 0,
    /// full-band content is a mis-routed channel
    pub lfe_highband_ratio: Option<f64>,
    /// mean rms_dbfs of surround channels minus mean rms_dbfs of L and R;
    /// None when the layout lacks either side
    pub surround_minus_front_db: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChannelsResult {
    pub per_channel: Vec<ChannelStats>,
    /// channels with active_ratio < 0.02 while some other channel has
    /// active_ratio ≥ 0.2
    pub silent_channels: Vec<usize>,
    /// stretches ≥ 5 s where a channel was inactive while another channel
    /// (for a side of the front pair, the other side) was active in the
    /// same windows; not reported for channels already in silent_channels
    pub silent_ranges: Vec<SilentRange>,
    /// stretches ≥ 5 s of the front pair where one side is ≥ 10 dB under
    /// the other while both are active, sorted by start
    pub one_sided: Vec<OneSidedRange>,
    /// stretches ≥ 3 s of the front pair cancelling (correlation under
    /// −0.3), sorted by start
    pub out_of_phase: Vec<PhaseRange>,
    /// for the L/R pair (layout::front_pair); None for mono or Other layouts
    pub stereo: Option<StereoStats>,
    /// for layouts where layout::is_surround; None otherwise
    pub surround: Option<SurroundStats>,
}

/// contract:
/// - windows of 400 ms, hop = window, carried across feed() boundaries; a
///   trailing partial window ≥ 100 ms still counts
/// - per window and channel: RMS and whether it's active (> −60 dBFS)
/// - correlation: Pearson per window where both L and R are active, then
///   the mean; kind: ≥ 0.98 DualMono, ≤ −0.5 PhaseInverted, else Stereo.
///   with no active windows correlation = 0 and kind = Stereo
/// - the LFE high-pass runs on the LFE channel's samples continuously
///   across feeds (filter state persists)
/// - unit tests must cover: identical L and R → DualMono, balance 0,
///   mono_sum_loss ≈ 0; R = −L → PhaseInverted, mono_sum_loss ≤ −40;
///   independent noise → Stereo, mono_sum_loss ≈ −3 ± 0.5; R at −6 dB of L
///   → balance ≈ +6; right channel zero for the whole file → in
///   silent_channels; right channel zero only from 10 s to 20 s of a 30 s
///   file → one SilentRange on channel 1 covering ≈ 10–20 s and not in
///   silent_channels; a 5.1 buffer whose LFE carries a 1 kHz tone →
///   lfe_highband_ratio > 0.9, LFE carrying 40 Hz → < 0.1
/// - one_sided: a window leans when L and R are both active and one is
///   ≥ 10 dB under the other. a stretch runs over leaning windows with the
///   same quiet side, bridging up to 2 s of windows that don't lean (pauses
///   in speech) and ending at a window that leans the other way. it is kept
///   when it spans ≥ 5 s from its first to its last leaning window and at
///   least half its windows lean. levels and spread cover every window in
///   the stretch; a quiet side that is silent in some of them counts at
///   the −120 dB floor, so it doesn't read as steady
/// - silent ranges: a window counts when the channel is inactive and its
///   reference is active. the reference is the other side for a channel of
///   the front pair (centre-only dialogue leaves both sides quiet, which is
///   normal) and any other channel otherwise. windows where the reference
///   is quiet too (pauses) bridge up to 2 s without ending the stretch; the
///   channel turning active ends it. a stretch spans its first to its last
///   counting window, and is kept when it lasts ≥ 5 s and the reference's
///   mean level over it is ≥ 20 dB above the channel's
/// - silent ranges carry the same level and spread for the silent channel,
///   so faint room tone (−70 dBFS, steady) can be told from digital zero
/// - out_of_phase: the per-window correlation of the front pair, where both
///   sides are active. a stretch runs over windows under −0.3, bridging up
///   to 2 s of windows where a side is quiet and ending at one that isn't
///   under −0.3. kept when it spans ≥ 3 s, first to last cancelling window.
///   the whole-film figure averages a flipped music cue away
/// - unit tests must also cover: right at −25 dB of left from 10 s to 20 s
///   → one stretch on channel 1 at ≈ 10–20 s with a small spread; the same
///   for 4 s → none; speech-like bursts with 1 s pauses on one side → one
///   stretch, not several; right at −6 dB of left all along → none
pub struct ChannelAnalyser {
    roles: Vec<ChannelRole>,
    sample_rate: u32,
    channels: usize,
    window_frames: usize,
    min_partial_frames: usize,
    frames_total: u64,

    // whole-file accumulators, per channel
    sum_sq: Vec<f64>,
    peak: Vec<f32>,

    // current window
    win_frames: usize,
    win_sq: Vec<f64>,
    win_pair: PairSums,

    /// mean square per closed window, flat: windows × channels
    power: Vec<f64>,
    windows: usize,

    pair: Option<(usize, usize)>,
    /// sum over the file of (L + R)², for the mono sum
    mono_sum_sq: f64,
    corr_sum: f64,
    corr_windows: usize,
    /// each window's correlation, NaN where a side was quiet
    window_corr: Vec<f32>,
    balance_left_sq: f64,
    balance_right_sq: f64,
    balance_frames: u64,

    lfe: Option<usize>,
    lfe_filter: Biquad,
    lfe_hp_sq: f64,
}

/// sums for one window's Pearson correlation
#[derive(Debug, Clone, Copy, Default)]
struct PairSums {
    l: f64,
    r: f64,
    ll: f64,
    rr: f64,
    lr: f64,
}

impl PairSums {
    fn correlation(&self, n: f64) -> Option<f64> {
        let cov = n * self.lr - self.l * self.r;
        let var_l = n * self.ll - self.l * self.l;
        let var_r = n * self.rr - self.r * self.r;
        let denom = (var_l * var_r).sqrt();
        // a dc-only window has no variance, so no meaningful correlation
        (denom > 0.0 && denom.is_finite()).then(|| (cov / denom).clamp(-1.0, 1.0))
    }
}

/// rms above −60 dBFS
const ACTIVE_DBFS: f64 = -60.0;
const WINDOW_SECONDS: f64 = 0.4;
const MIN_PARTIAL_SECONDS: f64 = 0.1;
const DUAL_MONO_CORRELATION: f64 = 0.98;
const PHASE_INVERTED_CORRELATION: f64 = -0.5;
const MIN_SILENT_RANGE_SECONDS: f64 = 5.0;
/// over a silent range its reference is at least this much louder: in a
/// quiet passage both sides hover round the activity line, a few dB apart,
/// and neither has dropped out
const SILENT_RANGE_MARGIN_DB: f64 = 20.0;
const ONE_SIDED_DB: f64 = 10.0;
const MIN_ONE_SIDED_SECONDS: f64 = 5.0;
const ONE_SIDED_GAP_SECONDS: f64 = 2.0;
/// a window this anti-correlated loses a lot of its sound in mono
const OUT_OF_PHASE_CORRELATION: f64 = -0.3;
const MIN_OUT_OF_PHASE_SECONDS: f64 = 3.0;
const SILENT_CHANNEL_MAX_ACTIVE: f64 = 0.02;
const OTHER_CHANNEL_MIN_ACTIVE: f64 = 0.2;
pub(crate) const MONO_SUM_LOSS_FLOOR_DB: f64 = -60.0;
const LFE_HIGHPASS_HZ: f64 = 120.0;
// differences between levels (balance, surround vs front) treat silence as
// this rather than −inf, so they stay finite and serialise as numbers
const DIFF_FLOOR_DBFS: f64 = -120.0;

impl ChannelAnalyser {
    pub fn new(roles: &[ChannelRole], sample_rate: u32) -> Self {
        let channels = roles.len();
        let rate = f64::from(sample_rate);
        let window_frames = ((WINDOW_SECONDS * rate).round() as usize).max(1);
        let min_partial_frames = ((MIN_PARTIAL_SECONDS * rate).round() as usize).max(1);
        let pair = layout::front_pair(roles);
        let lfe = if layout::is_surround(roles) {
            layout::index_of(roles, ChannelRole::Lfe)
        } else {
            None
        };
        Self {
            roles: roles.to_vec(),
            sample_rate,
            channels,
            window_frames,
            min_partial_frames,
            frames_total: 0,
            sum_sq: vec![0.0; channels],
            peak: vec![0.0; channels],
            win_frames: 0,
            win_sq: vec![0.0; channels],
            win_pair: PairSums::default(),
            power: Vec::new(),
            windows: 0,
            pair,
            mono_sum_sq: 0.0,
            corr_sum: 0.0,
            corr_windows: 0,
            window_corr: Vec::new(),
            balance_left_sq: 0.0,
            balance_right_sq: 0.0,
            balance_frames: 0,
            lfe,
            lfe_filter: Biquad::highpass(LFE_HIGHPASS_HZ, rate),
            lfe_hp_sq: 0.0,
        }
    }

    /// whole interleaved frames; a trailing partial frame is ignored
    pub fn feed(&mut self, interleaved: &[f32]) {
        if self.channels == 0 {
            return;
        }
        for frame in interleaved.chunks_exact(self.channels) {
            for (c, &x) in frame.iter().enumerate() {
                let v = f64::from(x);
                let sq = v * v;
                self.sum_sq[c] += sq;
                self.win_sq[c] += sq;
                let a = x.abs();
                if a > self.peak[c] {
                    self.peak[c] = a;
                }
            }
            if let Some((li, ri)) = self.pair {
                let l = f64::from(frame[li]);
                let r = f64::from(frame[ri]);
                let p = &mut self.win_pair;
                p.l += l;
                p.r += r;
                p.ll += l * l;
                p.rr += r * r;
                p.lr += l * r;
                self.mono_sum_sq += (l + r) * (l + r);
            }
            if let Some(i) = self.lfe {
                let y = self.lfe_filter.process(f64::from(frame[i]));
                self.lfe_hp_sq += y * y;
            }
            self.frames_total += 1;
            self.win_frames += 1;
            if self.win_frames == self.window_frames {
                self.close_window();
            }
        }
    }

    fn close_window(&mut self) {
        let n = self.win_frames;
        if n >= self.min_partial_frames {
            self.power
                .extend(self.win_sq.iter().map(|&sq| sq / n as f64));
            self.windows += 1;

            if let Some((li, ri)) = self.pair {
                let w = self.windows - 1;
                let left_on = self.is_active(w, li);
                let right_on = self.is_active(w, ri);
                let r = (left_on && right_on)
                    .then(|| self.win_pair.correlation(n as f64))
                    .flatten();
                if let Some(r) = r {
                    self.corr_sum += r;
                    self.corr_windows += 1;
                }
                self.window_corr.push(r.map_or(f32::NAN, |r| r as f32));
                if left_on || right_on {
                    self.balance_left_sq += self.win_sq[li];
                    self.balance_right_sq += self.win_sq[ri];
                    self.balance_frames += n as u64;
                }
            }
        }
        self.win_frames = 0;
        self.win_sq.iter_mut().for_each(|s| *s = 0.0);
        self.win_pair = PairSums::default();
    }

    pub fn finish(mut self) -> ChannelsResult {
        if self.win_frames > 0 {
            self.close_window();
        }

        let frames = self.frames_total as f64;
        let per_channel: Vec<ChannelStats> = (0..self.channels)
            .map(|c| ChannelStats {
                channel: c,
                role: self.roles[c],
                rms_dbfs: if frames > 0.0 {
                    power_to_db(self.sum_sq[c] / frames)
                } else {
                    f64::NEG_INFINITY
                },
                peak_dbfs: amplitude_to_db(f64::from(self.peak[c])),
                active_ratio: self.active_ratio(c),
            })
            .collect();

        let silent_channels: Vec<usize> = per_channel
            .iter()
            .filter(|s| {
                s.active_ratio < SILENT_CHANNEL_MAX_ACTIVE
                    && per_channel.iter().any(|o| {
                        o.channel != s.channel && o.active_ratio >= OTHER_CHANNEL_MIN_ACTIVE
                    })
            })
            .map(|s| s.channel)
            .collect();

        let silent_ranges = self.silent_ranges(&silent_channels);
        let one_sided = self.one_sided();
        let out_of_phase = self.out_of_phase();
        let stereo = self.stereo_stats();
        let surround = layout::is_surround(&self.roles).then(|| self.surround_stats(&per_channel));

        ChannelsResult {
            per_channel,
            silent_channels,
            silent_ranges,
            one_sided,
            out_of_phase,
            stereo,
            surround,
        }
    }

    fn out_of_phase(&self) -> Vec<PhaseRange> {
        let rate = f64::from(self.sample_rate.max(1));
        let window_seconds = self.window_frames as f64 / rate;
        let max_gap = (ONE_SIDED_GAP_SECONDS / window_seconds).round() as usize;
        // (first, last cancelling window, their correlations summed, count)
        let mut runs: Vec<(usize, usize, f64, usize)> = Vec::new();
        let mut run: Option<(usize, usize, f64, usize)> = None;
        for (w, &r) in self.window_corr.iter().enumerate() {
            if r.is_nan() {
                if run.is_some_and(|r| w - r.1 > max_gap) {
                    runs.extend(run.take());
                }
            } else if f64::from(r) < OUT_OF_PHASE_CORRELATION {
                match run.as_mut() {
                    Some(x) => {
                        x.1 = w;
                        x.2 += f64::from(r);
                        x.3 += 1;
                    }
                    None => run = Some((w, w, f64::from(r), 1)),
                }
            } else {
                runs.extend(run.take());
            }
        }
        runs.extend(run);
        runs.into_iter()
            .filter_map(|(first, last, sum, n)| {
                let range = self.window_range(first, last);
                (range.duration() >= MIN_OUT_OF_PHASE_SECONDS - 1e-9).then(|| PhaseRange {
                    range,
                    correlation: sum / n as f64,
                })
            })
            .collect()
    }

    fn power(&self, window: usize, channel: usize) -> f64 {
        self.power[window * self.channels + channel]
    }

    fn is_active(&self, window: usize, channel: usize) -> bool {
        self.power(window, channel) > db_to_power(ACTIVE_DBFS)
    }

    /// a channel over windows first..=last: power mean in dBFS, and the
    /// 90th minus 10th percentile of its window levels
    fn level(&self, channel: usize, first: usize, last: usize) -> (f64, f64) {
        let span = (last - first + 1) as f64;
        let mean = (first..=last).map(|w| self.power(w, channel)).sum::<f64>() / span;
        let mut levels: Vec<f64> = (first..=last)
            .map(|w| floored_db(self.power(w, channel)))
            .collect();
        levels.sort_by(f64::total_cmp);
        let at = |q: f64| levels[((levels.len() - 1) as f64 * q).round() as usize];
        (floored_db(mean), at(0.9) - at(0.1))
    }

    fn active_ratio(&self, channel: usize) -> f64 {
        if self.windows == 0 {
            return 0.0;
        }
        let on = (0..self.windows)
            .filter(|&w| self.is_active(w, channel))
            .count();
        on as f64 / self.windows as f64
    }

    fn window_range(&self, first: usize, last: usize) -> TimeRange {
        let rate = f64::from(self.sample_rate.max(1));
        let start = (first * self.window_frames) as f64 / rate;
        let end_frames = (((last + 1) * self.window_frames) as u64).min(self.frames_total);
        TimeRange::new(start, end_frames as f64 / rate)
    }

    fn silent_ranges(&self, skip: &[usize]) -> Vec<SilentRange> {
        let rate = f64::from(self.sample_rate.max(1));
        let window_seconds = self.window_frames as f64 / rate;
        let max_gap = (ONE_SIDED_GAP_SECONDS / window_seconds).round() as usize;
        let mut out = Vec::new();
        for c in (0..self.channels).filter(|c| !skip.contains(c)) {
            let partner = self
                .pair
                .and_then(|(l, r)| [(l, r), (r, l)].into_iter().find(|p| p.0 == c))
                .map(|(_, other)| other);
            let reference_active = |w: usize| match partner {
                Some(o) => self.is_active(w, o),
                None => (0..self.channels).any(|o| o != c && self.is_active(w, o)),
            };
            let mut runs: Vec<(usize, usize)> = Vec::new();
            // (first, last) counting window
            let mut run: Option<(usize, usize)> = None;
            for w in 0..self.windows {
                if self.is_active(w, c) {
                    runs.extend(run.take());
                } else if reference_active(w) {
                    match run.as_mut() {
                        Some(r) => r.1 = w,
                        None => run = Some((w, w)),
                    }
                } else if run.is_some_and(|r| w - r.1 > max_gap) {
                    runs.extend(run.take());
                }
            }
            runs.extend(run);
            for (first, last) in runs {
                let range = self.window_range(first, last);
                if range.duration() < MIN_SILENT_RANGE_SECONDS - 1e-9 {
                    continue;
                }
                let (level_dbfs, spread_db) = self.level(c, first, last);
                let reference = match partner {
                    Some(o) => self.level(o, first, last).0,
                    None => (0..self.channels)
                        .filter(|&o| o != c)
                        .map(|o| self.level(o, first, last).0)
                        .fold(f64::NEG_INFINITY, f64::max),
                };
                if reference - level_dbfs < SILENT_RANGE_MARGIN_DB {
                    continue;
                }
                out.push(SilentRange {
                    channel: c,
                    range,
                    level_dbfs,
                    spread_db,
                });
            }
        }
        out.sort_by(|a, b| a.range.start.total_cmp(&b.range.start));
        out
    }

    /// the quiet channel of a window that leans, None otherwise
    fn leaning(&self, w: usize) -> Option<usize> {
        let (li, ri) = self.pair?;
        if !(self.is_active(w, li) && self.is_active(w, ri)) {
            return None;
        }
        let diff = floored_db(self.power(w, li)) - floored_db(self.power(w, ri));
        if diff >= ONE_SIDED_DB {
            Some(ri)
        } else if diff <= -ONE_SIDED_DB {
            Some(li)
        } else {
            None
        }
    }

    fn one_sided(&self) -> Vec<OneSidedRange> {
        let Some((li, ri)) = self.pair else {
            return Vec::new();
        };
        let rate = f64::from(self.sample_rate.max(1));
        let window_seconds = self.window_frames as f64 / rate;
        let max_gap = (ONE_SIDED_GAP_SECONDS / window_seconds).round() as usize;

        // (quiet channel, first, last leaning window, leaning windows)
        let mut runs: Vec<(usize, usize, usize, usize)> = Vec::new();
        let mut run: Option<(usize, usize, usize, usize)> = None;
        for w in 0..self.windows {
            match (self.leaning(w), run.as_mut()) {
                (Some(q), Some(r)) if r.0 == q => {
                    r.2 = w;
                    r.3 += 1;
                }
                (Some(q), _) => {
                    runs.extend(run.take());
                    run = Some((q, w, w, 1));
                }
                (None, Some(r)) if w - r.2 > max_gap => runs.extend(run.take()),
                (None, _) => {}
            }
        }
        runs.extend(run);

        runs.into_iter()
            .filter_map(|(quiet, first, last, leaning)| {
                let range = self.window_range(first, last);
                let span = last - first + 1;
                if range.duration() < MIN_ONE_SIDED_SECONDS - 1e-9 || leaning * 2 < span {
                    return None;
                }
                let loud = if quiet == li { ri } else { li };
                let (quiet_dbfs, quiet_spread_db) = self.level(quiet, first, last);
                Some(OneSidedRange {
                    channel: quiet,
                    range,
                    loud_dbfs: self.level(loud, first, last).0,
                    quiet_dbfs,
                    quiet_spread_db,
                })
            })
            .collect()
    }

    fn stereo_stats(&self) -> Option<StereoStats> {
        let (left, right) = self.pair?;

        let correlation = if self.corr_windows > 0 {
            self.corr_sum / self.corr_windows as f64
        } else {
            0.0
        };
        let kind = if self.corr_windows == 0 {
            StereoKind::Stereo
        } else if correlation >= DUAL_MONO_CORRELATION {
            StereoKind::DualMono
        } else if correlation <= PHASE_INVERTED_CORRELATION {
            StereoKind::PhaseInverted
        } else {
            StereoKind::Stereo
        };

        let balance_db = if self.balance_frames > 0 {
            let n = self.balance_frames as f64;
            floored_db(self.balance_left_sq / n) - floored_db(self.balance_right_sq / n)
        } else {
            0.0
        };

        // the frame count cancels out of the ratio, so raw energies will do
        let el = self.sum_sq[left];
        let er = self.sum_sq[right];
        let denom = el.sqrt() + er.sqrt();
        let mono_sum_loss_db = if denom > 0.0 {
            (20.0 * (self.mono_sum_sq.sqrt() / denom).log10()).max(MONO_SUM_LOSS_FLOOR_DB)
        } else {
            0.0
        };

        Some(StereoStats {
            left,
            right,
            correlation,
            balance_db,
            mono_sum_loss_db,
            kind,
        })
    }

    fn surround_stats(&self, per_channel: &[ChannelStats]) -> SurroundStats {
        use ChannelRole::*;
        let center_active_ratio = layout::index_of(&self.roles, Center)
            .map(|c| per_channel[c].active_ratio)
            .unwrap_or(0.0);

        let lfe_highband_ratio = match self.lfe {
            Some(i) if per_channel[i].active_ratio > 0.0 && self.sum_sq[i] > 0.0 => {
                Some((self.lfe_hp_sq / self.sum_sq[i]).clamp(0.0, 1.0))
            }
            _ => None,
        };

        let mean_db = |wanted: &[ChannelRole]| -> Option<f64> {
            let levels: Vec<f64> = per_channel
                .iter()
                .filter(|s| wanted.contains(&s.role))
                .map(|s| s.rms_dbfs.max(DIFF_FLOOR_DBFS))
                .collect();
            (!levels.is_empty()).then(|| levels.iter().sum::<f64>() / levels.len() as f64)
        };
        let surround_minus_front_db = match (
            mean_db(&[LeftSurround, RightSurround, LeftBack, RightBack]),
            mean_db(&[Left, Right]),
        ) {
            (Some(s), Some(f)) => Some(s - f),
            _ => None,
        };

        SurroundStats {
            center_active_ratio,
            lfe_highband_ratio,
            surround_minus_front_db,
        }
    }
}

fn db_to_power(db: f64) -> f64 {
    10f64.powf(db / 10.0)
}

fn power_to_db(power: f64) -> f64 {
    if power > 0.0 {
        10.0 * power.log10()
    } else {
        f64::NEG_INFINITY
    }
}

fn amplitude_to_db(amplitude: f64) -> f64 {
    if amplitude > 0.0 {
        20.0 * amplitude.log10()
    } else {
        f64::NEG_INFINITY
    }
}

fn floored_db(power: f64) -> f64 {
    power_to_db(power).max(DIFF_FLOOR_DBFS)
}

/// RBJ cookbook biquad, transposed direct form II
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
    /// 2nd-order Butterworth (Q = 1/√2) high-pass
    fn highpass(cutoff_hz: f64, sample_rate: f64) -> Self {
        let rate = sample_rate.max(1.0);
        // keep the cutoff under nyquist so silly rates don't produce nan
        let f0 = cutoff_hz.min(rate * 0.45);
        let w0 = std::f64::consts::TAU * f0 / rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        let a0 = 1.0 + alpha;
        Self {
            b0: (1.0 + cos) / 2.0 / a0,
            b1: -(1.0 + cos) / a0,
            b2: (1.0 + cos) / 2.0 / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::channel_roles;
    use std::f64::consts::TAU;

    const SR: u32 = 48_000;
    const CHUNK: usize = 4096;

    /// xorshift64*, uniform in [-amp, amp)
    struct Noise(u64);

    impl Noise {
        fn new(seed: u64) -> Self {
            Self(seed.max(1))
        }

        fn next(&mut self, amp: f32) -> f32 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            let bits = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40;
            let unit = bits as f32 / (1u64 << 24) as f32;
            (unit * 2.0 - 1.0) * amp
        }
    }

    fn sine(freq: f64, amp: f64, i: usize) -> f32 {
        (amp * (TAU * freq * i as f64 / f64::from(SR)).sin()) as f32
    }

    fn frames(seconds: f64) -> usize {
        (seconds * f64::from(SR)) as usize
    }

    /// builds an interleaved buffer from a per-(frame, channel) generator
    fn build(channels: usize, n: usize, mut f: impl FnMut(usize, usize) -> f32) -> Vec<f32> {
        let mut out = Vec::with_capacity(channels * n);
        for i in 0..n {
            for c in 0..channels {
                out.push(f(i, c));
            }
        }
        out
    }

    fn run_chunked(roles: &[ChannelRole], buf: &[f32], chunk_frames: usize) -> ChannelsResult {
        let mut a = ChannelAnalyser::new(roles, SR);
        for chunk in buf.chunks(chunk_frames * roles.len()) {
            a.feed(chunk);
        }
        a.finish()
    }

    fn run(roles: &[ChannelRole], buf: &[f32]) -> ChannelsResult {
        run_chunked(roles, buf, CHUNK)
    }

    fn stereo() -> Vec<ChannelRole> {
        channel_roles(Some("stereo"), 2)
    }

    #[test]
    fn identical_channels_are_dual_mono() {
        let mut noise = Noise::new(1);
        let buf: Vec<f32> = (0..frames(5.0))
            .flat_map(|_| {
                let x = noise.next(0.5);
                [x, x]
            })
            .collect();
        let s = run(&stereo(), &buf).stereo.expect("stereo stats");
        assert_eq!(s.kind, StereoKind::DualMono);
        assert!((s.correlation - 1.0).abs() < 1e-6, "{}", s.correlation);
        assert!(s.balance_db.abs() < 1e-9, "{}", s.balance_db);
        assert!(s.mono_sum_loss_db.abs() < 1e-6, "{}", s.mono_sum_loss_db);
    }

    #[test]
    fn inverted_right_is_phase_inverted() {
        let mut noise = Noise::new(2);
        let buf: Vec<f32> = (0..frames(5.0))
            .flat_map(|_| {
                let x = noise.next(0.5);
                [x, -x]
            })
            .collect();
        let s = run(&stereo(), &buf).stereo.expect("stereo stats");
        assert_eq!(s.kind, StereoKind::PhaseInverted);
        assert!(s.correlation < -0.99, "{}", s.correlation);
        assert!(s.mono_sum_loss_db <= -40.0, "{}", s.mono_sum_loss_db);
        assert!(s.mono_sum_loss_db >= MONO_SUM_LOSS_FLOOR_DB);
    }

    #[test]
    fn independent_noise_is_stereo_and_loses_3db() {
        let mut l = Noise::new(3);
        let mut r = Noise::new(0xdead_beef);
        let buf: Vec<f32> = (0..frames(12.0))
            .flat_map(|_| [l.next(0.5), r.next(0.5)])
            .collect();
        let s = run(&stereo(), &buf).stereo.expect("stereo stats");
        assert_eq!(s.kind, StereoKind::Stereo);
        assert!(s.correlation.abs() < 0.05, "{}", s.correlation);
        assert!(
            (s.mono_sum_loss_db + 3.0).abs() <= 0.5,
            "{}",
            s.mono_sum_loss_db
        );
        assert!(s.balance_db.abs() < 0.2, "{}", s.balance_db);
    }

    #[test]
    fn quieter_right_shows_positive_balance() {
        let mut l = Noise::new(4);
        let mut r = Noise::new(5);
        let gain = 10f32.powf(-6.0 / 20.0);
        let buf: Vec<f32> = (0..frames(10.0))
            .flat_map(|_| [l.next(0.5), r.next(0.5) * gain])
            .collect();
        let res = run(&stereo(), &buf);
        // a lean of 6 dB is a balance matter, not a one-sided stretch
        assert!(res.one_sided.is_empty(), "{:?}", res.one_sided);
        let s = res.stereo.expect("stereo stats");
        assert!((s.balance_db - 6.0).abs() < 0.3, "{}", s.balance_db);
    }

    /// 30 s of noise on both sides, the right one turned down by `db` from
    /// `from` to `to`
    fn right_quieter(db: f32, from: f64, to: f64) -> ChannelsResult {
        let mut l = Noise::new(13);
        let mut r = Noise::new(14);
        let quiet = 10f32.powf(-db / 20.0);
        let (from, to) = (frames(from), frames(to));
        let buf: Vec<f32> = (0..frames(30.0))
            .flat_map(|i| {
                let gain = if (from..to).contains(&i) { quiet } else { 1.0 };
                [l.next(0.3), r.next(0.3) * gain]
            })
            .collect();
        run(&stereo(), &buf)
    }

    #[test]
    fn right_much_quieter_for_ten_seconds_is_one_sided() {
        let res = right_quieter(25.0, 10.0, 20.0);
        assert!(res.silent_ranges.is_empty(), "{:?}", res.silent_ranges);
        assert_eq!(res.one_sided.len(), 1, "{:?}", res.one_sided);
        let o = &res.one_sided[0];
        assert_eq!(o.channel, 1);
        assert!((o.range.start - 10.0).abs() < 0.41, "{:?}", o.range);
        assert!((o.range.end - 20.0).abs() < 0.41, "{:?}", o.range);
        assert!((o.loud_dbfs - o.quiet_dbfs - 25.0).abs() < 1.0, "{o:?}");
        assert!(o.quiet_spread_db < 1.0, "{o:?}");
    }

    #[test]
    fn four_seconds_on_one_side_is_too_short() {
        assert!(right_quieter(25.0, 10.0, 14.0).one_sided.is_empty());
    }

    #[test]
    fn pauses_in_speech_do_not_split_a_stretch() {
        // 1.5 s of "speech" then a 1 s pause on the left, steady room tone
        // on the right; in the pauses both sides sit at room tone
        let mut l = Noise::new(15);
        let mut r = Noise::new(16);
        let buf: Vec<f32> = (0..frames(20.0))
            .flat_map(|i| {
                let t = i as f64 / f64::from(SR);
                let talking = t % 2.5 < 1.5;
                [l.next(if talking { 0.3 } else { 0.003 }), r.next(0.003)]
            })
            .collect();
        let res = run(&stereo(), &buf);
        assert_eq!(res.one_sided.len(), 1, "{:?}", res.one_sided);
        let o = &res.one_sided[0];
        assert_eq!(o.channel, 1);
        assert!(o.range.duration() > 18.0, "{:?}", o.range);
        assert!(o.quiet_spread_db < 1.0, "{o:?}");
    }

    #[test]
    fn dead_right_channel_is_silent() {
        let mut noise = Noise::new(6);
        let buf: Vec<f32> = (0..frames(10.0))
            .flat_map(|_| [noise.next(0.5), 0.0])
            .collect();
        let res = run(&stereo(), &buf);
        assert_eq!(res.silent_channels, vec![1]);
        assert!(res.silent_ranges.is_empty(), "{:?}", res.silent_ranges);
        assert!(res.one_sided.is_empty(), "{:?}", res.one_sided);
        assert_eq!(res.per_channel[1].rms_dbfs, f64::NEG_INFINITY);
        assert_eq!(res.per_channel[1].peak_dbfs, f64::NEG_INFINITY);
        assert_eq!(res.per_channel[1].active_ratio, 0.0);
        assert!((res.per_channel[0].active_ratio - 1.0).abs() < 1e-9);
        let s = res.stereo.expect("stereo stats");
        // no window has both sides active
        assert_eq!(s.correlation, 0.0);
        assert_eq!(s.kind, StereoKind::Stereo);
        assert!(s.balance_db.is_finite() && s.balance_db > 60.0);
    }

    #[test]
    fn all_silent_file_flags_nothing() {
        let buf = vec![0.0f32; 2 * frames(10.0)];
        let res = run(&stereo(), &buf);
        assert!(res.silent_channels.is_empty());
        assert!(res.silent_ranges.is_empty());
        let s = res.stereo.expect("stereo stats");
        assert_eq!(s.kind, StereoKind::Stereo);
        assert_eq!(s.balance_db, 0.0);
        assert_eq!(s.mono_sum_loss_db, 0.0);
    }

    #[test]
    fn right_dropping_out_mid_file_is_a_silent_range() {
        let mut l = Noise::new(7);
        let mut r = Noise::new(8);
        let (from, to) = (frames(10.0), frames(20.0));
        let buf: Vec<f32> = (0..frames(30.0))
            .flat_map(|i| {
                let right = r.next(0.5);
                [
                    l.next(0.5),
                    if (from..to).contains(&i) { 0.0 } else { right },
                ]
            })
            .collect();
        let res = run(&stereo(), &buf);
        assert!(res.silent_channels.is_empty());
        assert_eq!(res.silent_ranges.len(), 1, "{:?}", res.silent_ranges);
        let sr = &res.silent_ranges[0];
        assert_eq!(sr.channel, 1);
        assert!((sr.range.start - 10.0).abs() < 0.41, "{:?}", sr.range);
        assert!((sr.range.end - 20.0).abs() < 0.41, "{:?}", sr.range);
        // digital zero sits at the floor
        assert_eq!(sr.level_dbfs, DIFF_FLOOR_DBFS);
    }

    #[test]
    fn faint_room_tone_in_a_silent_range_is_measured() {
        let mut l = Noise::new(17);
        let mut r = Noise::new(18);
        // uniform noise at this peak is −70 dBFS rms, under the −60 line
        let faint = (10f64.powf(-70.0 / 20.0) * 3f64.sqrt()) as f32;
        let (from, to) = (frames(10.0), frames(20.0));
        let buf: Vec<f32> = (0..frames(30.0))
            .flat_map(|i| {
                let amp = if (from..to).contains(&i) { faint } else { 0.3 };
                [l.next(0.3), r.next(amp)]
            })
            .collect();
        let res = run(&stereo(), &buf);
        assert!(res.one_sided.is_empty(), "{:?}", res.one_sided);
        assert_eq!(res.silent_ranges.len(), 1, "{:?}", res.silent_ranges);
        let sr = &res.silent_ranges[0];
        assert!((sr.level_dbfs + 70.0).abs() < 1.0, "{sr:?}");
        assert!(sr.spread_db < 1.0, "{sr:?}");
    }

    #[test]
    fn short_dropout_is_not_a_silent_range() {
        let mut l = Noise::new(9);
        let mut r = Noise::new(10);
        let (from, to) = (frames(10.0), frames(14.0));
        let buf: Vec<f32> = (0..frames(30.0))
            .flat_map(|i| {
                let right = r.next(0.5);
                [
                    l.next(0.5),
                    if (from..to).contains(&i) { 0.0 } else { right },
                ]
            })
            .collect();
        assert!(run(&stereo(), &buf).silent_ranges.is_empty());
    }

    #[test]
    fn trailing_partial_window_counts_only_from_100ms() {
        let roles = channel_roles(Some("mono"), 1);
        // 2 full windows of silence, then a loud partial window
        let with_tail = |tail: f64| -> f64 {
            let quiet = frames(0.8);
            let buf: Vec<f32> = (0..quiet + frames(tail))
                .map(|i| if i < quiet { 0.0 } else { 0.5 })
                .collect();
            run(&roles, &buf).per_channel[0].active_ratio
        };
        assert!((with_tail(0.15) - 1.0 / 3.0).abs() < 1e-9);
        assert_eq!(with_tail(0.05), 0.0);
    }

    #[test]
    fn chunk_boundaries_do_not_change_results() {
        let roles = channel_roles(Some("5.1"), 6);
        let mut noise = Noise::new(11);
        let buf = build(6, frames(3.3), |i, c| match c {
            3 => sine(1000.0, 0.3, i),
            _ => noise.next(0.3),
        });
        let whole = run_chunked(&roles, &buf, usize::MAX / 8);
        let odd = run_chunked(&roles, &buf, 977);
        let single = run_chunked(&roles, &buf, 1);
        for other in [&odd, &single] {
            for (a, b) in whole.per_channel.iter().zip(&other.per_channel) {
                assert!((a.rms_dbfs - b.rms_dbfs).abs() < 1e-9);
                assert_eq!(a.active_ratio, b.active_ratio);
            }
            let (sa, sb) = (whole.stereo.as_ref(), other.stereo.as_ref());
            let (sa, sb) = (sa.expect("stereo"), sb.expect("stereo"));
            assert!((sa.correlation - sb.correlation).abs() < 1e-9);
            let (ua, ub) = (whole.surround.as_ref(), other.surround.as_ref());
            let (ua, ub) = (ua.expect("surround"), ub.expect("surround"));
            let (la, lb) = (ua.lfe_highband_ratio, ub.lfe_highband_ratio);
            let (la, lb) = (la.expect("lfe"), lb.expect("lfe"));
            assert!((la - lb).abs() < 1e-12);
        }
    }

    fn surround_with_lfe(lfe: impl Fn(usize) -> f32) -> SurroundStats {
        let roles = channel_roles(Some("5.1"), 6);
        let mut noise = Noise::new(12);
        let buf = build(6, frames(5.0), |i, c| match c {
            3 => lfe(i),
            // surrounds 6 dB under the front
            4 | 5 => noise.next(0.25),
            _ => noise.next(0.5),
        });
        run(&roles, &buf).surround.expect("surround stats")
    }

    #[test]
    fn lfe_carrying_1khz_is_highband() {
        let s = surround_with_lfe(|i| sine(1000.0, 0.5, i));
        let ratio = s.lfe_highband_ratio.expect("lfe has sound");
        assert!(ratio > 0.9, "{ratio}");
        assert!((s.center_active_ratio - 1.0).abs() < 1e-9);
        let d = s.surround_minus_front_db.expect("both sides present");
        assert!((d + 6.0).abs() < 0.3, "{d}");
    }

    #[test]
    fn lfe_carrying_40hz_is_lowband() {
        let s = surround_with_lfe(|i| sine(40.0, 0.5, i));
        let ratio = s.lfe_highband_ratio.expect("lfe has sound");
        assert!(ratio < 0.1, "{ratio}");
    }

    #[test]
    fn silent_lfe_has_no_highband_ratio() {
        let s = surround_with_lfe(|_| 0.0);
        assert_eq!(s.lfe_highband_ratio, None);
    }

    #[test]
    fn mono_and_other_layouts_skip_pair_stats() {
        let mono = channel_roles(Some("mono"), 1);
        let buf = vec![0.25f32; frames(1.0)];
        let res = run(&mono, &buf);
        assert!(res.stereo.is_none() && res.surround.is_none());
        assert!((res.per_channel[0].rms_dbfs - 20.0 * 0.25f64.log10()).abs() < 1e-6);
        assert!((res.per_channel[0].peak_dbfs - 20.0 * 0.25f64.log10()).abs() < 1e-6);

        let other = channel_roles(None, 4);
        let res = run(&other, &vec![0.1f32; 4 * frames(1.0)]);
        assert!(res.stereo.is_none() && res.surround.is_none());
        assert_eq!(res.per_channel.len(), 4);
    }

    #[test]
    fn empty_input_is_harmless() {
        let res = ChannelAnalyser::new(&stereo(), SR).finish();
        assert_eq!(res.per_channel[0].active_ratio, 0.0);
        assert_eq!(res.per_channel[0].rms_dbfs, f64::NEG_INFINITY);
        assert!(res.silent_channels.is_empty());
        let res = ChannelAnalyser::new(&[], SR).finish();
        assert!(res.per_channel.is_empty());
    }

    #[test]
    fn pauses_in_speech_do_not_split_a_dropout() {
        // the right side is dead from 5 s to 25 s while the left talks in
        // 1.5 s bursts with 1 s pauses where nothing plays at all
        let mut l = Noise::new(31);
        let mut r = Noise::new(32);
        let (from, to) = (frames(5.0), frames(25.0));
        let buf: Vec<f32> = (0..frames(30.0))
            .flat_map(|i| {
                let t = i as f64 / f64::from(SR);
                let talking = t % 2.5 < 1.5;
                let left = l.next(0.5);
                let right = r.next(0.5);
                let dead = (from..to).contains(&i);
                [
                    if talking { left } else { 0.0 },
                    if talking && !dead { right } else { 0.0 },
                ]
            })
            .collect();
        let res = run(&stereo(), &buf);
        assert_eq!(res.silent_ranges.len(), 1, "{:?}", res.silent_ranges);
        let sr = &res.silent_ranges[0];
        assert_eq!(sr.channel, 1);
        // from the first window it's missed to the end of the last burst
        assert!(
            sr.range.start < 5.5 && sr.range.end > 23.5,
            "{:?}",
            sr.range
        );
    }

    #[test]
    fn centre_only_dialogue_leaves_the_front_pair_alone() {
        let roles = channel_roles(Some("5.1"), 6);
        let mut noise = Noise::new(33);
        let (from, to) = (frames(10.0), frames(20.0));
        let buf = build(6, frames(30.0), |i, c| {
            let centre_only = (from..to).contains(&i);
            match c {
                2 => noise.next(0.5),
                3 => 0.0,
                _ if centre_only => 0.0,
                _ => noise.next(0.3),
            }
        });
        let res = run(&roles, &buf);
        let fronts: Vec<_> = res
            .silent_ranges
            .iter()
            .filter(|s| s.channel == 0 || s.channel == 1)
            .collect();
        assert!(fronts.is_empty(), "{fronts:?}");
    }

    #[test]
    fn a_flipped_stretch_is_found_in_a_stereo_film() {
        // independent noise, with the right side the left one upside down
        // from 10 s to 20 s
        let mut l = Noise::new(51);
        let mut r = Noise::new(52);
        let (from, to) = (frames(10.0), frames(20.0));
        let buf: Vec<f32> = (0..frames(30.0))
            .flat_map(|i| {
                let left = l.next(0.5);
                let right = r.next(0.5);
                [
                    left,
                    if (from..to).contains(&i) {
                        -left
                    } else {
                        right
                    },
                ]
            })
            .collect();
        let res = run(&stereo(), &buf);
        assert_eq!(
            res.stereo.as_ref().map(|s| s.kind),
            Some(StereoKind::Stereo)
        );
        assert_eq!(res.out_of_phase.len(), 1, "{:?}", res.out_of_phase);
        let p = &res.out_of_phase[0];
        assert!(
            (p.range.start - 10.0).abs() < 0.41 && (p.range.end - 20.0).abs() < 0.41,
            "{p:?}"
        );
        assert!(p.correlation < -0.9, "{p:?}");

        // two seconds of it isn't enough to matter
        let (from, to) = (frames(10.0), frames(12.0));
        let buf: Vec<f32> = (0..frames(30.0))
            .flat_map(|i| {
                let left = l.next(0.5);
                let right = r.next(0.5);
                [
                    left,
                    if (from..to).contains(&i) {
                        -left
                    } else {
                        right
                    },
                ]
            })
            .collect();
        assert!(run(&stereo(), &buf).out_of_phase.is_empty());
    }

    #[test]
    fn a_quiet_passage_near_the_activity_line_is_not_a_dropout() {
        // the left just under −60 dBFS, the right ten dB above it, as in a
        // quiet stretch of a real mix
        let mut l = Noise::new(61);
        let mut r = Noise::new(62);
        let amp = |db: f64| (10f64.powf(db / 20.0) * 3f64.sqrt()) as f32;
        let buf: Vec<f32> = (0..frames(20.0))
            .flat_map(|_| [l.next(amp(-63.0)), r.next(amp(-53.0))])
            .collect();
        let res = run(&stereo(), &buf);
        assert!(res.silent_ranges.is_empty(), "{:?}", res.silent_ranges);
    }
}
