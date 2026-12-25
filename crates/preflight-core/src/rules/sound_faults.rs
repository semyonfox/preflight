use crate::audio::AudioAnalysis;
use crate::audio::clipping::{ClipKind, ClipRegion};
use crate::audio::dropouts::{Dropout, DropoutKind};
use crate::picture::PictureAnalysis;
use crate::types::{CheckId, Finding, FrameRate, Seconds, Severity, TimeRange, timecode};

use super::finding;
use super::leader::LEADER_GAP;
use super::stills::silent_in_black;
use super::text::{channel_label, channel_phrase, fmt_duration, fmt_range, or_list, plural};

const CLIP_FAIL_SAMPLES: u64 = 100;
const CLIP_FAIL_REGIONS: usize = 3;
const DROPOUT_EDGE: Seconds = 1.0;
const SILENCE_GAP_MIN: Seconds = 0.020;
/// a hole in sound that was already this quiet can't be heard (a fade's
/// last breath going to digital zero)
const DROPOUT_AUDIBLE_DBFS: f64 = -60.0;
const SILENCE_GAP_MAX: Seconds = 2.0;
/// a level drop this deep went below the noise floor of any real recording,
/// so the exact figure only reflects the analyser's floor for zero samples
const DROP_TO_SILENCE_DB: f64 = 100.0;
/// slack for durations that are a whole number of analysis blocks
const EPSILON: Seconds = 1e-6;

fn worst_region<'a>(regions: &[&'a ClipRegion]) -> Option<&'a ClipRegion> {
    regions
        .iter()
        .copied()
        .reduce(|best, r| if r.samples > best.samples { r } else { best })
}

pub(super) fn clipping(a: &AudioAnalysis, fps: Option<FrameRate>, out: &mut Vec<Finding>) {
    let regions = &a.clipping.regions;
    let full: Vec<&ClipRegion> = regions
        .iter()
        .filter(|r| r.kind == ClipKind::FullScale)
        .collect();
    if let Some(worst) = worst_region(&full) {
        // clipped_samples also counts flat tops, so the full-scale share is
        // summed from the regions
        let samples: u64 = full.iter().map(|r| u64::from(r.samples)).sum();
        let severity = if samples >= CLIP_FAIL_SAMPLES || full.len() >= CLIP_FAIL_REGIONS {
            Severity::Fail
        } else {
            Severity::Warn
        };
        out.push(finding(
            CheckId::Clipping,
            severity,
            "Audio clipping",
            format!(
                "{} at full scale, {} in all. The worst is on {}, {}, with {}.",
                plural(full.len(), "clipped region", "clipped regions"),
                plural(samples as usize, "clipped sample", "clipped samples"),
                channel_phrase(&a.roles, worst.channel),
                fmt_range(&worst.range, fps),
                plural(worst.samples as usize, "clipped sample", "clipped samples")
            ),
            "Clipped audio is distorted for good, and a cinema sound system makes it more \
             obvious, not less.",
            Some(
                "Turn those moments down with clip gain, then in Fairlight add a limiter on the \
                 main bus with true peak -1 dBTP. In Premiere add a Hard Limiter to the Mix \
                 track."
                    .into(),
            ),
            full.iter().map(|r| r.range).collect(),
        ));
    }

    let flat: Vec<&ClipRegion> = regions
        .iter()
        .filter(|r| r.kind == ClipKind::FlatTop)
        .collect();
    if let Some(worst) = worst_region(&flat) {
        out.push(finding(
            CheckId::Clipping,
            Severity::Warn,
            "Clipped before the mix",
            format!(
                "{} with flat tops at {:.1} dBFS, below full scale: it clipped at recording or \
                 in an earlier render and was turned down afterwards. The worst is at {} on {}.",
                plural(flat.len(), "region", "regions"),
                worst.level_dbfs,
                timecode(worst.range.start, fps),
                channel_phrase(&a.roles, worst.channel)
            ),
            "Turning clipped audio down doesn't remove the distortion, it's still audible.",
            Some(
                "Swap in an alternate take for those lines, or repair them with a de-clipper \
                 (Audition's DeClipper, iZotope RX De-clip) before the mix."
                    .into(),
            ),
            flat.iter().map(|r| r.range).collect(),
        ));
    }
}

