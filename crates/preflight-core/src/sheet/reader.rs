use crate::preset::Numbers;
use crate::vocab::Field;

use super::numbers::{Bound, Unit, bound, rate_id, rates_between, unit, values};
use super::tokens::Segment;
use super::words::COUNTS;

/// a value that matched, and the tokens that said so
pub(super) struct Hit {
    pub field: Field,
    pub id: String,
    pub from: usize,
    pub to: usize,
}

/// one line being read: which tokens are used up, and what they gave
pub(super) struct Reader<'a, 'b> {
    pub s: &'a Segment<'b>,
    pub claimed: Vec<bool>,
    pub hits: Vec<Hit>,
    pub numbers: Numbers,
    /// the sound's own bitrate or bit depth: understood, but no field for it
    pub unchecked: bool,
}

impl Reader<'_, '_> {
    pub(super) fn claim(&mut self, from: usize, to: usize) {
        self.claimed[from..to].fill(true);
    }

    pub(super) fn hit(&mut self, field: Field, id: impl Into<String>, from: usize, to: usize) {
        self.claim(from, to);
        self.hits.push(Hit {
            field,
            id: id.into(),
            from,
            to,
        });
    }

    pub(super) fn measures(&mut self, audio: bool) {
        let s = self.s;
        for i in 0..s.tokens.len() {
            let Some((unit, len)) = unit(s, i).filter(|_| !self.claimed[i]) else {
                continue;
            };
            let to = i + len;
            // "LUFS: -23" puts the number after
            let after = matches!(unit, Unit::Loudness | Unit::Peak)
                .then(|| s.tokens.get(to)?.number.filter(|_| !self.claimed[to]))
                .flatten();
            let (from, to, low, high) = match (values(s, &self.claimed, i), after) {
                (Some((from, low, high)), _) => (from, to, low, high),
                (None, Some(n)) => (i, to + 1, n, None),
                (None, None) => continue,
            };
            let limit = bound(s, &self.claimed, from, to);
            let n = &mut self.numbers;
            match unit {
                Unit::Gigabytes(scale) => {
                    if limit == Bound::AtLeast || s.word(to) == "per" {
                        continue;
                    }
                    n.max_gb = Some(high.unwrap_or(low) * scale);
                }
                Unit::Megabits(scale) => {
                    let of_sound = audio
                        || self.hits.iter().any(|h| {
                            h.field == Field::AudioCodec && h.to <= from && from - h.to <= 4
                        });
                    let top = high.unwrap_or(low) * scale;
                    if scale < 1.0 && (top <= 0.64 || of_sound && top <= 2.0) {
                        self.unchecked = true;
                        self.claim(from, to);
                        continue;
                    }
                    let round = |v: f64| (v * scale * 1e6).round() / 1e6;
                    (n.min_mbps, n.max_mbps) = match (high, limit) {
                        (Some(high), _) => (Some(round(low)), Some(round(high))),
                        (None, Bound::AtLeast) => (Some(round(low)), n.max_mbps),
                        (None, Bound::AtMost) => (n.min_mbps, Some(round(low))),
                        (None, Bound::Exactly) => (Some(round(low)), Some(round(low))),
                    };
                }
                Unit::Loudness => match high {
                    Some(high) => {
                        n.target_lufs = Some(-(low.abs() + high.abs()) / 2.0);
                        n.tolerance_lu = Some((low.abs() - high.abs()).abs() / 2.0);
                    }
                    None => {
                        n.target_lufs = Some(-low.abs());
                        self.tolerance(to);
                    }
                },
                Unit::Peak => n.max_true_peak_dbtp = Some(-high.unwrap_or(low).abs()),
                Unit::Bits => {
                    let pcm = self.hits.iter().any(|h| h.id.starts_with("pcm"));
                    let id = match low as u32 {
                        24 => "pcm-24",
                        16 => "pcm-16",
                        _ => continue,
                    };
                    if !pcm && !audio {
                        continue;
                    }
                    self.hit(Field::AudioCodec, id, from, to);
                    continue;
                }
            }
            self.claim(from, to);
        }
    }

    /// the ±1 in "-23 LUFS ±1 LU"
    fn tolerance(&mut self, to: usize) {
        let next = self.s.tokens.get(to).and_then(|t| t.number);
        let sign = |g: &str| g.contains('±') || g.contains("+/-");
        if let Some(n) = next
            && sign(self.s.gap(to))
        {
            self.numbers.tolerance_lu = Some(n);
            let unit = usize::from(matches!(self.s.word(to + 1), "lu" | "lufs" | "db" | "lkfs"));
            self.claim(to, to + 1 + unit);
        }
    }

    /// bare numbers, once something in the line says what they are
    pub(super) fn rates(&mut self, label: Option<Field>) {
        let s = self.s;
        let has = |f: Field| self.hits.iter().any(|h| h.field == f);
        let frames = label == Some(Field::FrameRate) || has(Field::FrameRate);
        let samples = label == Some(Field::SampleRate) || has(Field::SampleRate);
        if frames {
            for i in 1..s.tokens.len() {
                if let Some((low, high)) = self.rate_range(i) {
                    for id in rates_between(low, high) {
                        self.hit(Field::FrameRate, id, i, i + 1);
                    }
                }
            }
        }
        for i in 0..s.tokens.len() {
            let Some(n) = s.tokens[i].number.filter(|_| !self.claimed[i]) else {
                continue;
            };
            if COUNTS.contains(&s.word(i + 1)) || unit(s, i + 1).is_some() {
                continue;
            }
            if frames && let Some(id) = rate_id(n) {
                self.rate(id, bound(s, &self.claimed, i, i + 1), i, i + 1);
            } else if samples {
                let id = match n {
                    44.1 | 44100.0 => "44100",
                    48.0 | 48000.0 => "48000",
                    96.0 | 96000.0 => "96000",
                    _ => continue,
                };
                self.hit(Field::SampleRate, id, i, i + 1);
            }
        }
        for i in 0..s.tokens.len() {
            let unit = matches!(s.word(i), "fps" | "khz" | "hz" | "frames" | "progressive");
            if unit && (frames || samples) && !self.claimed[i] {
                if s.word(i) == "progressive" {
                    self.hit(Field::Scan, "progressive", i, i + 1);
                }
                self.claimed[i] = true;
            }
        }
    }

    /// one rate, or every rate up to it or above it
    pub(super) fn rate(&mut self, id: &str, limit: Bound, from: usize, to: usize) {
        let n = id.parse().unwrap_or_default();
        let ids = match limit {
            Bound::AtMost => rates_between(0.0, n),
            Bound::AtLeast => rates_between(n, f64::INFINITY),
            Bound::Exactly => {
                self.hit(Field::FrameRate, id, from, to);
                return;
            }
        };
        for id in ids {
            self.hit(Field::FrameRate, id, from, to);
        }
    }

    /// the 24 and the 30 when token `i` ends "24-30" or "24 to 30"
    fn rate_range(&self, i: usize) -> Option<(f64, f64)> {
        let s = self.s;
        let rate = |i: usize| s.tokens[i].number.filter(|n| rate_id(*n).is_some());
        let high = rate(i)?;
        let joined = s.word(i - 1) == "to" || s.word(i - 1) == "and" && s.has(&["between"]);
        let low = if matches!(s.gap(i).trim(), "-" | "–" | "—") {
            rate(i - 1)?
        } else if joined && i >= 2 {
            rate(i - 2)?
        } else {
            return None;
        };
        (low < high).then_some((low, high))
    }
}
