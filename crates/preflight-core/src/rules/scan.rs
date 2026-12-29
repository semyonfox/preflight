use crate::picture::PictureAnalysis;
use crate::preset::Preset;
use crate::types::{CheckId, FileFacts, Finding, Severity};
use crate::vocab::Field;

use super::finding;

pub(crate) const PROGRESSIVE_LABEL_TITLE: &str = "Labelled interlaced, picture is progressive";
const PROGRESSIVE_MIN_DECIDED: u64 = 100;
const PROGRESSIVE_MAX_FIELDS: f64 = 0.02;

pub(super) fn interlaced(
    facts: &FileFacts,
    preset: &Preset,
    picture: Option<&PictureAnalysis>,
    out: &mut Vec<Finding>,
) {
    let Some(v) = &facts.video else {
        return;
    };
    let Some(order) = v.field_order.as_deref() else {
        return;
    };
    if !preset.video.progressive_only || matches!(order, "progressive" | "unknown") {
        return;
    }
    // a reliable progressive read calls for relabelling. deinterlacing would harm the picture
    if let Some(i) = picture.and_then(|p| p.interlace) {
        let fields = i.tff + i.bff;
        let decided = fields + i.progressive;
        if decided >= PROGRESSIVE_MIN_DECIDED
            && (fields as f64) <= PROGRESSIVE_MAX_FIELDS * decided as f64
        {
            out.push(finding(
                CheckId::Interlaced,
                Severity::Warn,
                PROGRESSIVE_LABEL_TITLE,
                format!(
                    "The file says the picture is interlaced, but {:.0}% of its frames are \
                     progressive.",
                    i.progressive as f64 * 100.0 / decided as f64
                ),
                "A lab or player that trusts the label deinterlaces a picture that doesn't \
                 need it, which softens it.",
                Some(
                    "Export with the field order set to progressive (Resolve: untick Field \
                     rendering. Premiere: Field Order, Progressive), or click Fix here to \
                     relabel it."
                        .into(),
                ),
                vec![],
            ));
            return;
        }
    }
    out.push(finding(
        CheckId::Interlaced,
        preset.severity(Field::Scan, Severity::Fail),
        "Interlaced video",
        format!(
            "The picture is interlaced, {}. {}",
            match order {
                "tt" | "bt" => "top field first",
                "bb" | "tb" => "bottom field first",
                _ => "field order unclear",
            },
            preset.asks_for(Field::Scan, "progressive")
        ),
        "Projectors and screens are all progressive, so interlaced picture shows combing on \
         movement.",
        Some(
            "Export progressive: Resolve Deliver page > Video > Advanced Settings, untick \
             Field rendering. Premiere: Export > Video > Field Order, Progressive."
                .into(),
        ),
        vec![],
    ));
}

const COMBING_RATIO: f64 = 0.2;
const COMBING_MIN_FRAMES: u64 = 25;
const VFR_RATIO: f64 = 0.02;
/// frame durations spread by more than this share of the average vary for
/// real, not by timestamp rounding (one tick of 41 ms is 2.4%)
const VFR_SPREAD: f64 = 0.1;
const VFR_RATE_MISMATCH: f64 = 1e-4;

pub(super) fn combing(p: &PictureAnalysis, facts: &FileFacts, out: &mut Vec<Finding>) {
    let Some(i) = &p.interlace else { return };
    let labelled_interlaced = facts
        .video
        .as_ref()
        .and_then(|v| v.field_order.as_deref())
        .is_some_and(|o| matches!(o, "tt" | "bb" | "tb" | "bt"));
    if labelled_interlaced {
        // Interlaced already covers a file that says so
        return;
    }
    let fields = i.tff + i.bff;
    let decided = fields + i.progressive;
    if fields < COMBING_MIN_FRAMES || decided == 0 {
        return;
    }
    let ratio = fields as f64 / decided as f64;
    if ratio >= COMBING_RATIO {
        out.push(finding(
            CheckId::Combing,
            Severity::Warn,
            "Hidden interlacing",
            format!(
                "The file says it's progressive, but {:.0}% of frames look interlaced.",
                ratio * 100.0
            ),
            "Interlaced frames show comb-like lines on moving edges on any modern screen or projector.",
            Some("Deinterlace the source clips in your editor, or click Fix here.".into()),
            vec![],
        ));
    }
}

pub(super) fn vfr(p: &PictureAnalysis, facts: &FileFacts, out: &mut Vec<Finding>) {
    let Some(ratio) = p.vfr_ratio else { return };
    if ratio <= VFR_RATIO {
        return;
    }
    // containers with millisecond timestamps (mkv, webm) make a steady
    // 23.976 alternate 41 and 42 ms, which vfrdet counts as variable
    let really_varies = match p.vfr_spread {
        Some(spread) => spread > VFR_SPREAD,
        // older ffmpeg leaves the spread out; a real variable rate shows as
        // an average that disagrees with the stream's base rate
        None => facts.video.as_ref().is_some_and(|v| {
            v.r_frame_rate.is_some_and(|r| {
                let r = r.as_f64();
                r > 0.0 && ((v.frame_rate.as_f64() - r) / r).abs() > VFR_RATE_MISMATCH
            })
        }),
    };
    if !really_varies {
        return;
    }
    out.push(finding(
        CheckId::VariableFrameRate,
        Severity::Warn,
        "Frame rate changes during the film",
        format!(
            "{:.0}% of frames don't last as long as the ones around them. Phones and screen recorders do this.",
            ratio * 100.0
        ),
        "Labs, DCP tools and some players need one steady rate, or the picture drifts out of sync with the sound.",
        Some("Convert to a constant frame rate, or click Fix here.".into()),
        vec![],
    ));
}
