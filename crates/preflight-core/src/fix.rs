//! the fix button: turns findings we can safely repair into one ffmpeg run
//! that writes a new file next to the original, then checks that file again.
//!
//! rules of the house:
//! - the original is never touched; output goes to "<name> - fixed.<ext>",
//!   written under a temporary name and renamed only once it is complete
//! - the picture is stream-copied unless a chosen fix needs new pixels, and
//!   each option says up front when it will re-encode
//! - loudness is set by measuring the planned audio chain first, so the
//!   gain is exact rather than a guess, and a limiter is only added when the
//!   gain would push peaks over the limit
//! - nothing here pretends to fix what it can't: clipping, dropouts, black
//!   or frozen picture, frame rate and resolution need the edit itself

use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use serde::{Deserialize, Serialize};

use crate::audio::AudioAnalysis;
use crate::audio::channels::StereoKind;
use crate::audio::loudness::LoudnessMeter;
use crate::estimate::{self, Hardware};
use crate::eta::{Meter, Rate};
use crate::layout::{self, ChannelRole};
use crate::picture::PictureAnalysis;
use crate::pipeline::{self, Options, Progress, Stage};
use crate::preset::Preset;
use crate::preview::TempFile;
use crate::report::Report;
use crate::rules;
use crate::tools::{self, Tools};
use crate::types::{AudioFacts, CheckId, Finding, Severity, TimeRange, VideoFacts};
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FixId {
    /// gain to the preset target, with a limiter only if peaks need it
    Loudness,
    /// limiter only, for a mix that is at the right level but peaks over
    TruePeak,
    SampleRate,
    /// re-encode compressed audio as 24-bit PCM
    AudioPcm,
    AudioAac,
    /// write the channel layout tag the file was missing (lossless)
    ChannelLayout,
    /// mono into both sides of a stereo track
    Upmix,
    /// 5.1 folded down to stereo
    Downmix,
    /// copy the right channel into a silent left one
    FillLeft,
    /// copy the left channel into a silent right one
    FillRight,
    /// flip the right channel back when it is the left one upside down
    FlipPolarity,
    /// turn the quieter side up when the whole mix leans one way
    Balance,
    /// play the stretches where one side only has room tone in the middle
    CentreOneSided,
    /// narrow notches on the mains frequency and its harmonics
    Dehum,
    /// tag untagged HD/UHD video as Rec.709 without re-encoding
    ColorTags,
    VideoRange,
    Deinterlace,
    /// relabel a progressive picture that says it's interlaced
    MarkProgressive,
    ConstantFrameRate,
    /// 23.976 to 24 (or 29.97 to 30): the 0.1% speed change labs make
    Conform,
    Prores,
    H264,
    PixelAspect,
    /// write a phone's sideways picture the right way up
    Upright,
    /// one black line to make an odd width or height even
    EvenSize,
    /// crop baked-in bars and scale into a cinema's flat or scope frame
    CinemaContainer,
    /// move the index to the front so players can start straight away
    FastStart,
    /// a gentle low cut that takes out a DC offset
    RemoveDc,
    /// cut a countdown, slate or sync beep off the ends
    TrimLeader,
    /// a copy in the format chosen in Output, whatever the findings: never
    /// offered as a fix, only asked for ("Make a copy as")
    Convert,
}

impl FixId {
    /// needs new pixels, so the whole picture is re-encoded
    pub fn reencodes_video(self) -> bool {
        matches!(
            self,
            FixId::VideoRange
                | FixId::Deinterlace
                | FixId::MarkProgressive
                | FixId::ConstantFrameRate
                | FixId::Conform
                | FixId::Prores
                | FixId::H264
                | FixId::PixelAspect
                | FixId::Upright
                | FixId::EvenSize
                | FixId::CinemaContainer
                // a cut that isn't on a keyframe can't be copied
                | FixId::TrimLeader
                | FixId::Convert
        )
    }