fn worst_event<'a>(events: &[&'a Dropout], key: fn(&Dropout) -> f64) -> Option<&'a Dropout> {
    events
        .iter()
        .copied()
        .reduce(|best, e| if key(e) > key(best) { e } else { best })
}

pub(super) fn dropouts(
    a: &AudioAnalysis,
    picture: Option<&PictureAnalysis>,
    fps: Option<FrameRate>,
    out: &mut Vec<Finding>,
) {
    let body: Vec<&Dropout> =
        a.dropouts
            .events
            .iter()
            .filter(|e| {
                e.range.start >= a.start + DROPOUT_EDGE && e.range.end <= a.end() - DROPOUT_EDGE
            })
            // falling silent from a whisper is a fade ending, not a hole
            .filter(|e| e.reference_db >= DROPOUT_AUDIBLE_DBFS)
            // a countdown's silence either side of its sync beep is the leader's
            // card, not a hole in the film
            .filter(|e| {
                !a.signals.pops.iter().any(|p| {
                    e.range.start <= p.end + LEADER_GAP && e.range.end >= p.start - LEADER_GAP
                })
            })
            .collect();
    let silences = |keep: fn(Seconds) -> bool| -> Vec<&Dropout> {
        body.iter()
            .copied()
            .filter(|e| e.kind == DropoutKind::DigitalSilence && keep(e.range.duration()))
            .filter(|e| !picture.is_some_and(|p| silent_in_black(p, &e.range)))
            .collect()
    };
    let gaps = silences(|d| (SILENCE_GAP_MIN - EPSILON..=SILENCE_GAP_MAX).contains(&d));
    let long = silences(|d| d > SILENCE_GAP_MAX);
    let drops: Vec<&Dropout> = body
        .iter()
        .copied()
        .filter(|e| e.kind == DropoutKind::LevelDrop)
        .collect();

    let longest = |e: &Dropout| e.range.duration();
    let ranges = |events: &[&Dropout]| events.iter().map(|e| e.range).collect::<Vec<_>>();

    if let Some(worst) = worst_event(&gaps, longest) {
        out.push(finding(
            CheckId::Dropouts,
            Severity::Warn,
            "Possible gap in the audio",
            if gaps.len() == 1 {
                format!(
                    "{} of digital silence mid-film, at {}.",
                    fmt_duration(worst.range.duration()),
                    timecode(worst.range.start, fps)
                )
            } else {
                format!(
                    "{} holes of digital silence mid-film. The longest is {} at {}.",
                    gaps.len(),
                    fmt_duration(worst.range.duration()),
                    timecode(worst.range.start, fps)
                )
            },
            "A sudden hole of pure digital silence is usually a missing clip or a render gap, \
             and it's obvious in a quiet cinema.",
            Some(
                "Scrub to each timecode and fill the gap: extend the clip, crossfade across it, \
                 or lay room tone under it."
                    .into(),
            ),
            ranges(&gaps),
        ));
    }
    if let Some(worst) = worst_event(&long, longest) {
        out.push(finding(
            CheckId::Dropouts,
            Severity::Info,
            "Long digital silence",
            if long.len() == 1 {
                format!(
                    "{} of digital silence at {}. Check it's intentional.",
                    fmt_duration(worst.range.duration()),
                    timecode(worst.range.start, fps)
                )
            } else {
                format!(
                    "{} stretches of digital silence over 2 s. The longest is {} at {}. Check \
                     they're intentional.",
                    long.len(),
                    fmt_duration(worst.range.duration()),
                    timecode(worst.range.start, fps)
                )
            },
            "Pure digital silence sounds like the audio has cut out. Most films keep room tone \
             under quiet moments.",
            Some("If it isn't a deliberate silence, lay room tone under it.".into()),
            ranges(&long),
        ));
    }
    if let Some(worst) = worst_event(&drops, |e| e.depth_db) {
        let depth = if worst.depth_db.is_finite() && worst.depth_db < DROP_TO_SILENCE_DB {
            format!("by {:.0} dB", worst.depth_db)
        } else {
            "to silence".to_string()
        };
        let at = timecode(worst.range.start, fps);
        out.push(finding(
            CheckId::Dropouts,
            Severity::Warn,
            "Audio drops out",
            if drops.len() == 1 {
                format!(
                    "At {at} the level falls {depth} for {} and comes straight back.",
                    fmt_duration(worst.range.duration())
                )
            } else {
                format!(
                    "{} sudden drops where the level falls by 40 dB or more and comes straight \
                     back. The deepest falls {depth} at {at}.",
                    drops.len()
                )
            },
            "A brief deep drop is usually a wireless mic hit or a missing clip.",
            Some(
                "Scrub to each timecode. Patch it from an alternate take or the backup recorder, \
                 or crossfade across the hole."
                    .into(),
            ),
            ranges(&drops),
        ));
    }
}

