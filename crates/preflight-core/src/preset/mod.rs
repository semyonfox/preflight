mod asks;
mod bundled;
mod form;
mod own;
#[cfg(test)]
mod tests;

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::types::Severity;
use crate::vocab::Field;
use crate::{Error, Result};

pub use self::asks::{Ask, asks};
pub(crate) use self::asks::{height_name, number, or_list};
pub use self::bundled::bundled;
pub use self::form::{Form, Numbers};
pub use self::own::Library;

/// where a preset's rules come from
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Festival,
    /// an upload site several festivals use
    Upload,
    /// our own advice, not anyone's published rules
    Guide,
    #[default]
    Own,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Screen {
    Online,
    Cinema,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    /// kebab-case, what --preset takes, e.g. "galway-fleadh"
    pub id: String,
    pub name: String,
    /// who does the asking, for findings. the name when it's missing
    pub asker: Option<String>,
    pub summary: Option<String>,
    #[serde(default)]
    pub kind: Kind,
    /// the page the rules were read from
    pub source: Option<String>,
    /// when that was, e.g. "2026-12-29"
    pub read_on: Option<String>,
    /// the festival year the rules are for
    pub edition: Option<String>,
    /// the category and the step, e.g. "Short films, the file you upload"
    pub covers: Option<String>,
    /// where it plays. a guess from the codecs when it's missing
    pub screen: Option<Screen>,
    /// caveats: what the festival didn't publish and we assumed
    pub notes: Option<String>,
    /// rules only a person can check, such as burned-in subtitles
    #[serde(default)]
    pub reminders: Vec<String>,
    /// fields the festival suggests without insisting
    #[serde(default)]
    pub recommended: Vec<Field>,
    #[serde(default)]
    pub file: FileSpec,
    #[serde(default)]
    pub video: VideoSpec,
    #[serde(default)]
    pub audio: AudioSpec,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FileSpec {
    /// extensions, e.g. ["mp4", "mov"]; empty means any
    pub types: Vec<String>,
    pub max_gb: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VideoSpec {
    /// ffprobe codec_name values the spec prefers, e.g. ["prores"], or a
    /// kind of ProRes, e.g. "prores-422-hq"
    pub preferred_codecs: Vec<String>,
    /// also acceptable besides the preferred ones. with both lists empty
    /// any codec passes; otherwise a codec in neither list fails
    pub accepted_codecs: Vec<String>,
    /// exact rates accepted; empty means any. 23.976 is not 24
    pub frame_rates: Vec<f64>,
    /// exact sizes accepted, e.g. ["1920x1080"]; empty means any
    pub frame_sizes: Vec<String>,
    pub min_height: Option<u32>,
    pub max_height: Option<u32>,
    /// the same number in both means "about this much"
    pub min_mbps: Option<f64>,
    pub max_mbps: Option<f64>,
    pub progressive_only: bool,
    pub allow_hdr: bool,
    /// played straight on a cinema projector, so the frame has to be one of
    /// the DCI ones: 1.85 flat or 2.39 scope, at 2K or 4K
    pub cinema_container: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AudioSpec {
    pub target_lufs: Option<f64>,
    /// ± around target_lufs; 1.0 if unset
    pub tolerance_lu: Option<f64>,
    pub max_true_peak_dbtp: Option<f64>,
    /// empty means any
    pub sample_rates: Vec<u32>,
    /// ffmpeg layout names, e.g. ["stereo", "5.1", "5.1(side)"]; empty
    /// means any
    pub accepted_layouts: Vec<String>,
    /// ffprobe codec_name values, e.g. ["pcm_s16le", "pcm_s24le"]; empty
    /// means any
    pub accepted_codecs: Vec<String>,
}

/// festivals that ask for "10 Mbit/s" don't mean 10.0
const ABOUT: f64 = 0.25;

impl VideoSpec {
    /// the lowest and highest bitrate that pass, in Mb/s
    pub(crate) fn mbps_range(&self) -> Option<(f64, f64)> {
        let (min, max) = (self.min_mbps, self.max_mbps);
        if min.is_none() && max.is_none() {
            return None;
        }
        if min == max {
            return min.map(|m| (m * (1.0 - ABOUT), m * (1.0 + ABOUT)));
        }
        Some((min.unwrap_or(0.0), max.unwrap_or(f64::INFINITY)))
    }
}

impl Preset {
    pub fn asker(&self) -> &str {
        self.asker.as_deref().unwrap_or(&self.name)
    }

    pub(crate) fn only_recommends(&self, field: Field) -> bool {
        self.recommended.contains(&field)
    }

    /// a suggestion that isn't followed is worth a note, never a failure
    pub(crate) fn severity(&self, field: Field, severity: Severity) -> Severity {
        if self.only_recommends(field) {
            Severity::Info
        } else {
            severity
        }
    }

    /// "Berlinale asks for MP4."
    pub(crate) fn asks_for(&self, field: Field, what: &str) -> String {
        if self.only_recommends(field) {
            format!("{} recommends {what}, but doesn't insist.", self.asker())
        } else {
            format!("{} asks for {what}.", self.asker())
        }
    }

    pub(crate) fn title(&self, field: Field, rejected: &str, what: &str) -> String {
        if self.only_recommends(field) {
            format!("{what} isn't the recommended one")
        } else {
            rejected.to_string()
        }
    }

    pub(crate) fn for_cinema(&self) -> bool {
        match self.screen {
            Some(screen) => screen == Screen::Cinema,
            None => self.wants_prores() || self.accepts_pcm(),
        }
    }

    /// whether the first codec on the list we can write is ProRes
    pub(crate) fn wants_prores(&self) -> bool {
        self.video
            .preferred_codecs
            .iter()
            .find(|c| c.starts_with("prores") || matches!(c.as_str(), "h264" | "hevc"))
            .is_some_and(|c| c.starts_with("prores"))
    }

    pub(crate) fn accepts_pcm(&self) -> bool {
        self.audio
            .accepted_codecs
            .iter()
            .any(|c| c.starts_with("pcm_"))
    }
}

fn parse(text: &str) -> std::result::Result<Preset, String> {
    let mut p: Preset = toml::from_str(text).map_err(|e| e.to_string())?;
    let lower = |v: &mut Vec<String>| v.iter_mut().for_each(|s| *s = s.to_ascii_lowercase());
    lower(&mut p.video.preferred_codecs);
    lower(&mut p.video.accepted_codecs);
    lower(&mut p.audio.accepted_codecs);
    lower(&mut p.audio.accepted_layouts);
    lower(&mut p.video.frame_sizes);
    lower(&mut p.file.types);
    // TOML can't write 24000/1001, and specs write it 23.98: snap the
    // 1000/1001 family to its exact value so a 23.976 film matches
    for r in &mut p.video.frame_rates {
        for base in [24.0, 30.0, 48.0, 60.0, 120.0] {
            let ntsc = base * 1000.0 / 1001.0;
            if (*r - ntsc).abs() < 0.01 {
                *r = ntsc;
            }
        }
    }
    check(&p)?;
    Ok(p)
}

/// numbers a rule would turn into nonsense: a target without its minus
/// sign, a tolerance of zero, a rate of nothing
fn check(p: &Preset) -> std::result::Result<(), String> {
    let a = &p.audio;
    if let Some(t) = a.target_lufs
        && !(-70.0..=0.0).contains(&t)
    {
        return Err(format!(
            "target_lufs = {t} is out of range: loudness targets are negative, for example -23"
        ));
    }
    if let Some(t) = a.tolerance_lu
        && !(t > 0.0 && t <= 20.0)
    {
        return Err(format!(
            "tolerance_lu = {t} is out of range: it's the ± around the target, for example 1"
        ));
    }
    if let Some(t) = a.max_true_peak_dbtp
        && !(-30.0..=3.0).contains(&t)
    {
        return Err(format!(
            "max_true_peak_dbtp = {t} is out of range: the usual limit is -1 or -2"
        ));
    }
    if let Some(r) = p
        .video
        .frame_rates
        .iter()
        .find(|r| !(**r > 0.0 && **r <= 1000.0))
    {
        return Err(format!("frame_rates has {r}, which isn't a frame rate"));
    }
    if a.sample_rates.contains(&0) {
        return Err("sample_rates has 0, which isn't a sample rate".into());
    }
    if let Some(s) = p.video.frame_sizes.iter().find(|s| size(s).is_none()) {
        return Err(format!(
            "frame_sizes has {s}, which isn't a size: write it like 1920x1080"
        ));
    }
    let v = &p.video;
    for (key, n) in [
        ("max_gb", p.file.max_gb),
        ("min_mbps", v.min_mbps),
        ("max_mbps", v.max_mbps),
    ] {
        if n.is_some_and(|n| !(n > 0.0 && n.is_finite())) {
            return Err(format!("{key} has to be more than 0"));
        }
    }
    if matches!((v.min_mbps, v.max_mbps), (Some(a), Some(b)) if a > b) {
        return Err("min_mbps is higher than max_mbps".into());
    }
    if matches!((v.min_height, v.max_height), (Some(a), Some(b)) if a > b) {
        return Err("min_height is higher than max_height".into());
    }
    Ok(())
}

/// "1920x1080" as numbers
pub(crate) fn size(text: &str) -> Option<(u32, u32)> {
    let (w, h) = text.split_once('x')?;
    let (w, h) = (w.parse().ok()?, h.parse().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

pub fn load(id_or_path: &str) -> Result<Preset> {
    if let Some(preset) = bundled().into_iter().find(|p| p.id == id_or_path) {
        return Ok(preset);
    }
    let path = Path::new(id_or_path);
    if !path.is_file() {
        return Err(Error::UnknownPreset(id_or_path.to_string()));
    }
    read(path)
}

/// a preset file from anywhere, checked like the bundled ones
pub fn read(path: &Path) -> Result<Preset> {
    let fail = |cause: String| Error::Preset {
        path: path.display().to_string(),
        cause,
    };
    let text = fs::read_to_string(path).map_err(|e| fail(e.to_string()))?;
    parse(&text).map_err(fail)
}
