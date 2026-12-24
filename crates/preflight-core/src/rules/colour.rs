use crate::picture::PictureAnalysis;
use crate::preset::Preset;
use crate::types::{CheckId, FileFacts, Finding, FrameRate, Severity, VideoFacts, is_untagged};

use super::finding;
use super::text::{list_ranges, listed, or_list};

/// share of picture frames past both black and white that reads as full
/// range content behind a video-range label
const FULL_RANGE_LOOK: f64 = 0.2;
const LEVELS_INFO: f64 = 0.05;
const LEVELS_WARN: f64 = 0.2;
/// two range squeezes put black near 30 and white near 219. a dark shot alone proves nothing
const WASHED_BLACK: std::ops::RangeInclusive<u8> = 26..=42;
const WASHED_WHITE: std::ops::RangeInclusive<u8> = 200..=224;
/// fewer sampled picture frames than this and the levels say nothing
const LEVELS_MIN_FRAMES: u32 = 10;

fn hdr_transfer(t: Option<&str>) -> bool {
    matches!(t, Some("smpte2084" | "arib-std-b67"))
}

pub(super) fn color(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else { return };
    let prim = v.color_primaries.as_deref();
    let trc = v.color_transfer.as_deref();
    let space = v.color_space.as_deref();

    if hdr_transfer(trc) {
        if !preset.video.allow_hdr {
            let kind = if trc == Some("smpte2084") {
                "HDR10 (PQ)"
            } else {
                "HLG"
            };
            out.push(finding(
                CheckId::Hdr,
                Severity::Fail,
                "HDR picture in an SDR delivery",
                format!("The picture is {kind} HDR. This delivery expects standard dynamic range (Rec.709)."),
                "HDR played on a normal projector or screen looks grey and flat, or blown out.",
                Some("Grade or export for Rec.709 SDR.".into()),
                vec![],
            ));
        }
        return;
    }

    let tags = [prim, trc, space];
    let missing = tags.iter().filter(|t| is_untagged(**t)).count();
    // a master goes to a lab, where a guess is a risk; a screener is watched
    // in a browser that assumes Rec.709 for HD anyway
    let master = listed(&preset.video.preferred_codecs, "prores");
    if missing == 3 {
        out.push(finding(
            CheckId::ColorTags,
            if master { Severity::Warn } else { Severity::Info },
            "Colour isn't labelled",
            "The file doesn't say which colour standard it uses (primaries, transfer and matrix are all untagged).".into(),
            "Without labels each player guesses, so the same file can look darker or more washed out on different screens.",
            Some(if master {
                "Export with Rec.709 colour tags, or click Fix here to add them.".into()
            } else {
                "Export with Rec.709 colour tags.".into()
            }),
            vec![],
        ));
    } else if missing > 0 {
        let names = ["primaries", "transfer", "matrix"];
        let gaps: Vec<&str> = tags
            .iter()
            .zip(names)
            .filter(|(t, _)| is_untagged(**t))
            .map(|(_, n)| n)
            .collect();
        out.push(finding(
            CheckId::ColorTags,
            Severity::Info,
            "Colour is only partly labelled",
            format!(
                "The {} {} untagged.",
                or_list(&gaps).replace(" or ", " and "),
                if gaps.len() == 1 { "is" } else { "are" }
            ),
            "Players fill the gap with a guess, usually the right one for HD.",
            None,
            vec![],
        ));
    }

    let sd = |t: Option<&str>| matches!(t, Some("bt470bg" | "smpte170m" | "bt470m"));
    if v.height >= 720 && (sd(prim) || sd(space)) {
        out.push(finding(
            CheckId::ColorTags,
            Severity::Warn,
            "SD colour labels on an HD picture",
            format!(
                "The picture is {}×{} but labelled with standard-definition colour ({}).",
                v.width,
                v.height,
                [prim, space]
                    .into_iter()
                    .flatten()
                    .find(|t| sd(Some(t)))
                    .unwrap_or("bt601")
            ),
            "Players that trust the label shift reds and greens slightly compared with your grade.",
            Some("Export with Rec.709 colour, which is what HD uses.".into()),
            vec![],
        ));
    }
    if prim == Some("bt2020") {
        out.push(finding(
            CheckId::ColorTags,
            Severity::Warn,
            "Wide-gamut colour in an SDR file",
            "The picture is labelled Rec.2020 colour without HDR.".into(),
            "Projectors and players that expect Rec.709 show it duller, or with skin tones off.",
            Some("Export with Rec.709 colour unless the festival asked for Rec.2020.".into()),
            vec![],
        ));
    }
    if full_range(v) {
        out.push(finding(
            CheckId::VideoRange,
            Severity::Warn,
            "Full-range levels",
            format!(
                "The picture is labelled full range ({}). Films are normally delivered in video range.",
                v.color_range.as_deref().filter(|r| *r == "pc").map_or_else(|| v.pix_fmt.clone().unwrap_or_default(), |_| "pc".to_string())
            ),
            "Many players and projectors don't honour the label, so shadows go crushed or the picture looks flat.",
            Some("Export with video (limited) levels, or click Fix here to convert.".into()),
            vec![],
        ));
    }
}