    fn touches_audio(self) -> bool {
        matches!(
            self,
            FixId::Loudness
                | FixId::TruePeak
                | FixId::SampleRate
                | FixId::AudioPcm
                | FixId::AudioAac
                | FixId::ChannelLayout
                | FixId::Upmix
                | FixId::Downmix
                | FixId::FillLeft
                | FixId::FillRight
                | FixId::FlipPolarity
                | FixId::Balance
                | FixId::CentreOneSided
                | FixId::Dehum
                | FixId::RemoveDc
                // the sound speeds up with the picture to stay in sync
                | FixId::Conform
        )
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FixOption {
    pub id: FixId,
    pub title: String,
    pub description: String,
    /// re-encodes the picture: slower, bigger file
    pub slow: bool,
    /// which checks this takes care of
    pub checks: Vec<CheckId>,
    /// the findings it takes care of, as indexes into the report's
    /// findings: two findings can share a check when only one is fixable
    pub covers: Vec<usize>,
    /// ticked by default
    pub recommended: bool,
}

/// sample-peak limiter ceiling below the true-peak limit: the limiter can't
/// see the peaks between samples, so it needs headroom to land under
const LIMITER_HEADROOM_DB: f64 = 0.8;
/// when gain leaves at least this much room under the limit, no limiter
const PEAK_SAFETY_DB: f64 = 0.3;
/// what we aim peaks at when the preset sets a loudness target but no limit
const DEFAULT_TRUE_PEAK: f64 = -1.0;
/// a second pass with a lower ceiling if the first still peaked over
const MAX_ATTEMPTS: usize = 2;
/// -3 dB: a sound played from two speakers at this gain each is as loud as
/// it was from one
const HALF_POWER: f64 = std::f64::consts::FRAC_1_SQRT_2;
/// AAC's decoder rebuilds peaks a limiter never saw: a ceiling metered on
/// the f32 sound comes out this much higher once encoded, so a lossy copy
/// keeps that much more room and doesn't need a second encode
const LOSSY_OVERSHOOT_DB: f64 = 1.0;
/// mains harmonics notched out, and how narrow each notch is
const DEHUM_HARMONICS: u32 = 5;
const DEHUM_Q: f64 = 30.0;
/// audio both mov and mp4 take as a straight copy
const COPYABLE_AUDIO: [&str; 5] = ["aac", "ac3", "eac3", "mp3", "alac"];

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
    fn fits_mp4(self) -> bool {
        matches!(self, VideoFormat::H264 | VideoFormat::Hevc)
    }

    /// roughly what our ProRes encoders and dnxhd write, in bits per pixel. ProRes
    /// is VBR and lands under Apple's target rates on most films
    fn bits_per_pixel(self) -> Option<f64> {
        match self {
            VideoFormat::ProresHq => Some(PRORES_HQ_BITS_PER_PIXEL),
            VideoFormat::Prores => Some(2.0),
            VideoFormat::ProresLt => Some(1.4),
            VideoFormat::DnxhrHq => Some(3.5),
            _ => None,
        }
    }
}

/// for H.264 and H.265; the ProRes and DNxHR flavours are their own quality
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Quality {
    Best,
    #[default]
    High,
    Smaller,
}

/// what rewritten sound becomes. sound no fix touches is copied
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

/// how the fixed copy is written, when someone has a preference
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Output {
    pub video: VideoFormat,
    pub quality: Quality,
    pub sound: SoundFormat,
    pub file_type: FileType,
    /// None puts the copy next to the original
    pub folder: Option<PathBuf>,
    /// encode on the processor even where the graphics card is faster and
    /// looks as good
    pub cpu_only: bool,
}

fn active(report: &Report, check: CheckId) -> Option<&Finding> {
    report
        .findings
        .iter()
        .find(|f| f.check == check && f.severity >= Severity::Warn)
}

fn checked_stream(report: &Report) -> Option<&AudioFacts> {
    let a = report.audio.as_ref()?;
    report
        .file
        .audio
        .iter()
        .find(|s| s.audio_index == a.audio_index)
}

fn fmt_db(db: f64) -> String {
    format!("{:.1}", db.abs())
}

/// the quieter front channel and the dB that brings it level with the other
fn balance_gain(a: &AudioAnalysis) -> Option<(usize, f64)> {
    let st = a.channels.stereo.as_ref()?;
    let b = st.balance_db;
    b.is_finite()
        .then(|| (if b > 0.0 { st.right } else { st.left }, b.abs()))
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
            .map_or(0.0, |s| 10f64.powf(s.rms_dbfs / 10.0))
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

/// evening out the sides without the loudness fix holds the film at its
/// measured loudness when it already meets the target, so the fix doesn't
/// trade one problem for another
fn keeps_loudness(report: &Report, preset: &Preset) -> bool {
    preset.audio.target_lufs.is_some()
        && active(report, CheckId::Loudness).is_none()
        && report
            .audio
            .as_ref()
            .is_some_and(|a| a.loudness.integrated_lufs.is_some())
}

/// whether a fix for `f.check` takes care of this particular finding
fn covers(id: FixId, f: &Finding) -> bool {
    match id {
        // the whole-channel failure, not a channel dropping out for a while
        FixId::FillLeft | FixId::FillRight => f.severity == Severity::Fail,
        // the room-tone stretches, not the ones with something on both sides
        FixId::CentreOneSided => f.title == rules::ROOM_TONE_TITLE,
        _ => true,
    }
}

/// every repair that applies to this report, in the order they'd be listed
pub fn options(report: &Report, preset: &Preset) -> Vec<FixOption> {
    options_for(report, preset, &Output::default())
}

/// options, with titles and sizes for the way the copy will be written
pub fn options_for(report: &Report, preset: &Preset, output: &Output) -> Vec<FixOption> {
    let mut out = Vec::new();
    let mut push = |id: FixId, title: String, description: String, checks: Vec<CheckId>| {
        let slow = id.reencodes_video();
        // slow ones, and ones that change how the mix was panned, are only
        // pre-ticked when they clear a hard failure
        let cautious = slow || matches!(id, FixId::Balance | FixId::CentreOneSided);
        let recommended = !cautious
            || checks.iter().any(|c| {
                report
                    .findings
                    .iter()
                    .any(|f| f.check == *c && f.severity == Severity::Fail)
            });
        let covered = report
            .findings
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                f.severity >= Severity::Warn && checks.contains(&f.check) && covers(id, f)
            })
            .map(|(i, _)| i)
            .collect();
        out.push(FixOption {
            id,
            title,
            description,
            slow,
            checks,
            covers: covered,
            recommended,
        });
    };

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
            if wants_pcm(preset) {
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

    if let Some(v) = &report.file.video {
        if active(report, CheckId::ColorTags).is_some() && untagged(v) && hd(v) {
            push(
                FixId::ColorTags,
                "Tag the colour as Rec.709".into(),
                "Adds the missing colour labels so players show it the way it looked in your editor. The picture is copied, not re-encoded.".into(),
                vec![CheckId::ColorTags],
            );
        }
        if active(report, CheckId::VideoRange).is_some() {
            push(
                FixId::VideoRange,
                "Convert to standard video levels".into(),
                "Your file uses full-range levels, which many players and projectors show too dark or too flat. This converts it to the normal video range.".into(),
                vec![CheckId::VideoRange],
            );
        }
        let mislabelled = active(report, CheckId::Interlaced)
            .is_some_and(|f| f.title == rules::PROGRESSIVE_LABEL_TITLE);
        if mislabelled {
            push(
                FixId::MarkProgressive,
                "Label the picture progressive".into(),
                "The frames are already progressive, only the label says otherwise. This writes them with the right label and leaves the picture as it is."
                    .into(),
                vec![CheckId::Interlaced],
            );
        }
        let interlace: Vec<CheckId> = [CheckId::Interlaced, CheckId::Combing]
            .into_iter()
            .filter(|c| active(report, *c).is_some() && !(*c == CheckId::Interlaced && mislabelled))
            .collect();
        if !interlace.is_empty() {
            push(
                FixId::Deinterlace,
                "Remove the interlacing".into(),
                "Converts the picture to progressive so moving edges don't show comb-like lines."
                    .into(),
                interlace,
            );
        }
        if active(report, CheckId::VariableFrameRate).is_some() {
            let rate = standard_rate(v.frame_rate.as_f64());
            push(
                FixId::ConstantFrameRate,
                format!("Make the frame rate a steady {}", fmt_rate(rate)),
                "Phones and screen recorders change the frame rate on the fly. Festivals and labs need one rate all the way through.".into(),
                vec![CheckId::VariableFrameRate],
            );
        }
        if let Some(to) = conform_target(v, preset)
            && active(report, CheckId::FrameRate).is_some()
        {
            let faster = f64::from(to) > v.frame_rate.as_f64();
            let (pace, length, pitch) = if faster {
                ("faster", "shorter", "rises")
            } else {
                ("slower", "longer", "drops")
            };
            push(
                FixId::Conform,
                format!("Conform to {to} fps"),
                format!(
                    "Plays every frame {:.1}% {pace}, the way labs do it, so it runs at {to} fps. The film gets {} {length} and the sound {pitch} in pitch by an amount nobody can hear.",
                    (f64::from(to) / v.frame_rate.as_f64() - 1.0).abs() * 100.0,
                    fmt_short(
                        report.file.duration * (1.0 - v.frame_rate.as_f64() / f64::from(to)).abs()
                    )
                ),
                vec![CheckId::FrameRate],
            );
        }
        if active(report, CheckId::PixelAspect).is_some() {
            push(
                FixId::PixelAspect,
                "Use square pixels".into(),
                "Rescales the picture so it shows at the right shape in every player.".into(),
                vec![CheckId::PixelAspect],
            );
        }
        let turned = report
            .findings
            .iter()
            .any(|f| f.check == CheckId::Orientation && f.title == rules::TURNED_TITLE);
        if turned {
            push(
                FixId::Upright,
                "Write the picture the right way up".into(),
                "Turns the picture itself instead of relying on a label, so every player and projector shows it upright.".into(),
                vec![CheckId::Orientation],
            );
        }
        if active(report, CheckId::Leader).is_some()
            && let Some(cut) = leader_cut(report)
        {
            let tc = |t: f64| crate::types::timecode(t, Some(v.frame_rate));
            let black = |kept: bool, side: &str| {
                if kept {
                    format!(", keeping a second of black {side} the film")
                } else {
                    String::new()
                }
            };
            let (title, description) = match cut.end {
                None => (
                    "Start the copy at the film's first frame".to_string(),
                    format!(
                        "Cuts off what comes before {}{}.",
                        tc(cut.start),
                        black(cut.black_before, "before")
                    ),
                ),
                Some(end) if cut.start > 0.0 => (
                    "Cut the leader off both ends".to_string(),
                    format!(
                        "Keeps {} to {} and cuts off the rest.",
                        tc(cut.start),
                        tc(end)
                    ),
                ),
                Some(end) => (
                    "End the copy at the film's last frame".to_string(),
                    format!(
                        "Cuts off what comes after {}{}.",
                        tc(end),
                        black(cut.black_after, "after")
                    ),
                ),
            };
            push(FixId::TrimLeader, title, description, vec![CheckId::Leader]);
        }
        if active(report, CheckId::FrameSize).is_some() {
            push(
                FixId::EvenSize,
                "Make the frame size even".into(),
                format!(
                    "Adds one line of black to make it {}x{}. Nobody will see it.",
                    v.width + v.width % 2,
                    v.height + v.height % 2
                ),
                vec![CheckId::FrameSize],
            );
        }
        if preset.video.cinema_container && active(report, CheckId::CinemaContainer).is_some() {
            let fit = rules::cinema_fit(v, report.picture.as_ref());
            let (w, h) = fit.size;
            let b = fit.bars;
            let crop = if b.top + b.bottom + b.left + b.right >= 0.01 {
                "Crops off the black bars and scales"
            } else {
                "Scales"
            };
            let description = if fit.fill {
                format!(
                    "{crop} the picture to fill {w}x{h}, the {} frame cinema projectors play. A sliver at the edges may be trimmed to make it fit exactly.",
                    fit.shape.ratio()
                )
            } else {
                format!(
                    "{crop} the picture to {w}x{h}, the {} frame cinema projectors play, with thin black bars where its shape doesn't fill the frame. Nothing is cut off.",
                    fit.shape.ratio()
                )
            };
            let mut checks = vec![CheckId::CinemaContainer];
            if active(report, CheckId::Framing).is_some() {
                checks.push(CheckId::Framing);
            }
            push(
                FixId::CinemaContainer,
                format!("Fit it to the cinema's {} frame", fit.shape.ratio()),
                description,
                checks,
            );
        }
        // offered on the note, not ticked: it's only worth doing for a file
        // that will be played straight from a link
        if report
            .findings
            .iter()
            .any(|f| f.check == CheckId::FastStart)
        {
            push(
                FixId::FastStart,
                "Let it play straight away online".into(),
                "Moves the file's index to the front. Takes seconds, and picture and sound are copied exactly.".into(),
                vec![CheckId::FastStart],
            );
        }
        let playback = active(report, CheckId::Playback).is_some();
        let mut delivery_offered = false;
        if active(report, CheckId::VideoCodec).is_some() {
            if prefers(preset, "prores") {
                let flavour = prores_flavour(output);
                push(
                    FixId::Prores,
                    format!("Convert the picture to {}", flavour.name()),
                    format!(
                        "Meets the codec rule. It can't bring back detail an earlier, smaller export lost.{}",
                        if output.file_type == FileType::Mp4 {
                            " MP4 can't hold ProRes, so this copy is written as .mov."
                        } else {
                            ""
                        }
                    ),
                    vec![CheckId::VideoCodec],
                );
            } else if prefers(preset, "h264") {
                let mut checks = vec![CheckId::VideoCodec];
                if playback {
                    checks.push(CheckId::Playback);
                }
                let format = delivery_format(preset, output);
                push(
                    FixId::H264,
                    format!("Convert the picture to {}", format.name()),
                    if format == VideoFormat::Hevc {
                        "Makes a high-quality H.265, as chosen in Settings. It's smaller than H.264, but some browsers can't play it.".into()
                    } else {
                        "Makes a high-quality H.264 that uploads and plays everywhere.".into()
                    },
                    checks,
                );
                delivery_offered = true;
            }
        }
        if playback && !delivery_offered {
            let format = delivery_format(preset, output);
            push(
                FixId::H264,
                format!("Re-encode as standard {}", format.name()),
                if format == VideoFormat::Hevc {
                    "Writes 8-bit 4:2:0 H.265, as chosen in Settings. Some browsers still can't play H.265: choose H.264 in Settings for a file every browser plays.".into()
                } else {
                    "Writes 8-bit 4:2:0 H.264, the kind every browser, laptop and festival portal plays.".into()
                },
                vec![CheckId::Playback],
            );
        }
    }
    for o in out.iter_mut().filter(|o| o.id == FixId::FastStart) {
        o.recommended = false;
    }
    out
}

/// ProRes 422 HQ from prores_aw runs at about 3.5 bits per pixel (Apple's
/// 220 Mb/s for 1080p30 is 3.5)
const PRORES_HQ_BITS_PER_PIXEL: f64 = 3.5;

/// the delivery codec the H264 fix writes: H.265 when it's chosen and the
/// destination takes it, H.264 otherwise
fn delivery_format(preset: &Preset, output: &Output) -> VideoFormat {
    let takes_hevc =
        prefers(preset, "hevc") || preset.video.accepted_codecs.iter().any(|c| c == "hevc");
    if output.video == VideoFormat::Hevc && takes_hevc {
        VideoFormat::Hevc
    } else {
        VideoFormat::H264
    }
}

/// the ProRes the Prores fix writes: the chosen flavour, or HQ
fn prores_flavour(output: &Output) -> VideoFormat {
    if output.video.is_prores() {
        output.video
    } else {
        VideoFormat::ProresHq
    }
}

/// rough bits per pixel of x264 at our CRFs on film footage, best / high /
/// smaller; H.265 gets about half. a guess for "about how big", not a promise
const H264_BITS_PER_PIXEL: [f64; 3] = [0.2, 0.12, 0.07];
const AAC_BPS: u64 = 320_000;
/// past stereo, enough per channel to stay well clear of the audio-bitrate
/// rule's floor (64 kb/s a channel): 576 kb/s for 5.1
const AAC_BPS_PER_CHANNEL: u64 = 96_000;
/// ffmpeg's constant-quantiser search for aac. on 15 minutes of Sintel at
/// these rates it encoded stereo 3.4 times and 5.1 5.5 times faster than
/// the default two-loop search, within about a decibel of its signal to
/// distortion, and the encode is what a sound-only fix waits on
const AAC_CODER: &str = "fast";

/// aac's data rate for a stream of `channels`
fn aac_rate(channels: u16) -> u64 {
    (u64::from(channels) * AAC_BPS_PER_CHANNEL).max(AAC_BPS)
}

/// the encoder settings for aac on output stream `n`
fn aac_args(cmd: &mut Command, n: usize, channels: u16) {
    cmd.arg(format!("-c:a:{n}")).arg("aac");
    cmd.arg(format!("-b:a:{n}"))
        .arg(aac_rate(channels).to_string());
    cmd.arg(format!("-aac_coder:a:{n}")).arg(AAC_CODER);
}

/// about how big the fixed copy will be, in bytes, for the fixes `ids`:
/// the picture re-encoded or copied, the sound rewritten or copied, the
/// other sound tracks copied. a quick guess from typical data rates, for
/// before estimate() has sampled the real thing. None when the file says
/// too little to guess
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

/// how long the copy plays: what a leader cut keeps, sped up by a conform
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

/// a sound stream copied as it is, over `seconds`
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

/// every sound track in the copy: the checked one as the fixes rewrite it,
/// the others copied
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
    let mut sound = 0.0;
    for a in &f.audio {
        let is_checked = checked.is_some_and(|c| c.audio_index == a.audio_index);
        if !is_checked || !ids.iter().any(|i| i.touches_audio()) {
            sound += match carried_codec(a, mp4) {
                Some("aac") => aac_rate(a.channels) as f64 * seconds / 8.0,
                Some(_) => f64::from(a.sample_rate) * 24.0 * f64::from(a.channels) * seconds / 8.0,
                None => audio_bytes(a, seconds),
            };
            continue;
        }
        let out_channels = if ids
            .iter()
            .any(|i| matches!(i, FixId::Downmix | FixId::Upmix))
        {
            2
        } else {
            a.channels
        };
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

/// what re-encoding the picture for the fixes `ids` comes to, sampled
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FixEstimate {
    /// the whole copy, sound included
    pub bytes: u64,
    /// making it: the encode, then checking the copy again
    pub seconds: f64,
    /// what the picture is written as
    pub format: VideoFormat,
    pub picture: estimate::Estimate,
}

/// the size, time and picture quality of the copy the fixes `ids` make,
/// from a few seconds encoded the way the fix will (estimate.rs). None when
/// the picture is copied, which costs no time and loses nothing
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

/// a listed whole rate within the 1000/1001 family of the file's rate
fn conform_target(v: &VideoFacts, preset: &Preset) -> Option<u32> {
    let actual = v.frame_rate.as_f64();
    preset
        .video
        .frame_rates
        .iter()
        .copied()
        .filter(|r| r.fract() == 0.0 && *r > 0.0)
        .find(|r| {
            let d = (r - actual).abs();
            d > 0.001 && d <= r * 0.0015
        })
        .map(|r| r as u32)
}

/// "a fraction of a second", "1.5 s" or "52 s"
fn fmt_short(seconds: f64) -> String {
    if seconds < 0.1 {
        "a fraction of a second".into()
    } else if seconds < 10.0 {
        format!("{seconds:.1} s")
    } else {
        format!("{seconds:.0} s")
    }
}

fn prefers(preset: &Preset, codec: &str) -> bool {
    preset.video.preferred_codecs.iter().any(|c| c == codec)
}

fn wants_pcm(preset: &Preset) -> bool {
    preset
        .audio
        .accepted_codecs
        .iter()
        .any(|c| c.starts_with("pcm_"))
}

fn target_rate(preset: &Preset) -> u32 {
    let rates = &preset.audio.sample_rates;
    if rates.is_empty() || rates.contains(&48000) {
        48000
    } else {
        rates[0]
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

fn fmt_rate(rate: (u32, u32)) -> String {
    let r = f64::from(rate.0) / f64::from(rate.1);
    let s = format!("{r:.3}");
    format!("{} fps", s.trim_end_matches('0').trim_end_matches('.'))
}

/// the broadcast rate closest to what the file averages
fn standard_rate(avg: f64) -> (u32, u32) {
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
fn hd(v: &VideoFacts) -> bool {
    v.height >= 720 || v.width >= 1280
}

fn untagged(v: &VideoFacts) -> bool {
    [&v.color_primaries, &v.color_transfer, &v.color_space]
        .iter()
        .all(|t| crate::types::is_untagged(t.as_deref()))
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

/// where the fixed copy goes. never an existing file: " - fixed",
/// " - fixed 2", and so on
pub fn output_path(src: &Path, report: &Report, preset: &Preset) -> PathBuf {
    output_path_for(src, report, preset, &Output::default())
}

/// the copy's name and place: the chosen folder or next to the original,
/// with the extension the chosen formats need
pub fn output_path_for(src: &Path, report: &Report, preset: &Preset, output: &Output) -> PathBuf {
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "film".into());
    // fixing a fixed copy again makes "x - fixed 2", not "x - fixed - fixed"
    let stem = base_stem(&stem).to_string();
    let ext = output_ext(src, report, preset, output);
    let dir = output
        .folder
        .as_deref()
        .unwrap_or(src.parent().unwrap_or(Path::new(".")));
    let mut n = 1;
    loop {
        let name = if n == 1 {
            format!("{stem} - fixed.{ext}")
        } else {
            format!("{stem} - fixed {n}.{ext}")
        };
        let candidate = dir.join(name);
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

/// where the copy the fixes `ids` make goes
pub fn copy_path(report: &Report, preset: &Preset, ids: &[FixId], output: &Output) -> PathBuf {
    if ids.contains(&FixId::Convert) {
        convert_path(&report.file.path, output)
    } else {
        output_path_for(&report.file.path, report, preset, output)
    }
}

/// where "Make a copy as" writes: "<name> - H.265.mp4" in the chosen folder
/// or next to the original, at a name not taken yet. mp4 for H.264 and
/// H.265 unless .mov was chosen, mov for ProRes and DNxHR, which mp4 can't
/// carry
pub fn convert_path(src: &Path, output: &Output) -> PathBuf {
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "film".into());
    let label = match output.video {
        VideoFormat::Auto => "copy",
        VideoFormat::ProresHq => "ProRes HQ",
        VideoFormat::Prores => "ProRes 422",
        VideoFormat::ProresLt => "ProRes LT",
        VideoFormat::DnxhrHq => "DNxHR HQ",
        VideoFormat::H264 => "H.264",
        VideoFormat::Hevc => "H.265",
    };
    let mp4 = output.video.fits_mp4() && output.file_type != FileType::Mov;
    let dir = output
        .folder
        .as_deref()
        .unwrap_or(src.parent().unwrap_or(Path::new(".")));
    free_path(&dir.join(format!(
        "{} - {label}.{}",
        base_stem(&stem),
        if mp4 { "mp4" } else { "mov" }
    )))
}

/// "Night - fixed 3" → "Night"
fn base_stem(stem: &str) -> &str {
    let Some(i) = stem.rfind(" - fixed") else {
        return stem;
    };
    let tail = &stem[i + " - fixed".len()..];
    let numbered = tail
        .strip_prefix(' ')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    if tail.is_empty() || numbered {
        &stem[..i]
    } else {
        stem
    }
}

/// `path`, or the next " 2", " 3" variant of it that doesn't exist yet
fn free_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (2..)
        .map(|n| path.with_file_name(format!("{stem} {n}{ext}")))
        .find(|p| !p.exists())
        .unwrap_or_else(|| path.to_path_buf())
}

/// mp4 only for a screener-style delivery that started as mp4; everything
/// else is mov, which takes PCM and ProRes as well as H.264
fn output_ext(src: &Path, report: &Report, preset: &Preset, output: &Output) -> &'static str {
    // mp4 can't carry ProRes, DNxHR or uncompressed sound in a way players
    // agree on, so those always go in a mov whatever was asked for
    // a chosen delivery codec fits whatever the original was, as long as a
    // fix re-encodes; apply_with falls back to mov when none does
    let picture_fits = output.video.fits_mp4()
        || (output.video == VideoFormat::Auto
            && report
                .file
                .video
                .as_ref()
                .is_none_or(|v| matches!(v.codec.as_str(), "h264" | "hevc")));
    let fits = picture_fits && output.sound != SoundFormat::Pcm;
    match output.file_type {
        FileType::Mov => return "mov",
        FileType::Mp4 => return if fits { "mp4" } else { "mov" },
        FileType::Auto => {}
    }
    let ext = src
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let screener = !prefers(preset, "prores") && !wants_pcm(preset);
    let source_mp4 = matches!(ext.as_str(), "mp4" | "m4v");
    let pcm_audio = checked_stream(report).is_some_and(|s| s.codec.starts_with("pcm_"));
    if screener && source_mp4 && !pcm_audio && fits {
        "mp4"
    } else {
        "mov"
    }
}

/// one planned audio chain: shape (layout, resample) then level
#[derive(Debug, Clone, Default)]
struct AudioPlan {
    shape: Vec<String>,
    gain_db: f64,
    /// linear sample-peak ceiling
    limit: Option<f64>,
    codec: Option<&'static str>,
    out_channels: u16,
    out_rate: u32,
    out_layout: Option<&'static str>,
}

impl AudioPlan {
    fn filters(&self) -> Option<String> {
        let mut f = self.shape.clone();
        f.extend(self.level());
        (!f.is_empty()).then(|| f.join(","))
    }

    /// gain and limiter only, for sound that's already been shaped
    fn level_filters(&self) -> Option<String> {
        let f = self.level();
        (!f.is_empty()).then(|| f.join(","))
    }

    fn level(&self) -> Vec<String> {
        let mut f = Vec::new();
        if self.gain_db.abs() >= 0.05 {
            f.push(format!("volume={:.2}dB", self.gain_db));
        }
        if let Some(limit) = self.limit {
            // level=0 stops alimiter normalising its output back up, and
            // latency=1 removes its lookahead delay so sync is kept
            f.push(format!(
                "alimiter=limit={limit:.5}:attack=5:release=50:level=0:latency=1"
            ));
        }
        f
    }
}

fn shape_audio(
    ids: &[FixId],
    stream: &AudioFacts,
    preset: &Preset,
    video: Option<&VideoFacts>,
    audio: Option<&AudioAnalysis>,
) -> AudioPlan {
    let hum_hz = audio.and_then(|a| a.hum.mains_hz);
    let mut plan = AudioPlan {
        out_channels: stream.channels,
        out_rate: stream.sample_rate,
        ..AudioPlan::default()
    };
    if ids.contains(&FixId::RemoveDc) {
        // 8 Hz is far below anything audible: 0.1 dB down at 20 Hz
        plan.shape.push("highpass=f=8:poles=2".into());
    }
    if ids.contains(&FixId::Dehum)
        && let Some(hz) = hum_hz
    {
        // first in the chain, on the sound as recorded. Q 30 is about 2 Hz
        // wide at 50, narrow enough to miss a bass line
        for h in 1..=DEHUM_HARMONICS {
            plan.shape
                .push(format!("bandreject=f={}:width_type=q:w={DEHUM_Q}", hz * h));
        }
    }
    // both on the original channels and timeline, before anything resamples,
    // speeds up or folds down the sound
    if let Some(a) = audio
        && let Some(st) = &a.channels.stereo
        && let Some(layout) = pan_layout(stream)
    {
        if ids.contains(&FixId::Balance)
            && let Some((quiet, gain)) = balance_gain(a)
        {
            let channels: Vec<String> = (0..usize::from(stream.channels))
                .map(|c| {
                    if c == quiet {
                        format!("c{c}={:.5}*c{c}", db_to_lin_unclamped(gain))
                    } else {
                        format!("c{c}=c{c}")
                    }
                })
                .collect();
            plan.shape
                .push(format!("pan={layout}|{}", channels.join("|")));
        }
        let tone = rules::centre_ranges(a);
        if ids.contains(&FixId::CentreOneSided) && !tone.is_empty() {
            // the stretches are on the file's clock (the pipeline put them
            // there), which is the clock the filter's t runs on too
            plan.shape.push(centre_stretches(
                &tone,
                (st.left, st.right),
                usize::from(stream.channels),
                layout,
            ));
        }
    }
    if ids.contains(&FixId::Conform)
        && let Some(v) = video
        && let Some(to) = conform_target(v, preset)
    {
        // play the samples faster by the same ratio as the picture, then
        // bring the rate back: a clean speed change, no time-stretching
        let ratio = f64::from(to) / v.frame_rate.as_f64();
        let rate = (f64::from(stream.sample_rate) * ratio).round();
        plan.shape.push(format!(
            "asetrate={rate:.0},aresample={}",
            stream.sample_rate
        ));
    }
    if ids.contains(&FixId::SampleRate) {
        // the soxr resampler isn't in every build, swr at high precision is
        plan.out_rate = target_rate(preset);
        plan.shape.push(format!(
            "aresample={}:resampler=swr:filter_size=64:phase_shift=10:cutoff=0.97",
            plan.out_rate
        ));
    }
    // the front pair only: a 5.1 film keeps its centre, LFE and surrounds
    let front = audio
        .and_then(|a| a.channels.stereo.as_ref())
        .map(|st| (st.left, st.right))
        .zip(pan_layout(stream));
    if let Some(((left, right), layout)) = front {
        // a sound moved from one speaker to two at -3 dB each is as loud
        // as it was, so filling a side doesn't change the loudness
        let rewrite: Option<[(usize, String); 2]> = if ids.contains(&FixId::FillRight) {
            Some([
                (left, format!("{HALF_POWER:.5}*c{left}")),
                (right, format!("{HALF_POWER:.5}*c{left}")),
            ])
        } else if ids.contains(&FixId::FillLeft) {
            Some([
                (left, format!("{HALF_POWER:.5}*c{right}")),
                (right, format!("{HALF_POWER:.5}*c{right}")),
            ])
        } else if ids.contains(&FixId::FlipPolarity) {
            Some([(left, format!("c{left}")), (right, format!("-1*c{right}"))])
        } else {
            None
        };
        if let Some(rewrite) = rewrite {
            let channels: Vec<String> = (0..usize::from(stream.channels))
                .map(|c| match rewrite.iter().find(|(i, _)| *i == c) {
                    Some((_, expr)) => format!("c{c}={expr}"),
                    None => format!("c{c}=c{c}"),
                })
                .collect();
            plan.shape
                .push(format!("pan={layout}|{}", channels.join("|")));
            if stream.channels == 2 {
                plan.out_layout = Some("stereo");
            }
        }
    }
    if ids.contains(&FixId::Upmix) {
        plan.shape.push(format!(
            "pan=stereo|c0={HALF_POWER:.5}*c0|c1={HALF_POWER:.5}*c0"
        ));
        plan.out_channels = 2;
        plan.out_layout = Some("stereo");
    } else if ids.contains(&FixId::Downmix) {
        // ITU-R BS.775 fold-down: centre and surrounds at -3 dB, no LFE
        plan.shape
            .push("pan=stereo|c0=c0+0.707*c2+0.707*c4|c1=c1+0.707*c2+0.707*c5".into());
        plan.out_channels = 2;
        plan.out_layout = Some("stereo");
    } else if ids.contains(&FixId::ChannelLayout) {
        let tag = if stream.channels == 6 {
            "5.1"
        } else {
            "stereo"
        };
        plan.shape.push(format!("aformat=channel_layouts={tag}"));
        plan.out_layout = Some(if stream.channels == 6 {
            "5.1"
        } else {
            "stereo"
        });
    }
    plan
}

/// the layout name pan needs to write the stream's channels back as they were
fn pan_layout(stream: &AudioFacts) -> Option<&str> {
    match (stream.layout.as_deref(), stream.channels) {
        (Some(l), _) => Some(l),
        (None, 2) => Some("stereo"),
        (None, 6) => Some("5.1"),
        _ => None,
    }
}

/// seconds the centring takes to fade in and out at each end of a stretch
const CENTRE_RAMP: f64 = 0.2;
/// gain samples for the centring fade: 256 is about 5 ms at 48 kHz, fine
/// enough that the steps can't be heard
const CENTRE_STEP_SAMPLES: u32 = 256;
/// and back to big frames after the fade, or everything downstream pays
/// its per-frame cost sixteen times over
const REGROUP_SAMPLES: u32 = 4096;

/// within the stretches, left and right both become (L + R) at −3 dB, the
/// pan law that keeps a centred sound as loud as it was on one side. no
/// widening or delay: the same sound on both speakers. built as the
/// original plus a gain-ramped difference, since per-sample expressions
/// (aeval) run at a fraction of real time on a feature
fn centre_stretches(
    stretches: &[TimeRange],
    (left, right): (usize, usize),
    channels: usize,
    layout: &str,
) -> String {
    let terms: Vec<String> = stretches
        .iter()
        .map(|r| {
            let from = r.start - CENTRE_RAMP / 2.0;
            let to = r.end + CENTRE_RAMP / 2.0;
            format!("clip((t-{from:.3})/{CENTRE_RAMP},0,1)*clip(({to:.3}-t)/{CENTRE_RAMP},0,1)")
        })
        .collect();
    let (half, rest) = (
        std::f64::consts::FRAC_1_SQRT_2,
        1.0 - std::f64::consts::FRAC_1_SQRT_2,
    );
    let merged: Vec<String> = (0..channels)
        .map(|c| {
            if c == left {
                format!("c{c}=c{c}+c{channels}")
            } else if c == right {
                format!("c{c}=c{c}+c{}", channels + 1)
            } else {
                format!("c{c}=c{c}")
            }
        })
        .collect();
    format!(
        "asplit=2[pf_orig][pf_diff];\
         [pf_diff]pan=stereo|c0={half:.5}*c{right}-{rest:.5}*c{left}|c1={half:.5}*c{left}-{rest:.5}*c{right},\
         asetnsamples=n={CENTRE_STEP_SAMPLES}:p=0,\
         volume=volume='min(1,{})':eval=frame,\
         asetnsamples=n={REGROUP_SAMPLES}:p=0[pf_ramp];\
         [pf_orig][pf_ramp]amerge=inputs=2,pan={layout}|{}",
        terms.join("+"),
        merged.join("|")
    )
}

fn audio_codec(ids: &[FixId], stream: &AudioFacts, mp4: bool, output: &Output) -> &'static str {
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
        // compressed audio we have to re-encode: back to the same family
        "aac" => "aac",
        _ => "pcm_s24le",
    }
}

/// what the checked sound becomes when fixes rewrite it
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SoundWrite {
    /// ffmpeg's encoder name: "aac", "pcm_s24le" and so on
    pub codec: &'static str,
    /// the data rate, for compressed sound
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
    let channels = if ids
        .iter()
        .any(|i| matches!(i, FixId::Downmix | FixId::Upmix))
    {
        2
    } else {
        stream.channels
    };
    Some(SoundWrite {
        codec,
        bit_rate: (codec == "aac").then(|| aac_rate(channels)),
    })
}

/// what a sound stream no fix touches becomes in the copy: None when it's
/// copied as it is, otherwise the lossless or near-lossless codec the file
/// type can carry. the same choice encode() makes
fn carried_codec(a: &AudioFacts, mp4: bool) -> Option<&'static str> {
    let pcm = a.codec.starts_with("pcm_");
    if COPYABLE_AUDIO.contains(&a.codec.as_str()) || (!mp4 && pcm) {
        None
    } else if mp4 {
        Some("aac")
    } else {
        Some("pcm_s24le")
    }
}

/// writes the fixed copy to `out`, checks it, and returns the new report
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

/// whether the copy can be the mp4 `out` asks for: a mov path to use
/// instead when it can't, and whether it's an mp4 after all
fn container(report: &Report, ids: &[FixId], out: &Path) -> (Option<PathBuf>, bool) {
    let reencodes = ids.iter().any(|i| i.reencodes_video());
    let copied_fits = report
        .file
        .video
        .as_ref()
        .is_none_or(|v| matches!(v.codec.as_str(), "h264" | "hevc"));
    let asked_mp4 = out
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
    // a ProRes picture copied as it is can't go in an mp4, and neither can
    // the ProRes or PCM a codec fix was chosen to write
    let needs_mov = ids.contains(&FixId::Prores) || ids.contains(&FixId::AudioPcm);
    let fallback = (asked_mp4 && ((!reencodes && !copied_fits) || needs_mov))
        .then(|| out.with_extension("mov"));
    let mp4 = asked_mp4 && fallback.is_none();
    (fallback, mp4)
}

/// apply, writing re-encoded picture and sound the way `output` asks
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
    // before anything is written there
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
    let cut = ids
        .contains(&FixId::TrimLeader)
        .then(|| leader_cut(report))
        .flatten();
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
            // the graphics card again only if it won the trial for the original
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

/// the stretch of the original the copy keeps, in its seconds
fn kept_range(report: &Report, ids: &[FixId]) -> (f64, f64) {
    let content = content_length(report);
    match ids
        .contains(&FixId::TrimLeader)
        .then(|| leader_cut(report))
        .flatten()
    {
        Some(c) => (c.start, c.end.unwrap_or(content).min(content)),
        None => (0.0, content),
    }
}

/// the picture `plan` re-encodes, as estimate.rs takes it. None when the
/// picture is copied
fn picture_job<'a>(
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

/// the graphics card to encode on, when estimate.rs found one as good and
/// clearly faster: from the fix sheet's estimate if it made one, otherwise
/// tried here when the encode is long enough for a trial to pay. a trial
/// that goes wrong leaves the encode on the processor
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
    if let Some(e) = estimate::known(&job) {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Measure,
    Encode,
    Recheck,
}

/// the fix's time left: the step underway at its own pace, plus a guess for
/// each step still to come from what's been timed so far
struct Clock<'a> {
    meter: Meter<'a>,
    /// the original's check, standing in for checking the fixed copy
    recheck: Option<f64>,
    /// a stream copy writes about as fast as a measuring pass reads, since
    /// both get through all the sound and pass the picture by
    copies_video: bool,
    now: Mutex<Current>,
}

