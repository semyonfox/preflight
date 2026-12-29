mod balance;
mod channels;
mod cinema;
mod codecs;
mod colour;
mod container;
mod damage;
mod frame;
mod leader;
mod loudness;
mod motion;
mod scan;
mod sound_faults;
mod stills;
#[cfg(test)]
mod tests;
mod text;

use std::cmp::{Ordering, Reverse};

use crate::audio::AudioAnalysis;
use crate::picture::PictureAnalysis;
use crate::preset::Preset;
use crate::types::{CheckId, FileFacts, Finding, Seconds, Severity, TimeRange};

use self::balance::{balance, one_sided};
use self::channels::{channel_layout, correlation, silent_channels, surround};
use self::cinema::cinema_container;
use self::codecs::{audio_codec, bitrate, playback, sample_rate, video_codec};
use self::colour::{color, levels};
use self::container::{
    av_length, fast_start, file_size, file_type_accepted, multiple_streams, sound_sync, subtitles,
};
use self::damage::damage;
use self::frame::{
    alpha, frame_rate, frame_size, framing, listed_size, orientation, pixel_aspect, resolution,
};
use self::leader::{leader, test_tone};
use self::loudness::{loudness, loudness_range, true_peak};
use self::motion::{flashing, stray_frames, stutter};
use self::scan::{combing, interlaced, vfr};
use self::sound_faults::{clipping, dc_offset, dropouts, hum};
use self::stills::{black_frames, frozen_frames, picture_end};

pub(crate) use self::balance::{ROOM_TONE_TITLE, centre_ranges, lean_is_even};
pub(crate) use self::cinema::{CinemaFit, cinema_fit};
pub(crate) use self::codecs::video_bitrate;
pub(crate) use self::frame::TURNED_TITLE;
pub(crate) use self::leader::Leader;
pub(crate) use self::scan::PROGRESSIVE_LABEL_TITLE;

#[cfg(test)]
pub(crate) use self::cinema::Cinema;

pub fn evaluate(
    facts: &FileFacts,
    preset: &Preset,
    audio: Option<&AudioAnalysis>,
    picture: Option<&PictureAnalysis>,
) -> Vec<Finding> {
    let fps = facts.video.as_ref().map(|v| v.frame_rate);
    let mut out = Vec::new();

    file_type_accepted(facts, preset, &mut out);
    file_size(facts, preset, &mut out);
    video_codec(facts, preset, &mut out);
    frame_rate(facts, preset, &mut out);
    resolution(facts, preset, &mut out);
    listed_size(facts, preset, &mut out);
    cinema_container(facts, preset, picture, &mut out);
    interlaced(facts, preset, picture, &mut out);
    color(facts, preset, &mut out);
    pixel_aspect(facts, &mut out);
    orientation(facts, preset, &mut out);
    frame_size(facts, &mut out);
    playback(facts, preset, &mut out);
    fast_start(facts, preset, &mut out);
    alpha(facts, &mut out);
    subtitles(facts, preset, &mut out);

    // the stream the analysis ran on, or the first one when there's none
    let stream = audio
        .and_then(|a| facts.audio_track(a.audio_index))
        .or(facts.audio.first());
    match stream {
        None => out.push(finding(
            CheckId::AudioCodec,
            Severity::Fail,
            "No audio stream",
            "There's no sound in this file.".into(),
            "A festival can't screen a film without its soundtrack.",
            Some(
                "Make sure audio is in the export: Resolve Deliver page > Audio > Export Audio. \
                 In Premiere, Export > Audio enabled."
                    .into(),
            ),
            vec![],
        )),
        Some(s) => {
            audio_codec(s, preset, &mut out);
            sample_rate(s, preset, &mut out);
            channel_layout(s, preset, audio, &mut out);
            multiple_streams(facts, s, &mut out);
        }
    }
    bitrate(facts, preset, stream, &mut out);
    sound_sync(facts, stream, &mut out);

    if let Some(a) = audio {
        clipping(a, fps, &mut out);
        true_peak(a, preset, &mut out);
        loudness(a, preset, &mut out);
        loudness_range(a, &mut out);
        silent_channels(a, fps, &mut out);
        correlation(a, fps, &mut out);
        balance(a, &mut out);
        one_sided(a, fps, &mut out);
        surround(a, &mut out);
        dropouts(a, picture, fps, &mut out);
        av_length(facts, a, &mut out);
        hum(a, &mut out);
        dc_offset(a, &mut out);
        test_tone(a, preset, facts.duration, fps, &mut out);
    }

    if let Some(p) = picture {
        let end = picture_end(p, facts);
        black_frames(p, audio, end, fps, &mut out);
        frozen_frames(p, end, fps, &mut out);
        levels(p, facts, fps, &mut out);
        combing(p, facts, &mut out);
        vfr(p, facts, &mut out);
        damage(p, facts, fps, &mut out);
        stray_frames(p, end, fps, &mut out);
        stutter(p, fps, &mut out);
        flashing(p, fps, &mut out);
        framing(p, &mut out);
    }
    leader(facts, preset, audio, picture, fps, &mut out);

    sort(&mut out);
    out
}

pub fn sort(findings: &mut [Finding]) {
    findings.sort_by(|a, b| {
        Reverse(a.severity)
            .cmp(&Reverse(b.severity))
            .then_with(|| cmp_start(first_start(a), first_start(b)))
            .then_with(|| a.title.cmp(&b.title))
    });
}

fn finding(
    check: CheckId,
    severity: Severity,
    title: &str,
    detail: String,
    why: &str,
    fix: Option<String>,
    ranges: Vec<TimeRange>,
) -> Finding {
    Finding {
        check,
        severity,
        title: title.into(),
        detail,
        why: why.into(),
        fix,
        ranges,
    }
}

fn first_start(f: &Finding) -> Option<Seconds> {
    f.ranges.iter().map(|r| r.start).min_by(f64::total_cmp)
}

fn cmp_start(a: Option<Seconds>, b: Option<Seconds>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
        (Some(x), Some(y)) => x.total_cmp(&y),
    }
}
