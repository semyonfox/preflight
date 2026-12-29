use crate::vocab::{self, Field};

use super::tokens::Segment;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Bound {
    AtLeast,
    AtMost,
    Exactly,
}

const BEFORE: &[(&str, Bound)] = &[
    ("max", Bound::AtMost),
    ("maximum", Bound::AtMost),
    ("up to", Bound::AtMost),
    ("more than", Bound::AtMost),
    ("larger than", Bound::AtMost),
    ("bigger than", Bound::AtMost),
    ("higher than", Bound::AtMost),
    ("greater than", Bound::AtMost),
    ("exceed", Bound::AtMost),
    ("exceeding", Bound::AtMost),
    ("under", Bound::AtMost),
    ("below", Bound::AtMost),
    ("less than", Bound::AtMost),
    ("smaller than", Bound::AtMost),
    ("limit", Bound::AtMost),
    ("limited to", Bound::AtMost),
    ("min", Bound::AtLeast),
    ("minimum", Bound::AtLeast),
    ("at least", Bound::AtLeast),
    ("from", Bound::AtLeast),
    ("no less than", Bound::AtLeast),
    ("no lower than", Bound::AtLeast),
    ("no smaller than", Bound::AtLeast),
    ("not less than", Bound::AtLeast),
    ("not lower than", Bound::AtLeast),
];

const AFTER: &[(&str, Bound)] = &[
    ("max", Bound::AtMost),
    ("maximum", Bound::AtMost),
    ("limit", Bound::AtMost),
    ("or less", Bound::AtMost),
    ("or lower", Bound::AtMost),
    ("or below", Bound::AtMost),
    ("or smaller", Bound::AtMost),
    ("or under", Bound::AtMost),
    ("min", Bound::AtLeast),
    ("minimum", Bound::AtLeast),
    ("or more", Bound::AtLeast),
    ("or higher", Bound::AtLeast),
    ("or above", Bound::AtLeast),
    ("or better", Bound::AtLeast),
    ("or greater", Bound::AtLeast),
    ("or larger", Bound::AtLeast),
    ("and above", Bound::AtLeast),
    ("and higher", Bound::AtLeast),
    ("and up", Bound::AtLeast),
];

/// whether the value in tokens `from..to` is a floor, a ceiling or the
/// number itself. reads no further back than the value before it
pub(super) fn bound(s: &Segment, claimed: &[bool], from: usize, to: usize) -> Bound {
    if to < s.tokens.len() && !s.gap(to).contains([',', ':', '/']) {
        let after = (to..s.tokens.len().min(to + 3))
            .map(|i| s.word(i))
            .collect::<Vec<_>>()
            .join(" ");
        let hit = AFTER
            .iter()
            .find(|(p, _)| after == *p || after.starts_with(&format!("{p} ")));
        if let Some((_, b)) = hit {
            return *b;
        }
    }
    let start = (from.saturating_sub(7)..from)
        .rev()
        .take_while(|i| !claimed[*i] && s.tokens[*i].number.is_none())
        .last()
        .unwrap_or(from);
    let before = format!(
        " {} ",
        (start..from)
            .map(|i| s.word(i))
            .collect::<Vec<_>>()
            .join(" ")
    );
    BEFORE
        .iter()
        .filter_map(|(p, b)| {
            let at = before.rfind(&format!(" {p} "))?;
            Some((at + p.len(), p.len(), *b))
        })
        .max_by_key(|(end, len, _)| (*end, *len))
        .map_or(Bound::Exactly, |(_, _, b)| b)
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
    let next = s.word(i + 1);
    let per_second = |n: usize| match next {
        "s" | "sec" if s.gap(i + 1).contains('/') => Some(n + 1),
        "per" if s.word(i + 2).starts_with("sec") => Some(n + 2),
        "second" | "sec" if s.gap(i + 1).contains('/') => Some(n + 1),
        _ => None,
    };
    let rate = |scale: f64| Some((Unit::Megabits(scale), per_second(1)?));
    match s.word(i) {
        "mbps" | "mbits" => Some((Unit::Megabits(1.0), per_second(1).unwrap_or(1))),
        "kbps" | "kbits" => Some((Unit::Megabits(1e-3), per_second(1).unwrap_or(1))),
        "mbit" | "megabit" | "megabits" => rate(1.0).or(Some((Unit::Megabits(1.0), 1))),
        "kbit" | "kilobits" => rate(1e-3).or(Some((Unit::Megabits(1e-3), 1))),
        "kb" => rate(1e-3),
        "mb" | "megabytes" => rate(1.0).or(Some((Unit::Gigabytes(1e-3), 1))),
        "gb" | "gib" | "gig" | "gigs" | "gigabyte" | "gigabytes" if per_second(1).is_none() => {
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
