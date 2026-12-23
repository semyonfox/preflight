use crate::audio::AudioAnalysis;
use crate::audio::channels::StereoKind;
use crate::preset::Preset;
use crate::report::Report;
use crate::rules;
use crate::types::{AudioFacts, CheckId};

use super::level::{DEFAULT_TRUE_PEAK, PEAK_SAFETY_DB, keeps_loudness};
use super::output::{FileType, Output};
use super::sound::{balance_gain, target_rate};
use super::{FixId, active, checked_stream};

fn fmt_db(db: f64) -> String {
    format!("{:.1}", db.abs())
}

/// roughly how much louder the film gets with `channel` turned up, from
/// the whole-film channel levels
fn loudness_rise(a: &AudioAnalysis, channel: usize, gain_db: f64) -> f64 {
    let Some(st) = &a.channels.stereo else {
        return 0.0;
    };
    let power = |c: usize| {
        a.channels
            .per_channel
            .get(c)
            .map_or(0.0, |s| db_to_power(s.rms_dbfs))
    };
    let (l, r) = (power(st.left), power(st.right));
    let before = l + r;
    let after = before + power(channel) * (db_to_power(gain_db) - 1.0);
    if before > 0.0 {
        10.0 * (after / before).log10()
    } else {
        0.0
    }
}

fn db_to_power(db: f64) -> f64 {
    10f64.powf(db / 10.0)
}

