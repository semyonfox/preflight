use crate::audio::AudioAnalysis;
use crate::layout::ChannelRole;
use crate::preset::Preset;
use crate::types::{CheckId, Finding, Seconds, Severity};
use crate::vocab::Field;

use super::finding;
use super::text::round1;

const TRUE_PEAK_FAIL_OVER_DB: f64 = 1.0;
const DEFAULT_TOLERANCE_LU: f64 = 1.0;
const LOUDNESS_FAIL_LU: f64 = 3.0;
const LOUDNESS_RANGE_INFO_LU: f64 = 20.0;
/// peaks above this mean there is sound, whatever the loudness reading
const SILENT_PEAK_DBFS: f64 = -70.0;
/// the loudness standard's shortest block
const LOUDNESS_MIN_SECONDS: Seconds = 0.4;

pub(super) fn true_peak(a: &AudioAnalysis, preset: &Preset, out: &mut Vec<Finding>) {
    let Some(max) = preset.audio.max_true_peak_dbtp else {
        return;
    };
    let peak = round1(a.loudness.true_peak_dbtp);
    if peak <= max {
        return;
    }
    let over = peak - max;
    out.push(finding(
        CheckId::TruePeak,
        preset.severity(
            Field::TruePeak,
            if over > TRUE_PEAK_FAIL_OVER_DB {
                Severity::Fail
            } else {
                Severity::Warn
            },
        ),
        "True peak over the limit",
        format!(
            "True peak reaches {peak:.1} dBTP, {over:.1} dB over. {}",
            preset.asks_for(Field::TruePeak, &preset.wants(Field::TruePeak))
        ),
        "Peaks over the limit clip when the file is converted for the cinema or encoded for \
         streaming.",
        Some(format!(
            "Fairlight: add a limiter on the main bus with true peak {max:.1} dBTP, or lower the \
             master by {over:.1} dB. Premiere: add a Hard Limiter to the Mix track a little \
             under {max:.1} dB, or lower the mix."
        )),
        vec![],
    ));
}

/// why a mix has no loudness reading: three different things, of which
/// only one is a silent soundtrack
enum Unmeasured {
    /// no channel the loudness standard counts: an unusual layout read as
    /// plain numbered channels, or only an LFE
    Layout,
    TooShort,
    Silent,
}

fn unmeasured(a: &AudioAnalysis) -> Unmeasured {
    let counted = a
        .roles
        .iter()
        .any(|r| !matches!(r, ChannelRole::Lfe | ChannelRole::Other));
    let sound = a
        .channels
        .per_channel
        .iter()
        .any(|c| c.peak_dbfs > SILENT_PEAK_DBFS);
    if !counted && sound {
        Unmeasured::Layout
    } else if a.duration < LOUDNESS_MIN_SECONDS && sound {
        Unmeasured::TooShort
    } else {
        Unmeasured::Silent
    }
}

pub(super) fn loudness(a: &AudioAnalysis, preset: &Preset, out: &mut Vec<Finding>) {
    let measured = a.loudness.integrated_lufs;
    if measured.is_none() {
        let why = match unmeasured(a) {
            Unmeasured::Silent => None,
            Unmeasured::Layout => Some((
                "Loudness couldn't be measured",
                "The sound tracks aren't labelled as speakers the loudness standard knows (left, \
                 right, centre, surrounds), so there's nothing to measure them against.",
                Some(
                    "Export the mix as stereo or 5.1 so each channel is labelled, then check again."
                        .to_string(),
                ),
            )),
            Unmeasured::TooShort => Some((
                "Too short to measure loudness",
                "Loudness is measured over 400 ms at a time, and this film is shorter than that.",
                None,
            )),
        };
        if let Some((title, detail, fix)) = why {
            let severity = if preset.audio.target_lufs.is_some() && fix.is_some() {
                Severity::Warn
            } else {
                Severity::Info
            };
            out.push(finding(
                CheckId::Loudness,
                severity,
                title,
                detail.into(),
                "The festival's loudness check can't be confirmed until it can be measured.",
                fix,
                vec![],
            ));
            return;
        }
    }
    let Some(target) = preset.audio.target_lufs else {
        let detail = match measured {
            Some(m) => format!(
                "Integrated loudness is {m:.1} LUFS. {} doesn't state a target.",
                preset.asker()
            ),
            None => "The mix is silent or close to it, so there's no loudness to measure.".into(),
        };
        out.push(finding(
            CheckId::Loudness,
            Severity::Info,
            "Loudness",
            detail,
            if preset.for_cinema() {
                "Ask the festival if they have a target. This is for reference."
            } else {
                "Platforms normalise playback, so this is for reference."
            },
            None,
            vec![],
        ));
        return;
    };
    let Some(m) = measured else {
        out.push(finding(
            CheckId::Loudness,
            Severity::Fail,
            "No measurable loudness",
            format!(
                "The mix is silent or close to it. {} asks for {target:.1} LUFS.",
                preset.asker()
            ),
            "A silent soundtrack is almost always a routing or export mistake.",
            Some(
                "Check the audio made it into the export: Resolve Deliver page > Audio > Export \
                 Audio with the main bus selected. In Premiere, Export > Audio enabled."
                    .into(),
            ),
            vec![],
        ));
        return;
    };
    let tolerance = preset.audio.tolerance_lu.unwrap_or(DEFAULT_TOLERANCE_LU);
    // judged on the value we print, so "-22.0 against -23 ±1" never warns
    let m = round1(m);
    let diff = m - target;
    if diff.abs() <= tolerance {
        return;
    }
    let (title, direction) = if diff > 0.0 {
        ("Mix is too loud", "down")
    } else {
        ("Mix is too quiet", "up")
    };
    out.push(finding(
        CheckId::Loudness,
        preset.severity(
            Field::Loudness,
            if diff.abs() > LOUDNESS_FAIL_LU {
                Severity::Fail
            } else {
                Severity::Warn
            },
        ),
        title,
        format!(
            "Integrated loudness is {m:.1} LUFS. {} asks for {target:.1} LUFS, give or take \
             {tolerance:.1}. Turn the whole mix {direction} by {:.1} dB.{}",
            preset.asker(),
            diff.abs(),
            // only a channel the loudness standard counts: an empty LFE
            // doesn't lower the reading
            if diff < 0.0
                && a.channels.silent_channels.iter().any(|&c| {
                    !matches!(
                        a.roles.get(c),
                        None | Some(ChannelRole::Lfe | ChannelRole::Other)
                    )
                })
            {
                " A silent channel is part of why it reads quiet, so fix that first and check \
                 again."
            } else {
                ""
            }
        ),
        "Festivals play shorts back to back at one volume, so a mix off target stands out next \
         to the others.",
        Some(format!(
            "Resolve Deliver page > Audio > Normalize Audio Levels, target {target:.1} LUFS, or \
             move the Fairlight main bus fader {direction} {:.1} dB. Premiere: Export > Effects > \
             Loudness Normalization, target {target:.1} LUFS. Check the true peak again after.",
            diff.abs()
        )),
        vec![],
    ));
}

pub(super) fn loudness_range(a: &AudioAnalysis, out: &mut Vec<Finding>) {
    let Some(lra) = a.loudness.range_lu else {
        return;
    };
    if lra <= LOUDNESS_RANGE_INFO_LU {
        return;
    }
    out.push(finding(
        CheckId::LoudnessRange,
        Severity::Info,
        "Wide loudness range",
        format!("Loudness range is {lra:.1} LU."),
        "Wide dynamics are fine in a cinema, but TV and online delivery often want 20 LU or \
         less.",
        None,
        vec![],
    ));
}
