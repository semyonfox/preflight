use crate::picture::PictureAnalysis;
use crate::preset::{Preset, height_name, size};
use crate::types::{CheckId, FileFacts, Finding, Severity};
use crate::vocab::Field;

use super::cinema::Cinema;
use super::finding;
use super::text::{fmt_rate, or_list};

const FRAME_RATE_EXACT: f64 = 0.001;
/// this close is the 1000/1001 family (23.976 vs 24), a conform not a re-edit
const FRAME_RATE_NEAR: f64 = 0.1;
/// the widest shape films come in (Ultra Panavision is 2.76:1)
const SCOPE_WIDEST: f64 = 2.8;

pub(super) fn frame_rate(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else {
        return;
    };
    let rates = &preset.video.frame_rates;
    let actual = v.frame_rate.as_f64();
    let Some(nearest) = rates
        .iter()
        .copied()
        .min_by(|a, b| (a - actual).abs().total_cmp(&(b - actual).abs()))
    else {
        return;
    };
    let diff = (nearest - actual).abs();
    if diff <= FRAME_RATE_EXACT {
        return;
    }
    let wanted = or_list(&rates.iter().map(|r| fmt_rate(*r)).collect::<Vec<_>>());
    let field = Field::FrameRate;
    let detail = format!(
        "Your film runs at {} fps. {}",
        v.frame_rate,
        preset.asks_for(field, &preset.wants(field))
    );
    let export = "Resolve Deliver page > Video > Frame rate (the timeline frame rate has to \
                  match). Premiere: Export > Video > Frame Rate.";
    if diff <= FRAME_RATE_NEAR {
        out.push(finding(
            CheckId::FrameRate,
            preset.severity(field, Severity::Warn),
            "Frame rate is close but not exact",
            detail,
            "Labs usually conform this with a 0.1% speed change, but confirm with the festival \
             before you send it.",
            Some(format!(
                "Ask the festival whether {} fps is fine. If not, export at {} fps: {export}",
                v.frame_rate,
                fmt_rate(nearest)
            )),
            vec![],
        ));
    } else {
        out.push(finding(
            CheckId::FrameRate,
            preset.severity(field, Severity::Fail),
            &preset.title(field, "Frame rate not accepted", "The frame rate"),
            detail,
            "A frame rate the festival doesn't list stutters on their playback system or gets \
             the film rejected.",
            Some(format!(
                "Conform to {wanted} fps in the export settings: {export}"
            )),
            vec![],
        ));
    }
}

pub(super) fn resolution(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let (Some(v), Some(min)) = (&facts.video, preset.video.min_height) else {
        return;
    };
    // the picture as it plays: a phone clip stored sideways is judged the
    // way it shows, and an upright one by its short side, the "lines"
    let (w, h) = v.shown_size();
    let (long, short) = (w.max(h), w.min(h));
    if short >= min || (preset.video.cinema_container && Cinema::of_frame(w, h).is_some()) {
        return;
    }
    // scope at full HD width still counts as HD. the height rule rejects genuinely small frames
    let full_width = u64::from(min) * 16 / 9;
    if w > h && u64::from(long) >= full_width && f64::from(long) <= SCOPE_WIDEST * f64::from(short)
    {
        out.push(finding(
            CheckId::Resolution,
            Severity::Info,
            "Wide frame without letterbox",
            format!(
                "Your film is {w} x {h}: full width, shorter than {min} because of the wide shape."
            ),
            "Most festivals take this as it is. A few want wide films letterboxed inside \
             1920x1080, so check their spec.",
            None,
            vec![],
        ));
        return;
    }
    let field = Field::Resolution;
    out.push(finding(
        CheckId::Resolution,
        preset.severity(field, Severity::Fail),
        "Resolution too low",
        format!(
            "Your film is {w} x {h}. {}",
            preset.asks_for(field, &preset.wants(field))
        ),
        "A low-resolution file gets upscaled for the big screen and looks soft.",
        Some(
            "Export at 1920x1080 or larger: Resolve Deliver page > Video > Resolution. \
             Premiere: Export > Video > Frame Size. Re-render from the source rather than \
             upscaling a small export."
                .into(),
        ),
        vec![],
    ));
}

