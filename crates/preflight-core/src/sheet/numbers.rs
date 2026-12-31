use crate::vocab::{self, Field};

use super::tokens::Segment;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Bound {
    AtLeast,
    AtMost,
    Exactly,
}

fn single_bound(word: &str) -> Option<Bound> {
    match word {
        "max" | "maximum" | "limit" => Some(Bound::AtMost),
        "min" | "minimum" => Some(Bound::AtLeast),
        _ => None,
    }
}

/// whether the value in tokens `from..to` is a floor, a ceiling or the
/// number itself. reads no further back than the value before it
pub(super) fn bound(s: &Segment, claimed: &[bool], from: usize, to: usize) -> Bound {
    use Bound::{AtLeast, AtMost, Exactly};
    if to < s.tokens.len() && !s.gap(to).contains([',', ':', '/']) {
        let after = match (s.word(to), s.word(to + 1)) {
            ("or", "less" | "lower" | "below" | "smaller" | "under") => Some(AtMost),
            ("or", "more" | "higher" | "above" | "better" | "greater" | "larger")
            | ("and", "above" | "higher" | "up") => Some(AtLeast),
            (word, _) => single_bound(word),
        };
        if let Some(b) = after {
            return b;
        }
    }
    let mut before: Vec<_> = (from.saturating_sub(7)..from)
        .rev()
        .take_while(|i| !claimed[*i] && s.tokens[*i].number.is_none())
        .map(|i| s.word(i))
        .collect();
    before.reverse();
    // nearest phrase first, with "no less than" ahead of "less than"
    while let Some(&last) = before.last() {
        let limit = match before.as_slice() {
            [.., "no" | "not", "less" | "lower", "than"]
            | [.., "no", "smaller", "than"]
            | [.., "at", "least"]
            | [.., "from"] => Some(AtLeast),
            [
                ..,
                "more" | "larger" | "bigger" | "higher" | "greater",
                "than",
            ]
            | [.., "less" | "smaller", "than"]
            | [.., "up" | "limited", "to"]
            | [.., "exceed" | "exceeding" | "under" | "below"] => Some(AtMost),
            _ => single_bound(last),
        };
        if let Some(b) = limit {
            return b;
        }
        before.pop();
    }
    Exactly
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Unit {
    Gigabytes(f64),
    Megabits(f64),
    Loudness,
    Peak,
    Bits,
}

/// the unit starting at token `i`, and how many tokens it takes
pub(super) fn unit(s: &Segment, i: usize) -> Option<(Unit, usize)> {
    let per_second = match s.word(i + 1) {
        "s" | "sec" | "second" if s.gap(i + 1).contains('/') => Some(2),
        "per" if s.word(i + 2).starts_with("sec") => Some(3),
        _ => None,
    };
    let rate = |scale| Some((Unit::Megabits(scale), per_second.unwrap_or(1)));
    match s.word(i) {
        "mbps" | "mbits" | "mbit" | "megabit" | "megabits" => rate(1.0),
        "kbps" | "kbits" | "kbit" | "kilobits" => rate(1e-3),
        "kb" if per_second.is_some() => rate(1e-3),
        "mb" | "megabytes" if per_second.is_some() => rate(1.0),
        "mb" | "megabytes" => Some((Unit::Gigabytes(1e-3), 1)),
        "gb" | "gib" | "gig" | "gigs" | "gigabyte" | "gigabytes" if per_second.is_none() => {
            Some((Unit::Gigabytes(1.0), 1))
        }
        "tb" => Some((Unit::Gigabytes(1000.0), 1)),
        "lufs" | "lkfs" => Some((Unit::Loudness, 1)),
        "dbtp" => Some((Unit::Peak, 1)),
        "db" | "dbfs" if s.has(&["peak", "peaks", "dbtp"]) => Some((Unit::Peak, 1)),
        "bit" | "bits" => Some((Unit::Bits, 1)),
        _ => None,
    }
}

/// the numbers right before token `i`: one, or two when it's a range
pub(super) fn values(s: &Segment, claimed: &[bool], i: usize) -> Option<(usize, f64, Option<f64>)> {
    let last = i.checked_sub(1)?;
    let high = s.tokens[last].number.filter(|_| !claimed[last])?;
    let dash = |i: usize| matches!(s.gap(i).trim(), "-" | "–" | "—");
    let low = |at: usize| Some((at, s.tokens[at].number.filter(|_| !claimed[at])?));
    let pair = if last >= 1 && dash(last) {
        low(last - 1)
    } else if last >= 2 && matches!(s.word(last - 1), "to" | "and") {
        low(last - 2)
    } else {
        None
    };
    Some(match pair {
        Some((at, low)) if low <= high || s.word(i).starts_with("lufs") => (at, low, Some(high)),
        _ => (last, high, None),
    })
}

/// the id for a frame rate in our list, or the plain number
pub(super) fn rate_id(n: f64) -> Option<&'static str> {
    vocab::choices(Field::FrameRate)
        .iter()
        .map(|c| c.id)
        .find(|id| id.parse::<f64>().is_ok_and(|r| (r - n).abs() < 0.006))
}

/// every rate a "24 to 30 fps" or "up to 60 fps" covers
pub(super) fn rates_between(low: f64, high: f64) -> Vec<&'static str> {
    vocab::choices(Field::FrameRate)
        .iter()
        .map(|c| c.id)
        .filter(|id| {
            id.parse::<f64>()
                .is_ok_and(|r| r >= low - 0.006 && r <= high + 0.001)
        })
        .collect()
}