struct Current {
    step: Step,
    rate: Rate,
    began: f64,
    /// measuring passes expected after this one
    rounds_after: usize,
    /// how long the last measuring pass took
    round: Option<f64>,
}

impl<'a> Clock<'a> {
    fn new(out: &'a (dyn Fn(Progress) + Sync), recheck: Option<f64>, copies_video: bool) -> Self {
        Self {
            meter: Meter::new(out),
            recheck,
            copies_video,
            now: Mutex::new(Current {
                step: Step::Measure,
                rate: Rate::default(),
                began: 0.0,
                rounds_after: 0,
                round: None,
            }),
        }
    }

    fn start(&self, step: Step, rounds_after: usize) {
        let now = self.meter.elapsed();
        let Ok(mut c) = self.now.lock() else { return };
        if c.step == Step::Measure && c.rate.fraction() > 0.0 {
            c.round = Some(now - c.began);
        }
        c.step = step;
        c.rate = Rate::default();
        c.began = now;
        c.rounds_after = rounds_after;
    }

    fn measuring(&self, f: f64) {
        let now = self.meter.elapsed();
        let Ok(mut c) = self.now.lock() else { return };
        c.rate.push(now, f);
        let round = c.round.or_else(|| c.rate.total());
        let encode = round.filter(|_| self.copies_video);
        let eta = c
            .rate
            .left()
            .and_then(|left| Some(left + c.rounds_after as f64 * round? + encode? + self.recheck?));
        drop(c);
        self.meter.send(Stage::Measure, 0.1 * f, eta);
    }

