use std::sync::atomic::AtomicBool;

use serde::Serialize;

use crate::preset::Preset;
use crate::report::Report;
use crate::tools::Tools;
use crate::types::AudioFacts;
use crate::{Result, estimate};

use super::names::{container, copy_path};
use super::output::{Output, Quality, VideoFormat, picture_format};
use super::picture::video_plan;
use super::run::picture_job;
use super::sound::target_rate;
use super::sound_codec::{aac_rate, audio_codec, carried_codec, channels_after};
use super::timing::{conform_ratio, kept_range};
use super::{FixId, checked_stream};

/// rough bits per pixel of x264 at our CRFs on film footage, best / high /
/// smaller; H.265 gets about half. a guess for "about how big", not a promise
const H264_BITS_PER_PIXEL: [f64; 3] = [0.2, 0.12, 0.07];

/// a fast estimate that sizes the re-encoded streams and allows for muxer overhead
pub fn estimated_size(
    report: &Report,
    preset: &Preset,
    ids: &[FixId],
    output: &Output,
) -> Option<u64> {
    let f = &report.file;
    let seconds = copy_seconds(report, preset, ids);
    let (_, mp4) = container(report, ids, &copy_path(report, preset, ids, output));
    let picture = match &f.video {
        Some(v) if ids.iter().any(|i| i.reencodes_video()) => {
            let format = picture_format(ids, preset, mp4, output);
            let bpp = format.bits_per_pixel().unwrap_or_else(|| {
                let i = match output.quality {
                    Quality::Best => 0,
                    Quality::High => 1,
                    Quality::Smaller => 2,
                };
                let h264 = H264_BITS_PER_PIXEL[i];
                if format == VideoFormat::Hevc {
                    h264 / 2.0
                } else {
                    h264
                }
            });
            let pixels = f64::from(v.width) * f64::from(v.height) * v.frame_rate.as_f64();
            pixels * bpp * seconds / 8.0
        }
        Some(v) => match crate::rules::video_bitrate(f, v) {
            Some(b) => b as f64 * seconds / 8.0,
            None => {
                let sound: f64 = f.audio.iter().map(|a| audio_bytes(a, seconds)).sum();
                (f.size_bytes as f64 - sound).max(0.0)
            }
        },
        None => 0.0,
    };
    let total = picture + sound_bytes(report, preset, ids, output, mp4, seconds);
    (total.is_finite() && total > 0.0).then_some(total as u64)
}

fn copy_seconds(report: &Report, preset: &Preset, ids: &[FixId]) -> f64 {
    let (from, to) = kept_range(report, ids);
    let ratio = conform_ratio(ids, report, preset).unwrap_or(1.0);
    let kept = (to - from) / ratio;
    if kept > 0.0 {
        kept
    } else {
        report.file.duration.max(0.0)
    }
}

fn audio_bytes(a: &AudioFacts, seconds: f64) -> f64 {
    match a.bit_rate {
        Some(b) => b as f64,
        None => {
            f64::from(a.sample_rate)
                * f64::from(a.bits_per_sample.unwrap_or(24))
                * f64::from(a.channels)
        }
    }
    .max(0.0)
        * seconds
        / 8.0
}

fn sound_bytes(
    report: &Report,
    preset: &Preset,
    ids: &[FixId],
    output: &Output,
    mp4: bool,
    seconds: f64,
) -> f64 {
    let f = &report.file;
    let checked = checked_stream(report).or(f.audio.first());
    let conform = conform_ratio(ids, report, preset).is_some();
    let mut sound = 0.0;
    for a in &f.audio {
        let is_checked = checked.is_some_and(|c| c.audio_index == a.audio_index);
        if !is_checked || !ids.iter().any(|i| i.touches_audio()) {
            sound += match carried_codec(a, mp4, conform) {
                Some("aac") => aac_rate(a.channels) as f64 * seconds / 8.0,
                Some(_) => f64::from(a.sample_rate) * 24.0 * f64::from(a.channels) * seconds / 8.0,
                None => audio_bytes(a, seconds),
            };
            continue;
        }
        let out_channels = channels_after(ids, a);
        let channels = f64::from(out_channels);
        let rate = if ids.contains(&FixId::SampleRate) {
            f64::from(target_rate(preset))
        } else {
            f64::from(a.sample_rate)
        };
        sound += match audio_codec(ids, a, mp4, output) {
            "aac" => aac_rate(out_channels) as f64,
            "pcm_s32le" | "pcm_f32le" => rate * 32.0 * channels,
            _ => rate * 24.0 * channels,
        } * seconds
            / 8.0;
    }
    sound
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FixEstimate {
    pub bytes: u64,
    pub seconds: f64,
    pub format: VideoFormat,
    pub picture: estimate::Estimate,
}

/// use the same picture filters and encoder as the fix. None for a stream copy
pub fn estimate(
    tools: &Tools,
    report: &Report,
    preset: &Preset,
    ids: &[FixId],
    output: &Output,
    cancel: &AtomicBool,
) -> Result<Option<FixEstimate>> {
    let Some(v) = report.file.video.as_ref() else {
        return Ok(None);
    };
    let (_, mp4) = container(report, ids, &copy_path(report, preset, ids, output));
    let plan = video_plan(ids, v, preset, mp4, output, report.picture.as_ref());
    let Some(job) = picture_job(report, preset, ids, &plan, output) else {
        return Ok(None);
    };
    let picture = estimate::run(tools, &job, cancel)?;
    let seconds = copy_seconds(report, preset, ids);
    let sound = sound_bytes(report, preset, ids, output, mp4, seconds);
    Ok(Some(FixEstimate {
        bytes: picture.picture_bytes + sound.max(0.0) as u64,
        seconds: picture.encode_seconds + report.check_seconds.unwrap_or(0.0),
        format: plan.format,
        picture,
    }))
}
