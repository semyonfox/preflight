use crate::audio::AudioAnalysis;
use crate::audio::channels::{OneSidedRange, SilentRange};
use crate::layout::ChannelRole;
use crate::types::{CheckId, Finding, FrameRate, Seconds, Severity, TimeRange};

use super::channels::{front_side_silent, is_front_side};
use super::finding;
use super::text::{channel_label, list_stretches, stretches};

const BALANCE_WARN_DB: f64 = 3.0;
const BALANCE_FAIL_DB: f64 = 6.0;
/// real room tone moved 1.0 to 2.5 dB over 15 s. music and ambience with people moved more
const ROOM_TONE_MAX_DBFS: f64 = -45.0;
const ROOM_TONE_SPREAD_DB: f64 = 2.5;
/// a side under the −60 dBFS line but above this still has something on
/// it; at or below it is digital silence or dither, a muted track
const ROOM_TONE_MIN_DBFS: f64 = -90.0;
/// one-sided stretches on the side a leaning mix favours, covering this
/// share of the film, are the lean itself rather than scenes
const LEAN_COVERAGE: f64 = 0.5;

pub(super) fn balance(a: &AudioAnalysis, out: &mut Vec<Finding>) {
    let Some(s) = &a.channels.stereo else {
        return;
    };
    let b = s.balance_db;
    if front_side_silent(a) || !b.is_finite() || b.abs() <= BALANCE_WARN_DB {
        return;
    }
    let (louder, quieter) = if b > 0.0 {
        ("left", "right")
    } else {
        ("right", "left")
    };
    // only stretches quiet on the side the whole mix leans away from add to
    // the lean; ones quiet on the other side work against it
    let quiet_channel = if b > 0.0 { s.right } else { s.left };
    let scenes = if !one_sided_scenes(a)
        .iter()
        .any(|r| r.channel == quiet_channel)
    {
        ""
    } else {
        " Some of that comes from the stretches where one side is much quieter, listed \
         separately."
    };
    out.push(finding(
        CheckId::ChannelBalance,
        if b.abs() > BALANCE_FAIL_DB {
            Severity::Fail
        } else {
            Severity::Warn
        },
        &format!("Mix leans {louder}"),
        format!(
            "The {louder} channel is {:.1} dB louder than the {quieter} across the film.{scenes}",
            b.abs()
        ),
        "An off-centre mix pulls dialogue to one side of the screen.",
        Some(
            "Check the pan on each track (Fairlight mixer, Premiere Audio Track Mixer). Mono \
             dialogue should sit centre."
                .into(),
        ),
        vec![],
    ));
}

/// the quiet side of a one-sided stretch only carries room tone, so
/// centring the stretch loses nothing
pub(crate) fn room_tone(r: &OneSidedRange) -> bool {
    r.quiet_dbfs <= ROOM_TONE_MAX_DBFS && r.quiet_spread_db <= ROOM_TONE_SPREAD_DB
}

pub(crate) const ROOM_TONE_TITLE: &str = "Sound on one side in places";

/// a front side under the −60 dBFS line that still carries steady noise:
/// room tone too quiet to count as sound, not a muted track
pub(super) fn faint_room_tone(s: &SilentRange) -> bool {
    s.level_dbfs > ROOM_TONE_MIN_DBFS && s.spread_db <= ROOM_TONE_SPREAD_DB
}

fn front_faint_room_tone(a: &AudioAnalysis) -> Vec<&SilentRange> {
    a.channels
        .silent_ranges
        .iter()
        .filter(|s| is_front_side(a, s.channel) && faint_room_tone(s))
        .collect()
}

/// where one side only has room tone, faint or not: the stretches the
/// centring fix plays in the middle, sorted
pub(crate) fn centre_ranges(a: &AudioAnalysis) -> Vec<TimeRange> {
    let mut ranges: Vec<TimeRange> = one_sided_scenes(a)
        .into_iter()
        .filter(|r| room_tone(r))
        .map(|r| r.range)
        .chain(front_faint_room_tone(a).into_iter().map(|s| s.range))
        .collect();
    ranges.sort_by(|a, b| a.start.total_cmp(&b.start));
    ranges
}