    /// trying the graphics card, which reports no progress of its own
    fn trying(&self) {
        self.meter.send(Stage::Trial, 0.0, None);
    }

    fn encoding(&self, f: f64) {
        let now = self.meter.elapsed();
        let Ok(mut c) = self.now.lock() else { return };
        c.rate.push(now, f);
        let eta = c.rate.left().zip(self.recheck).map(|(a, b)| a + b);
        drop(c);
        self.meter.send(Stage::Fix, 0.1 + 0.5 * f, eta);
    }

    fn rechecking(&self, p: Progress) {
        let now = self.meter.elapsed();
        let began = self.now.lock().map_or(now, |c| c.began);
        let eta = p
            .eta
            .or_else(|| self.recheck.map(|r| (r - (now - began)).max(0.0)));
        self.meter.send(Stage::Recheck, 0.6 + 0.4 * p.fraction, eta);
    }
}

/// a re-check that only reads the sound takes roughly this share of a full
/// check (measured 5% on a 1080p film, 11% on 5.1 under a small picture);
/// it's only the first guess, the re-check's own pace takes over
const SOUND_RECHECK_SHARE: f64 = 0.1;

/// measuring rounds for the full chain once a limiter is involved
const MEASURE_ROUNDS: usize = 4;
/// close enough to the target that another round isn't worth it
const LOUDNESS_SETTLED_LU: f64 = 0.2;