pub(super) fn digital_silences(a: &AudioAnalysis) -> Vec<TimeRange> {
    a.dropouts
        .events
        .iter()
        .filter(|e| e.kind == DropoutKind::DigitalSilence)
        .map(|e| e.range)
        .collect()
}

const HUM_WARN_PRESENCE: f64 = 0.5;
const HUM_INFO_PRESENCE: f64 = 0.25;
const HUM_MIN_STRENGTH_DB: f64 = 12.0;

pub(super) fn hum(a: &AudioAnalysis, out: &mut Vec<Finding>) {
    let h = &a.hum;
    let Some(hz) = h.mains_hz else { return };
    if h.presence < HUM_INFO_PRESENCE || h.strength_db < HUM_MIN_STRENGTH_DB {
        return;
    }
    let warn = h.presence >= HUM_WARN_PRESENCE;
    out.push(finding(
        CheckId::Hum,
        if warn { Severity::Warn } else { Severity::Info },
        &format!("Mains hum at {hz} Hz"),
        format!(
            "A steady {hz} Hz buzz with its harmonics runs through {:.0}% of the film, about {:.0} dB above the sound around it.",
            h.presence * 100.0,
            h.strength_db
        ),
        "Hum comes from lights and cables on set, and a cinema's subwoofer makes it impossible to miss.",
        Some(if warn {
            "Run a de-hum filter on the dialogue, or click Fix here.".into()
        } else {
            "If you can hear it, run a de-hum filter on the dialogue.".into()
        }),
        vec![],
    ));
}

/// a DC offset this far from zero (-40 dBFS) is a fault, not a mix choice
const DC_WARN: f64 = 0.01;

pub(super) fn dc_offset(a: &AudioAnalysis, out: &mut Vec<Finding>) {
    let shifted: Vec<(usize, f64)> = a
        .signals
        .dc_offset
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, dc)| dc.abs() >= DC_WARN)
        .collect();
    let Some(&(worst, dc)) = shifted
        .iter()
        .max_by(|x, y| x.1.abs().total_cmp(&y.1.abs()))
    else {
        return;
    };
    let names: Vec<String> = shifted
        .iter()
        .map(|(c, _)| channel_label(&a.roles, *c))
        .collect();
    let which = if shifted.len() == a.signals.dc_offset.len() && shifted.len() > 1 {
        "every channel".to_string()
    } else {
        format!("the {}", or_list(&names).replace(" or ", " and "))
    };
    out.push(finding(
        CheckId::DcOffset,
        Severity::Warn,
        "Sound is shifted off centre (DC offset)",
        format!(
            "The waveform on {which} sits off zero, by up to {:.1}% ({:.0} dBFS on the {}).",
            dc.abs() * 100.0,
            20.0 * dc.abs().log10(),
            channel_label(&a.roles, worst)
        ),
        "An offset usually comes from a faulty audio interface or plugin. It wastes headroom and \
         makes a click wherever the sound is cut.",
        Some("Click Fix here, or put a DC offset or low-cut filter on that track.".into()),
        vec![],
    ));
}
