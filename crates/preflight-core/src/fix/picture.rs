use crate::estimate::Hardware;
use crate::picture::PictureAnalysis;
use crate::preset::Preset;
use crate::rules;
use crate::types::VideoFacts;

use super::FixId;
use super::output::{Output, Quality, VideoFormat, picture_format};
use super::timing::conform_target;

pub(super) fn standard_rate(avg: f64) -> (u32, u32) {
    const RATES: [(u32, u32); 8] = [
        (24000, 1001),
        (24, 1),
        (25, 1),
        (30000, 1001),
        (30, 1),
        (50, 1),
        (60000, 1001),
        (60, 1),
    ];
    RATES
        .into_iter()
        .min_by(|a, b| {
            let da = (f64::from(a.0) / f64::from(a.1) - avg).abs();
            let db = (f64::from(b.0) / f64::from(b.1) - avg).abs();
            da.total_cmp(&db)
        })
        .unwrap_or((25, 1))
}

/// HD and up: Rec.709 is the right label. SD pictures are BT.601, and
/// labelling them 709 would shift their colours in every player
pub(super) fn hd(v: &VideoFacts) -> bool {
    v.height >= 720 || v.width >= 1280
}

pub(super) fn untagged(v: &VideoFacts) -> bool {
    [&v.color_primaries, &v.color_transfer, &v.color_space]
        .iter()
        .all(|t| crate::types::is_untagged(t.as_deref()))
}

/// a picture with more than 8 bits a channel: ProRes always, and anything
/// ffmpeg names with its depth (yuv420p10le, p010le, gbrp12le)
pub(super) fn deep(v: &VideoFacts) -> bool {
    let pix = v.pix_fmt.as_deref().unwrap_or("");
    v.codec == "prores"
        || [
            "10le", "10be", "12le", "12be", "14le", "14be", "16le", "16be",
        ]
        .iter()
        .any(|d| pix.ends_with(d))
        || [
            "p010", "p012", "p016", "p210", "p216", "p410", "p416", "y210", "y212",
        ]
        .iter()
        .any(|d| pix.starts_with(d))
}

/// ADR-0004
pub(super) fn encoder_args(format: VideoFormat, output: &Output, deep: bool) -> Vec<String> {
    let crf = |best, high, smaller| match output.quality {
        Quality::Best => best,
        Quality::High => high,
        Quality::Smaller => smaller,
    };
    let prores = |encoder: &'static str, profile: &'static str| {
        vec![
            "-c:v",
            encoder,
            "-profile:v",
            profile,
            "-vendor",
            "apl0",
            "-pix_fmt",
            "yuv422p10le",
        ]
    };
    let args: Vec<&str> = match format {
        // ADR-0004
        VideoFormat::ProresHq | VideoFormat::Auto => prores("prores_aw", "3"),
        VideoFormat::Prores => prores("prores_ks", "2"),
        VideoFormat::ProresLt => prores("prores_ks", "1"),
        VideoFormat::DnxhrHq => vec![
            "-c:v",
            "dnxhd",
            "-profile:v",
            "dnxhr_hq",
            "-pix_fmt",
            "yuv422p",
        ],
        VideoFormat::H264 => vec![
            "-c:v",
            "libx264",
            "-preset",
            "slow",
            "-crf",
            crf("13", "16", "20"),
            "-profile:v",
            "high",
            "-pix_fmt",
            "yuv420p",
        ],
        // hvc1 is the tag QuickTime and Apple devices insist on
        VideoFormat::Hevc => vec![
            "-c:v",
            "libx265",
            "-preset",
            "medium",
            "-crf",
            crf("16", "19", "24"),
            "-pix_fmt",
            if deep { "yuv420p10le" } else { "yuv420p" },
            "-tag:v",
            "hvc1",
            "-x265-params",
            "log-level=error",
        ],
    };
    args.into_iter().map(String::from).collect()
}

#[derive(Debug, Clone)]
pub(crate) struct VideoPlan {
    pub(crate) encode: Option<Vec<String>>,
    pub(crate) format: VideoFormat,
    pub(crate) quality: Quality,
    pub(crate) deep: bool,
    /// the graphics card that encodes instead, once estimate.rs has found
    /// one that's faster and looks as good
    pub(crate) hardware: Option<Hardware>,
    pub(crate) filters: Vec<String>,
    pub(crate) rate: Option<(u32, u32)>,
    pub(super) tag_bt709: bool,
    pub(super) codec: String,
}

impl VideoPlan {
    #[cfg(test)]
    pub(crate) fn plain(format: VideoFormat, quality: Quality) -> Self {
        let output = Output {
            quality,
            ..Output::default()
        };
        Self {
            encode: Some(encoder_args(format, &output, false)),
            format,
            quality,
            deep: false,
            hardware: None,
            filters: Vec::new(),
            rate: None,
            tag_bt709: false,
            codec: String::new(),
        }
    }

    fn ten_bit(&self) -> bool {
        self.deep && self.format == VideoFormat::Hevc
    }

