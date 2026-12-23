//! fixes leave the original untouched and publish the copy only after it is complete
//! ADR-0004

mod carried;
mod clock;
mod encode;
mod level;
mod names;
mod options;
mod output;
mod picture;
mod picture_options;
mod publish;
mod run;
mod size;
mod sound;
mod sound_codec;
mod sound_options;
#[cfg(test)]
mod tests;
mod timing;

use serde::{Deserialize, Serialize};

use crate::report::Report;
use crate::types::{AudioFacts, CheckId, Finding, Severity};

pub use self::carried::{carried_findings, restore_carried};
pub use self::names::{convert_path, copy_path, output_path, output_path_for};
pub use self::options::{FixOption, options, options_for};
pub use self::output::{FileType, Output, Quality, SoundFormat, VideoFormat};
pub(crate) use self::picture::VideoPlan;
pub use self::run::{apply, apply_with};
pub use self::size::{FixEstimate, estimate, estimated_size};
pub use self::sound_codec::{SoundWrite, sound_written};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FixId {
    /// gain to the preset target, with a limiter only if peaks need it
    Loudness,
    /// limiter only, for a mix that is at the right level but peaks over
    TruePeak,
    SampleRate,
    AudioPcm,
    AudioAac,
    /// write the channel layout tag the file was missing (lossless)
    ChannelLayout,
    Upmix,
    Downmix,
    FillLeft,
    FillRight,
    /// flip the right channel back when it is the left one upside down
    FlipPolarity,
    Balance,
    /// play the stretches where one side only has room tone in the middle
    CentreOneSided,
    /// narrow notches on the mains frequency and its harmonics
    Dehum,
    /// tag untagged HD/UHD video as Rec.709 without re-encoding
    ColorTags,
    VideoRange,
    Deinterlace,
    MarkProgressive,
    ConstantFrameRate,
    /// 23.976 to 24 (or 29.97 to 30): the 0.1% speed change labs make
    Conform,
    Prores,
    H264,
    PixelAspect,
    Upright,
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
                | FixId::Conform
        )
    }
}

fn active(report: &Report, check: CheckId) -> Option<&Finding> {
    report
        .findings
        .iter()
        .find(|f| f.check == check && f.severity >= Severity::Warn)
}

fn checked_stream(report: &Report) -> Option<&AudioFacts> {
    report.file.audio_track(report.audio.as_ref()?.audio_index)
}