/// exact sizes and an upper limit. the smallest size is `resolution`'s
pub(super) fn listed_size(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else { return };
    let field = Field::Resolution;
    let (w, h) = v.shown_size();
    let sizes: Vec<(u32, u32)> = preset
        .video
        .frame_sizes
        .iter()
        .filter_map(|s| size(s))
        .collect();
    let too_big = preset.video.max_height.is_some_and(|max| {
        // the 16:9 box that height stands for, so a wide film can't slip past
        h > max || u64::from(w) > u64::from(max) * 2048 / 1080
    });
    if !too_big && (sizes.is_empty() || sizes.contains(&(w, h))) {
        return;
    }
    // a scope or 4:3 film fills a listed frame one way and not the other
    let fills = |(bw, bh): &(u32, u32)| (w == *bw && h < *bh) || (h == *bh && w < *bw);
    if !too_big && w >= h && sizes.iter().any(fills) {
        out.push(finding(
            CheckId::Resolution,
            Severity::Info,
            "Fits the frame without black bars",
            format!(
                "Your film is {w} x {h}. {} It fills that frame one way and is smaller the other.",
                preset.asks_for(field, &named_sizes(&sizes))
            ),
            "Most festivals take a film in its own shape. A few want it inside the full frame, \
             with black bars.",
            None,
            vec![],
        ));
        return;
    }
    let (rejected, wants) = if too_big {
        (
            "Resolution too high",
            preset
                .video
                .max_height
                .map(|m| format!("{} at most", height_name(m)))
                .unwrap_or_default(),
        )
    } else {
        ("Resolution not accepted", named_sizes(&sizes))
    };
    out.push(finding(
        CheckId::Resolution,
        preset.severity(field, Severity::Fail),
        &preset.title(field, rejected, "The resolution"),
        format!("Your film is {w} x {h}. {}", preset.asks_for(field, &wants)),
        "A size the festival doesn't list gets scaled by its system, or turned away.",
        Some(
            "Set the resolution in the export settings: Resolve Deliver page > Video > \
             Resolution. Premiere: Export > Video > Frame Size."
                .into(),
        ),
        vec![],
    ));
}

fn named_sizes(sizes: &[(u32, u32)]) -> String {
    or_list(
        &sizes
            .iter()
            .map(|(w, h)| format!("{w} x {h}"))
            .collect::<Vec<_>>(),
    )
}

pub(crate) const TURNED_TITLE: &str = "Picture is stored turned";
const PIXEL_ASPECT_TOLERANCE: f64 = 0.01;

pub(super) fn pixel_aspect(facts: &FileFacts, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else { return };
    let Some(sar) = v.sample_aspect_ratio.as_deref() else {
        return;
    };
    // scaling leaves ratios like 1636:1635 behind, which no player shows
    let ratio = sar.split_once(':').and_then(|(n, d)| {
        let (n, d) = (n.parse::<f64>().ok()?, d.parse::<f64>().ok()?);
        (n > 0.0 && d > 0.0).then_some(n / d)
    });
    match ratio {
        Some(r) if (r - 1.0).abs() > PIXEL_ASPECT_TOLERANCE => {}
        _ => return,
    }
    out.push(finding(
        CheckId::PixelAspect,
        Severity::Warn,
        "Non-square pixels",
        format!(
            "The pixels are {sar} rather than square, so the {}×{} picture is meant to be stretched to {}.",
            v.width,
            v.height,
            v.display_aspect_ratio.as_deref().unwrap_or("another shape")
        ),
        "Some players and lab tools ignore the stretch and show the picture squashed.",
        Some("Export with square pixels, or click Fix here.".into()),
        vec![],
    ));
}