/// picks gain and limiter by measuring. the first pass meters the shaped
/// sound as is; if peaks need limiting, the whole chain is metered again,
/// because limiting loud transients lowers the loudness and the gain has to
/// make up for it. every round is an audio-only decode, much cheaper than
/// writing the file
#[allow(clippy::too_many_arguments)]
fn set_level(
    tools: &Tools,
    report: &Report,
    stream: &AudioFacts,
    plan: &mut AudioPlan,
    ids: &[FixId],
    preset: &Preset,
    out: &Path,
    clock: &Clock,
    cancel: &AtomicBool,
) -> Result<()> {
    let src = report.file.path.as_path();
    // a lossy copy aims lower, so the peaks AAC rebuilds still land under
    let margin = if plan.codec == Some("aac") {
        LOSSY_OVERSHOOT_DB
    } else {
        0.0
    };
    let max_tp = preset.audio.max_true_peak_dbtp.unwrap_or(DEFAULT_TRUE_PEAK) - margin;
    let holds = ids.contains(&FixId::Balance) || ids.contains(&FixId::Downmix);
    let target = if ids.contains(&FixId::Loudness) {
        preset.audio.target_lufs
    } else if holds && keeps_loudness(report, preset) {
        report
            .audio
            .as_ref()
            .and_then(|a| a.loudness.integrated_lufs)
    } else {
        None
    };
    let measuring = |f: f64| clock.measuring(f);

    // the film is read at most once for measuring: the first pass that
    // has to decode it keeps the shaped sound in a raw file beside the
    // output, and every later pass reads that instead
    let film = Sound::Film(src, stream.audio_index);
    let mut shaped: Option<TempFile> = None;
    // `meter` false when the numbers are known already and only the kept
    // sound is wanted
    let keep = |shaped: &mut Option<TempFile>, plan: &AudioPlan, meter: bool| -> Result<Measured> {
        let t = TempFile::at(shaped_path(out));
        // the shape filters only: gain and limiter change from pass to pass
        let bare = AudioPlan {
            gain_db: 0.0,
            limit: None,
            ..plan.clone()
        };
        clock.start(Step::Measure, 0);
        let m = measure(
            tools,
            &film,
            stream,
            &bare,
            Some(&t.0),
            meter,
            &measuring,
            cancel,
        )?;
        *shaped = Some(t);
        Ok(m)
    };

    // with nothing reshaping the sound, the check already measured exactly
    // what a first pass would
    let checked = report
        .audio
        .as_ref()
        .filter(|a| a.audio_index == stream.audio_index && plan.shape.is_empty())
        .map(|a| Measured {
            integrated: a.loudness.integrated_lufs,
            true_peak: a.loudness.true_peak_dbtp,
        });
    let first = match checked {
        Some(m) => m,
        None => keep(&mut shaped, plan, true)?,
    };
    if let (Some(target), Some(integrated)) = (target, first.integrated) {
        plan.gain_db = target - integrated;
    }
    if first.true_peak + plan.gain_db <= max_tp - PEAK_SAFETY_DB {
        return Ok(());
    }
    if shaped.is_none() {
        keep(&mut shaped, plan, false)?;
    }
    let Some(shaped) = shaped else {
        return Ok(());
    };
    let decoded = Sound::Shaped(&shaped.0);
    let mut ceiling = max_tp - LIMITER_HEADROOM_DB;
    plan.limit = Some(db_to_lin(ceiling));
    for round in 1..=MEASURE_ROUNDS {
        // most settle on the second limited pass
        clock.start(Step::Measure, usize::from(round < 2));
        let m = measure(
            tools, &decoded, stream, plan, None, true, &measuring, cancel,
        )?;
        let mut settled = true;
        if let (Some(target), Some(integrated)) = (target, m.integrated) {
            let short = target - integrated;
            if short.abs() > LOUDNESS_SETTLED_LU {
                plan.gain_db += short;
                settled = false;
            }
        }
        if m.true_peak > max_tp - 0.1 {
            ceiling -= m.true_peak - (max_tp - 0.1) + 0.2;
            plan.limit = Some(db_to_lin(ceiling));
            settled = false;
        }
        if settled {
            break;
        }
    }
    Ok(())
}

/// how a finding carried over from the original starts
const CARRIED: &str = "In the original export: ";

/// the findings a fixed copy carries over from its original. judging the
/// copy's own measurements again can't bring them back, so a front end that
/// re-judges a remembered copy keeps these and hands them to restore_carried
pub fn carried_findings(report: &Report) -> Vec<Finding> {
    report
        .findings
        .iter()
        .filter(|f| f.detail.starts_with(CARRIED))
        .cloned()
        .collect()
}

/// puts carried findings back into a report judged afresh
pub fn restore_carried(report: &mut Report, carried: &[Finding]) {
    let mut added = false;
    for f in carried {
        if !report
            .findings
            .iter()
            .any(|g| g.check == f.check && g.title == f.title)
        {
            report.findings.push(f.clone());
            added = true;
        }
    }
    if added {
        crate::rules::sort(&mut report.findings);
        report.verdict = crate::types::Verdict::from_findings(&report.findings);
    }
}

/// re-encoding a starved export into ProRes or PCM makes the bitrate look
/// healthy, but the blocks and swirl are baked in. the fixed report keeps
/// the original's bitrate findings so it doesn't claim a clean bill
fn carry_over_lost_quality(before: &Report, after: &mut Report, ids: &[FixId]) {
    let video_redone = ids.iter().any(|i| i.reencodes_video());
    let audio_redone = ids.iter().any(|i| i.touches_audio());
    if !video_redone && !audio_redone {
        return;
    }
    let mut carried = false;
    // a starved picture stays starved inside a re-encode, and so does
    // squeezed sound inside PCM
    for f in before.findings.iter().filter(|f| {
        (f.check == CheckId::Bitrate && video_redone)
            || (f.check == CheckId::AudioBitrate && audio_redone)
    }) {
        let still_there = after
            .findings
            .iter()
            .any(|g| g.check == f.check && g.title == f.title);
        if still_there {
            continue;
        }
        let mut f = f.clone();
        f.detail = format!(
            "{CARRIED}{} Converting it doesn't bring the lost detail back.",
            f.detail
        );
        after.findings.push(f);
        carried = true;
    }
    if carried {
        crate::rules::sort(&mut after.findings);
        after.verdict = crate::types::Verdict::from_findings(&after.findings);
    }
}

