use crate::preset::Preset;
use crate::types::{AudioFacts, CheckId, FileFacts, Finding, Severity, VideoFacts};

use crate::vocab::{self, Field, codec_fits, video_name};

use super::finding;
use super::text::{fmt_khz, fmt_rate, listed, plural};

fn codec_fix(codec: &str) -> String {
    match codec {
        c if c.starts_with("prores") => format!(
            "Resolve Deliver page: Format QuickTime, Codec Apple {0}. \
             Premiere: Export > Format QuickTime, Video Codec Apple {0}.",
            if c == "prores" {
                "ProRes 422 HQ".into()
            } else {
                vocab::name_of(Field::VideoCodec, c)
            }
        ),
        "dnxhd" => "Resolve Deliver page: Format QuickTime or MXF OP1A, Codec DNxHR HQ. \
                    Premiere: Export > Format QuickTime, Video Codec DNxHR/DNxHD."
            .into(),
        "h264" => "Resolve Deliver page: Format MP4, Codec H.264. \
                   Premiere: Export > Format H.264."
            .into(),
        "hevc" => "Resolve Deliver page: Format MP4, Codec H.265. \
                   Premiere: Export > Format HEVC (H.265)."
            .into(),
        other => format!(
            "Export again as {}.",
            vocab::name_of(Field::VideoCodec, other)
        ),
    }
}

pub(super) fn video_codec(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else {
        out.push(finding(
            CheckId::VideoCodec,
            Severity::Fail,
            "No video stream",
            "There's no picture in this file.".into(),
            "A festival can't screen a file without picture.",
            Some(
                "Make sure video is in the export: Resolve Deliver page > Video > Export Video. \
                 In Premiere, Export > Video enabled."
                    .into(),
            ),
            vec![],
        ));
        return;
    };
    let spec = &preset.video;
    if spec.preferred_codecs.iter().any(|c| codec_fits(c, v)) {
        return;
    }
    let target = spec
        .preferred_codecs
        .first()
        .or(spec.accepted_codecs.first());
    let Some(target) = target else {
        return;
    };
    if spec.accepted_codecs.iter().any(|c| codec_fits(c, v)) {
        // with nothing preferred, accepted is all there is to say
        if spec.preferred_codecs.is_empty() {
            return;
        }
        out.push(finding(
            CheckId::VideoCodec,
            Severity::Info,
            "Video codec accepted but not preferred",
            format!(
                "Your file is {}. {} takes it, but prefers {}.",
                video_name(v),
                preset.asker(),
                preset.prefers_codecs()
            ),
            "They'll take it, but the preferred codec is what their lab is set up for.",
            Some(codec_fix(target)),
            vec![],
        ));
    } else {
        let field = Field::VideoCodec;
        out.push(finding(
            CheckId::VideoCodec,
            preset.severity(field, Severity::Fail),
            &preset.title(field, "Video codec not accepted", "The video codec"),
            format!(
                "Your file is {}. {}",
                video_name(v),
                preset.asks_for(field, &preset.wants(field))
            ),
            "A file in the wrong codec gets rejected, or re-encoded by someone else at a cost \
             to quality.",
            Some(codec_fix(target)),
            vec![],
        ));
    }
}

/// QuickTime's big-endian PCM (in24, twos) is the same sound as the
/// little-endian codec a preset lists
fn little_endian(codec: &str) -> Option<String> {
    let base = codec.strip_prefix("pcm_")?.strip_suffix("be")?;
    Some(format!("pcm_{base}le"))
}

pub(super) fn audio_codec(stream: &AudioFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let accepted = &preset.audio.accepted_codecs;
    let same = little_endian(&stream.codec);
    if accepted.is_empty()
        || listed(accepted, &stream.codec)
        || same.is_some_and(|c| listed(accepted, &c))
    {
        return;
    }
    let fix = if accepted.iter().all(|c| c.starts_with("pcm_")) {
        "Export uncompressed audio: Resolve Deliver page > Audio > Codec Linear PCM, 24 bit. \
         Premiere: Export > Audio > Audio Format Uncompressed."
            .to_string()
    } else {
        format!(
            "Export again with the sound as {}.",
            preset.wants(Field::AudioCodec)
        )
    };
    out.push(finding(
        CheckId::AudioCodec,
        preset.severity(Field::AudioCodec, Severity::Fail),
        &preset.title(
            Field::AudioCodec,
            "Audio codec not accepted",
            "The audio codec",
        ),
        format!(
            "The sound is {}. {}",
            codec_name(&stream.codec),
            preset.asks_for(Field::AudioCodec, &preset.wants(Field::AudioCodec))
        ),
        if preset.accepts_pcm() {
            "The wrong audio codec gets the file rejected, and lossy audio like AAC can't get its \
             detail back when the master is made."
        } else {
            "An upload site or player can refuse sound it doesn't know, or play the film silent."
        },
        Some(fix),
        vec![],
    ));
}