    pub(crate) fn on(&self, hw: Hardware) -> Self {
        Self {
            hardware: Some(hw),
            ..self.clone()
        }
    }

    pub(crate) fn device_args(&self) -> Vec<String> {
        match (&self.hardware, &self.encode) {
            (Some(h), Some(_)) => h.device_args(),
            _ => Vec::new(),
        }
    }

    pub(crate) fn encode_args(&self) -> Option<Vec<String>> {
        let software = self.encode.as_ref()?;
        let mut args = match &self.hardware {
            Some(h) => h.encoder_args(self.format, self.quality, self.ten_bit()),
            None => software.clone(),
        };
        let mut filters = self.filters.clone();
        if let Some(tail) = self
            .hardware
            .as_ref()
            .and_then(|h| h.filter_tail(self.ten_bit()))
        {
            filters.push(tail.to_string());
        }
        if !filters.is_empty() {
            args.extend(["-vf".to_string(), filters.join(",")]);
        }
        if let Some((num, den)) = self.rate {
            args.extend([
                "-fps_mode".to_string(),
                "cfr".to_string(),
                "-r".to_string(),
                format!("{num}/{den}"),
            ]);
        }
        Some(args)
    }

    pub(crate) fn colour_args(&self) -> Vec<String> {
        if !self.tag_bt709 {
            return Vec::new();
        }
        [
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-colorspace",
            "bt709",
        ]
        .map(String::from)
        .to_vec()
    }
}

/// crop fractions survive rotation and pixel-shape changes before fitting the cinema frame
pub(super) fn cinema_filters(fit: &rules::CinemaFit) -> Vec<String> {
    let b = fit.bars;
    let (w, h) = fit.size;
    let mut filters = Vec::new();
    if b.top + b.bottom + b.left + b.right > 0.0 {
        filters.push(format!(
            "crop=trunc(iw*{:.6}/2)*2:trunc(ih*{:.6}/2)*2:trunc(iw*{:.6}/2)*2:trunc(ih*{:.6}/2)*2",
            1.0 - b.left - b.right,
            1.0 - b.top - b.bottom,
            b.left,
            b.top
        ));
    }
    if fit.fill {
        filters.push(format!(
            "scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}"
        ));
    } else {
        filters.push(format!(
            "scale={w}:{h}:force_original_aspect_ratio=decrease:force_divisible_by=2,pad={w}:{h}:-1:-1"
        ));
    }
    filters.push("setsar=1".to_string());
    filters
}

pub(super) fn video_plan(
    ids: &[FixId],
    v: &VideoFacts,
    preset: &Preset,
    mp4: bool,
    output: &Output,
    picture: Option<&PictureAnalysis>,
) -> VideoPlan {
    let reencode = ids.iter().any(|i| i.reencodes_video());
    let mut filters = Vec::new();
    if ids.contains(&FixId::Deinterlace) {
        filters.push("bwdif=mode=send_frame:parity=auto:deint=all".to_string());
    } else if ids.contains(&FixId::MarkProgressive) {
        filters.push("setfield=prog".to_string());
    }
    if ids.contains(&FixId::PixelAspect) {
        filters.push("scale=trunc(iw*sar/2)*2:ih,setsar=1".to_string());
    }
    if ids.contains(&FixId::CinemaContainer) {
        filters.extend(cinema_filters(&rules::cinema_fit(v, picture)));
    }
    if ids.contains(&FixId::VideoRange) {
        filters.push("scale=in_range=full:out_range=tv".to_string());
    }
    // every encoder we write needs even sides: pad any re-encode of an odd
    // frame, ticked or not, and after square pixels, which can leave one
    let odd = v.width % 2 == 1 || v.height % 2 == 1;
    if ids.contains(&FixId::EvenSize) || (reencode && (odd || ids.contains(&FixId::PixelAspect))) {
        filters.push("pad=ceil(iw/2)*2:ceil(ih/2)*2".to_string());
    }
    let mut rate = ids
        .contains(&FixId::ConstantFrameRate)
        .then(|| standard_rate(v.frame_rate.as_f64()));
    if ids.contains(&FixId::Conform)
        && let Some(to) = conform_target(v, preset)
    {
        filters.push(format!(
            "setpts=PTS*{}/{}",
            u64::from(v.frame_rate.num),
            u64::from(v.frame_rate.den) * u64::from(to)
        ));
        rate = Some((to, 1));
    }
    let tag_bt709 = hd(v) && (ids.contains(&FixId::ColorTags) || (reencode && untagged(v)));
    if reencode && tag_bt709 {
        // ffmpeg 7 and later take colour from the frames over the -color_*
        // options, so the frames themselves have to carry the tags
        filters
            .push("setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709".to_string());
    }
    let format = picture_format(ids, preset, mp4, output);
    let deep = deep(v);
    let encode = reencode.then(|| encoder_args(format, output, deep));
    VideoPlan {
        encode,
        format,
        quality: output.quality,
        deep,
        hardware: None,
        filters,
        rate,
        tag_bt709,
        codec: v.codec.clone(),
    }
}
