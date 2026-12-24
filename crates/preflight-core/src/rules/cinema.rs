use crate::framing::Bars;
use crate::picture::PictureAnalysis;
use crate::preset::Preset;
use crate::types::{CheckId, FileFacts, Finding, Severity, VideoFacts};

use super::finding;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cinema {
    Flat,
    Scope,
}

/// a picture this wide or wider goes in the scope frame: the geometric
/// middle of 1.85 and 2.39, so each shape goes to the nearer one
const SCOPE_FROM: f64 = 2.1;
/// cover near-matches to avoid very thin bars. fit wider mismatches so the picture survives
const FILL_WITHIN: f64 = 0.03;
const WIDE_4K: u32 = 2560;

impl Cinema {
    pub(crate) fn ratio(self) -> &'static str {
        match self {
            Cinema::Flat => "1.85:1 flat",
            Cinema::Scope => "2.39:1 scope",
        }
    }

    pub(crate) fn size(self, four_k: bool) -> (u32, u32) {
        match (self, four_k) {
            (Cinema::Flat, false) => (1998, 1080),
            (Cinema::Flat, true) => (3996, 2160),
            (Cinema::Scope, false) => (2048, 858),
            (Cinema::Scope, true) => (4096, 1716),
        }
    }

    pub(crate) fn of_frame(w: u32, h: u32) -> Option<Cinema> {
        [Cinema::Flat, Cinema::Scope]
            .into_iter()
            .find(|c| [false, true].iter().any(|&k| c.size(k) == (w, h)))
    }
}

/// where a picture goes in a cinema frame, shared by the card and the fix
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CinemaFit {
    pub bars: Bars,
    pub picture: (u32, u32),
    pub shape: Cinema,
    pub size: (u32, u32),
    /// scale to cover the frame and trim the overhang, instead of fitting
    /// inside it with thin black bars
    pub fill: bool,
}

pub(crate) fn cinema_fit(v: &VideoFacts, picture: Option<&PictureAnalysis>) -> CinemaFit {
    let (w, h) = v.shown_size();
    let bars = picture
        .and_then(|p| p.framing.as_ref())
        .and_then(|f| f.bars)
        .unwrap_or(Bars {
            top: 0.0,
            bottom: 0.0,
            left: 0.0,
            right: 0.0,
        });
    let pw = (f64::from(w) * (1.0 - bars.left - bars.right))
        .round()
        .max(1.0);
    let ph = (f64::from(h) * (1.0 - bars.top - bars.bottom))
        .round()
        .max(1.0);
    let shape = if pw / ph >= SCOPE_FROM {
        Cinema::Scope
    } else {
        Cinema::Flat
    };
    let size = shape.size(w > WIDE_4K);
    let frame = f64::from(size.0) / f64::from(size.1);
    CinemaFit {
        bars,
        picture: (pw as u32, ph as u32),
        shape,
        size,
        fill: ((pw / ph) / frame - 1.0).abs() <= FILL_WITHIN,
    }
}

pub(super) fn cinema_container(
    facts: &FileFacts,
    preset: &Preset,
    picture: Option<&PictureAnalysis>,
    out: &mut Vec<Finding>,
) {
    let Some(v) = &facts.video else {
        return;
    };
    if !preset.video.cinema_container {
        return;
    }
    let fit = cinema_fit(v, picture);
    let (w, h) = v.shown_size();
    if (w, h) == fit.size {
        return;
    }
    let (pw, ph) = fit.picture;
    let shape = |w: u32, h: u32| format!("{:.2}:1", f64::from(w) / f64::from(h));
    let b = fit.bars;
    let sides = match (b.top + b.bottom >= 0.01, b.left + b.right >= 0.01) {
        (true, true) => Some("on all four sides"),
        (true, false) => Some("at the top and bottom"),
        (false, true) => Some("at the sides"),
        (false, false) => None,
    };
    let what = match sides {
        Some(sides) => format!(
            "Video is {w}x{h} with black bars {sides}, so the picture itself is about {pw}x{ph} ({}).",
            shape(pw, ph)
        ),
        None => format!("Video is {w}x{h} ({}).", shape(w, h)),
    };
    let (sw, sh) = fit.size;
    let (fw, fh) = Cinema::Flat.size(sw > 2048);
    let (cw, ch) = Cinema::Scope.size(sw > 2048);
    out.push(finding(
        CheckId::CinemaContainer,
        Severity::Warn,
        "Doesn't fit the cinema's frame",
        format!(
            "{what} A cinema projector plays 1.85:1 flat at {fw}x{fh} or 2.39:1 scope at {cw}x{ch}. \
             This picture belongs in {} at {sw}x{sh}.",
            fit.shape.ratio()
        ),
        "The projector shows the whole frame, bars and all, so your film plays smaller than \
         the screen with black around it, or the cinema has to rescale it.",
        Some(format!(
            "Export at {sw}x{sh}, with the picture scaled to fill the width and any baked-in \
             bars cropped off."
        )),
        vec![],
    ));
}