fn db_to_lin_unclamped(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

fn db_to_lin(db: f64) -> f64 {
    10f64.powf(db / 20.0).clamp(0.0625, 1.0)
}

fn lin_to_db(lin: f64) -> f64 {
    20.0 * lin.max(1e-9).log10()
}

/// how much film the check actually found: what it decoded, not what the
/// container claims, so a film that was already cut short can still be fixed
fn content_length(report: &Report) -> f64 {
    let sound = report.audio.as_ref().map(|a| a.duration);
    let picture = report.picture.as_ref().and_then(|p| p.last_frame);
    match (sound, picture) {
        (None, None) => report.file.duration,
        (a, b) => a.unwrap_or(0.0).max(b.unwrap_or(0.0)),
    }
}

/// the part of the film to keep when a leader is cut off, start and end in
/// the original's seconds (start 0 when only the tail goes), and whether a
/// second of black is kept at each end
struct LeaderCut {
    start: f64,
    end: Option<f64>,
    black_before: bool,
    black_after: bool,
}

fn leader_cut(report: &Report) -> Option<LeaderCut> {
    let fps = report.file.video.as_ref().map(|v| v.frame_rate);
    let l = rules::Leader::find(
        &report.file,
        report.audio.as_ref(),
        report.picture.as_ref(),
        fps,
    )?;
    let start = l.film_start();
    let end = l.film_end();
    (start.is_some() || end.is_some()).then(|| LeaderCut {
        start: start.unwrap_or(0.0).max(0.0),
        end,
        black_before: l.black_after_head(),
        black_after: l.black_before_tail(),
    })
}

/// how much faster a conform plays the film, when one was chosen
fn conform_ratio(ids: &[FixId], report: &Report, preset: &Preset) -> Option<f64> {
    let v = report.file.video.as_ref()?;
    let to = conform_target(v, preset).filter(|_| ids.contains(&FixId::Conform))?;
    Some(f64::from(to) / v.frame_rate.as_f64())
}

/// a name for this run alone: two fixes of the same film at once (two
/// windows, or the app and the command line) must not write into one file
fn run_tag() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    format!(
        "{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

/// partial copies and kept sound left beside the output by a run that
/// died before it could clean up (a crash, a killed process, the power):
/// hidden, and up to several GB each. a name carries its run's process id,
/// so one whose process is gone is safe to remove. only linux can tell
/// which processes are alive without another dependency, so elsewhere
/// nothing is removed
fn sweep_stale_partials(dir: &Path) {
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if let Some(pid) = name.to_str().and_then(partial_owner)
            && !process_alive(pid)
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// the process id in a partial or kept-sound name: ".<name>.<pid>-<n>.
/// partial.<ext>" or ".<stem>.<pid>-<n>.sound.partial.f32"
fn partial_owner(name: &str) -> Option<u32> {
    let rest = name.strip_prefix('.')?;
    let (before, _) = rest.rsplit_once(".partial.")?;
    let before = before.strip_suffix(".sound").unwrap_or(before);
    let (_, tag) = before.rsplit_once('.')?;
    let (pid, n) = tag.split_once('-')?;
    n.parse::<u64>().ok()?;
    pid.parse().ok()
}

fn process_alive(pid: u32) -> bool {
    if cfg!(target_os = "linux") {
        Path::new("/proc").join(pid.to_string()).exists()
    } else {
        true
    }
}

fn partial_path(out: &Path) -> PathBuf {
    let name = out
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "fixed".into());
    let ext = out
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_else(|| "mov".into());
    // keep the real extension last so ffmpeg picks the right muxer
    out.with_file_name(format!(".{name}.{}.partial.{ext}", run_tag()))
}

/// moves the finished copy to `out`, or the next free " 2", " 3" name,
/// never replacing a file: a hard link fails when the name is taken, where
/// a rename would quietly overwrite. drives that can't link (FAT, exFAT)
/// get a check and a rename instead
fn move_into_place(partial: &Path, out: &Path) -> std::io::Result<PathBuf> {
    let mut target = free_path(out);
    for _ in 0..1000 {
        match std::fs::hard_link(partial, &target) {
            Ok(()) => {
                let _ = std::fs::remove_file(partial);
                return Ok(target);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                target = free_path(&target);
            }
            Err(_) => {
                let target = free_path(&target);
                std::fs::rename(partial, &target)?;
                return Ok(target);
            }
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "no free name for the fixed copy",
    ))
}

struct Measured {
    integrated: Option<f64>,
    true_peak: f64,
}

/// where a measuring pass gets its sound
enum Sound<'a> {
    /// the film itself, through the shape filters: a read of the whole file
    Film(&'a Path, usize),
    /// the shaped sound a pass already kept, raw f32 at the plan's rate and
    /// channels: only gain and limiter are left to apply
    Shaped(&'a Path),
}

/// beside the output, never in the temp folder: two hours of 5.1 is 8 GB,
/// and on many systems /tmp is memory
fn shaped_path(out: &Path) -> PathBuf {
    let stem = out
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "film".into());
    out.with_file_name(format!(".{stem}.{}.sound.partial.f32", run_tag()))
}

/// decodes the sound through the planned filters and meters it, so the
/// gain we pick is measured on what will actually be written. with `keep`,
/// the decoded samples are also written there. without `meter`, nothing is
/// metered (the numbers are known already) and the result says nothing
#[allow(clippy::too_many_arguments)]
fn measure(
    tools: &Tools,
    from: &Sound<'_>,
    stream: &AudioFacts,
    plan: &AudioPlan,
    keep: Option<&Path>,
    meter: bool,
    progress: &dyn Fn(f64),
    cancel: &AtomicBool,
) -> Result<Measured> {
    let channels = usize::from(plan.out_channels.max(1));
    let rate = plan.out_rate.max(1);
    // made before ffmpeg starts, so a folder that has gone fails cleanly
    let mut kept = match keep {
        Some(p) => Some(BufWriter::new(
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(p)
                .map_err(explain_io)?,
        )),
        None => None,
    };
    let mut cmd = tools::command(&tools.ffmpeg);
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error"]);
    let filters = match from {
        Sound::Film(src, index) => {
            cmd.arg("-i")
                .arg(tools::media_path(src))
                .arg("-map")
                .arg(format!("0:a:{index}"))
                .arg("-vn");
            plan.filters()
        }
        Sound::Shaped(raw) => {
            cmd.args(["-f", "f32le", "-ar"])
                .arg(rate.to_string())
                .arg("-ac")
                .arg(channels.to_string())
                .arg("-i")
                .arg(tools::media_path(raw));
            plan.level_filters()
        }
    };
    if let Some(f) = filters {
        cmd.arg("-af").arg(f);
    }
    cmd.args([
        "-ac",
        &channels.to_string(),
        "-f",
        "f32le",
        "-c:a",
        "pcm_f32le",
        "pipe:1",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let stderr = child.stderr.take();
    let drain = thread::spawn(move || stderr.map(tools::read_lossy).unwrap_or_default());

    let layout = plan.out_layout.or(stream.layout.as_deref());
    let roles: Vec<ChannelRole> = layout::channel_roles(layout, plan.out_channels);
    let mut meter = meter.then(|| LoudnessMeter::for_level(&roles, rate));
    let expected = stream.duration.unwrap_or(0.0) * f64::from(rate);
    let mut read = || -> Result<()> {
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| Error::Fix("no audio pipe".into()))?;
        let mut bytes = vec![0u8; 4096 * channels * 4];
        let mut samples = vec![0f32; 4096 * channels];
        let mut carry = 0usize;
        let mut frames_done = 0u64;
        let mut reported = 0.0;
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(Error::Cancelled);
            }
            let n = stdout.read(&mut bytes[carry..])?;
            if n == 0 {
                break;
            }
            if let Some(w) = kept.as_mut() {
                w.write_all(&bytes[carry..carry + n]).map_err(explain_io)?;
            }
            let have = carry + n;
            let frame_bytes = channels * 4;
            let whole = have / frame_bytes * frame_bytes;
            let count = whole / 4;
            if let Some(m) = meter.as_mut() {
                for (i, s) in samples.iter_mut().take(count).enumerate() {
                    let b = &bytes[i * 4..i * 4 + 4];
                    *s = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                }
                m.feed(Arc::from(&samples[..count]));
            }
            frames_done += (count / channels) as u64;
            if expected > 0.0 {
                // pipe reads come thousands of times a second
                let f = (frames_done as f64 / expected).min(1.0);
                if f - reported >= 0.002 {
                    reported = f;
                    progress(f);
                }
            }
            bytes.copy_within(whole..have, 0);
            carry = have - whole;
        }
        if let Some(w) = kept.as_mut() {
            w.flush().map_err(explain_io)?;
        }
        Ok(())
    };
    let result = read();
    if result.is_err() {
        // stopped early: ffmpeg is still going, and must not be left behind
        let _ = child.kill();
    }
    let status = child.wait()?;
    let err = drain.join().unwrap_or_default();
    result?;
    if !status.success() {
        return Err(Error::ToolFailed {
            tool: "ffmpeg",
            status: status.to_string(),
            stderr: err.trim().to_string(),
        });
    }
    let l = meter.map(LoudnessMeter::finish);
    Ok(Measured {
        integrated: l.as_ref().and_then(|l| l.integrated_lufs),
        true_peak: l.map_or(f64::NEG_INFINITY, |l| l.true_peak_dbtp),
    })
}

/// a write failure in words a filmmaker can act on: FAT32 drives, which
/// many USB sticks are, can't hold a file over 4 GB
fn explain_io(e: std::io::Error) -> Error {
    if e.kind() == std::io::ErrorKind::FileTooLarge
        || (cfg!(unix) && e.raw_os_error() == Some(EFBIG))
    {
        return Error::Fix(TOO_LARGE.into());
    }
    if e.kind() == std::io::ErrorKind::StorageFull {
        return Error::Fix(
            "the drive filled up while the copy was being written. Free some space, or choose a fixed-copies folder on another drive in Settings".into(),
        );
    }
    e.into()
}

const TOO_LARGE: &str = "the drive the copy goes to can't hold files this big (it's probably formatted FAT32, which stops at 4 GB). Choose a fixed-copies folder on another drive in Settings";
/// "File too large" on linux and macOS alike
const EFBIG: i32 = 27;

/// the format a re-encode writes: what a codec fix asked for, else the
/// chosen format, else what the destination prefers
fn picture_format(ids: &[FixId], preset: &Preset, mp4: bool, output: &Output) -> VideoFormat {
    let format = if ids.contains(&FixId::H264) {
        delivery_format(preset, output)
    } else if ids.contains(&FixId::Prores) {
        prores_flavour(output)
    } else if output.video != VideoFormat::Auto {
        output.video
    } else if mp4 || !prefers(preset, "prores") {
        VideoFormat::H264
    } else {
        VideoFormat::ProresHq
    };
    if mp4 && !format.fits_mp4() {
        VideoFormat::H264
    } else {
        format
    }
}

/// a picture with more than 8 bits a channel: ProRes always, and anything
/// ffmpeg names with its depth (yuv420p10le, p010le, gbrp12le)
fn deep(v: &VideoFacts) -> bool {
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

/// the processor's encoder settings. H.265 from a deeper master stays
/// 10-bit (Main 10, which HEVC players all decode): at 8 bits a 10-bit
/// render's smooth gradients banded, CAMBI 9.4 against 4.5, where VMAF
/// scored both alike, and the copy came out 6% bigger. H.264 stays 8-bit,
/// as most players can't decode its 10-bit profile
fn encoder_args(format: VideoFormat, output: &Output, deep: bool) -> Vec<String> {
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
        // for HQ, prores_aw is under half the time of prores_ks and a touch
        // closer to the source (SSIM 0.9986 against 0.9982 on Sintel). at
        // 422 and LT it undershoots the data rate well below prores_ks, so
        // those stay with prores_ks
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
    /// the processor's encoder settings. None means stream copy
    pub(crate) encode: Option<Vec<String>>,
    /// what a re-encode writes
    pub(crate) format: VideoFormat,
    pub(crate) quality: Quality,
    /// the original has more than 8 bits a channel
    pub(crate) deep: bool,
    /// the graphics card that encodes instead, once estimate.rs has found
    /// one that's faster and looks as good
    pub(crate) hardware: Option<Hardware>,
    pub(crate) filters: Vec<String>,
    pub(crate) rate: Option<(u32, u32)>,
    tag_bt709: bool,
    codec: String,
}

impl VideoPlan {
    /// a plain re-encode with no filters, for tests elsewhere in the crate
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

    /// written as 10-bit H.265
    fn ten_bit(&self) -> bool {
        self.deep && self.format == VideoFormat::Hevc
    }

    /// the same plan, encoded on `hw`
    pub(crate) fn on(&self, hw: Hardware) -> Self {
        Self {
            hardware: Some(hw),
            ..self.clone()
        }
    }

    /// options before the inputs: the card the frames are uploaded to
    pub(crate) fn device_args(&self) -> Vec<String> {
        match (&self.hardware, &self.encode) {
            (Some(h), Some(_)) => h.device_args(),
            _ => Vec::new(),
        }
    }

    /// encoder, filters and frame rate for a re-encode, None for a copy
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

    /// the container's colour tags, when the plan writes them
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

/// crop the bars, then cover the cinema frame and trim the overhang, or fit
/// inside it and pad. the crop is in fractions so it holds after square
/// pixels or turning upright
fn cinema_filters(fit: &rules::CinemaFit) -> Vec<String> {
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

fn video_plan(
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
        // every frame kept, each shown for 1/to of a second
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

#[allow(clippy::too_many_arguments)]
fn encode(
    tools: &Tools,
    report: &Report,
    stream: Option<&AudioFacts>,
    audio: Option<&AudioPlan>,
    video: Option<&VideoPlan>,
    picture_from: Option<&Path>,
    trim: Option<(f64, Option<f64>)>,
    partial: &Path,
    mp4: bool,
    faststart: bool,
    conform: Option<f64>,
    progress: &dyn Fn(f64),
    cancel: &AtomicBool,
) -> Result<()> {
    let mut cmd = tools::command(&tools.ffmpeg);
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostats",
        "-progress",
        "pipe:2",
        "-y",
    ]);
    if let Some(v) = video.filter(|_| picture_from.is_none()) {
        cmd.args(v.device_args());
    }
    cmd.arg("-i").arg(tools::media_path(&report.file.path));
    if let Some(p) = picture_from {
        cmd.arg("-i").arg(tools::media_path(p));
    }
    cmd.args(["-map_metadata", "0"]);

    if let Some(v) = video {
        // a picture an earlier pass already re-encoded is copied from there
        if picture_from.is_some() {
            cmd.args(["-map", "1:V:0", "-c:v", "copy"]);
        } else {
            cmd.args(["-map", "0:V:0"]);
        }
        match v.encode_args() {
            _ if picture_from.is_some() => {}
            Some(args) => {
                cmd.args(args);
            }
            None => {
                cmd.args(["-c:v", "copy"]);
                if v.tag_bt709 {
                    // the container tag covers mov players, the bitstream
                    // tag covers everything that reads the h.264/hevc header
                    match v.codec.as_str() {
                        "h264" => {
                            cmd.args(["-bsf:v", "h264_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1"]);
                        }
                        "hevc" => {
                            cmd.args(["-bsf:v", "hevc_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1"]);
                        }
                        _ => {}
                    }
                }
            }
        }
        cmd.args(v.colour_args());
    }

    // every audio stream comes along; only the checked one is processed.
    // what mov and mp4 can't carry as is gets a lossless re-encode, and a
    // conform speeds every one of them up with the picture, or the other
    // tracks would drift out of sync by seconds
    let lossless = |cmd: &mut Command, a: &AudioFacts| {
        let n = a.audio_index;
        if mp4 {
            aac_args(cmd, n, a.channels);
        } else {
            cmd.arg(format!("-c:a:{n}")).arg("pcm_s24le");
        }
    };
    if !report.file.audio.is_empty() {
        cmd.args(["-map", "0:a", "-c:a", "copy"]);
        for a in &report.file.audio {
            if stream.is_some_and(|s| s.audio_index == a.audio_index) && audio.is_some() {
                continue;
            }
            let n = a.audio_index;
            if let Some(ratio) = conform {
                let rate = (f64::from(a.sample_rate) * ratio).round();
                cmd.arg(format!("-filter:a:{n}"))
                    .arg(format!("asetrate={rate:.0},aresample={}", a.sample_rate));
                lossless(&mut cmd, a);
                continue;
            }
            // pcm goes into mov as is; in mp4 most players won't play it
            if carried_codec(a, mp4).is_some() {
                lossless(&mut cmd, a);
            }
        }
    }
    if let (Some(stream), Some(plan)) = (stream, audio) {
        let n = stream.audio_index;
        let codec = plan.codec.unwrap_or("pcm_s24le");
        if codec == "aac" {
            aac_args(&mut cmd, n, plan.out_channels);
        } else {
            cmd.arg(format!("-c:a:{n}")).arg(codec);
        }
        if let Some(f) = plan.filters() {
            cmd.arg(format!("-filter:a:{n}")).arg(f);
        }
        if let Some(layout) = plan.out_layout {
            cmd.arg(format!("-ch_layout:a:{n}")).arg(layout);
        }
    }
    // as output options, so the filters still see the film's own clock
    // (the centring stretches are timed on it) and only the writing skips
    if let Some((start, length)) = trim {
        cmd.arg("-ss").arg(format!("{start:.3}"));
        if let Some(length) = length {
            cmd.arg("-t").arg(format!("{length:.3}"));
        }
    }
    // putting the index first means reading the written file back and
    // rewriting it, so only where a link could play it
    if faststart {
        cmd.args(["-movflags", "+faststart"]);
    }
    if mp4 {
        cmd.args(["-f", "mp4"]);
    } else {
        cmd.args(["-f", "mov"]);
    }
    cmd.arg(tools::media_path(partial))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn()?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| Error::Fix("no progress pipe".into()))?;
    // lines come off a thread, so cancel works even while ffmpeg is silent
    // (moving the index to the front rewrites the whole file without a word)
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let reader = thread::spawn(move || {
        for line in tools::lossy_lines(stderr) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let duration = report.file.duration.max(0.001);
    let mut errors = Vec::new();
    loop {
        match rx.recv_timeout(std::time::Duration::from_millis(200)) {
            Ok(line) => {
                if let Some(us) = line.strip_prefix("out_time_us=") {
                    if let Ok(us) = us.trim().parse::<f64>() {
                        progress((us / 1e6 / duration).clamp(0.0, 1.0));
                    }
                } else if !line.contains('=') || line.starts_with('[') {
                    errors.push(line);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err(Error::Cancelled);
        }
    }
    let status = child.wait()?;
    let _ = reader.join();
    let said = errors.join("\n");
    if said.contains("File too large") {
        return Err(Error::Fix(TOO_LARGE.into()));
    }
    if !status.success() {
        return Err(Error::ToolFailed {
            tool: "ffmpeg",
            status: status.to_string(),
            stderr: said,
        });
    }
    // ffmpeg exits happily after reading a file cut short under it. one the
    // check already found incomplete is read as far as it goes, as before
    let known = report
        .picture
        .as_ref()
        .is_some_and(|p| p.damage.partial_file);
    if said.contains("partial file") && !known {
        return Err(Error::Fix(
            "the original couldn't be read to the end while the copy was made. Check it's still all there and try again".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cinema_filters_crop_the_bars_then_cover_or_pad() {
        use crate::framing::Bars;
        let fit = |top: f64, size: (u32, u32), fill: bool| rules::CinemaFit {
            bars: Bars {
                top,
                bottom: top,
                left: 0.0,
                right: 0.0,
            },
            picture: (0, 0),
            shape: rules::Cinema::Scope,
            size,
            fill,
        };
        let scope = cinema_filters(&fit(0.125, (4096, 1716), true));
        assert!(scope[0].starts_with("crop=trunc(iw*1.000000/2)*2:trunc(ih*0.750000/2)*2"));
        assert_eq!(
            scope[1],
            "scale=4096:1716:force_original_aspect_ratio=increase,crop=4096:1716"
        );
        let flat = cinema_filters(&fit(0.0, (1998, 1080), false));
        assert_eq!(flat.len(), 2, "no crop without bars: {flat:?}");
        assert!(flat[0].ends_with("pad=1998:1080:-1:-1"), "{flat:?}");
    }

    #[test]
    fn standard_rate_snaps_to_broadcast_rates() {
        assert_eq!(standard_rate(29.97), (30000, 1001));
        assert_eq!(standard_rate(24.3), (24, 1));
        assert_eq!(standard_rate(23.9), (24000, 1001));
        assert_eq!(standard_rate(58.2), (60000, 1001));
    }

    #[test]
    fn prores_size_guess_is_in_the_right_ballpark() {
        // Sintel at 1024x436, 24 fps, came out at 5.5 GB for 888 s, sound
        // included
        let picture = |f: VideoFormat| {
            1024.0 * 436.0 * 24.0 * f.bits_per_pixel().unwrap_or(0.0) * 888.0 / 8.0
        };
        let (hq, lt) = (
            picture(VideoFormat::ProresHq),
            picture(VideoFormat::ProresLt),
        );
        assert!(lt < hq * 0.6, "LT should be well under HQ: {lt} vs {hq}");
        assert!((3.5e9..7.0e9).contains(&hq), "{hq}");
    }

    fn preset(id: &str) -> Preset {
        crate::preset::load(id).unwrap()
    }

    #[test]
    fn re_encodes_follow_the_chosen_format_within_what_the_file_can_hold() {
        let master = preset("festival-master");
        let screener = preset("online-screener");
        let auto = Output::default();
        let lt = Output {
            video: VideoFormat::ProresLt,
            ..Output::default()
        };
        let hevc = Output {
            video: VideoFormat::Hevc,
            ..Output::default()
        };
        let deint = [FixId::Deinterlace];
        // nothing chosen: what the destination prefers
        assert_eq!(
            picture_format(&deint, &master, false, &auto),
            VideoFormat::ProresHq
        );
        assert_eq!(
            picture_format(&deint, &screener, false, &auto),
            VideoFormat::H264
        );
        // a chosen format wins over the destination's preference
        assert_eq!(
            picture_format(&deint, &master, false, &hevc),
            VideoFormat::Hevc
        );
        // the ProRes fix keeps a chosen ProRes flavour and ignores others
        assert_eq!(
            picture_format(&[FixId::Prores], &master, false, &lt),
            VideoFormat::ProresLt
        );
        assert_eq!(
            picture_format(&[FixId::Prores], &master, false, &hevc),
            VideoFormat::ProresHq
        );
        // the delivery-codec fix goes to H.265 only where it's accepted
        assert_eq!(
            picture_format(&[FixId::H264], &screener, false, &hevc),
            VideoFormat::Hevc
        );
        assert_eq!(
            picture_format(&[FixId::H264], &master, false, &hevc),
            VideoFormat::H264
        );
        // mp4 can't hold ProRes
        assert_eq!(
            picture_format(&deint, &master, true, &lt),
            VideoFormat::H264
        );
    }

    #[test]
    fn quality_sets_the_crf() {
        let at = |quality| {
            let args = encoder_args(
                VideoFormat::H264,
                &Output {
                    quality,
                    ..Output::default()
                },
                false,
            );
            let i = args.iter().position(|a| a == "-crf").unwrap();
            args[i + 1].parse::<u32>().unwrap()
        };
        assert!(at(Quality::Best) < at(Quality::High));
        assert!(at(Quality::High) < at(Quality::Smaller));
        let hevc = encoder_args(VideoFormat::Hevc, &Output::default(), false);
        assert!(hevc.windows(2).any(|w| w[0] == "-tag:v" && w[1] == "hvc1"));
    }

    #[test]
    fn a_deeper_master_keeps_ten_bits_in_hevc_only() {
        let v = |codec: &str, pix: &str| VideoFacts {
            codec: codec.into(),
            pix_fmt: Some(pix.into()),
            ..picture(1920, 1080, true)
        };
        assert!(deep(&v("prores", "yuv422p10le")));
        assert!(deep(&v("hevc", "yuv420p10le")));
        assert!(deep(&v("h264", "p010le")));
        assert!(deep(&v("dnxhd", "yuv422p10le")));
        // 8-bit names with a 10 or 12 in them
        assert!(!deep(&v("h264", "yuv410p")));
        assert!(!deep(&v("rawvideo", "nv12")));
        assert!(!deep(&v("h264", "yuv420p")));
        let pix = |format, deep| {
            let a = encoder_args(format, &Output::default(), deep);
            let i = a.iter().position(|x| x == "-pix_fmt").unwrap();
            a[i + 1].clone()
        };
        assert_eq!(pix(VideoFormat::Hevc, true), "yuv420p10le");
        assert_eq!(pix(VideoFormat::Hevc, false), "yuv420p");
        assert_eq!(pix(VideoFormat::H264, true), "yuv420p");
    }

    #[test]
    fn settings_round_trip_with_kebab_case_names() {
        let o: Output = serde_json::from_str(
            r#"{"video":"prores-lt","quality":"smaller","sound":"aac","file_type":"mp4"}"#,
        )
        .unwrap();
        assert_eq!(o.video, VideoFormat::ProresLt);
        assert_eq!(o.file_type, FileType::Mp4);
        assert_eq!(o.folder, None);
        // fields left out keep their defaults
        let o: Output = serde_json::from_str("{}").unwrap();
        assert_eq!(o, Output::default());
    }

    #[test]
    fn free_path_never_returns_an_existing_file() {
        let dir = std::env::temp_dir().join(format!("preflight-free-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let want = dir.join("Night - fixed.mov");
        assert_eq!(free_path(&want), want);
        let _ = std::fs::write(&want, b"x");
        assert_eq!(free_path(&want), dir.join("Night - fixed 2.mov"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_converted_copy_is_named_for_its_format() {
        let dir = crate::tools::test_scratch("convert-name");
        let src = dir.join("Night - fixed 2.mov");
        let as_ = |video, file_type| {
            convert_path(
                &src,
                &Output {
                    video,
                    file_type,
                    ..Output::default()
                },
            )
        };
        assert_eq!(
            as_(VideoFormat::Hevc, FileType::Auto),
            dir.join("Night - H.265.mp4")
        );
        assert_eq!(
            as_(VideoFormat::H264, FileType::Mov),
            dir.join("Night - H.264.mov")
        );
        // mp4 can't carry ProRes, whatever was asked
        assert_eq!(
            as_(VideoFormat::ProresLt, FileType::Mp4),
            dir.join("Night - ProRes LT.mov")
        );
        // a name that's taken moves along rather than being replaced
        std::fs::write(dir.join("Night - H.265.mp4"), b"x").expect("a file in the way");
        assert_eq!(
            as_(VideoFormat::Hevc, FileType::Auto),
            dir.join("Night - H.265 2.mp4")
        );
        let elsewhere = convert_path(
            &src,
            &Output {
                video: VideoFormat::Hevc,
                folder: Some(PathBuf::from("/copies")),
                ..Output::default()
            },
        );
        assert_eq!(elsewhere, Path::new("/copies/Night - H.265.mp4"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn untouched_sound_is_copied_unless_the_file_type_cant_carry_it() {
        let sound = |codec: &str| AudioFacts {
            stream_index: 1,
            audio_index: 0,
            codec: codec.into(),
            sample_rate: 48000,
            channels: 2,
            layout: Some("stereo".into()),
            bits_per_sample: None,
            bit_rate: None,
            duration: None,
            start_time: None,
        };
        assert_eq!(carried_codec(&sound("pcm_s24le"), false), None);
        assert_eq!(carried_codec(&sound("pcm_s24le"), true), Some("aac"));
        assert_eq!(carried_codec(&sound("aac"), true), None);
        assert_eq!(carried_codec(&sound("flac"), false), Some("pcm_s24le"));
        assert_eq!(carried_codec(&sound("opus"), true), Some("aac"));
    }

    #[test]
    fn fixing_a_fixed_copy_counts_up() {
        assert_eq!(base_stem("Night - fixed"), "Night");
        assert_eq!(base_stem("Night - fixed 3"), "Night");
        assert_eq!(base_stem("Night - fixed cut"), "Night - fixed cut");
        assert_eq!(base_stem("Night"), "Night");
    }

    #[test]
    fn partial_keeps_the_extension_last() {
        let p = partial_path(Path::new("/films/Night - fixed.mov"));
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
        let name = name.unwrap_or_default();
        assert!(name.starts_with(".Night - fixed.mov."), "{name}");
        assert!(name.ends_with(".partial.mov"), "{name}");
        // and a second run of the same fix gets a file of its own
        assert_ne!(p, partial_path(Path::new("/films/Night - fixed.mov")));
    }

    fn picture(width: u32, height: u32, tagged: bool) -> VideoFacts {
        let tag = tagged.then(|| "bt709".to_string());
        VideoFacts {
            stream_index: 0,
            codec: "h264".into(),
            profile: None,
            width,
            height,
            frame_rate: crate::types::FrameRate { num: 25, den: 1 },
            display_aspect_ratio: None,
            pix_fmt: Some("yuv420p".into()),
            field_order: Some("tt".into()),
            color_primaries: tag.clone(),
            color_transfer: tag.clone(),
            color_space: tag,
            color_range: None,
            sample_aspect_ratio: None,
            r_frame_rate: None,
            duration: Some(10.0),
            bit_rate: None,
            rotation: None,
            start_time: None,
            closed_captions: false,
        }
    }

    #[test]
    fn an_odd_frame_is_padded_whenever_the_picture_is_re_encoded() {
        let master = preset("festival-master");
        let pads = |ids: &[FixId], v: &VideoFacts| {
            video_plan(ids, v, &master, false, &Output::default(), None)
                .filters
                .iter()
                .any(|f| f.starts_with("pad="))
        };
        let odd = picture(1919, 1080, true);
        assert!(pads(&[FixId::Deinterlace], &odd));
        assert!(!pads(&[FixId::Deinterlace], &picture(1920, 1080, true)));
        // square pixels can leave an odd side of their own
        assert!(pads(&[FixId::PixelAspect], &picture(720, 576, true)));
        // a stream copy can't be padded and needn't be
        assert!(!pads(&[FixId::FastStart], &odd));
    }

    #[test]
    fn standard_definition_is_never_labelled_rec709() {
        let master = preset("festival-master");
        let tags = |v: &VideoFacts, ids: &[FixId]| {
            video_plan(ids, v, &master, false, &Output::default(), None).tag_bt709
        };
        assert!(tags(&picture(1920, 1080, false), &[FixId::Deinterlace]));
        assert!(!tags(&picture(720, 576, false), &[FixId::Deinterlace]));
        assert!(!tags(&picture(720, 480, false), &[FixId::ColorTags]));
    }

    #[test]
    fn the_finished_copy_never_replaces_a_file() {
        let dir = crate::tools::test_scratch("fix-move");
        let out = dir.join("Night - fixed.mov");
        std::fs::write(&out, b"someone else's").unwrap();
        let partial = partial_path(&out);
        std::fs::write(&partial, b"ours").unwrap();
        let landed = move_into_place(&partial, &out).unwrap();
        assert_eq!(landed, dir.join("Night - fixed 2.mov"));
        assert_eq!(std::fs::read(&out).unwrap(), b"someone else's");
        assert_eq!(std::fs::read(&landed).unwrap(), b"ours");
        assert!(!partial.exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn limiter_ceiling_is_clamped_to_what_alimiter_accepts() {
        assert!((db_to_lin(-1.8) - 0.8128).abs() < 1e-3);
        assert_eq!(db_to_lin(-40.0), 0.0625);
        assert_eq!(db_to_lin(3.0), 1.0);
    }

    #[test]
    fn audio_plan_only_adds_what_is_needed() {
        let plan = AudioPlan::default();
        assert_eq!(plan.filters(), None);
        let plan = AudioPlan {
            gain_db: -6.2,
            limit: Some(0.8),
            ..AudioPlan::default()
        };
        let f = plan.filters().unwrap_or_default();
        assert!(
            f.starts_with("volume=-6.20dB,alimiter=limit=0.80000"),
            "{f}"
        );
        assert!(f.contains("level=0") && f.contains("latency=1"), "{f}");
    }

    #[test]
    fn the_size_estimate_follows_what_gets_rewritten() {
        let master = preset("festival-master");
        let mut v = picture(1920, 1080, true);
        v.codec = "prores".into();
        v.bit_rate = Some(180_000_000);
        let facts = crate::types::FileFacts {
            path: PathBuf::from("/films/Night.mov"),
            container: "mov,mp4,m4a,3gp,3g2,mj2".into(),
            size_bytes: 13_700_000_000,
            bit_rate: None,
            duration: 600.0,
            video: Some(v),
            audio: vec![AudioFacts {
                stream_index: 1,
                audio_index: 0,
                codec: "pcm_s24le".into(),
                sample_rate: 48000,
                channels: 2,
                layout: Some("stereo".into()),
                bits_per_sample: Some(24),
                bit_rate: None,
                duration: Some(600.0),
                start_time: None,
            }],
            fast_start: None,
            subtitles: vec![],
        };
        let report = Report::new(&master, "test".into(), facts, None, None, vec![]);
        let out = Output::default();
        let gb = |ids: &[FixId]| {
            estimated_size(&report, &master, ids, &out).map_or(0.0, |b| b as f64 / 1e9)
        };
        // the picture copied: its own bitrate plus 24-bit stereo
        let copied = gb(&[FixId::Loudness]);
        assert!((copied - 13.67).abs() < 0.05, "{copied}");
        // re-encoded as ProRes 422 HQ, about 3.5 bits a pixel: 181 Mb/s at
        // 1080p25, close to this original
        let redone = gb(&[FixId::Deinterlace]);
        assert!((redone - 13.78).abs() < 0.05, "{redone}");
        // H.264 at high quality is a fraction of that
        let small = Output {
            video: VideoFormat::H264,
            ..Output::default()
        };
        let h264 = estimated_size(&report, &master, &[FixId::Deinterlace], &small)
            .map_or(0.0, |b| b as f64 / 1e9);
        assert!(h264 < 1.5 && h264 > 0.3, "{h264}");
    }

    #[test]
    fn partial_names_give_their_owner_away() {
        let p = partial_path(Path::new("/films/Night - fixed.mov"));
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        assert_eq!(partial_owner(name), Some(std::process::id()));
        let s = shaped_path(Path::new("/films/Night - fixed.mov"));
        let name = s.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        assert_eq!(partial_owner(name), Some(std::process::id()));
        // a film that merely has the word in its name isn't ours
        assert_eq!(partial_owner("Night.partial.mov"), None);
        assert_eq!(partial_owner(".Night.partial.mov"), None);
        assert_eq!(partial_owner(".Night - fixed.mov.12-x.partial.mov"), None);
    }

    #[test]
    fn partials_of_dead_runs_are_swept_and_live_ones_kept() {
        let dir = crate::tools::test_scratch("sweep");
        std::fs::create_dir_all(&dir).unwrap();
        // no process has this id: the kernel's limit is lower
        let dead = dir.join(".Night - fixed.mov.4294967-0.partial.mov");
        let dead_sound = dir.join(".Night - fixed.4294967-1.sound.partial.f32");
        let ours = partial_path(&dir.join("Night - fixed.mov"));
        let film = dir.join("Night.mov");
        for f in [&dead, &dead_sound, &ours, &film] {
            std::fs::write(f, b"x").unwrap();
        }
        sweep_stale_partials(&dir);
        if cfg!(target_os = "linux") {
            assert!(!dead.exists() && !dead_sound.exists());
        }
        assert!(ours.exists() && film.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn aac_gets_enough_bits_for_every_channel() {
        assert_eq!(aac_rate(1), 320_000);
        assert_eq!(aac_rate(2), 320_000);
        // 5.1 clears the audio-bitrate rule's 64 kb/s a channel
        assert!(aac_rate(6) >= 6 * 64_000);
    }

    /// the picture's packets in a file, hashed
    fn picture_hash(tools: &Tools, path: &Path) -> String {
        let out = tools::command(&tools.ffmpeg)
            .args(["-nostdin", "-loglevel", "error", "-i"])
            .arg(path)
            .args(["-map", "0:v", "-c", "copy", "-f", "streamhash", "-"])
            .output()
            .expect("ffmpeg hashes the picture");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn a_second_pass_copies_the_picture_the_first_encoded() {
        let Ok(tools) = Tools::locate() else {
            return;
        };
        let dir = crate::tools::test_scratch("second-pass");
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("film.mov");
        let made = tools::command(&tools.ffmpeg)
            .args(["-nostdin", "-loglevel", "error", "-y"])
            .args([
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=3:size=640x360:rate=25",
            ])
            .args([
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=3:sample_rate=48000",
            ])
            .args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
            ])
            .args(["-c:a", "pcm_s24le", "-shortest"])
            .arg(&src)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(made, "ffmpeg couldn't make the test film");
        let preset = crate::preset::load("online-screener").unwrap();
        let never = AtomicBool::new(false);
        let report =
            pipeline::check(&tools, &src, &Options::new(&preset), &|_| {}, &never).unwrap();
        let v = report.file.video.as_ref().unwrap();
        let plan = video_plan(&[FixId::H264], v, &preset, false, &Output::default(), None);
        assert!(plan.encode.is_some());
        let run = |picture_from: Option<&Path>, out: &Path| {
            encode(
                &tools,
                &report,
                None,
                None,
                Some(&plan),
                picture_from,
                None,
                out,
                false,
                false,
                None,
                &|_| {},
                &never,
            )
            .unwrap();
        };
        // a fresh encode of the film would match this, so the picture to
        // copy comes from a different film: only a copy can match it
        let fresh = dir.join("fresh.mov");
        run(None, &fresh);
        let other = dir.join("other.mov");
        let made = tools::command(&tools.ffmpeg)
            .args(["-nostdin", "-loglevel", "error", "-y"])
            .args([
                "-f",
                "lavfi",
                "-i",
                "testsrc2=duration=3:size=640x360:rate=25",
            ])
            .args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&other)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(made, "ffmpeg couldn't make the other film");
        let second = dir.join("second.mov");
        run(Some(&other), &second);
        let copied = picture_hash(&tools, &second);
        assert!(copied.contains("SHA256"), "{copied}");
        assert_eq!(
            copied,
            picture_hash(&tools, &other),
            "the picture wasn't copied"
        );
        assert_ne!(copied, picture_hash(&tools, &fresh));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