pub(super) fn sample_rate(stream: &AudioFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let rates = &preset.audio.sample_rates;
    let Some(&target) = rates.first() else {
        return;
    };
    if rates.contains(&stream.sample_rate) {
        return;
    }
    out.push(finding(
        CheckId::SampleRate,
        preset.severity(Field::SampleRate, Severity::Fail),
        &preset.title(
            Field::SampleRate,
            "Audio sample rate not accepted",
            "The sample rate",
        ),
        format!(
            "The sound is {}. {}",
            fmt_khz(stream.sample_rate),
            preset.asks_for(Field::SampleRate, &preset.wants(Field::SampleRate))
        ),
        "A different sample rate gets converted by the festival's tools, which can drift out \
         of sync or add artefacts.",
        Some(format!(
            "Resample to {} in the export settings: Resolve Deliver page > Audio > Sample Rate. \
             Premiere: Export > Audio > Sample Rate.",
            fmt_khz(target)
        )),
        vec![],
    ));
}

/// bits per pixel per frame below which h.264 starts to show blocks in
/// shadows and smeared motion; 1080p25 at 0.08 is about 4 Mb/s
const BPP_WARN_H264: f64 = 0.08;

/// how much bitrate each codec needs compared with h.264 for the same look
const CODEC_EFFICIENCY: [(&str, f64); 6] = [
    ("h264", 1.0),
    ("hevc", 0.6),
    ("av1", 0.5),
    ("vp9", 0.6),
    ("mpeg4", 1.6),
    ("mpeg2video", 2.0),
];

/// aac below this per channel is audibly squeezed (128 kb/s for stereo)
const AAC_LOW_BPS_PER_CHANNEL: u64 = 64_000;

pub(crate) fn video_bitrate(facts: &FileFacts, v: &VideoFacts) -> Option<u64> {
    if let Some(b) = v.bit_rate.filter(|b| *b > 0) {
        return Some(b);
    }
    // mkv and webm don't state a video bitrate: take the file's and
    // subtract the audio
    let total = facts.bit_rate.filter(|b| *b > 0)?;
    let audio: u64 = facts.audio.iter().filter_map(|a| a.bit_rate).sum();
    total.checked_sub(audio).filter(|b| *b > 0)
}

/// the festival's own number. true when it states one, and then ours isn't
/// worth a second opinion
fn asked_bitrate(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) -> bool {
    let Some((low, high)) = preset.video.mbps_range() else {
        return false;
    };
    let Some(bps) = facts.video.as_ref().and_then(|v| video_bitrate(facts, v)) else {
        return true;
    };
    let mbps = bps as f64 / 1e6;
    if (low..=high).contains(&mbps) {
        return true;
    }
    let (rejected, why) = if mbps < low {
        (
            "Video bitrate too low",
            "Low bitrate shows as blocky shadows, banding in skies and smeared motion on a big screen.",
        )
    } else {
        (
            "Video bitrate too high",
            "The festival's site may refuse the file, or make a smaller copy of it with some loss in quality.",
        )
    };
    let field = Field::Bitrate;
    out.push(finding(
        CheckId::Bitrate,
        preset.severity(field, Severity::Fail),
        &preset.title(field, rejected, "The video bitrate"),
        format!(
            "Your file is {mbps:.1} Mb/s. {}",
            preset.asks_for(field, &preset.wants(field))
        ),
        why,
        Some(format!(
            "Set the bitrate in the export settings to {}.",
            preset.wants(field)
        )),
        vec![],
    ));
    true
}

