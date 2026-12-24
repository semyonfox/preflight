use crate::picture::PictureAnalysis;
use crate::types::{
    CheckId, FileFacts, Finding, FrameRate, Seconds, Severity, TimeRange, timecode,
};

use super::finding;
use super::text::plural;

const DAMAGE_FAIL_ERRORS: u64 = 10;
/// the picture ending this much earlier than the file says is a cut-off file
const SHORT_BY: Seconds = 1.0;
const SHORT_SHARE: f64 = 0.02;

pub(super) fn damage(
    p: &PictureAnalysis,
    facts: &FileFacts,
    fps: Option<FrameRate>,
    out: &mut Vec<Finding>,
) {
    let d = &p.damage;
    // the picture's own length; the container's is the longest stream, and
    // a sound track running on past the picture isn't a cut-off file
    let expected = facts
        .video
        .as_ref()
        .and_then(|v| v.duration)
        .filter(|d| *d > 0.0);
    let stops = expected.and_then(|expected| {
        p.last_frame
            .filter(|&last| expected - last > SHORT_BY.max(SHORT_SHARE * expected))
    });
    if d.partial_file || stops.is_some() {
        let detail = match stops {
            Some(last) => format!(
                "The picture stops at {}, but the file says it runs to {}.",
                timecode(last, fps),
                timecode(expected.unwrap_or(facts.duration), fps)
            ),
            None => "The file says part of the film's data is missing.".into(),
        };
        out.push(finding(
            CheckId::Damage,
            Severity::Fail,
            "File is incomplete",
            detail,
            "The export or the copy stopped before it finished, so the end of the film is missing.",
            Some(
                "Export again and let it finish, or copy the file again from the original drive."
                    .into(),
            ),
            stops
                .map(|s| vec![TimeRange::new(s, expected.unwrap_or(facts.duration))])
                .unwrap_or_default(),
        ));
    }
    // a file that stops short trips the decoder where it stops; the
    // incomplete card already says so
    let cut_short = d.partial_file || stops.is_some();
    let worth = |errors: u64| errors > 0 && !(cut_short && errors <= 2);
    let severity = |errors: u64| {
        if errors >= DAMAGE_FAIL_ERRORS {
            Severity::Fail
        } else {
            Severity::Warn
        }
    };
    if worth(d.errors) {
        out.push(finding(
            CheckId::Damage,
            severity(d.errors),
            "Damaged frames",
            format!(
                "The decoder hit {} while reading the picture, first around {}.",
                plural(d.errors as usize, "bad frame", "bad frames"),
                timecode(d.at.first().copied().unwrap_or(0.0), fps)
            ),
            "Damaged frames show as smears, blocks or a freeze, and some players stop altogether.",
            Some("Export again. If it comes back at the same moment, check the source clip there. If you copied the file, copy it again.".into()),
            merge_points(&d.at, 1.0),
        ));
    }
    if worth(d.sound_errors) {
        out.push(finding(
            CheckId::Damage,
            severity(d.sound_errors),
            "Damaged sound",
            format!(
                "The sound decoder hit {}, first around {}.",
                plural(d.sound_errors as usize, "bad stretch", "bad stretches"),
                timecode(d.sound_at.first().copied().unwrap_or(0.0), fps)
            ),
            "Damaged sound plays as a click, a gap or a burst of noise, and some players mute \
             the rest of the track.",
            Some("Export again. If it comes back at the same moment, check the source audio there. If you copied the file, copy it again.".into()),
            merge_points(&d.sound_at, 1.0),
        ));
    }
}

fn merge_points(at: &[Seconds], gap: Seconds) -> Vec<TimeRange> {
    let mut out: Vec<TimeRange> = Vec::new();
    for &t in at {
        match out.last_mut() {
            Some(last) if t - last.end <= gap => last.end = last.end.max(t + 0.04),
            _ => out.push(TimeRange::new(t, t + 0.04)),
        }
    }
    out
}
