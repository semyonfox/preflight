//! shared vocabulary for every module: what we know about a file, and what we
//! tell the user about it

use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// seconds from the start of the file. analysers report in seconds; the
/// report layer turns them into timecodes with the video frame rate
pub type Seconds = f64;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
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

/// rational frame rate as ffprobe reports it, e.g. 24000/1001
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    /// mov/mp4 only: whether the index comes before the media, so a player
    /// can start before the whole file has arrived. None for other
    /// containers or when the boxes couldn't be read
    #[serde(default)]
    pub fast_start: Option<bool>,
    /// subtitle tracks stored beside the picture (soft subtitles)
    #[serde(default)]
    pub subtitles: Vec<SubtitleFacts>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleFacts {
    pub stream_index: usize,
    /// ffprobe codec_name, e.g. "mov_text", "subrip"
    pub codec: String,
    /// the language tag, e.g. "eng", when there is one
    pub language: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoFacts {
    pub stream_index: usize,
    /// ffprobe codec_name, e.g. "prores", "h264", "hevc", "dnxhd"
    pub codec: String,
    /// ffprobe profile, e.g. "HQ", "LT", "High"
    pub profile: Option<String>,
    pub width: u32,
    pub height: u32,
    pub frame_rate: FrameRate,
    /// e.g. "16:9", "239:100"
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
    #[serde(default)]
    pub rotation: Option<i32>,
    #[serde(default)]
    pub start_time: Option<Seconds>,
    /// captions carried inside the picture stream (CEA-608/708 in H.264)
    #[serde(default)]
    pub closed_captions: bool,
}

impl VideoFacts {
    /// width and height the way a player shows it, after any rotation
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioFacts {
    /// absolute ffprobe stream index, for display
    pub stream_index: usize,
    /// position among the audio streams, what `-map 0:a:N` wants
    pub audio_index: usize,
    /// ffprobe codec_name, e.g. "pcm_s24le", "aac"
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u16,
    /// ffprobe channel_layout, e.g. "stereo", "5.1", "5.1(side)"; often
    /// missing on PCM in MOV
    pub layout: Option<String>,
    pub bits_per_sample: Option<u16>,
    pub bit_rate: Option<u64>,
    pub duration: Option<Seconds>,
    #[serde(default)]
    pub start_time: Option<Seconds>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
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
    /// subtitles or captions carried as a separate track
    Subtitles,
    Clipping,
    TruePeak,
    Loudness,
    LoudnessRange,
    SilentChannel,
    ChannelCorrelation,
    ChannelBalance,
    /// one side much quieter than the other for a stretch
    OneSided,
    Surround,
    Dropouts,
    BlackFrames,
    FrozenFrames,
    Bitrate,
    /// compressed sound at too low a data rate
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
    Playback,
    FastStart,
    SoundSync,
    Alpha,
    Damage,
    StrayFrames,
    Stutter,
    Flashing,
    Framing,
    /// not one of the frames a cinema projector plays: 1.85 flat or 2.39 scope
    CinemaContainer,
    DcOffset,
    TestTone,
    /// a slate, countdown or sync beep left before the film
    Leader,
}

impl CheckId {
    pub const ALL: [CheckId; 47] = [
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Finding {
    pub check: CheckId,
    pub severity: Severity,
    /// short label, e.g. "Audio clipping"
    pub title: String,
    /// what we measured, with the numbers and worst timecode
    pub detail: String,
    /// one sentence on why a festival or an audience would care
    pub why: String,
    /// how to fix it in Resolve or Premiere, when we know
    pub fix: Option<String>,
    /// where in the file; empty for file-level findings
    pub ranges: Vec<TimeRange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
pub fn drop_frames(f: FrameRate) -> u64 {
    match (f.num, f.den) {
        (30000, 1001) => 2,
        (60000, 1001) => 4,
        _ => 0,
    }
}

/// HH:MM:SS:FF as an NLE timeline starting at zero would show it: the
/// frame count comes from the exact rate, the display from the nominal one,
/// so 23.976 content drifts from wall-clock exactly like it does in an
/// editor. 29.97 and 59.94 count drop-frame, HH:MM:SS;FF, the way Premiere
/// and Final Cut number those timelines and SMPTE defines them: two (or
/// four) frame numbers skipped each minute except every tenth, so the clock
/// keeps time. without a frame rate, or with one too far from a whole
/// number for frames to count seconds right (a 1.5 fps timelapse would run
/// a third fast), falls back to HH:MM:SS.mmm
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
        // 3600 s of 23.976 is 86314 frames, shown against a nominal 24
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
        // at 59.94 the first frame of minute one is ;04
        assert_eq!(timecode(3600.0 / (60000.0 / 1001.0), double), "00:01:00;04");
        // 23.976 has no drop-frame form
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
