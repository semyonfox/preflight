use crate::audio::AudioAnalysis;
use crate::picture::PictureAnalysis;
use crate::preset::Preset;
use crate::types::{
    CheckId, FileFacts, Finding, FrameRate, Seconds, Severity, TimeRange, timecode,
};

use super::finding;
use super::sound_faults::digital_silences;
use super::stills::{PICTURE_EDGE, overlap, picture_end};
use super::text::{fmt_duration, fmt_range, list_ranges};

/// how far into the film a leader can run, at most a quarter of a short
const LEADER_EDGE: Seconds = 20.0;
const LEADER_EDGE_SHARE: f64 = 0.25;
/// a held card this long with no sound under it is a slate
const SLATE_MIN: Seconds = 3.0;

/// ADR-0004
pub(crate) struct Leader {
    /// what's there and how to say it, sorted by start
    head: Vec<(TimeRange, String)>,
    tail: Vec<(TimeRange, String)>,
    black: Vec<TimeRange>,
    duration: Seconds,
}

const LEADER_KEEP_BLACK: Seconds = 1.0;
pub(super) const LEADER_GAP: Seconds = 0.5;

impl Leader {
    pub(crate) fn find(
        facts: &FileFacts,
        audio: Option<&AudioAnalysis>,
        picture: Option<&PictureAnalysis>,
        fps: Option<FrameRate>,
    ) -> Option<Self> {
        let a = audio?;
        let duration = picture.map_or(facts.duration, |p| picture_end(p, facts));
        let edge = LEADER_EDGE.min(duration * LEADER_EDGE_SHARE);
        let mut head: Vec<(TimeRange, String)> = Vec::new();
        let mut tail: Vec<(TimeRange, String)> = Vec::new();
        for r in &a.signals.pops {
            let what = format!("a sync beep at {}", timecode(r.start, fps));
            if r.start <= edge {
                head.push((*r, what));
            } else if r.end >= duration - edge {
                tail.push((*r, what));
            }
        }
        let silences = digital_silences(a);
        for r in picture.map(|p| p.frozen.as_slice()).unwrap_or_default() {
            let black: Seconds = picture
                .map(|p| p.black.iter().map(|b| overlap(r, b)).sum())
                .unwrap_or(0.0);
            let silent: Seconds = silences.iter().map(|s| overlap(r, s)).sum();
            if r.start <= PICTURE_EDGE
                && r.duration() >= SLATE_MIN
                && black < r.duration() * 0.5
                && silent >= r.duration() * 0.8
            {
                head.push((
                    *r,
                    format!(
                        "a still card with no sound for {} ({})",
                        fmt_duration(r.duration()),
                        fmt_range(r, fps)
                    ),
                ));
            }
        }
        if head.is_empty() && tail.is_empty() {
            return None;
        }
        head.sort_by(|x, y| x.0.start.total_cmp(&y.0.start));
        Some(Self {
            head,
            tail,
            black: picture.map(|p| p.black.clone()).unwrap_or_default(),
            duration,
        })
    }

    pub(crate) fn black_after_head(&self) -> bool {
        self.film_start()
            .zip(self.head.iter().map(|(r, _)| r.end).reduce(f64::max))
            .is_some_and(|(start, end)| start > end)
    }

    pub(crate) fn black_before_tail(&self) -> bool {
        self.film_end()
            .zip(self.tail.iter().map(|(r, _)| r.start).reduce(f64::min))
            .is_some_and(|(end, start)| end < start)
    }

    pub(crate) fn film_start(&self) -> Option<Seconds> {
        let end = self.head.iter().map(|(r, _)| r.end).reduce(f64::max)?;
        let black = self
            .black
            .iter()
            .find(|b| b.start <= end + LEADER_GAP && b.end > end)
            .map_or(end, |b| b.end - LEADER_KEEP_BLACK);
        Some(end.max(black))
    }

    pub(crate) fn film_end(&self) -> Option<Seconds> {
        let start = self.tail.iter().map(|(r, _)| r.start).reduce(f64::min)?;
        let black = self
            .black
            .iter()
            .find(|b| b.end >= start - LEADER_GAP && b.start < start)
            .map_or(start, |b| b.start + LEADER_KEEP_BLACK);
        Some(start.min(black).min(self.duration))
    }
}

pub(super) fn leader(
    facts: &FileFacts,
    preset: &Preset,
    audio: Option<&AudioAnalysis>,
    picture: Option<&PictureAnalysis>,
    fps: Option<FrameRate>,
    out: &mut Vec<Finding>,
) {
    let Some(l) = Leader::find(facts, audio, picture, fps) else {
        return;
    };
    let mut parts = Vec::new();
    if let Some(start) = l.film_start() {
        let items: Vec<&str> = l.head.iter().map(|(_, w)| w.as_str()).collect();
        parts.push(format!(
            "At the start: {}. The film itself seems to start at {}.",
            items.join(", "),
            timecode(start, fps)
        ));
    }
    if let Some(end) = l.film_end() {
        let items: Vec<&str> = l.tail.iter().map(|(_, w)| w.as_str()).collect();
        parts.push(format!(
            "At the end: {}. The film itself seems to end at {}.",
            items.join(", "),
            timecode(end, fps)
        ));
    }
    let master = preset.accepts_pcm();
    out.push(finding(
        CheckId::Leader,
        if master {
            Severity::Info
        } else {
            Severity::Warn
        },
        "Leader left in",
        parts.join(" "),
        if master {
            "Some labs want a countdown with a sync beep on a master, most festivals don't. \
             Check their spec."
        } else {
            "Festivals want the film's first frame at the start of the file, and a sync beep \
             played in a cinema or on a judge's laptop is a classic complaint."
        },
        Some(
            "Move the timeline's In point to the film's first frame (and the Out point to its \
             last) and export again, or click Fix here."
                .into(),
        ),
        l.head.iter().chain(&l.tail).map(|(r, _)| *r).collect(),
    ));
}

const TONE_EDGE: Seconds = 120.0;
const TONE_EDGE_SHARE: f64 = 0.2;

pub(super) fn test_tone(
    a: &AudioAnalysis,
    preset: &Preset,
    duration: Seconds,
    fps: Option<FrameRate>,
    out: &mut Vec<Finding>,
) {
    let ranges: Vec<TimeRange> = a
        .signals
        .tone
        .iter()
        .copied()
        // a fifth of a short film at most: in a three-minute short, 120 s
        // would make the whole film its head and tail
        .filter(|r| {
            let edge = TONE_EDGE.min(duration * TONE_EDGE_SHARE);
            r.start <= edge || r.end >= duration - edge
        })
        .collect();
    // tone from start to end is a test file, not a film with tone left in
    let toned: Seconds = a.signals.tone.iter().map(TimeRange::duration).sum();
    if ranges.is_empty() || toned >= 0.9 * a.duration {
        return;
    }
    // a lab master can carry bars and tone by arrangement; a screening copy can't
    let master = preset.accepts_pcm();
    out.push(finding(
        CheckId::TestTone,
        if master { Severity::Info } else { Severity::Warn },
        "Test tone left in",
        format!("1 kHz line-up tone at {}.", list_ranges(&ranges, fps)),
        if master {
            "Some labs want bars and tone at the head of a master, most festivals don't. Check \
             their spec."
        } else {
            "In a cinema or on a judge's laptop that's a loud beep before (or after) your film."
        },
        Some("Move the timeline's In point past the bars and tone (or Out point before them) and export again.".into()),
        ranges,
    ));
}