pub(super) fn orientation(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else { return };
    if let Some(turn) = v.rotation {
        let (sw, sh) = v.shown_size();
        let how = if turn == 180 {
            "upside down, with a label telling players to turn it over".to_string()
        } else {
            format!(
                "on its side ({}x{}), with a label telling players to give it a quarter turn to {sw}x{sh}",
                v.width, v.height
            )
        };
        out.push(finding(
            CheckId::Orientation,
            Severity::Warn,
            TURNED_TITLE,
            format!("The file keeps the picture {how}."),
            "Phones save video this way. Your computer turns it back, but projection, DCP and \
             upload tools often ignore the label, and the film plays sideways.",
            Some(
                "Click Fix here to write it the right way up, or export it again from your editor."
                    .into(),
            ),
            vec![],
        ));
    }
    let (w, h) = v.shown_size();
    if h > w {
        out.push(finding(
            CheckId::Orientation,
            if preset.for_cinema() {
                Severity::Fail
            } else {
                Severity::Warn
            },
            "Vertical video",
            format!("The picture is {w}x{h}, taller than it is wide."),
            "Cinema screens and festival players are wide. A vertical film shows as a thin strip \
             with black either side, and many festivals don't take it.",
            Some(
                "Re-frame the edit on a horizontal 16:9 timeline. If vertical is the point, check \
                 the festival accepts it and how they want it delivered."
                    .into(),
            ),
            vec![],
        ));
    }
}

pub(super) fn frame_size(facts: &FileFacts, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else { return };
    if v.width % 2 == 0 && v.height % 2 == 0 {
        return;
    }
    out.push(finding(
        CheckId::FrameSize,
        Severity::Warn,
        "Odd frame size",
        format!("The picture is {}x{}.", v.width, v.height),
        "Video sizes are even numbers. Labs, DCP tools and many players crop a line, stretch the \
         picture or refuse the file when they're not.",
        Some("Export at a standard size such as 1920x1080, or click Fix here to add the missing line.".into()),
        vec![],
    ));
}

pub(super) fn alpha(facts: &FileFacts, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else { return };
    let pix = v.pix_fmt.as_deref().unwrap_or("");
    let has_alpha = pix.starts_with("yuva")
        || pix.starts_with("gbrap")
        || pix.starts_with("ya")
        || ["rgba", "bgra", "argb", "abgr", "rgba64", "bgra64"]
            .iter()
            .any(|p| pix.starts_with(p));
    if !has_alpha {
        return;
    }
    out.push(finding(
        CheckId::Alpha,
        Severity::Warn,
        "Picture has a transparency layer",
        format!("The video carries an alpha channel ({pix})."),
        "Festivals and labs don't use transparency. Some tools show transparent parts as black, \
         others as white or a checkerboard, and the file is much bigger.",
        Some("Export without alpha: ProRes 422 HQ rather than ProRes 4444, and turn off Export Alpha.".into()),
        vec![],
    ));
}

const WINDOWBOX: f64 = 0.04;
const PILLARBOX: f64 = 0.08;

pub(super) fn framing(p: &PictureAnalysis, out: &mut Vec<Finding>) {
    let Some(b) = p.framing.as_ref().and_then(|f| f.bars) else {
        return;
    };
    let tb = b.top + b.bottom;
    let lr = b.left + b.right;
    if tb >= WINDOWBOX && lr >= WINDOWBOX {
        out.push(finding(
            CheckId::Framing,
            Severity::Warn,
            "Black bars on all four sides",
            format!(
                "The picture sits inside a black frame: {:.0}% of the height at the top and bottom, {:.0}% of the width at the sides.",
                tb * 100.0,
                lr * 100.0
            ),
            "Every screen shows your film smaller than it should be, and a cinema shows a black \
             border around it.",
            Some(
                "Usually the export size doesn't match the timeline, or letterboxed footage was \
                 fitted into a different shape. Export at the timeline's size, and scale clips \
                 to fill the frame."
                    .into(),
            ),
            vec![],
        ));
    } else if lr >= PILLARBOX && tb < 0.01 {
        out.push(finding(
            CheckId::Framing,
            Severity::Info,
            "Black bars at the sides",
            format!("Black bars take {:.0}% of the width.", lr * 100.0),
            "That's 4:3 or vertical footage inside a wide frame. Fine if it's the look. If not, \
             scale the clips to fill.",
            None,
            vec![],
        ));
    }
}