pub(super) fn sound_options(
    report: &Report,
    preset: &Preset,
    output: &Output,
    push: &mut impl FnMut(FixId, String, String, Vec<CheckId>),
) {
    let stream = checked_stream(report);
    let audio = report.audio.as_ref();
    let max_tp = preset.audio.max_true_peak_dbtp;

    if let (Some(a), Some(_)) = (audio, stream) {
        let l = &a.loudness;
        let loud = active(report, CheckId::Loudness);
        let peak = active(report, CheckId::TruePeak);
        match (loud, preset.audio.target_lufs, l.integrated_lufs) {
            (Some(_), Some(target), Some(integrated)) => {
                let gain = target - integrated;
                let dir = if gain >= 0.0 { "up" } else { "down" };
                let mut checks = vec![CheckId::Loudness];
                if peak.is_some() {
                    checks.push(CheckId::TruePeak);
                }
                let limit = max_tp.unwrap_or(DEFAULT_TRUE_PEAK);
                let limits = l.true_peak_dbtp + gain > limit - PEAK_SAFETY_DB;
                let peaks = if limits {
                    format!(", and gently limits the few peaks that would go over {limit:.0} dBTP")
                } else {
                    String::new()
                };
                push(
                    FixId::Loudness,
                    format!("Set the loudness to {target:.0} LUFS"),
                    format!(
                        "Turns the whole mix {dir} by about {} dB{peaks}. The balance of your mix stays the same, and the picture is copied untouched.",
                        fmt_db(gain),
                    ),
                    checks,
                );
            }
            _ => {
                if peak.is_some()
                    && let Some(limit) = max_tp
                {
                    push(
                        FixId::TruePeak,
                        format!("Keep peaks under {limit:.0} dBTP"),
                        "A limiter catches only the moments that go over. Everything else is left exactly as it is.".into(),
                        vec![CheckId::TruePeak],
                    );
                }
            }
        }
    }

    if let Some(stream) = stream {
        if active(report, CheckId::SampleRate).is_some() {
            let rate = target_rate(preset);
            push(
                FixId::SampleRate,
                format!("Convert the sound to {} kHz", fmt_khz(rate)),
                format!(
                    "Resamples from {} kHz with a high-quality converter. You won't hear a difference.",
                    fmt_khz(stream.sample_rate)
                ),
                vec![CheckId::SampleRate],
            );
        }
        if active(report, CheckId::AudioCodec).is_some() {
            if preset.accepts_pcm() {
                let already = if stream.codec.starts_with("pcm_") {
                    "Your sound is already uncompressed, so nothing is lost.".to_string()
                } else {
                    format!(
                        "It can't restore detail the {} compression already removed, but it stops it getting worse.",
                        stream.codec
                    )
                };
                let mov = if output.file_type == FileType::Mp4 {
                    " MP4 can't hold it, so this copy is written as .mov."
                } else {
                    ""
                };
                push(
                    FixId::AudioPcm,
                    "Write the sound as uncompressed PCM".into(),
                    format!(
                        "Stores the sound as 24-bit PCM, which labs and festivals expect. {already}{mov}"
                    ),
                    vec![CheckId::AudioCodec],
                );
            } else if preset.audio.accepted_codecs.iter().any(|c| c == "aac") {
                push(
                    FixId::AudioAac,
                    "Write the sound as AAC".into(),
                    "Encodes the sound as high-quality AAC at 320 kb/s.".into(),
                    vec![CheckId::AudioCodec],
                );
            }
        }
        if active(report, CheckId::ChannelLayout).is_some() {
            match channel_fix(stream, preset) {
                Some(FixId::ChannelLayout) => push(
                    FixId::ChannelLayout,
                    "Label the audio channels".into(),
                    format!(
                        "Marks the {} channels as {} so players route them to the right speakers. The sound itself isn't changed.",
                        stream.channels,
                        if stream.channels == 6 { "5.1" } else { "stereo" }
                    ),
                    vec![CheckId::ChannelLayout],
                ),
                Some(FixId::Upmix) => push(
                    FixId::Upmix,
                    "Play the mono sound on both speakers".into(),
                    "Turns the single mono channel into stereo with the same sound on left and right.".into(),
                    vec![CheckId::ChannelLayout],
                ),
                Some(FixId::Downmix) => push(
                    FixId::Downmix,
                    "Mix the 5.1 down to stereo".into(),
                    "Folds the surround channels into left and right using the standard downmix.".into(),
                    vec![CheckId::ChannelLayout],
                ),
                _ => {}
            }
        }
    }

    if let Some(a) = audio
        && let Some(st) = &a.channels.stereo
    {
        if active(report, CheckId::SilentChannel).is_some() {
            let silent = &a.channels.silent_channels;
            let left_silent = silent.contains(&st.left);
            let right_silent = silent.contains(&st.right);
            if right_silent && !left_silent {
                push(
                    FixId::FillRight,
                    "Play the left channel on both sides".into(),
                    "Copies the left channel into the silent right one, so everyone in the room hears it.".into(),
                    vec![CheckId::SilentChannel],
                );
            } else if left_silent && !right_silent {
                push(
                    FixId::FillLeft,
                    "Play the right channel on both sides".into(),
                    "Copies the right channel into the silent left one, so everyone in the room hears it.".into(),
                    vec![CheckId::SilentChannel],
                );
            }
        }
        if st.kind == StereoKind::PhaseInverted
            && active(report, CheckId::ChannelCorrelation).is_some()
        {
            push(
                FixId::FlipPolarity,
                "Flip the right channel back".into(),
                "The right side is the left one upside down, which cancels out on mono speakers. This turns it the right way up.".into(),
                vec![CheckId::ChannelCorrelation],
            );
        }
        if active(report, CheckId::ChannelBalance).is_some()
            && rules::lean_is_even(a)
            && let Some((quiet, gain)) = balance_gain(a)
        {
            let side = if quiet == st.left { "left" } else { "right" };
            let keep = keeps_loudness(report, preset);
            let rise = if keep {
                loudness_rise(a, quiet, gain)
            } else {
                0.0
            };
            let limit = max_tp.unwrap_or(DEFAULT_TRUE_PEAK);
            let peak = a
                .loudness
                .true_peak_per_channel_dbtp
                .get(quiet)
                .copied()
                .unwrap_or(a.loudness.true_peak_dbtp);
            let mut description = format!(
                "Turns the {side} side up by about {} dB so both sides play equally loud.",
                fmt_db(gain)
            );
            if keep {
                description.push_str(
                    " The whole mix then comes down a touch so it still meets the loudness target.",
                );
            }
            if peak + gain - rise > limit - PEAK_SAFETY_DB {
                description.push_str(&format!(
                    " A limiter gently catches the few peaks that would go over {limit:.0} dBTP."
                ));
            }
            push(
                FixId::Balance,
                "Even out left and right".into(),
                description,
                vec![CheckId::ChannelBalance],
            );
        }
        let tone = rules::centre_ranges(a);
        if !tone.is_empty() && active(report, CheckId::OneSided).is_some() {
            let n = tone.len();
            let stretches = if n == 1 {
                "the stretch".to_string()
            } else {
                format!("the {n} stretches")
            };
            push(
                FixId::CentreOneSided,
                format!(
                    "Play {} in the middle",
                    if n == 1 {
                        "the one-sided stretch".to_string()
                    } else {
                        format!("{n} one-sided stretches")
                    }
                ),
                format!(
                    "In {stretches} where one side only has room tone, puts the sound in the middle so it comes from both speakers equally. The rest of the film isn't touched."
                ),
                vec![CheckId::OneSided],
            );
        }
    }

    if let Some(a) = audio
        && let Some(hz) = a.hum.mains_hz
        && active(report, CheckId::Hum).is_some()
    {
        push(
            FixId::Dehum,
            format!("Remove the {hz} Hz hum"),
            format!(
                "Cuts very narrow notches at {hz} Hz and its harmonics, which takes the buzz out and leaves voices and music alone."
            ),
            vec![CheckId::Hum],
        );
    }

    if audio.is_some() && active(report, CheckId::DcOffset).is_some() {
        push(
            FixId::RemoveDc,
            "Take out the DC offset".into(),
            "A very low cut, far below anything you can hear, that centres the waveform again."
                .into(),
            vec![CheckId::DcOffset],
        );
    }
}

fn fmt_khz(hz: u32) -> String {
    let k = f64::from(hz) / 1000.0;
    if k.fract() == 0.0 {
        format!("{k:.0}")
    } else {
        format!("{k:.1}")
    }
}

fn channel_fix(stream: &AudioFacts, preset: &Preset) -> Option<FixId> {
    let accepted = &preset.audio.accepted_layouts;
    let stereo_ok = accepted.is_empty() || accepted.iter().any(|l| l == "stereo");
    let surround_ok = accepted.iter().any(|l| l.starts_with("5.1"));
    match (stream.channels, stream.layout.as_deref()) {
        (2, None) if stereo_ok => Some(FixId::ChannelLayout),
        (6, None) if surround_ok => Some(FixId::ChannelLayout),
        (6, _) if stereo_ok && !surround_ok => Some(FixId::Downmix),
        (1, _) if stereo_ok => Some(FixId::Upmix),
        _ => None,
    }
}