pub(super) fn bitrate(
    facts: &FileFacts,
    preset: &Preset,
    audio: Option<&AudioFacts>,
    out: &mut Vec<Finding>,
) {
    let asked = asked_bitrate(facts, preset, out);
    if let Some(v) = &facts.video {
        if v.codec == "prores" && v.profile.as_deref().is_some_and(|p| p.contains("Proxy")) {
            out.push(finding(
                CheckId::Bitrate,
                Severity::Warn,
                "ProRes Proxy is an editing format",
                "The picture is ProRes Proxy, the smallest ProRes, made for editing rather than delivery.".into(),
                "On a cinema screen Proxy shows soft detail and blocky shadows.",
                Some("Export again as ProRes 422 HQ, or 422 if the file size matters.".into()),
                vec![],
            ));
        }
        let factor = CODEC_EFFICIENCY
            .iter()
            .find(|(c, _)| *c == v.codec)
            .map(|(_, f)| *f);
        let fps = v.frame_rate.as_f64();
        if let (Some(factor), Some(bps)) = (factor, video_bitrate(facts, v))
            && !asked
            && fps > 0.0
            && v.width > 0
            && v.height > 0
        {
            let pixels_per_second = f64::from(v.width) * f64::from(v.height) * fps;
            let bpp = bps as f64 / pixels_per_second;
            let floor = BPP_WARN_H264 * factor;
            if bpp < floor {
                let expect = (floor * pixels_per_second / 1e6).ceil();
                out.push(finding(
                    CheckId::Bitrate,
                    Severity::Warn,
                    "Low bitrate for the picture size",
                    format!(
                        "The picture is {:.1} Mb/s for {}×{} at {} fps in {}. For this size we'd expect at least {expect:.0} Mb/s.",
                        bps as f64 / 1e6,
                        v.width,
                        v.height,
                        fmt_rate(fps),
                        codec_name(&v.codec),
                    ),
                    "Low bitrate shows as blocky shadows, banding in skies and smeared motion on a big screen.",
                    Some(format!("Export again at {expect:.0} Mb/s or more, or as ProRes.")),
                    vec![],
                ));
            }
        }
    }
    if let Some(a) = audio
        && a.codec == "aac"
        && let Some(b) = a.bit_rate
    {
        let floor = AAC_LOW_BPS_PER_CHANNEL * u64::from(a.channels.max(1));
        if b < floor {
            let advise = (floor.max(320_000) / 1000).div_ceil(32) * 32;
            out.push(finding(
                CheckId::AudioBitrate,
                Severity::Warn,
                "Sound is heavily compressed",
                format!(
                    "The AAC sound is {} kb/s for {}. We'd expect at least {} kb/s.",
                    b / 1000,
                    plural(usize::from(a.channels), "channel", "channels"),
                    floor / 1000
                ),
                "Squeezed AAC makes music swirl and sibilants hiss, which a cinema system shows up.",
                Some(format!(
                    "Export the sound at {advise} kb/s or more, or as uncompressed PCM."
                )),
                vec![],
            ));
        }
    }
}

pub(super) fn codec_name(codec: &str) -> &str {
    match codec {
        "h264" => "H.264",
        "hevc" => "H.265",
        "av1" => "AV1",
        "vp9" => "VP9",
        "mpeg4" => "MPEG-4",
        "mpeg2video" => "MPEG-2",
        "prores" => "ProRes",
        "dnxhd" => "DNxHD/DNxHR",
        "v210" => "uncompressed 10-bit (v210)",
        "aac" => "AAC",
        "mp3" => "MP3",
        "ac3" => "Dolby Digital (AC-3)",
        "eac3" => "Dolby Digital Plus",
        "opus" => "Opus",
        "flac" => "FLAC",
        "alac" => "Apple Lossless",
        "pcm_s16le" | "pcm_s16be" => "16-bit PCM",
        "pcm_s24le" | "pcm_s24be" => "24-bit PCM",
        "pcm_s32le" | "pcm_s32be" => "32-bit PCM",
        "pcm_f32le" | "pcm_f32be" => "32-bit float PCM",
        other => other,
    }
}

/// H.264 or HEVC in a flavour most players can't decode in hardware
fn exotic_delivery(v: &VideoFacts) -> Option<&'static str> {
    if !matches!(v.codec.as_str(), "h264" | "hevc") {
        return None;
    }
    let pix = v.pix_fmt.as_deref().unwrap_or("");
    let profile = v.profile.as_deref().unwrap_or("").to_ascii_lowercase();
    if pix.contains("444") || profile.contains("4:4:4") {
        Some("4:4:4")
    } else if pix.contains("422") || profile.contains("4:2:2") {
        Some("4:2:2")
    } else if v.codec == "h264" && (pix.contains("10") || profile.contains("high 10")) {
        Some("10-bit")
    } else if pix.contains("12") {
        Some("12-bit")
    } else {
        None
    }
}

pub(super) fn playback(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else { return };
    let Some(kind) = exotic_delivery(v) else {
        return;
    };
    // a master destination already fails the codec itself
    let spec = &preset.video;
    if preset.for_cinema()
        && !spec.preferred_codecs.is_empty()
        && !listed(&spec.accepted_codecs, &v.codec)
        && !listed(&spec.preferred_codecs, &v.codec)
    {
        return;
    }
    let codec = if v.codec == "h264" { "H.264" } else { "HEVC" };
    out.push(finding(
        CheckId::Playback,
        Severity::Warn,
        &format!("{kind} {codec} won't play everywhere"),
        format!(
            "This is {kind} {codec}{}. Browsers, QuickTime and most festival viewing portals \
             only play 8-bit 4:2:0.",
            v.profile
                .as_deref()
                .map(|p| format!(" ({p} profile)"))
                .unwrap_or_default()
        ),
        "Judges may get a black screen or an error instead of your film.",
        Some("Export H.264 at 8-bit 4:2:0 (the normal setting), or click Fix here.".into()),
        vec![],
    ));
}
