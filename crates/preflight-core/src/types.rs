use std::fmt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

/// seconds from the start of the file. analysers report in seconds; the
/// report layer turns them into timecodes with the video frame rate
pub type Seconds = f64;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct TimeRange {
    pub start: Seconds,
    pub end: Seconds,
}

impl TimeRange {
    pub fn new(start: Seconds, end: Seconds) -> Self {
        Self { start, end }
    }

    pub fn duration(&self) -> Seconds {
        (self.end - self.start).max(0.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FrameRate {
    pub num: u32,
    pub den: u32,
}

impl FrameRate {
    pub fn as_f64(&self) -> f64 {
        if self.den == 0 {
            0.0
        } else {
            self.num as f64 / self.den as f64
        }
    }
}

impl fmt::Display for FrameRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = format!("{:.3}", self.as_f64());
        f.write_str(s.trim_end_matches('0').trim_end_matches('.'))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FilmKey(PathBuf, u64, Option<SystemTime>);

impl FilmKey {
    pub fn of(path: &Path) -> Option<Self> {
        let meta = path.metadata().ok()?;
        Some(Self(path.to_owned(), meta.len(), meta.modified().ok()))
    }

    pub fn unchanged(&self) -> bool {
        Self::of(&self.0).as_ref() == Some(self)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FileFacts {
    pub path: PathBuf,
    /// ffprobe format_name, e.g. "mov,mp4,m4a,3gp,3g2,mj2"
    pub container: String,
    pub size_bytes: u64,
    pub duration: Seconds,
    /// whole-file bitrate from the container, bits per second
    pub bit_rate: Option<u64>,
    /// first real video stream; attached pictures (cover art) don't count
    pub video: Option<VideoFacts>,
    /// every audio stream, in ffprobe order
    pub audio: Vec<AudioFacts>,
    /// whether a MOV or MP4 can start from an incomplete download.
    /// None for other containers or unreadable boxes
    pub fast_start: Option<bool>,
    pub subtitles: Vec<SubtitleFacts>,
}

impl FileFacts {
    pub(crate) fn audio_track(&self, audio_index: usize) -> Option<&AudioFacts> {
        self.audio.iter().find(|s| s.audio_index == audio_index)
    }

    /// when the earliest stream starts, which ffmpeg moves to zero
    pub(crate) fn first_start(&self) -> Option<Seconds> {
        let video = self.video.iter().filter_map(|v| v.start_time);
        let first = video
            .chain(self.audio.iter().filter_map(|a| a.start_time))
            .fold(f64::INFINITY, f64::min);
        first.is_finite().then_some(first)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SubtitleFacts {
    pub stream_index: usize,
    pub codec: String,
    pub language: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VideoFacts {
    pub stream_index: usize,
    pub codec: String,
    pub profile: Option<String>,
    pub width: u32,
    pub height: u32,
    pub frame_rate: FrameRate,
    pub display_aspect_ratio: Option<String>,
    pub pix_fmt: Option<String>,
    /// ffprobe field_order: "progressive", "tt", "bb", "tb", "bt"
    pub field_order: Option<String>,
    pub color_primaries: Option<String>,
    pub color_transfer: Option<String>,
    pub color_space: Option<String>,
    /// "tv" (video range) or "pc" (full range); None when untagged
    pub color_range: Option<String>,
    /// pixel shape, e.g. "1:1"; anything else is stretched on display
    pub sample_aspect_ratio: Option<String>,
    /// the stream's base rate; far from frame_rate on variable-rate files
    pub r_frame_rate: Option<FrameRate>,
    pub duration: Option<Seconds>,
    pub bit_rate: Option<u64>,
    /// degrees a player turns the picture to show it (phones store video
    /// sideways and set this); None when it isn't turned
    pub rotation: Option<i32>,
    pub start_time: Option<Seconds>,
    pub closed_captions: bool,
}

impl VideoFacts {
    pub fn shown_size(&self) -> (u32, u32) {
        match self.rotation {
            Some(90 | 270) => (self.height, self.width),
            _ => (self.width, self.height),
        }
    }
}

/// ffprobe spells a missing colour tag several ways; probe.rs folds them all
/// into None, and this is the one place that knows the spellings
pub fn is_untagged(tag: Option<&str>) -> bool {
    matches!(
        tag,
        None | Some("" | "unknown" | "unspecified" | "reserved")
    )
}

#[derive(Debug, Clone, Serialize)]
pub struct AudioFacts {
    pub stream_index: usize,
    /// position among the audio streams, what `-map 0:a:N` wants
    pub audio_index: usize,
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u16,
    /// ffprobe channel_layout, e.g. "stereo", "5.1", "5.1(side)"; often
    /// missing on PCM in MOV
    pub layout: Option<String>,
    pub bits_per_sample: Option<u16>,
    pub bit_rate: Option<u64>,
    pub duration: Option<Seconds>,
    pub start_time: Option<Seconds>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warn,
    Fail,
}

/// stable identifiers so the UI and tests can match findings without
/// matching on prose
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckId {
    VideoCodec,
    FrameRate,
    Resolution,
    Interlaced,
    AudioCodec,
    SampleRate,
    ChannelLayout,
    MultipleAudioStreams,
    Subtitles,
    Clipping,
    TruePeak,
    Loudness,
    LoudnessRange,
    SilentChannel,
    ChannelCorrelation,
    ChannelBalance,
    OneSided,
    Surround,
    Dropouts,
    BlackFrames,
    FrozenFrames,
    Bitrate,
    AudioBitrate,
    ColorTags,
    Hdr,
    VideoRange,
    VideoLevels,
    VariableFrameRate,
    AudioVideoLength,
    PixelAspect,
    Combing,
    Hum,
    Orientation,
    FrameSize,
    FileType,
    FileSize,
    Playback,
    FastStart,
    SoundSync,
    Alpha,
    Damage,
    StrayFrames,
    Stutter,
    Flashing,
    Framing,
    CinemaContainer,
    DcOffset,
    TestTone,
    Leader,
}

impl CheckId {
    pub const ALL: [CheckId; 49] = [
        CheckId::VideoCodec,
        CheckId::FrameRate,
        CheckId::Resolution,
        CheckId::Interlaced,
        CheckId::AudioCodec,
        CheckId::SampleRate,
        CheckId::ChannelLayout,
        CheckId::MultipleAudioStreams,
        CheckId::Subtitles,
        CheckId::Clipping,
        CheckId::TruePeak,
        CheckId::Loudness,
        CheckId::LoudnessRange,
        CheckId::SilentChannel,
        CheckId::ChannelCorrelation,
        CheckId::ChannelBalance,
        CheckId::OneSided,
        CheckId::Surround,
        CheckId::Dropouts,
        CheckId::BlackFrames,
        CheckId::FrozenFrames,
        CheckId::Bitrate,
        CheckId::AudioBitrate,
        CheckId::ColorTags,
        CheckId::Hdr,
        CheckId::VideoRange,
        CheckId::VideoLevels,
        CheckId::VariableFrameRate,
        CheckId::AudioVideoLength,
        CheckId::PixelAspect,
        CheckId::Combing,
        CheckId::Hum,
        CheckId::Orientation,
        CheckId::FrameSize,
        CheckId::FileType,
        CheckId::FileSize,
        CheckId::Playback,
        CheckId::FastStart,
        CheckId::SoundSync,
        CheckId::Alpha,
        CheckId::Damage,
        CheckId::StrayFrames,
        CheckId::Stutter,
        CheckId::Flashing,
        CheckId::Framing,
        CheckId::CinemaContainer,
        CheckId::DcOffset,
        CheckId::TestTone,
        CheckId::Leader,
    ];
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub check: CheckId,
    pub severity: Severity,
    pub title: String,
    pub detail: String,
    pub why: String,
    pub fix: Option<String>,
    /// where in the file; empty for file-level findings
    pub ranges: Vec<TimeRange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Pass,
    Warn,
    Fail,
}

impl Verdict {
    pub fn from_findings(findings: &[Finding]) -> Self {
        match findings.iter().map(|f| f.severity).max() {
            Some(Severity::Fail) => Verdict::Fail,
            Some(Severity::Warn) => Verdict::Warn,
            _ => Verdict::Pass,
        }
    }
}

/// how far the exact rate may sit from the nominal one: 1000/1001 is 0.1%
const TIMECODE_RATE_SLACK: f64 = 0.01;

/// frame numbers a drop-frame clock skips each minute: 2 at 29.97, 4 at
/// 59.94, none at any other rate
fn drop_frames(f: FrameRate) -> u64 {
    match (f.num, f.den) {
        (30000, 1001) => 2,
        (60000, 1001) => 4,
        _ => 0,
    }
}

pub fn timecode_count(f: FrameRate) -> &'static str {
    if drop_frames(f) > 0 {
        "from 00:00:00;00, drop-frame"
    } else {
        "from 00:00:00:00"
    }
}

/// ADR-0003
pub fn timecode(seconds: Seconds, fps: Option<FrameRate>) -> String {
    let t = if seconds.is_finite() {
        seconds.max(0.0)
    } else {
        0.0
    };
    let countable = |f: &FrameRate| {
        let exact = f.as_f64();
        exact >= 1.0 && (exact.round() / exact - 1.0).abs() < TIMECODE_RATE_SLACK
    };
    match fps.filter(countable) {
        Some(f) => {
            let exact = f.as_f64();
            let nominal = exact.round().max(1.0) as u64;
            let mut frame = (t * exact).round() as u64;
            let drop = drop_frames(f);
            if drop > 0 {
                // the frame numbers a drop-frame clock skips, added back in
                let per_ten = 600 * nominal - 9 * drop;
                let per_minute = 60 * nominal - drop;
                let (tens, rest) = (frame / per_ten, frame % per_ten);
                frame += 9 * drop * tens;
                if rest > drop {
                    frame += drop * ((rest - drop) / per_minute);
                }
            }
            let total_s = frame / nominal;
            format!(
                "{:02}:{:02}:{:02}{}{:02}",
                total_s / 3600,
                (total_s % 3600) / 60,
                total_s % 60,
                if drop > 0 { ';' } else { ':' },
                frame % nominal
            )
        }
        None => {
            let ms = (t * 1000.0).round() as u64;
            let s = ms / 1000;
            format!(
                "{:02}:{:02}:{:02}.{:03}",
                s / 3600,
                (s % 3600) / 60,
                s % 60,
                ms % 1000
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fps(num: u32, den: u32) -> Option<FrameRate> {
        Some(FrameRate { num, den })
    }

    #[test]
    fn frame_rate_display_trims_zeros() {
        assert_eq!(FrameRate { num: 25, den: 1 }.to_string(), "25");
        assert_eq!(
            FrameRate {
                num: 24000,
                den: 1001
            }
            .to_string(),
            "23.976"
        );
        assert_eq!(
            FrameRate {
                num: 30000,
                den: 1001
            }
            .to_string(),
            "29.97"
        );
    }

    #[test]
    fn timecode_integer_rates() {
        assert_eq!(timecode(221.0, fps(25, 1)), "00:03:41:00");
        assert_eq!(timecode(1.52, fps(25, 1)), "00:00:01:13");
        assert_eq!(timecode(3661.0, fps(24, 1)), "01:01:01:00");
    }

    #[test]
    fn timecode_fractional_rate_counts_frames_not_seconds() {
        assert_eq!(timecode(3600.0, fps(24000, 1001)), "00:59:56:10");
    }

    #[test]
    fn timecode_without_rate_uses_millis() {
        assert_eq!(timecode(90.5, None), "00:01:30.500");
    }

    #[test]
    fn timecode_clamps_garbage() {
        assert_eq!(timecode(-3.0, fps(25, 1)), "00:00:00:00");
        assert_eq!(timecode(f64::NAN, None), "00:00:00.000");
    }

    #[test]
    fn ntsc_rates_count_drop_frame() {
        let ntsc = fps(30000, 1001);
        let at = |frame: f64| timecode(frame / (30000.0 / 1001.0), ntsc);
        assert_eq!(at(0.0), "00:00:00;00");
        assert_eq!(at(1799.0), "00:00:59;29");
        // frames ;00 and ;01 of minute one don't exist
        assert_eq!(at(1800.0), "00:01:00;02");
        // except every tenth minute
        assert_eq!(at(17982.0), "00:10:00;00");
        // an hour of 29.97 reads an hour, which non-drop misses by 3.6 s
        assert_eq!(timecode(3600.0, ntsc), "01:00:00;00");
        let double = fps(60000, 1001);
        assert_eq!(timecode(3600.0, double), "01:00:00;00");
        assert_eq!(timecode(3600.0 / (60000.0 / 1001.0), double), "00:01:00;04");
        assert_eq!(timecode(60.0, fps(24000, 1001)), "00:00:59:23");
    }

    #[test]
    fn rates_far_from_a_whole_number_use_millis() {
        // 90 s of a 1.5 fps timelapse is 90 s, not 67
        assert_eq!(timecode(90.0, fps(3, 2)), "00:01:30.000");
        assert_eq!(timecode(90.0, fps(1, 2)), "00:01:30.000");
        assert_eq!(timecode(90.0, fps(24000, 1001)), "00:01:29:22");
    }

    #[test]
    fn verdict_is_worst_severity() {
        let f = |severity| Finding {
            check: CheckId::Clipping,
            severity,
            title: String::new(),
            detail: String::new(),
            why: String::new(),
            fix: None,
            ranges: vec![],
        };
        assert_eq!(Verdict::from_findings(&[]), Verdict::Pass);
        assert_eq!(Verdict::from_findings(&[f(Severity::Info)]), Verdict::Pass);
        assert_eq!(
            Verdict::from_findings(&[f(Severity::Info), f(Severity::Warn)]),
            Verdict::Warn
        );
        assert_eq!(
            Verdict::from_findings(&[f(Severity::Fail), f(Severity::Warn)]),
            Verdict::Fail
        );
    }
}
