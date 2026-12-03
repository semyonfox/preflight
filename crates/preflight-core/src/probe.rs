//! ffprobe → FileFacts. the only module that knows ffprobe's JSON shape

use std::path::Path;

use serde::Deserialize;

use crate::tools::{self, Tools, run_checked};
use crate::types::{AudioFacts, FileFacts, FrameRate, SubtitleFacts, VideoFacts};
use crate::{Error, Result};

/// runs `ffprobe -v error -print_format json -show_format -show_streams`
/// and converts the output into typed facts.
///
/// contract:
/// - deserialize into private serde structs where every field we read is
///   Option (ffprobe omits fields freely and reports numbers as strings);
///   then convert to FileFacts, failing with Error::Probe when a video stream
///   has no width/height or an audio stream has no sample_rate/channels
/// - video: first stream with codec_type "video" whose
///   disposition.attached_pic != 1; codec_type "data" (timecode tracks) is
///   ignored
/// - frame_rate from avg_frame_rate, falling back to r_frame_rate; "0/0" or
///   unparsable counts as missing and is an Error::Probe
/// - duration from format.duration, else the longest stream duration
/// - size_bytes from format.size
/// - audio_index is the position among audio streams only
/// - bits_per_sample: bits_per_raw_sample (string) if present and non-zero,
///   else bits_per_sample if non-zero
/// - channel_layout copied verbatim when present
/// - subtitle streams are listed with their language tag, and the picture's
///   closed_captions flag (608/708 captions inside H.264) is kept
/// - unit tests feed captured ffprobe JSON (a ProRes MOV with pcm_s24le,
///   an MP4 with aac and an attached cover art stream, a file with a tmcd
///   data stream) through the private conversion step; the ffprobe run
///   itself is covered by the integration tests
pub fn probe(tools: &Tools, path: &Path) -> Result<FileFacts> {
    let out = run_checked(
        "ffprobe",
        tools::command(&tools.ffprobe)
            .args([
                "-v",
                "error",
                "-print_format",
                "json",
                "-show_format",
                "-show_streams",
                "-i",
            ])
            .arg(tools::media_path(path)),
    )?;
    let mut facts = facts_from_json(path, &out.stdout)?;
    if facts.container.contains("mov") || facts.container.contains("mp4") {
        facts.fast_start = std::fs::File::open(path)
            .ok()
            .and_then(|f| index_first(std::io::BufReader::new(f)));
    }
    Ok(facts)
}

/// walks the top-level boxes of a mov/mp4: Some(true) when `moov` (the
/// index) comes before `mdat` (the media), Some(false) when after, None
/// when the file doesn't look like one or ends before either shows up
fn index_first(mut r: impl std::io::Read + std::io::Seek) -> Option<bool> {
    use std::io::SeekFrom;
    let mut at: u64 = 0;
    // a real file has a handful of top-level boxes; this is just a guard
    for _ in 0..64 {
        let mut head = [0u8; 8];
        r.read_exact(&mut head).ok()?;
        let size32 = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        let kind = &head[4..8];
        let size = match size32 {
            // the rest of the file
            0 => return box_order(kind),
            1 => {
                let mut big = [0u8; 8];
                r.read_exact(&mut big).ok()?;
                u64::from_be_bytes(big)
            }
            n => u64::from(n),
        };
        if let Some(order) = box_order(kind) {
            return Some(order);
        }
        if size < 8 || !kind.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
            return None;
        }
        at = at.checked_add(size)?;
        r.seek(SeekFrom::Start(at)).ok()?;
    }
    None
}

