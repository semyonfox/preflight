use std::path::Path;
use std::sync::atomic::AtomicBool;

use crate::estimate::{self, Hardware};
use crate::picture::PictureAnalysis;
use crate::pipeline::{self, Options, Progress, Stage};
use crate::preset::Preset;
use crate::preview::TempFile;
use crate::report::Report;
use crate::tools::Tools;
use crate::types::CheckId;
use crate::{Error, Result};

use super::carried::carry_over_lost_quality;
use super::clock::{Clock, Step};
use super::encode::encode;
use super::level::{DEFAULT_TRUE_PEAK, LIMITER_HEADROOM_DB, db_to_lin, lin_to_db, set_level};
use super::names::container;
use super::output::{Output, VideoFormat};
use super::picture::{VideoPlan, video_plan};
use super::publish::{move_into_place, partial_path, sweep_stale_partials};
use super::sound::shape_audio;
use super::sound_codec::audio_codec;
use super::timing::{chosen_cut, conform_ratio, content_length, kept_range};
use super::{FixId, checked_stream};

/// a second pass with a lower ceiling if the first still peaked over
const MAX_ATTEMPTS: usize = 2;

pub fn apply(
    tools: &Tools,
    report: &Report,
    preset: &Preset,
    ids: &[FixId],
    out: &Path,
    progress: &(dyn Fn(Progress) + Sync),
    cancel: &AtomicBool,
) -> Result<Report> {
    apply_with(
        tools,
        report,
        preset,
        ids,
        out,
        &Output::default(),
        progress,
        cancel,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn apply_with(
    tools: &Tools,
    report: &Report,
    preset: &Preset,
    ids: &[FixId],
    out: &Path,
    output: &Output,
    progress: &(dyn Fn(Progress) + Sync),
    cancel: &AtomicBool,
) -> Result<Report> {
    if ids.is_empty() {
        return Err(Error::Fix("no fixes were chosen".into()));
    }
    let src = report.file.path.as_path();
    if out == src {
        return Err(Error::Fix(
            "the fixed copy can't replace the original".into(),
        ));
    }
    let (fallback, mp4) = container(report, ids, out);
    let out = fallback.as_deref().unwrap_or(out);
    let stream = checked_stream(report);
    let wants_audio = ids.iter().any(|i| i.touches_audio());
    if wants_audio && stream.is_none() {
        return Err(Error::Fix("this file has no sound to fix".into()));
    }

    let mut video = report
        .file
        .video
        .as_ref()
        .map(|v| video_plan(ids, v, preset, mp4, output, report.picture.as_ref()));
    // with the picture copied packet for packet, its measurements still
    // hold; the re-check only has to read the sound again
    let reuse_picture = report.picture.is_some() && !ids.iter().any(|i| i.reencodes_video());
    let recheck_estimate = report.check_seconds.map(|s| {
        if reuse_picture {
            s * SOUND_RECHECK_SHARE
        } else {
            s
        }
    });
    let clock = Clock::new(
        progress,
        recheck_estimate,
        video.as_ref().is_none_or(|v| v.encode.is_none()),
    );

    let mut plan = stream.map(|s| {
        shape_audio(
            ids,
            s,
            preset,
            report.file.video.as_ref(),
            report.audio.as_ref(),
        )
    });
    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty())
        && !dir.is_dir()
    {
        return Err(Error::Fix(format!(
            "the folder for fixed copies, {}, isn't there any more",
            dir.display()
        )));
    }
    if let Some(dir) = out.parent() {
        sweep_stale_partials(dir);
    }
    if let (Some(plan), Some(stream)) = (plan.as_mut(), stream) {
        plan.codec = Some(audio_codec(ids, stream, mp4, output));
    }
    // turning one side up or folding 5.1 down can push peaks over, so those
    // go through the same measuring and limiter as the loudness fixes
    let level = ids.contains(&FixId::Loudness)
        || ids.contains(&FixId::TruePeak)
        || ids.contains(&FixId::Balance)
        || ids.contains(&FixId::Downmix);
    if let (Some(plan), Some(stream), true) = (plan.as_mut(), stream, level) {
        set_level(
            tools, report, stream, plan, ids, preset, out, &clock, cancel,
        )?;
    }

    if let Some(plan) = video.as_ref()
        && let Some(hw) = pick_card(tools, report, preset, ids, plan, output, &clock, cancel)?
    {
        video = Some(plan.on(hw));
    }

    // removed however this ends, a panic included; once the copy is moved
    // into place there's nothing left to remove
    let partial = TempFile::at(partial_path(out));
    let faststart = mp4
        || ids.contains(&FixId::FastStart)
        || report
            .findings
            .iter()
            .any(|f| f.check == CheckId::FastStart);
    let ratio = conform_ratio(ids, report, preset).unwrap_or(1.0);
    // cut as the copy is written, on its own clock: a conform plays faster,
    // so its cut lands earlier
    let cut = chosen_cut(report, ids);
    let trim = cut
        .as_ref()
        .map(|c| (c.start / ratio, c.end.map(|e| (e - c.start) / ratio)));
    // a second pass only changes the sound: the picture a first pass
    // re-encoded is taken from its copy, and so are its measurements
    let mut redone: Option<(TempFile, Option<PictureAnalysis>, Option<String>)> = None;
    let mut attempt = 0;
    loop {
        attempt += 1;
        clock.start(Step::Encode, 0);
        encode(
            tools,
            report,
            stream,
            plan.as_ref().filter(|_| wants_audio),
            video.as_ref(),
            redone.as_ref().map(|(t, ..)| t.0.as_path()),
            trim,
            &partial.0,
            mp4,
            faststart,
            conform_ratio(ids, report, preset),
            &|f| clock.encoding(f),
            cancel,
        )?;

        clock.start(Step::Recheck, 0);
        let recheck = |p: Progress| clock.rechecking(p);
        let known_picture = reuse_picture || redone.is_some();
        let opts = Options {
            preset,
            audio_stream: report.audio.as_ref().map_or(0, |a| a.audio_index),
            picture: report.picture.is_some() && !known_picture,
            gpu: report.decoded_on.is_some(),
        };
        let mut m = pipeline::measure(tools, &partial.0, &opts, &recheck, &|_| {}, cancel)?;
        if reuse_picture {
            m.picture = report.picture.clone();
            m.decoded_on = report.decoded_on.clone();
        } else if let Some((_, picture, decoded_on)) = &redone {
            m.picture = picture.clone();
            m.decoded_on = decoded_on.clone();
        }
        let first_look = (m.picture.clone(), m.decoded_on.clone());
        let mut fixed = pipeline::judge(m, preset);
        // ffmpeg finishes happily when the original is cut short under it
        // (a re-export over the same name, a pulled drive): a copy shorter
        // than the original is a failure, not a fixed film
        let content = content_length(report);
        let kept = cut
            .as_ref()
            .map_or(content, |c| c.end.unwrap_or(content).min(content) - c.start);
        let expected = kept / ratio;
        if fixed.file.duration < expected - (expected * 0.002).max(1.0) {
            return Err(Error::Fix(format!(
                "the copy came out {} long instead of {}: the original changed or couldn't be read to the end while it was being made",
                crate::types::timecode(fixed.file.duration, None),
                crate::types::timecode(expected, None)
            )));
        }

        // a limiter that reads samples can still leave a peak between them
        // a hair over; one more pass with the ceiling lowered by the excess
        let over = fixed
            .audio
            .as_ref()
            .zip(preset.audio.max_true_peak_dbtp)
            .map(|(a, max)| a.loudness.true_peak_dbtp - max)
            .filter(|excess| *excess > 0.0);
        if let (Some(excess), Some(p)) = (over, plan.as_mut())
            && level
            && attempt < MAX_ATTEMPTS
        {
            let ceiling = p.limit.map(lin_to_db).unwrap_or(
                preset.audio.max_true_peak_dbtp.unwrap_or(DEFAULT_TRUE_PEAK) - LIMITER_HEADROOM_DB,
            );
            p.limit = Some(db_to_lin(ceiling - excess - 0.3));
            // a copy already cut can't be cut again, so a trimmed one is
            // encoded afresh
            if redone.is_none()
                && trim.is_none()
                && video.as_ref().is_some_and(|v| v.encode.is_some())
            {
                let picture = TempFile::at(partial_path(out));
                std::fs::rename(&partial.0, &picture.0)?;
                redone = Some((picture, first_look.0, first_look.1));
            }
            continue;
        }

        // the name was free when it was picked; if something took it since,
        // move along rather than replace it
        let out = move_into_place(&partial.0, out)?;
        fixed.file.path = out;
        carry_over_lost_quality(report, &mut fixed, ids);
        clock.meter.done(Stage::Recheck);
        return Ok(fixed);
    }
}

/// the picture `plan` re-encodes, as estimate.rs takes it. None when the
/// picture is copied
pub(super) fn picture_job<'a>(
    report: &'a Report,
    preset: &Preset,
    ids: &[FixId],
    plan: &'a VideoPlan,
    output: &Output,
) -> Option<estimate::Job<'a>> {
    plan.encode.as_ref()?;
    let v = report.file.video.as_ref()?;
    let (from, to) = kept_range(report, ids);
    let ratio = conform_ratio(ids, report, preset).unwrap_or(1.0);
    let fps = plan.rate.map_or(v.frame_rate.as_f64(), |(num, den)| {
        f64::from(num) / f64::from(den.max(1))
    });
    Some(estimate::Job {
        src: &report.file.path,
        plan,
        from,
        to,
        frames: (to - from).max(0.0) / ratio * fps,
        fps,
        source_fps: v.frame_rate.as_f64(),
        hardware: !output.cpu_only,
    })
}