/// one-sided stretches to report as scenes. empty when they are the whole
/// mix leaning one way, which the balance rule reports instead
pub(crate) fn one_sided_scenes(a: &AudioAnalysis) -> Vec<&OneSidedRange> {
    let stretches = &a.channels.one_sided;
    let Some(s) = &a.channels.stereo else {
        return Vec::new();
    };
    let quieter = if s.balance_db > 0.0 { s.right } else { s.left };
    let covered: Seconds = stretches.iter().map(|r| r.range.duration()).sum();
    let lean = s.balance_db.abs() > BALANCE_WARN_DB
        && stretches.iter().all(|r| r.channel == quieter)
        && covered >= LEAN_COVERAGE * a.duration;
    if lean {
        Vec::new()
    } else {
        stretches.iter().collect()
    }
}

/// fix a lean only when it holds across the film. local one-sided scenes need a local fix
pub(crate) fn lean_is_even(a: &AudioAnalysis) -> bool {
    let dropouts = a
        .channels
        .silent_ranges
        .iter()
        .any(|r| is_front_side(a, r.channel));
    a.channels.stereo.is_some()
        && !front_side_silent(a)
        && !dropouts
        && one_sided_scenes(a).is_empty()
}

fn quieter_by(r: &OneSidedRange, roles: &[ChannelRole]) -> (TimeRange, String) {
    (
        r.range,
        format!(
            "{} {:.0} dB quieter",
            channel_label(roles, r.channel),
            r.loud_dbfs - r.quiet_dbfs
        ),
    )
}

pub(super) fn one_sided(a: &AudioAnalysis, fps: Option<FrameRate>, out: &mut Vec<Finding>) {
    let (tone, other): (Vec<&OneSidedRange>, Vec<&OneSidedRange>) =
        one_sided_scenes(a).into_iter().partition(|r| room_tone(r));
    let mut tone: Vec<(TimeRange, String)> =
        tone.into_iter().map(|r| quieter_by(r, &a.roles)).collect();
    tone.extend(front_faint_room_tone(a).into_iter().map(|s| {
        (
            s.range,
            format!(
                "{} only faint room tone",
                channel_label(&a.roles, s.channel)
            ),
        )
    }));
    tone.sort_by(|x, y| x.0.start.total_cmp(&y.0.start));
    let other: Vec<(TimeRange, String)> =
        other.into_iter().map(|r| quieter_by(r, &a.roles)).collect();
    let ranges = |v: &[(TimeRange, String)]| v.iter().map(|(r, _)| *r).collect::<Vec<_>>();
    if !tone.is_empty() {
        out.push(finding(
            CheckId::OneSided,
            Severity::Warn,
            ROOM_TONE_TITLE,
            format!(
                "In {} one speaker carries the sound and the other only quiet room tone: {}.",
                stretches(tone.len()),
                list_stretches(&tone, fps)
            ),
            "The sound comes from one side of the screen, so people sitting on the other side \
             of the room barely hear it.",
            Some(
                "Pan those clips to the centre, or let Fix here play those stretches in the \
                 middle."
                    .into(),
            ),
            ranges(&tone),
        ));
    }
    if !other.is_empty() {
        out.push(finding(
            CheckId::OneSided,
            Severity::Warn,
            "One side much quieter in places",
            format!(
                "In {} one side is 10 dB or more quieter than the other: {}.",
                stretches(other.len()),
                list_stretches(&other, fps)
            ),
            "If it's dialogue, it comes from one side of the screen and people on the other \
             side barely hear it. Fine if it's a deliberate effect or music panned that way.",
            Some(
                "Go to each timecode and check the pan and channel settings of the clips there. \
                 Dialogue belongs in the centre."
                    .into(),
            ),
            ranges(&other),
        ));
    }
}
