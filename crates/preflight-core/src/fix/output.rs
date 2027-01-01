use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::preset::Preset;

use super::FixId;

/// what a re-encoded picture becomes. only used when a fix has to redo the
/// picture; everything else is copied as it is
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VideoFormat {
    /// what the destination prefers: ProRes 422 HQ for a master, H.264 for
    /// a screener
    #[default]
    Auto,
    ProresHq,
    Prores,
    ProresLt,
    DnxhrHq,
    H264,
    Hevc,
}

impl VideoFormat {
    pub fn name(self) -> &'static str {
        match self {
            VideoFormat::Auto => "what the destination prefers",
            VideoFormat::ProresHq => "ProRes 422 HQ",
            VideoFormat::Prores => "ProRes 422",
            VideoFormat::ProresLt => "ProRes 422 LT",
            VideoFormat::DnxhrHq => "DNxHR HQ",
            VideoFormat::H264 => "H.264",
            VideoFormat::Hevc => "H.265 (HEVC)",
        }
    }

    fn is_prores(self) -> bool {
        matches!(
            self,
            VideoFormat::ProresHq | VideoFormat::Prores | VideoFormat::ProresLt
        )
    }

    /// mp4 only carries the delivery codecs; ProRes and DNxHR live in mov
    pub(super) fn fits_mp4(self) -> bool {
        matches!(self, VideoFormat::H264 | VideoFormat::Hevc)
    }

    /// roughly what our ProRes encoders and dnxhd write, in bits per pixel. ProRes
    /// is VBR and lands under Apple's target rates on most films
    pub(super) fn bits_per_pixel(self) -> Option<f64> {
        match self {
            VideoFormat::ProresHq => Some(PRORES_HQ_BITS_PER_PIXEL),
            VideoFormat::Prores => Some(2.0),
            VideoFormat::ProresLt => Some(1.4),
            VideoFormat::DnxhrHq => Some(3.5),
            _ => None,
        }
    }
}

/// best first: the encoder tables are indexed by it
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Quality {
    Best,
    #[default]
    High,
    Smaller,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SoundFormat {
    /// PCM for a master or a PCM original, AAC for an AAC screener
    #[default]
    Auto,
    Pcm,
    Aac,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileType {
    #[default]
    Auto,
    Mov,
    Mp4,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Output {
    pub video: VideoFormat,
    pub quality: Quality,
    pub sound: SoundFormat,
    pub file_type: FileType,
    pub folder: Option<PathBuf>,
    /// encode on the processor even where the graphics card is faster and
    /// looks as good
    pub cpu_only: bool,
}

/// ProRes 422 HQ from prores_aw runs at about 3.5 bits per pixel (Apple's
/// 220 Mb/s for 1080p30 is 3.5)
const PRORES_HQ_BITS_PER_PIXEL: f64 = 3.5;

/// the delivery codec the H264 fix writes: H.265 when it's chosen and the
/// destination takes it, H.264 otherwise
pub(super) fn delivery_format(preset: &Preset, output: &Output) -> VideoFormat {
    let takes = |codec: &str| {
        prefers(preset, codec) || preset.video.accepted_codecs.iter().any(|c| c == codec)
    };
    let only_hevc = prefers(preset, "hevc") && !takes("h264");
    if takes("hevc") && (output.video == VideoFormat::Hevc || only_hevc) {
        VideoFormat::Hevc
    } else {
        VideoFormat::H264
    }
}

/// the kind of ProRes a fix writes: the one chosen in Settings if the
/// destination takes it, else the first kind on its list. None when it only
/// takes one we can't write, such as 4444
pub(super) fn prores_flavour(preset: &Preset, output: &Output) -> Option<VideoFormat> {
    let kind = |c: &str| match c {
        "prores" | "prores-422-hq" => Some(VideoFormat::ProresHq),
        "prores-422" => Some(VideoFormat::Prores),
        "prores-422-lt" => Some(VideoFormat::ProresLt),
        _ => None,
    };
    let spec = &preset.video;
    let mut listed = spec.preferred_codecs.iter().chain(&spec.accepted_codecs);
    let any = listed.clone().any(|c| c == "prores");
    if output.video.is_prores() && (any || listed.clone().any(|c| kind(c) == Some(output.video))) {
        return Some(output.video);
    }
    listed.find_map(|c| kind(c))
}

pub(super) fn prefers(preset: &Preset, codec: &str) -> bool {
    preset.video.preferred_codecs.iter().any(|c| c == codec)
}

/// the format a re-encode writes: what a codec fix asked for, else the
/// chosen format, else what the destination prefers
pub(super) fn picture_format(
    ids: &[FixId],
    preset: &Preset,
    mp4: bool,
    output: &Output,
) -> VideoFormat {
    let format = if ids.contains(&FixId::H264) {
        delivery_format(preset, output)
    } else if ids.contains(&FixId::Prores) {
        prores_flavour(preset, output).unwrap_or(VideoFormat::ProresHq)
    } else if output.video != VideoFormat::Auto {
        output.video
    } else if mp4 || !preset.wants_prores() {
        delivery_format(preset, output)
    } else {
        prores_flavour(preset, output).unwrap_or(VideoFormat::ProresHq)
    };
    if mp4 && !format.fits_mp4() {
        VideoFormat::H264
    } else {
        format
    }
}
