use std::process::Command;

use serde::Serialize;

use crate::preset::Preset;
use crate::report::Report;
use crate::types::AudioFacts;

use super::names::{container, copy_path};
use super::output::{Output, SoundFormat};
use super::{FixId, checked_stream};

/// audio both mov and mp4 take as a straight copy
const COPYABLE_AUDIO: [&str; 5] = ["aac", "ac3", "eac3", "mp3", "alac"];
const AAC_BPS: u64 = 320_000;
/// past stereo, enough per channel to stay well clear of the audio-bitrate
/// rule's floor (64 kb/s a channel): 576 kb/s for 5.1
const AAC_BPS_PER_CHANNEL: u64 = 96_000;
/// on 15 minutes of Sintel, fast AAC encoded stereo 3.4× and 5.1 5.5× faster
/// than the default search, with signal-to-distortion within about 1 dB
const AAC_CODER: &str = "fast";

pub(super) fn aac_rate(channels: u16) -> u64 {
    (u64::from(channels) * AAC_BPS_PER_CHANNEL).max(AAC_BPS)
}

pub(super) fn aac_args(cmd: &mut Command, n: usize, channels: u16) {
    cmd.arg(format!("-c:a:{n}")).arg("aac");
    cmd.arg(format!("-b:a:{n}"))
        .arg(aac_rate(channels).to_string());
    cmd.arg(format!("-aac_coder:a:{n}")).arg(AAC_CODER);
}

pub(super) fn channels_after(ids: &[FixId], stream: &AudioFacts) -> u16 {
    if ids.contains(&FixId::Downmix) || ids.contains(&FixId::Upmix) {
        2
    } else {
        stream.channels
    }
}

pub(super) fn audio_codec(
    ids: &[FixId],
    stream: &AudioFacts,
    mp4: bool,
    output: &Output,
) -> &'static str {
    if ids.contains(&FixId::AudioAac) || mp4 {
        return "aac";
    }
    if ids.contains(&FixId::AudioPcm) {
        return "pcm_s24le";
    }
    match output.sound {
        SoundFormat::Aac => return "aac",
        SoundFormat::Pcm => return "pcm_s24le",
        SoundFormat::Auto => {}
    }
    // keep pcm at its own depth, never below 24 bits once we've touched it.
    // QuickTime's big-endian PCM is just as uncompressed
    match stream.codec.as_str() {
        "pcm_s32le" | "pcm_s32be" => "pcm_s32le",
        "pcm_f32le" | "pcm_f32be" => "pcm_f32le",
        c if c.starts_with("pcm_") => "pcm_s24le",
        "aac" => "aac",
        _ => "pcm_s24le",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SoundWrite {
    pub codec: &'static str,
    pub bit_rate: Option<u64>,
}

/// how the fixes `ids` write the checked sound, for saying what that does
/// to its quality. None when it's copied as it is
pub fn sound_written(
    report: &Report,
    preset: &Preset,
    ids: &[FixId],
    output: &Output,
) -> Option<SoundWrite> {
    let stream = checked_stream(report)?;
    let (_, mp4) = container(report, ids, &copy_path(report, preset, ids, output));
    if !ids.iter().any(|i| i.touches_audio()) {
        let codec = carried_codec(stream, mp4)?;
        return Some(SoundWrite {
            codec,
            bit_rate: (codec == "aac").then(|| aac_rate(stream.channels)),
        });
    }
    let codec = audio_codec(ids, stream, mp4, output);
    Some(SoundWrite {
        codec,
        bit_rate: (codec == "aac").then(|| aac_rate(channels_after(ids, stream))),
    })
}

/// extra sound streams are copied where the container supports them, with a fallback for incompatible codecs
pub(super) fn carried_codec(a: &AudioFacts, mp4: bool) -> Option<&'static str> {
    let pcm = a.codec.starts_with("pcm_");
    if COPYABLE_AUDIO.contains(&a.codec.as_str()) || (!mp4 && pcm) {
        None
    } else if mp4 {
        Some("aac")
    } else {
        Some("pcm_s24le")
    }
}