fn box_order(kind: &[u8]) -> Option<bool> {
    match kind {
        b"moov" => Some(true),
        b"mdat" => Some(false),
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
struct ProbeOutput {
    #[serde(default)]
    streams: Vec<Stream>,
    format: Option<Format>,
}

#[derive(Debug, Deserialize)]
struct Format {
    format_name: Option<String>,
    duration: Option<String>,
    size: Option<String>,
    bit_rate: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Stream {
    index: Option<usize>,
    codec_name: Option<String>,
    codec_type: Option<String>,
    profile: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    display_aspect_ratio: Option<String>,
    pix_fmt: Option<String>,
    field_order: Option<String>,
    color_primaries: Option<String>,
    color_transfer: Option<String>,
    color_space: Option<String>,
    color_range: Option<String>,
    sample_aspect_ratio: Option<String>,
    bit_rate: Option<String>,
    sample_rate: Option<String>,
    channels: Option<u16>,
    channel_layout: Option<String>,
    bits_per_sample: Option<u16>,
    bits_per_raw_sample: Option<String>,
    duration: Option<String>,
    start_time: Option<String>,
    disposition: Option<Disposition>,
    side_data_list: Option<Vec<SideData>>,
    closed_captions: Option<u8>,
    tags: Option<StreamTags>,
}

#[derive(Debug, Deserialize)]
struct SideData {
    rotation: Option<f64>,
}

/// older muxers (and older ffprobe) keep the turn in a `rotate` tag;
/// Matroska keeps each stream's length in a `DURATION` tag, as a clock
#[derive(Debug, Deserialize)]
struct StreamTags {
    rotate: Option<String>,
    #[serde(rename = "DURATION")]
    duration: Option<String>,
    language: Option<String>,
}

/// a stream's length: ffprobe's own figure, else Matroska's DURATION tag
/// ("00:00:20.000000000"), which is where an mkv or webm keeps it
fn stream_duration(s: &Stream) -> Option<f64> {
    parse_num(s.duration.as_deref()).or_else(|| {
        let tag = s.tags.as_ref()?.duration.as_deref()?;
        let mut parts = tag.trim().split(':').rev();
        let secs: f64 = parts.next()?.parse().ok()?;
        let mins: f64 = parts.next().map_or(Some(0.0), |m| m.parse().ok())?;
        let hours: f64 = parts.next().map_or(Some(0.0), |h| h.parse().ok())?;
        let d = hours * 3600.0 + mins * 60.0 + secs;
        (d.is_finite() && d > 0.0).then_some(d)
    })
}

#[derive(Debug, Deserialize)]
struct Disposition {
    attached_pic: Option<u8>,
}

impl Stream {
    fn is_attached_pic(&self) -> bool {
        self.disposition
            .as_ref()
            .and_then(|d| d.attached_pic)
            .is_some_and(|a| a == 1)
    }
}

pub(crate) fn facts_from_json(path: &Path, json: &[u8]) -> Result<FileFacts> {
    let parsed: ProbeOutput = serde_json::from_slice(json).map_err(|cause| Error::Json {
        what: "ffprobe output",
        cause,
    })?;

    let format = parsed.format.as_ref();
    let duration = format
        .and_then(|f| parse_num::<f64>(f.duration.as_deref()))
        .or_else(|| {
            parsed
                .streams
                .iter()
                .filter_map(|s| parse_num::<f64>(s.duration.as_deref()))
                .reduce(f64::max)
        })
        .unwrap_or(0.0);

    let video = parsed
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("video") && !s.is_attached_pic())
        .map(video_facts)
        .transpose()?;

    let audio = parsed
        .streams
        .iter()
        .filter(|s| s.codec_type.as_deref() == Some("audio"))
        .enumerate()
        .map(|(audio_index, s)| audio_facts(audio_index, s))
        .collect::<Result<Vec<_>>>()?;

    let subtitles = parsed
        .streams
        .iter()
        .filter(|s| s.codec_type.as_deref() == Some("subtitle"))
        .map(|s| SubtitleFacts {
            stream_index: s.index.unwrap_or_default(),
            codec: s.codec_name.clone().unwrap_or_default(),
            language: s
                .tags
                .as_ref()
                .and_then(|t| t.language.clone())
                .filter(|l| !l.is_empty() && l != "und"),
        })
        .collect();

    Ok(FileFacts {
        path: path.to_path_buf(),
        container: format
            .and_then(|f| f.format_name.clone())
            .unwrap_or_default(),
        size_bytes: format
            .and_then(|f| parse_num::<u64>(f.size.as_deref()))
            .unwrap_or(0),
        duration,
        bit_rate: format.and_then(|f| parse_num(f.bit_rate.as_deref())),
        video,
        audio,
        fast_start: None,
        subtitles,
    })
}

fn video_facts(s: &Stream) -> Result<VideoFacts> {
    let index = s.index.unwrap_or_default();
    let (Some(width), Some(height)) = (s.width, s.height) else {
        return Err(Error::Probe {
            what: "video stream",
            detail: format!("stream {index} has no width/height"),
        });
    };
    let frame_rate = parse_rate(s.avg_frame_rate.as_deref())
        .or_else(|| parse_rate(s.r_frame_rate.as_deref()))
        .ok_or_else(|| Error::Probe {
            what: "video stream",
            detail: format!("stream {index} has no usable frame rate"),
        })?;
    Ok(VideoFacts {
        stream_index: index,
        codec: s.codec_name.clone().unwrap_or_default(),
        profile: s.profile.clone(),
        width,
        height,
        frame_rate,
        display_aspect_ratio: s.display_aspect_ratio.clone(),
        pix_fmt: s.pix_fmt.clone(),
        field_order: s.field_order.clone(),
        color_primaries: tag(&s.color_primaries),
        color_transfer: tag(&s.color_transfer),
        color_space: tag(&s.color_space),
        color_range: tag(&s.color_range),
        sample_aspect_ratio: s.sample_aspect_ratio.clone(),
        r_frame_rate: parse_rate(s.r_frame_rate.as_deref()),
        duration: stream_duration(s),
        bit_rate: parse_num(s.bit_rate.as_deref()),
        rotation: rotation(s),
        start_time: parse_num(s.start_time.as_deref()),
        closed_captions: s.closed_captions == Some(1),
    })
}

/// the display matrix's rotation as a clockwise turn of 0, 90, 180 or 270,
/// None for no turn. ffprobe reports the matrix angle, which is
/// counter-clockwise, so -90 means the player turns it 90° clockwise
fn rotation(s: &Stream) -> Option<i32> {
    let matrix = s.side_data_list.iter().flatten().find_map(|d| d.rotation);
    let tag = s
        .tags
        .as_ref()
        .and_then(|t| t.rotate.as_deref())
        .and_then(|r| r.trim().parse::<f64>().ok())
        .map(|r| -r);
    let degrees = matrix.or(tag)?;
    let turn = ((-degrees).round() as i32).rem_euclid(360);
    // a skewed matrix isn't a turn a player makes; only quarter turns count
    (turn != 0 && turn % 90 == 0).then_some(turn)
}

fn audio_facts(audio_index: usize, s: &Stream) -> Result<AudioFacts> {
    let index = s.index.unwrap_or_default();
    let sample_rate = parse_num::<u32>(s.sample_rate.as_deref()).filter(|&r| r > 0);
    let (Some(sample_rate), Some(channels)) = (sample_rate, s.channels.filter(|&c| c > 0)) else {
        return Err(Error::Probe {
            what: "audio stream",
            detail: format!("stream {index} has no sample_rate/channels"),
        });
    };
    let bits_per_sample = parse_num::<u16>(s.bits_per_raw_sample.as_deref())
        .filter(|&b| b > 0)
        .or(s.bits_per_sample.filter(|&b| b > 0));
    Ok(AudioFacts {
        stream_index: index,
        audio_index,
        codec: s.codec_name.clone().unwrap_or_default(),
        sample_rate,
        channels,
        layout: s.channel_layout.clone(),
        bits_per_sample,
        bit_rate: parse_num(s.bit_rate.as_deref()),
        duration: stream_duration(s),
        start_time: parse_num(s.start_time.as_deref()),
    })
}

/// "unknown" and friends mean nobody set the tag, which is the same as no tag
fn tag(s: &Option<String>) -> Option<String> {
    s.clone().filter(|t| !crate::types::is_untagged(Some(t)))
}

/// ffprobe writes "N/A" for unknown values, which falls out as None here
fn parse_num<T: std::str::FromStr>(s: Option<&str>) -> Option<T> {
    s?.trim().parse().ok()
}

fn parse_rate(s: Option<&str>) -> Option<FrameRate> {
    let (num, den) = s?.split_once('/')?;
    let rate = FrameRate {
        num: num.trim().parse().ok()?,
        den: den.trim().parse().ok()?,
    };
    (rate.num > 0 && rate.den > 0).then_some(rate)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_matroska_stream_length_comes_from_its_duration_tag() {
        let json = br#"{"streams":[{"index":0,"codec_type":"video","codec_name":"h264","width":640,"height":360,"r_frame_rate":"24/1","avg_frame_rate":"24/1","tags":{"DURATION":"00:00:20.000000000"}}],"format":{"format_name":"matroska,webm","duration":"23.023"}}"#;
        let f = facts_from_json(Path::new("t.mkv"), json).expect("facts");
        assert_eq!(f.video.and_then(|v| v.duration), Some(20.0));
    }

    use super::*;

    fn boxes(list: &[(&[u8; 4], u32)]) -> std::io::Cursor<Vec<u8>> {
        let mut v = Vec::new();
        for (kind, size) in list {
            v.extend_from_slice(&size.to_be_bytes());
            v.extend_from_slice(*kind);
            v.resize(v.len() + *size as usize - 8, 0);
        }
        std::io::Cursor::new(v)
    }

    #[test]
    fn index_before_media_is_fast_start() {
        let fast = boxes(&[(b"ftyp", 24), (b"moov", 100), (b"free", 8), (b"mdat", 400)]);
        assert_eq!(index_first(fast), Some(true));
        let slow = boxes(&[(b"ftyp", 24), (b"wide", 8), (b"mdat", 400), (b"moov", 100)]);
        assert_eq!(index_first(slow), Some(false));
        let junk = std::io::Cursor::new(b"RIFF\x10\x00\x00\x00WAVEfmt ".to_vec());
        assert_eq!(index_first(junk), None);
    }

    #[test]
    fn phone_rotation_reads_as_a_quarter_turn() {
        let json = br#"{"streams":[{"index":0,"codec_type":"video","codec_name":"hevc",
            "width":1920,"height":1080,"avg_frame_rate":"30/1",
            "side_data_list":[{"side_data_type":"Display Matrix","rotation":-90}]}],
            "format":{"duration":"3.0"}}"#;
        let f = facts_from_json(Path::new("phone.mov"), json).unwrap();
        let v = f.video.unwrap();
        assert_eq!(v.rotation, Some(90));
        assert_eq!(v.shown_size(), (1080, 1920));
    }

    // captured from ffmpeg 6.1: testsrc + sine, prores_ks profile 0, pcm_s24le
    const PRORES_MOV: &str = r#"{
        "streams": [
            {
                "index": 0,
                "codec_name": "prores",
                "profile": "Proxy",
                "codec_type": "video",
                "width": 320,
                "height": 240,
                "display_aspect_ratio": "4:3",
                "pix_fmt": "yuv444p10le",
                "field_order": "progressive",
                "r_frame_rate": "25/1",
                "avg_frame_rate": "25/1",
                "duration": "1.000000",
                "bit_rate": "1788360",
                "bits_per_raw_sample": "10",
                "disposition": { "default": 1, "attached_pic": 0, "still_image": 0 }
            },
            {
                "index": 1,
                "codec_name": "pcm_s24le",
                "codec_type": "audio",
                "sample_fmt": "s32",
                "sample_rate": "48000",
                "channels": 2,
                "channel_layout": "stereo",
                "bits_per_sample": 24,
                "r_frame_rate": "0/0",
                "avg_frame_rate": "0/0",
                "duration": "1.000000",
                "bit_rate": "2304000",
                "bits_per_raw_sample": "24",
                "disposition": { "default": 1, "attached_pic": 0, "still_image": 0 }
            }
        ],
        "format": {
            "filename": "a.mov",
            "nb_streams": 2,
            "format_name": "mov,mp4,m4a,3gp,3g2,mj2",
            "duration": "1.000000",
            "size": "513206",
            "bit_rate": "4105648",
            "probe_score": 100
        }
    }"#;

    // mpeg4 at 30000/1001 with aac, plus a png cover art stream. the mp4
    // muxer puts attached pictures last
    const MP4_WITH_COVER: &str = r#"{
        "streams": [
            {
                "index": 0,
                "codec_name": "mpeg4",
                "profile": "Simple Profile",
                "codec_type": "video",
                "width": 320,
                "height": 240,
                "display_aspect_ratio": "4:3",
                "pix_fmt": "yuv420p",
                "r_frame_rate": "30000/1001",
                "avg_frame_rate": "30000/1001",
                "duration": "1.001000",
                "bit_rate": "405026",
                "disposition": { "default": 1, "attached_pic": 0 }
            },
            {
                "index": 1,
                "codec_name": "aac",
                "profile": "LC",
                "codec_type": "audio",
                "sample_fmt": "fltp",
                "sample_rate": "48000",
                "channels": 1,
                "channel_layout": "mono",
                "bits_per_sample": 0,
                "r_frame_rate": "0/0",
                "avg_frame_rate": "0/0",
                "duration": "1.000000",
                "bit_rate": "70409",
                "disposition": { "default": 1, "attached_pic": 0 }
            },
            {
                "index": 2,
                "codec_name": "png",
                "codec_type": "video",
                "width": 64,
                "height": 64,
                "display_aspect_ratio": "1:1",
                "pix_fmt": "rgb24",
                "color_space": "gbr",
                "r_frame_rate": "90000/1",
                "avg_frame_rate": "0/0",
                "duration": "1.001000",
                "disposition": { "default": 0, "attached_pic": 1 }
            }
        ],
        "format": {
            "filename": "d.mp4",
            "nb_streams": 3,
            "format_name": "mov,mp4,m4a,3gp,3g2,mj2",
            "duration": "1.001000",
            "size": "62216",
            "bit_rate": "497230"
        }
    }"#;

    // made with -timecode 01:00:00:00, which adds a tmcd data stream
    const MOV_WITH_TMCD: &str = r#"{
        "streams": [
            {
                "index": 0,
                "codec_name": "prores",
                "profile": "4444",
                "codec_type": "video",
                "width": 320,
                "height": 240,
                "display_aspect_ratio": "4:3",
                "pix_fmt": "yuv444p12le",
                "field_order": "progressive",
                "r_frame_rate": "25/1",
                "avg_frame_rate": "25/1",
                "duration": "1.000000",
                "bit_rate": "5787480",
                "bits_per_raw_sample": "12",
                "disposition": { "default": 1, "attached_pic": 0 },
                "tags": { "timecode": "01:00:00:00" }
            },
            {
                "index": 1,
                "codec_name": "pcm_s16le",
                "codec_type": "audio",
                "sample_rate": "48000",
                "channels": 1,
                "channel_layout": "mono",
                "bits_per_sample": 16,
                "r_frame_rate": "0/0",
                "avg_frame_rate": "0/0",
                "duration": "1.000000",
                "bit_rate": "768000",
                "disposition": { "default": 1, "attached_pic": 0 }
            },
            {
                "index": 2,
                "codec_type": "data",
                "codec_tag_string": "tmcd",
                "r_frame_rate": "0/0",
                "avg_frame_rate": "12800/512",
                "duration": "1.000000",
                "bit_rate": "32",
                "disposition": { "default": 0, "attached_pic": 0 },
                "tags": { "timecode": "01:00:00:00" }
            }
        ],
        "format": {
            "filename": "c.mov",
            "nb_streams": 3,
            "format_name": "mov,mp4,m4a,3gp,3g2,mj2",
            "duration": "1.000000",
            "size": "821660",
            "bit_rate": "6573280"
        }
    }"#;

    fn facts(json: &str) -> Result<FileFacts> {
        facts_from_json(Path::new("film.mov"), json.as_bytes())
    }

    #[test]
    fn prores_mov_with_pcm() {
        let f = facts(PRORES_MOV).unwrap();
        assert_eq!(f.path, Path::new("film.mov"));
        assert_eq!(f.container, "mov,mp4,m4a,3gp,3g2,mj2");
        assert_eq!(f.size_bytes, 513206);
        assert_eq!(f.duration, 1.0);

        let v = f.video.unwrap();
        assert_eq!(v.stream_index, 0);
        assert_eq!(v.codec, "prores");
        assert_eq!(v.profile.as_deref(), Some("Proxy"));
        assert_eq!((v.width, v.height), (320, 240));
        assert_eq!(v.frame_rate, FrameRate { num: 25, den: 1 });
        assert_eq!(v.display_aspect_ratio.as_deref(), Some("4:3"));
        assert_eq!(v.pix_fmt.as_deref(), Some("yuv444p10le"));
        assert_eq!(v.field_order.as_deref(), Some("progressive"));
        assert_eq!(v.color_space, None);
        assert_eq!(v.bit_rate, Some(1788360));

        assert_eq!(f.audio.len(), 1);
        let a = &f.audio[0];
        assert_eq!((a.stream_index, a.audio_index), (1, 0));
        assert_eq!(a.codec, "pcm_s24le");
        assert_eq!(a.sample_rate, 48000);
        assert_eq!(a.channels, 2);
        assert_eq!(a.layout.as_deref(), Some("stereo"));
        assert_eq!(a.bits_per_sample, Some(24));
        assert_eq!(a.bit_rate, Some(2304000));
        assert_eq!(a.duration, Some(1.0));
    }

    #[test]
    fn mp4_skips_cover_art_and_reads_ntsc_rate() {
        let f = facts(MP4_WITH_COVER).unwrap();
        let v = f.video.unwrap();
        assert_eq!(v.codec, "mpeg4");
        assert_eq!(
            v.frame_rate,
            FrameRate {
                num: 30000,
                den: 1001
            }
        );
        assert_eq!(f.duration, 1.001);
        assert_eq!(f.size_bytes, 62216);

        // aac reports bits_per_sample 0 and no raw bits: unknown, not zero
        let a = &f.audio[0];
        assert_eq!(a.codec, "aac");
        assert_eq!(a.channels, 1);
        assert_eq!(a.bits_per_sample, None);
    }

    #[test]
    fn cover_art_first_is_still_skipped() {
        let mut json: serde_json::Value = serde_json::from_str(MP4_WITH_COVER).unwrap();
        let streams = json["streams"].as_array_mut().unwrap();
        streams.rotate_right(1);
        let f = facts(&json.to_string()).unwrap();
        assert_eq!(f.video.unwrap().codec, "mpeg4");
    }

    #[test]
    fn only_cover_art_means_no_video() {
        let mut json: serde_json::Value = serde_json::from_str(MP4_WITH_COVER).unwrap();
        json["streams"].as_array_mut().unwrap().remove(0);
        let f = facts(&json.to_string()).unwrap();
        assert!(f.video.is_none());
        assert_eq!(f.audio.len(), 1);
    }

    #[test]
    fn tmcd_data_stream_is_ignored() {
        let f = facts(MOV_WITH_TMCD).unwrap();
        let v = f.video.unwrap();
        assert_eq!(v.stream_index, 0);
        assert_eq!(v.profile.as_deref(), Some("4444"));
        assert_eq!(f.audio.len(), 1);
        assert_eq!(f.audio[0].codec, "pcm_s16le");
        // no raw bits on this one, so bits_per_sample is used
        assert_eq!(f.audio[0].bits_per_sample, Some(16));
    }

    #[test]
    fn audio_index_counts_audio_streams_only() {
        let json = r#"{
            "streams": [
                { "index": 0, "codec_type": "video", "codec_name": "h264", "width": 1920,
                  "height": 1080, "avg_frame_rate": "24/1", "disposition": { "attached_pic": 0 } },
                { "index": 1, "codec_type": "data" },
                { "index": 2, "codec_type": "audio", "codec_name": "pcm_s24le",
                  "sample_rate": "48000", "channels": 6, "channel_layout": "5.1(side)" },
                { "index": 3, "codec_type": "subtitle", "codec_name": "mov_text",
                  "tags": { "language": "eng" } },
                { "index": 4, "codec_type": "audio", "codec_name": "pcm_s24le",
                  "sample_rate": "48000", "channels": 2 }
            ],
            "format": { "format_name": "mov,mp4,m4a,3gp,3g2,mj2", "duration": "60.0", "size": "1" }
        }"#;
        let f = facts(json).unwrap();
        let idx: Vec<_> = f
            .audio
            .iter()
            .map(|a| (a.stream_index, a.audio_index))
            .collect();
        assert_eq!(idx, vec![(2, 0), (4, 1)]);
        assert_eq!(f.audio[0].layout.as_deref(), Some("5.1(side)"));
        assert_eq!(f.audio[1].layout, None);
        // the subtitle track is kept apart, with its language
        assert_eq!(f.subtitles.len(), 1);
        assert_eq!(f.subtitles[0].codec, "mov_text");
        assert_eq!(f.subtitles[0].language.as_deref(), Some("eng"));
        assert!(!f.video.is_some_and(|v| v.closed_captions));
    }

    #[test]
    fn captions_inside_h264_are_noticed() {
        let json = r#"{ "streams": [ { "index": 0, "codec_type": "video", "codec_name": "h264",
            "width": 1920, "height": 1080, "avg_frame_rate": "25/1", "closed_captions": 1 } ] }"#;
        assert!(facts(json).unwrap().video.unwrap().closed_captions);
    }

    #[test]
    fn frame_rate_falls_back_to_r_frame_rate() {
        let json = r#"{ "streams": [ { "index": 0, "codec_type": "video", "width": 1,
            "height": 1, "avg_frame_rate": "0/0", "r_frame_rate": "24000/1001" } ] }"#;
        let v = facts(json).unwrap().video.unwrap();
        assert_eq!(
            v.frame_rate,
            FrameRate {
                num: 24000,
                den: 1001
            }
        );
    }

    #[test]
    fn missing_frame_rate_is_an_error() {
        for rates in [
            r#""avg_frame_rate": "0/0", "r_frame_rate": "0/0""#,
            r#""avg_frame_rate": "garbage""#,
            "",
        ] {
            let json = format!(
                r#"{{ "streams": [ {{ "index": 0, "codec_type": "video", "width": 1,
                "height": 1 {} {rates} }} ] }}"#,
                if rates.is_empty() { "" } else { "," }
            );
            assert!(
                matches!(facts(&json), Err(Error::Probe { .. })),
                "rates: {rates}"
            );
        }
    }

    #[test]
    fn video_without_dimensions_is_an_error() {
        let json = r#"{ "streams": [ { "index": 0, "codec_type": "video",
            "width": 1920, "avg_frame_rate": "25/1" } ] }"#;
        assert!(matches!(facts(json), Err(Error::Probe { .. })));
    }

    #[test]
    fn audio_without_rate_or_channels_is_an_error() {
        let no_rate = r#"{ "streams": [ { "index": 0, "codec_type": "audio", "channels": 2 } ] }"#;
        let no_channels =
            r#"{ "streams": [ { "index": 0, "codec_type": "audio", "sample_rate": "48000" } ] }"#;
        let na_rate = r#"{ "streams": [ { "index": 0, "codec_type": "audio",
            "sample_rate": "N/A", "channels": 2 } ] }"#;
        for json in [no_rate, no_channels, na_rate] {
            assert!(matches!(facts(json), Err(Error::Probe { .. })), "{json}");
        }
    }

    #[test]
    fn duration_falls_back_to_longest_stream() {
        let json = r#"{
            "streams": [
                { "index": 0, "codec_type": "audio", "sample_rate": "48000", "channels": 2,
                  "duration": "9.5" },
                { "index": 1, "codec_type": "audio", "sample_rate": "48000", "channels": 2,
                  "duration": "12.25" },
                { "index": 2, "codec_type": "data", "duration": "N/A" }
            ],
            "format": { "format_name": "wav", "duration": "N/A" }
        }"#;
        let f = facts(json).unwrap();
        assert_eq!(f.duration, 12.25);
        assert_eq!(f.size_bytes, 0);
        assert!(f.video.is_none());
    }

    #[test]
    fn bits_per_raw_sample_wins_over_bits_per_sample() {
        let json = r#"{ "streams": [ { "index": 0, "codec_type": "audio",
            "sample_rate": "48000", "channels": 2, "bits_per_sample": 32,
            "bits_per_raw_sample": "24" } ] }"#;
        assert_eq!(facts(json).unwrap().audio[0].bits_per_sample, Some(24));

        let zero_raw = r#"{ "streams": [ { "index": 0, "codec_type": "audio",
            "sample_rate": "48000", "channels": 2, "bits_per_sample": 16,
            "bits_per_raw_sample": "0" } ] }"#;
        assert_eq!(facts(zero_raw).unwrap().audio[0].bits_per_sample, Some(16));
    }

    #[test]
    fn bad_json_is_a_json_error() {
        assert!(matches!(facts("not json"), Err(Error::Json { .. })));
    }
}
