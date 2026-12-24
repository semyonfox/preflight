use crate::picture::PictureAnalysis;
use crate::types::{CheckId, Finding, FrameRate, Seconds, Severity, TimeRange};

use super::finding;
use super::stills::in_body;
use super::text::list_ranges;

fn frame_seconds(fps: Option<FrameRate>) -> Seconds {
    fps.map_or(0.04, |f| 1.0 / f.as_f64().max(1.0))
}

/// more stray frames than this is a style (strobe, fast montage)
const STRAY_STYLE: usize = 5;

pub(super) fn stray_frames(
    p: &PictureAnalysis,
    duration: Seconds,
    fps: Option<FrameRate>,
    out: &mut Vec<Finding>,
) {
    let Some(m) = &p.motion else { return };
    let frame = frame_seconds(fps);
    let ranges: Vec<TimeRange> = m
        .stray_frames
        .iter()
        .map(|&t| TimeRange::new(t, t + frame))
        .filter(|r| in_body(r, duration))
        // a strobe is all flashes; the flashing card covers it
        .filter(|r| {
            !m.flashing
                .iter()
                .any(|f| r.start >= f.start - 0.5 && r.start <= f.end + 0.5)
        })
        .collect();
    if ranges.is_empty() {
        return;
    }
    // only the strays left after the strobe and edge filters: a lightning
    // sequence mustn't turn one real leftover frame into "deliberate"
    let dropped = m.stray_frames.len().saturating_sub(ranges.len());
    let kept = m.stray_count.saturating_sub(dropped);
    let style = kept > STRAY_STYLE;
    out.push(finding(
        CheckId::StrayFrames,
        if style { Severity::Info } else { Severity::Warn },
        if style { "Lots of single-frame flashes" } else { "Single stray frame" },
        if style {
            format!(
                "{} frames don't match the frames either side, for example at {}. With this many it looks deliberate.",
                kept,
                list_ranges(&ranges[..ranges.len().min(3)], fps)
            )
        } else {
            format!(
                "A frame that doesn't match the shots either side: {}.",
                list_ranges(&ranges, fps)
            )
        },
        "One leftover frame from a trim shows up as a flash. Audiences notice it even when they \
         can't say what it was. If it's a deliberate flash, ignore this.",
        Some("Click the timecode to see it, then delete that frame in your timeline.".into()),
        ranges,
    ));
}

/// moving frames needed before repeats mean anything, about ten seconds
const STUTTER_MIN_MOVING: u64 = 240;
const STUTTER_WARN: f64 = 0.02;
/// past this it's animation on twos or a half-rate source
const STUTTER_HALF: f64 = 0.3;

pub(super) fn stutter(p: &PictureAnalysis, fps: Option<FrameRate>, out: &mut Vec<Finding>) {
    let Some(m) = &p.motion else { return };
    let Some(ratio) = m.repeat_ratio() else {
        return;
    };
    if m.moving_frames < STUTTER_MIN_MOVING || ratio < STUTTER_WARN {
        return;
    }
    let frame = frame_seconds(fps);
    let ranges: Vec<TimeRange> = m
        .repeat_examples
        .iter()
        .map(|&t| TimeRange::new(t, t + frame))
        .collect();
    if ratio > STUTTER_HALF {
        out.push(finding(
            CheckId::Stutter,
            Severity::Info,
            "Frames repeat in pairs",
            format!(
                "{:.0}% of the frames in moving shots repeat the frame before.",
                ratio * 100.0
            ),
            "That's how animation on twos or threes looks, or footage at a lower frame rate \
             than the timeline (24 fps clips on a 60 fps timeline). Fine if it's the look you \
             wanted.",
            None,
            ranges,
        ));
        return;
    }
    // a gap of one is repeats side by side, which says nothing about the
    // pattern; the share does
    let every = m
        .repeat_every
        .filter(|e| *e >= 2)
        .unwrap_or_else(|| (1.0 / ratio).round().max(2.0) as u32);
    out.push(finding(
        CheckId::Stutter,
        Severity::Warn,
        "Motion stutters",
        format!(
            "About 1 in every {every} frames repeats the one before it in moving shots, for example at {}.",
            list_ranges(&ranges[..ranges.len().min(3)], fps)
        ),
        "That happens when footage at one frame rate is dropped onto a timeline at another \
         (24 fps clips on a 25 or 30 fps timeline). Every pan and walk judders.",
        Some("Set the timeline to the footage's frame rate, or retime the clips properly instead of letting the editor repeat frames.".into()),
        ranges,
    ));
}

pub(super) fn flashing(p: &PictureAnalysis, fps: Option<FrameRate>, out: &mut Vec<Finding>) {
    let Some(m) = &p.motion else { return };
    if m.flashing.is_empty() {
        return;
    }
    out.push(finding(
        CheckId::Flashing,
        Severity::Warn,
        "Rapid flashing",
        format!(
            "The picture flashes more than three times a second: {}.",
            list_ranges(&m.flashing, fps)
        ),
        "Flashing this fast can trigger seizures in people with photosensitive epilepsy. \
         Festivals and broadcasters ask for a warning card, or for it to be slowed or dimmed.",
        Some("Slow or soften the flashes, or put a photosensitivity warning before the film and tell the festival.".into()),
        m.flashing.clone(),
    ));
}