fn full_range(v: &VideoFacts) -> bool {
    v.color_range.as_deref() == Some("pc")
        || v.pix_fmt.as_deref().is_some_and(|p| p.starts_with("yuvj"))
}

pub(super) fn levels(
    p: &PictureAnalysis,
    facts: &FileFacts,
    fps: Option<FrameRate>,
    out: &mut Vec<Finding>,
) {
    let Some(l) = &p.levels else { return };
    if l.picture_frames < LEVELS_MIN_FRAMES {
        return;
    }
    let flagged_full = facts.video.as_ref().is_some_and(full_range);
    if flagged_full {
        // the content is meant to use the whole range; VideoRange covers it
        return;
    }
    if l.below_ratio >= FULL_RANGE_LOOK && l.above_ratio >= FULL_RANGE_LOOK {
        out.push(finding(
            CheckId::VideoLevels,
            Severity::Warn,
            "Levels look like full range",
            format!(
                "Across the film the picture goes below video black (in {:.0}% of the shots with picture in them) and above video white ({:.0}%), which is what full-range footage looks like when it's labelled as normal video.",
                l.below_ratio * 100.0,
                l.above_ratio * 100.0
            ),
            "Players will crush the shadows and clip the highlights compared with what you graded.",
            Some("Check the export's data levels setting (Video, not Full).".into()),
            l.out_of_range.clone(),
        ));
        return;
    }
    if WASHED_BLACK.contains(&l.darkest) && WASHED_WHITE.contains(&l.brightest) {
        out.push(finding(
            CheckId::VideoLevels,
            Severity::Warn,
            "Picture looks washed out",
            format!(
                "The darkest parts never go below {} and the brightest never above {} (video black is 16, white 235). That's the usual sign of levels being converted twice.",
                l.darkest, l.brightest
            ),
            "Blacks show as dark grey and the whole picture looks flat on every screen. Ignore this if you graded a faded look on purpose.",
            Some("Check the export's data levels setting, and that clips weren't interpreted as full range.".into()),
            vec![],
        ));
        return;
    }
    let worst = l.below_ratio.max(l.above_ratio);
    if worst >= LEVELS_INFO {
        let (side, ranges) = match (l.below_ratio >= LEVELS_INFO, l.above_ratio >= LEVELS_INFO) {
            (true, true) => ("below black and above white", &l.out_of_range),
            (true, false) => ("below video black", &l.below_ranges),
            _ => ("above video white", &l.above_ranges),
        };
        out.push(finding(
            CheckId::VideoLevels,
            if worst >= LEVELS_WARN {
                Severity::Warn
            } else {
                Severity::Info
            },
            "Some shots go past black or white",
            format!(
                "Parts of the picture go {side} in {:.0}% of the shots with picture in them: {}.",
                worst * 100.0,
                list_ranges(ranges, fps)
            ),
            "Anything past the legal range gets clipped by the projector, so detail there is lost.",
            None,
            ranges.clone(),
        ));
    }
}
