use crate::layout::{self, ChannelRole};
use crate::types::{FrameRate, Seconds, TimeRange, timecode};

const MAX_LISTED: usize = 5;

pub(super) fn round1(x: f64) -> f64 {
    if x.is_finite() {
        (x * 10.0).round() / 10.0
    } else {
        x
    }
}

pub(super) fn listed(list: &[String], value: &str) -> bool {
    list.iter().any(|v| v.eq_ignore_ascii_case(value))
}

pub(super) fn or_list<T: ToString>(items: &[T]) -> String {
    let items: Vec<String> = items.iter().map(T::to_string).collect();
    match items.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

pub(super) fn fmt_rate(rate: f64) -> String {
    let s = format!("{rate:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

pub(super) fn fmt_khz(hz: u32) -> String {
    format!("{} kHz", fmt_rate(f64::from(hz) / 1000.0))
}

pub(super) fn fmt_duration(s: Seconds) -> String {
    if s < 1.0 {
        format!("{:.0} ms", s * 1000.0)
    } else {
        format!("{s:.1} s")
    }
}

pub(super) fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

pub(super) fn fmt_range(r: &TimeRange, fps: Option<FrameRate>) -> String {
    format!("{}–{}", timecode(r.start, fps), timecode(r.end, fps))
}

fn list_first<T>(items: &[T], show: impl Fn(&T) -> String) -> String {
    let mut s: Vec<String> = items.iter().take(MAX_LISTED).map(show).collect();
    if items.len() > MAX_LISTED {
        s.push(format!("and {} more", items.len() - MAX_LISTED));
    }
    s.join(", ")
}

pub(super) fn list_ranges(ranges: &[TimeRange], fps: Option<FrameRate>) -> String {
    list_first(ranges, |r| fmt_range(r, fps))
}

pub(super) fn channel_label(roles: &[ChannelRole], channel: usize) -> String {
    match roles.get(channel) {
        Some(ChannelRole::Other) | None => format!("channel {}", channel + 1),
        Some(role) => layout::role_name(*role).to_string(),
    }
}

pub(super) fn channel_noun(roles: &[ChannelRole], channel: usize) -> String {
    match roles.get(channel) {
        Some(ChannelRole::Other) | None => format!("channel {}", channel + 1),
        Some(role) => format!("{} channel", layout::role_name(*role)),
    }
}

pub(super) fn channel_phrase(roles: &[ChannelRole], channel: usize) -> String {
    match roles.get(channel) {
        Some(ChannelRole::Other) | None => format!("channel {}", channel + 1),
        Some(role) => format!("the {} channel", layout::role_name(*role)),
    }
}

pub(super) fn capitalise(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

pub(super) fn list_stretches(items: &[(TimeRange, String)], fps: Option<FrameRate>) -> String {
    list_first(items, |(r, note)| format!("{} ({note})", fmt_range(r, fps)))
}

pub(super) fn stretches(n: usize) -> String {
    if n == 1 {
        "one stretch".into()
    } else {
        format!("{n} stretches")
    }
}
