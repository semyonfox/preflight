use crate::preset::Preset;
use crate::report::Report;
use crate::rules;
use crate::types::{CheckId, VideoFacts};

use super::output::{FileType, Output, VideoFormat, delivery_format, prefers, prores_flavour};
use super::picture::{hd, standard_rate, untagged};
use super::timing::{conform_target, leader_cut};
use super::{FixId, active};

pub(super) fn picture_options(
    report: &Report,
    v: &VideoFacts,
    preset: &Preset,
    output: &Output,
    push: &mut impl FnMut(FixId, String, String, Vec<CheckId>),
) {
    if active(report, CheckId::ColorTags).is_some() && untagged(v) && hd(v) {
        push(
            FixId::ColorTags,
            "Tag the colour as Rec.709".into(),
            "Adds the missing colour labels so players show it the way it looked in your editor. The picture is copied, not re-encoded.".into(),
            vec![CheckId::ColorTags],
        );
    }
    if active(report, CheckId::VideoRange).is_some() {
        push(
            FixId::VideoRange,
            "Convert to standard video levels".into(),
            "Your file uses full-range levels, which many players and projectors show too dark or too flat. This converts it to the normal video range.".into(),
            vec![CheckId::VideoRange],
        );
    }
    let mislabelled = active(report, CheckId::Interlaced)
        .is_some_and(|f| f.title == rules::PROGRESSIVE_LABEL_TITLE);
    if mislabelled {
        push(
            FixId::MarkProgressive,
            "Label the picture progressive".into(),
            "The frames are already progressive, only the label says otherwise. This writes them with the right label and leaves the picture as it is."
                .into(),
            vec![CheckId::Interlaced],
        );
    }
    let interlace: Vec<CheckId> = [CheckId::Interlaced, CheckId::Combing]
        .into_iter()
        .filter(|c| active(report, *c).is_some() && !(*c == CheckId::Interlaced && mislabelled))
        .collect();
    if !interlace.is_empty() {
        push(
            FixId::Deinterlace,
            "Remove the interlacing".into(),
            "Converts the picture to progressive so moving edges don't show comb-like lines."
                .into(),
            interlace,
        );
    }
    if active(report, CheckId::VariableFrameRate).is_some() {
        let rate = standard_rate(v.frame_rate.as_f64());
        push(
            FixId::ConstantFrameRate,
            format!("Make the frame rate a steady {}", fmt_rate(rate)),
            "Phones and screen recorders change the frame rate on the fly. Festivals and labs need one rate all the way through.".into(),
            vec![CheckId::VariableFrameRate],
        );
    }
    if let Some(to) = conform_target(v, preset)
        && active(report, CheckId::FrameRate).is_some()
    {
        let faster = f64::from(to) > v.frame_rate.as_f64();
        let (pace, length, pitch) = if faster {
            ("faster", "shorter", "rises")
        } else {
            ("slower", "longer", "drops")
        };
        push(
            FixId::Conform,
            format!("Conform to {to} fps"),
            format!(
                "Plays every frame {:.1}% {pace}, the way labs do it, so it runs at {to} fps. The film gets {} {length} and the sound {pitch} in pitch by an amount nobody can hear.",
                (f64::from(to) / v.frame_rate.as_f64() - 1.0).abs() * 100.0,
                fmt_short(
                    report.file.duration * (1.0 - v.frame_rate.as_f64() / f64::from(to)).abs()
                )
            ),
            vec![CheckId::FrameRate],
        );
    }
    if active(report, CheckId::PixelAspect).is_some() {
        push(
            FixId::PixelAspect,
            "Use square pixels".into(),
            "Rescales the picture so it shows at the right shape in every player.".into(),
            vec![CheckId::PixelAspect],
        );
    }
    let turned = report
        .findings
        .iter()
        .any(|f| f.check == CheckId::Orientation && f.title == rules::TURNED_TITLE);
    if turned {
        push(
            FixId::Upright,
            "Write the picture the right way up".into(),
            "Turns the picture itself instead of relying on a label, so every player and projector shows it upright.".into(),
            vec![CheckId::Orientation],
        );
    }
    if active(report, CheckId::Leader).is_some()
        && let Some(cut) = leader_cut(report)
    {
        let tc = |t: f64| crate::types::timecode(t, Some(v.frame_rate));
        let black = |kept: bool, side: &str| {
            if kept {
                format!(", keeping a second of black {side} the film")
            } else {
                String::new()
            }
        };
        let (title, description) = match cut.end {
            None => (
                "Start the copy at the film's first frame".to_string(),
                format!(
                    "Cuts off what comes before {}{}.",
                    tc(cut.start),
                    black(cut.black_before, "before")
                ),
            ),
            Some(end) if cut.start > 0.0 => (
                "Cut the leader off both ends".to_string(),
                format!(
                    "Keeps {} to {} and cuts off the rest.",
                    tc(cut.start),
                    tc(end)
                ),
            ),
            Some(end) => (
                "End the copy at the film's last frame".to_string(),
                format!(
                    "Cuts off what comes after {}{}.",
                    tc(end),
                    black(cut.black_after, "after")
                ),
            ),
        };
        push(FixId::TrimLeader, title, description, vec![CheckId::Leader]);
    }
    if active(report, CheckId::FrameSize).is_some() {
        push(
            FixId::EvenSize,
            "Make the frame size even".into(),
            format!(
                "Adds one line of black to make it {}x{}. Nobody will see it.",
                v.width + v.width % 2,
                v.height + v.height % 2
            ),
            vec![CheckId::FrameSize],
        );
    }
    if preset.video.cinema_container && active(report, CheckId::CinemaContainer).is_some() {
        let fit = rules::cinema_fit(v, report.picture.as_ref());
        let (w, h) = fit.size;
        let b = fit.bars;
        let crop = if b.top + b.bottom + b.left + b.right >= 0.01 {
            "Crops off the black bars and scales"
        } else {
            "Scales"
        };
        let description = if fit.fill {
            format!(
                "{crop} the picture to fill {w}x{h}, the {} frame cinema projectors play. A sliver at the edges may be trimmed to make it fit exactly.",
                fit.shape.ratio()
            )
        } else {
            format!(
                "{crop} the picture to {w}x{h}, the {} frame cinema projectors play, with thin black bars where its shape doesn't fill the frame. Nothing is cut off.",
                fit.shape.ratio()
            )
        };
        let mut checks = vec![CheckId::CinemaContainer];
        if active(report, CheckId::Framing).is_some() {
            checks.push(CheckId::Framing);
        }
        push(
            FixId::CinemaContainer,
            format!("Fit it to the cinema's {} frame", fit.shape.ratio()),
            description,
            checks,
        );
    }
    let wrong_type = active(report, CheckId::FileType).is_some();
    let wrong_codec = active(report, CheckId::VideoCodec).is_some();
    let slow_start = report
        .findings
        .iter()
        .any(|f| f.check == CheckId::FastStart);
    if wrong_type && !wrong_codec && rewraps_as_mp4(v, preset, output) {
        push(
            FixId::FastStart,
            "Save it as an MP4".into(),
            "Moves the film into an .mp4 file. The picture is copied exactly, and uncompressed sound becomes AAC, because an MP4 can't hold it.".into(),
            vec![CheckId::FileType, CheckId::FastStart],
        );
    } else if slow_start {
        // offered on the note, not ticked: it's only worth doing for a file
        // that will be played straight from a link
        push(
            FixId::FastStart,
            "Let it play straight away online".into(),
            "Moves the file's index to the front. Takes seconds, and picture and sound are copied exactly.".into(),
            vec![CheckId::FastStart],
        );
    }
    // a converted picture goes in a new file, of a type they take
    let retyped = |ext: &str| wrong_type && preset.file.types.iter().any(|t| t == ext);
    let playback = active(report, CheckId::Playback).is_some();
    let mut delivery_offered = false;
    if wrong_codec {
        if preset.wants_prores() {
            if let Some(flavour) = prores_flavour(preset, output) {
                push(
                    FixId::Prores,
                    format!("Convert the picture to {}", flavour.name()),
                    format!(
                        "Meets the codec rule. It can't bring back detail an earlier, smaller export lost.{}",
                        if output.file_type == FileType::Mp4 {
                            " MP4 can't hold ProRes, so this copy is written as .mov."
                        } else {
                            ""
                        }
                    ),
                    if retyped("mov") {
                        vec![CheckId::VideoCodec, CheckId::FileType]
                    } else {
                        vec![CheckId::VideoCodec]
                    },
                );
            }
        } else if prefers(preset, "h264") || prefers(preset, "hevc") {
            let mut checks = vec![CheckId::VideoCodec];
            if playback {
                checks.push(CheckId::Playback);
            }
            if retyped("mp4") && output.file_type != FileType::Mov {
                checks.push(CheckId::FileType);
            }
            let format = delivery_format(preset, output);
            push(
                FixId::H264,
                format!("Convert the picture to {}", format.name()),
                if format == VideoFormat::Hevc {
                    "Makes a high-quality H.265. It's smaller than H.264, but some browsers can't play it.".into()
                } else {
                    "Makes a high-quality H.264 that uploads and plays everywhere.".into()
                },
                checks,
            );
            delivery_offered = true;
        }
    }
    if playback && !delivery_offered {
        let format = delivery_format(preset, output);
        push(
            FixId::H264,
            format!("Re-encode as standard {}", format.name()),
            if format == VideoFormat::Hevc {
                "Writes 8-bit 4:2:0 H.265, as chosen in Settings. Some browsers still can't play H.265: choose H.264 in Settings for a file every browser plays.".into()
            } else {
                "Writes 8-bit 4:2:0 H.264, the kind every browser, laptop and festival portal plays.".into()
            },
            vec![CheckId::Playback],
        );
    }
}

/// an H.264 or H.265 picture can move into an mp4 as it is
fn rewraps_as_mp4(v: &VideoFacts, preset: &Preset, output: &Output) -> bool {
    output.file_type != FileType::Mov
        && matches!(v.codec.as_str(), "h264" | "hevc")
        && preset.file.types.iter().any(|t| t == "mp4")
}

fn fmt_short(seconds: f64) -> String {
    if seconds < 0.1 {
        "a fraction of a second".into()
    } else if seconds < 10.0 {
        format!("{seconds:.1} s")
    } else {
        format!("{seconds:.0} s")
    }
}

fn fmt_rate(rate: (u32, u32)) -> String {
    let r = f64::from(rate.0) / f64::from(rate.1);
    let s = format!("{r:.3}");
    format!("{} fps", s.trim_end_matches('0').trim_end_matches('.'))
}
