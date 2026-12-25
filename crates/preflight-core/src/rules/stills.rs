use crate::audio::AudioAnalysis;
use crate::picture::PictureAnalysis;
use crate::types::{CheckId, FileFacts, Finding, FrameRate, Seconds, Severity, TimeRange};

use super::finding;
use super::sound_faults::digital_silences;
use super::text::{fmt_duration, fmt_range, list_ranges, plural};

/// black or frozen picture this close to the head or tail is a leader or a
/// fade, not a gap
pub(super) const PICTURE_EDGE: Seconds = 2.0;

pub(super) fn in_body(r: &TimeRange, duration: Seconds) -> bool {
    r.start > PICTURE_EDGE && r.end < duration - PICTURE_EDGE
}

/// more short cuts to black than this is a style (trailers, title sequences)
const BLINK_STYLE: usize = 5;

/// silence and black over the same stretch are one gap, and black_frames
/// reports it. a short hole inside a longer black is its own fault
pub(super) fn is_silent_gap(p: &PictureAnalysis, silence: &TimeRange) -> bool {
    p.black
        .iter()
        .chain(p.motion.iter().flat_map(|m| &m.short_black))
        .any(|b| overlap(b, silence) > b.duration().max(silence.duration()) * 0.5)
}

/// black and silent at the same time is what an empty stretch of timeline
/// renders as; black with sound is a fade or a dark shot
pub(super) fn black_frames(
    p: &PictureAnalysis,
    audio: Option<&AudioAnalysis>,
    duration: Seconds,
    fps: Option<FrameRate>,
    out: &mut Vec<Finding>,
) {
    let (body, edges): (Vec<TimeRange>, Vec<TimeRange>) =
        p.black.iter().partition(|r| in_body(r, duration));
    let silences = audio.map(digital_silences).unwrap_or_default();
    let silent = |r: &TimeRange| silences.iter().any(|s| overlap(r, s) > 0.0);
    let (mut gaps, fades): (Vec<TimeRange>, Vec<TimeRange>) = body.into_iter().partition(&silent);
    let (short_gaps, blinks): (Vec<TimeRange>, Vec<TimeRange>) = p
        .motion
        .iter()
        .flat_map(|m| &m.short_black)
        .copied()
        .filter(|r| in_body(r, duration))
        // half a second exactly can land on both sides
        .filter(|r| !p.black.iter().any(|b| overlap(r, b) > 0.0))
        .partition(&silent);
    gaps.extend(short_gaps);
    gaps.sort_by(|a, b| a.start.total_cmp(&b.start));
    if !gaps.is_empty() {
        out.push(finding(
            CheckId::BlackFrames,
            Severity::Warn,
            "Gap in the timeline",
            format!(
                "Picture and sound both drop out together, {}: {}.",
                plural(gaps.len(), "time", "times"),
                list_ranges(&gaps, fps)
            ),
            "Black with total silence mid-film is almost always an empty gap between clips, \
             and a cinema audience notices it.",
            Some("Close the gap or put the missing clip back at those timecodes.".into()),
            gaps,
        ));
    }
    if !blinks.is_empty() {
        let style = blinks.len() > BLINK_STYLE;
        out.push(finding(
            CheckId::BlackFrames,
            if style { Severity::Info } else { Severity::Warn },
            if style { "Lots of short cuts to black" } else { "Short cut to black" },
            if style {
                format!(
                    "The picture cuts to black for under half a second {} times, for example at {}. With this many it looks deliberate.",
                    blinks.len(),
                    list_ranges(&blinks[..3], fps)
                )
            } else {
                format!(
                    "The picture cuts to black for under half a second, {}: {}.",
                    plural(blinks.len(), "time", "times"),
                    list_ranges(&blinks, fps)
                )
            },
            "A small gap between two shots looks like this when music or room tone runs \
             underneath, and an audience sees the picture blink. If you meant it, ignore this.",
            Some(
                "Click the timecode to see it. If it's a slip, drag the end of the shot before it \
                 until it meets the next one."
                    .into(),
            ),
            blinks,
        ));
    }
    if !fades.is_empty() {
        out.push(finding(
            CheckId::BlackFrames,
            Severity::Info,
            "Black mid-film",
            format!(
                "{} with sound still playing: {}.",
                plural(fades.len(), "stretch of black", "stretches of black"),
                list_ranges(&fades, fps)
            ),
            "Usually a fade to black between scenes. Check it's one you meant.",
            None,
            fades,
        ));
    }
    if !edges.is_empty() {
        let head = |r: &TimeRange| r.start <= PICTURE_EDGE;
        let parts: Vec<String> = edges
            .iter()
            .map(|r| {
                let place = if head(r) { "head" } else { "tail" };
                format!(
                    "{} at the {place} ({})",
                    fmt_duration(r.duration()),
                    fmt_range(r, fps)
                )
            })
            .collect();
        let long_head = edges.iter().any(|r| head(r) && r.duration() >= LONG_HEAD);
        let long_tail = edges.iter().any(|r| !head(r) && r.duration() >= LONG_TAIL);
        if long_head || long_tail {
            let at = match (long_head, long_tail) {
                (true, true) => "start and end",
                (true, false) => "start",
                _ => "end",
            };
            const HEAD_WHY: &str = "Judges pressing play see nothing for a long time and may \
                                    think the file is broken. Festival players also use the \
                                    first frames for the thumbnail.";
            const TAIL_WHY: &str = "A long stretch of black after the credits makes the film \
                                    look longer than it is, and some festivals count it in the \
                                    running time.";
            out.push(finding(
                CheckId::BlackFrames,
                Severity::Warn,
                &format!("Long black at the {at}"),
                format!("Black {}.", parts.join(", ")),
                match (long_head, long_tail) {
                    (true, true) => "Judges pressing play see nothing for a long time, and the \
                                     black after the credits makes the film look longer than it \
                                     is.",
                    (true, false) => HEAD_WHY,
                    _ => TAIL_WHY,
                },
                Some("Trim the timeline's In and Out points to a second or two of black at each end.".into()),
                edges,
            ));
            return;
        }
        out.push(finding(
            CheckId::BlackFrames,
            Severity::Info,
            "Black at head or tail",
            format!("Black {}.", parts.join(", ")),
            "Black at the start and end is normal. Some festivals ask for a set length, so \
             check their spec.",
            None,
            edges,
        ));
    }
}