/// ADR-0001
#[allow(clippy::too_many_arguments)]
fn pick_card(
    tools: &Tools,
    report: &Report,
    preset: &Preset,
    ids: &[FixId],
    plan: &VideoPlan,
    output: &Output,
    clock: &Clock,
    cancel: &AtomicBool,
) -> Result<Option<Hardware>> {
    let Some(job) = picture_job(report, preset, ids, plan, output) else {
        return Ok(None);
    };
    if !job.hardware || !matches!(plan.format, VideoFormat::H264 | VideoFormat::Hevc) {
        return Ok(None);
    }
    if let Some(e) = estimate::key(&job).as_ref().and_then(estimate::known) {
        return Ok(e.hardware);
    }
    let pixels = report
        .file
        .video
        .as_ref()
        .map_or(0.0, |v| f64::from(v.width) * f64::from(v.height));
    if job.frames * pixels < estimate::WORTH_PIXELS {
        return Ok(None);
    }
    clock.trying();
    match estimate::run(tools, &job, cancel) {
        Ok(e) => Ok(e.hardware),
        Err(Error::Cancelled) => Err(Error::Cancelled),
        Err(_) => Ok(None),
    }
}

/// with no picture decode, measured re-check time was 5% on one 1080p film and 11% on another
const SOUND_RECHECK_SHARE: f64 = 0.1;