/// where the picture stops: the video stream's own length, or its last
/// frame, before the container's, which a longer sound track stretches
pub(super) fn picture_end(p: &PictureAnalysis, facts: &FileFacts) -> Seconds {
    let stream = facts
        .video
        .as_ref()
        .and_then(|v| v.duration)
        .filter(|d| *d > 0.0);
    let last = p.last_frame.map(|t| {
        let frame = facts
            .video
            .as_ref()
            .map_or(0.0, |v| 1.0 / v.frame_rate.as_f64().max(1.0));
        t + frame
    });
    stream.or(last).unwrap_or(facts.duration)
}

/// black at the very start this long looks like a broken file
const LONG_HEAD: Seconds = 10.0;
/// a credits tail with this much black after it
const LONG_TAIL: Seconds = 30.0;

pub(super) fn overlap(a: &TimeRange, b: &TimeRange) -> Seconds {
    (a.end.min(b.end) - a.start.max(b.start)).max(0.0)
}

/// held shots and stills are part of film language, so a freeze is only
/// ever a note; black is frozen too, and black_frames already covers it
pub(super) fn frozen_frames(
    p: &PictureAnalysis,
    duration: Seconds,
    fps: Option<FrameRate>,
    out: &mut Vec<Finding>,
) {
    let body: Vec<TimeRange> = p
        .frozen
        .iter()
        .copied()
        .filter(|r| in_body(r, duration))
        .filter(|r| {
            let black: Seconds = p.black.iter().map(|b| overlap(r, b)).sum();
            black < r.duration() * 0.5
        })
        .collect();
    if body.is_empty() {
        return;
    }
    let longest = body.iter().map(TimeRange::duration).fold(0.0, f64::max);
    out.push(finding(
        CheckId::FrozenFrames,
        Severity::Info,
        "Picture holds still",
        format!(
            "{} where the picture doesn't change for 2 s or more, the longest {}: {}.",
            plural(body.len(), "stretch", "stretches"),
            fmt_duration(longest),
            list_ranges(&body, fps)
        ),
        "Fine for a held shot or a still. Check none of them is a clip that failed to render.",
        None,
        body,
    ));
}
