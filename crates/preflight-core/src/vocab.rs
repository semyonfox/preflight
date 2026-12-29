//! the names festivals use for the same thing. the preset screens, the paste
//! box and the findings all read this one list, so they say the same words

use serde::{Deserialize, Serialize};

use crate::types::VideoFacts;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Field {
    FileType,
    VideoCodec,
    AlsoAccepted,
    Resolution,
    SmallestResolution,
    LargestResolution,
    FrameRate,
    Scan,
    Bitrate,
    FileSize,
    AudioCodec,
    Channels,
    SampleRate,
    Loudness,
    TruePeak,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Choice {
    pub id: &'static str,
    /// the common name, shown first
    pub name: &'static str,
    /// every other name for it. the first few are shown in small text
    pub also: &'static [&'static str],
    /// what a preset stores when that isn't the id: ffprobe has a codec per
    /// bit depth and two spellings of 5.1
    #[serde(skip)]
    pub stored: &'static [&'static str],
}

impl Choice {
    pub fn stores(&self) -> Vec<&'static str> {
        if self.stored.is_empty() {
            vec![self.id]
        } else {
            self.stored.to_vec()
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct FieldInfo {
    pub field: Field,
    pub label: &'static str,
    pub also: &'static [&'static str],
    pub choices: &'static [Choice],
}

const fn choice(
    id: &'static str,
    name: &'static str,
    also: &'static [&'static str],
    stored: &'static [&'static str],
) -> Choice {
    Choice {
        id,
        name,
        also,
        stored,
    }
}

const FILE_TYPES: &[Choice] = &[
    choice("mp4", "MP4", &[".mp4", "MPEG-4 file", "m4v"], &[]),
    choice("mov", "QuickTime", &[".mov", "MOV", "QT"], &[]),
    choice("mxf", "MXF", &[".mxf", "MXF OP1a"], &[]),
    choice("mkv", "Matroska", &[".mkv", "MKV"], &[]),
    choice("avi", "AVI", &[".avi"], &[]),
    choice("wmv", "Windows Media", &[".wmv", "WMV"], &[]),
    choice("flv", "Flash video", &[".flv", "FLV"], &[]),
    choice("webm", "WebM", &[".webm"], &[]),
];

const VIDEO_CODECS: &[Choice] = &[
    choice(
        "h264",
        "H.264",
        &[
            "AVC",
            "x264",
            "MPEG-4 Part 10",
            "MPEG-4 AVC",
            "H264",
            "AVC1",
            "Advanced Video Coding",
        ],
        &[],
    ),
    choice(
        "hevc",
        "H.265",
        &["HEVC", "x265", "MPEG-H Part 2", "H265"],
        &[],
    ),
    choice(
        "prores-422-hq",
        "ProRes 422 HQ",
        &[
            "Apple ProRes HQ",
            "ProRes HQ",
            "Apple ProRes 422 HQ",
            "422 HQ",
        ],
        &[],
    ),
    choice(
        "prores-422",
        "ProRes 422",
        &["Apple ProRes 422", "ProRes 422 Standard", "ProRes SQ"],
        &[],
    ),
    choice(
        "prores-422-lt",
        "ProRes 422 LT",
        &["ProRes LT", "Apple ProRes LT", "Apple ProRes 422 LT"],
        &[],
    ),
    choice(
        "prores-4444",
        "ProRes 4444",
        &[
            "Apple ProRes 4444",
            "ProRes 444",
            "Apple ProRes 444",
            "ProRes 4444 XQ",
            "Apple ProRes 4444 XQ",
        ],
        &[],
    ),
    choice(
        "prores",
        "ProRes (any kind)",
        &["ProRes", "Apple ProRes"],
        &[],
    ),
    choice(
        "dnxhd",
        "DNxHR or DNxHD",
        &[
            "DNxHR",
            "DNxHD",
            "Avid DNxHR",
            "Avid DNxHD",
            "DNxHR HQ",
            "DNxHR HQX",
            "DNx",
            "VC-3",
        ],
        &[],
    ),
    choice(
        "uncompressed",
        "Uncompressed video",
        &["v210", "Uncompressed 10-bit", "Uncompressed 4:2:2"],
        &["v210", "rawvideo", "v410", "r210"],
    ),
    choice("mjpeg", "Motion JPEG", &["MJPEG", "M-JPEG"], &[]),
    choice("mpeg2video", "MPEG-2", &["MPEG2", "H.262"], &[]),
    choice("mpeg4", "MPEG-4 Part 2", &["DivX", "Xvid"], &[]),
    choice("av1", "AV1", &[], &[]),
    choice("vp9", "VP9", &[], &[]),
];

const RESOLUTIONS: &[Choice] = &[
    choice(
        "1920x1080",
        "1920 x 1080",
        &["Full HD", "1080p", "FHD", "HD 1080"],
        &[],
    ),
    choice(
        "3840x2160",
        "3840 x 2160",
        &["4K UHD", "UHD", "2160p", "Ultra HD", "4K"],
        &[],
    ),
    choice("1280x720", "1280 x 720", &["720p", "HD 720"], &[]),
    choice(
        "1998x1080",
        "1998 x 1080",
        &["2K flat", "1.85 flat", "DCI 2K", "2K DCI", "2K"],
        &[],
    ),
    choice(
        "2048x858",
        "2048 x 858",
        &["2K scope", "2.39 scope", "DCI 2K", "2K DCI", "2K"],
        &[],
    ),
    choice(
        "2048x1080",
        "2048 x 1080",
        &["2K full", "DCI 2K", "2K DCI", "2K"],
        &[],
    ),
    choice(
        "3996x2160",
        "3996 x 2160",
        &["4K flat", "DCI 4K", "4K DCI"],
        &[],
    ),
    choice(
        "4096x1716",
        "4096 x 1716",
        &["4K scope", "DCI 4K", "4K DCI"],
        &[],
    ),
    choice(
        "4096x2160",
        "4096 x 2160",
        &["4K full", "DCI 4K", "4K DCI"],
        &[],
    ),
];

const FRAME_RATES: &[Choice] = &[
    choice(
        "23.976",
        "23.976 fps",
        &["23.98", "23.976p", "23.98p", "24000/1001"],
        &[],
    ),
    choice("24", "24 fps", &["24p", "24 progressive"], &[]),
    choice("25", "25 fps", &["25p", "25 progressive", "PAL"], &[]),
    choice("29.97", "29.97 fps", &["29.97p", "NTSC", "30000/1001"], &[]),
    choice("30", "30 fps", &["30p", "30 progressive"], &[]),
    choice("48", "48 fps", &["48p"], &[]),
    choice("50", "50 fps", &["50p"], &[]),
    choice("59.94", "59.94 fps", &["59.94p"], &[]),
    choice("60", "60 fps", &["60p"], &[]),
];

const SCANS: &[Choice] = &[choice(
    "progressive",
    "Progressive",
    &["deinterlaced", "non-interlaced", "not interlaced"],
    &[],
)];

const AUDIO_CODECS: &[Choice] = &[
    choice("aac", "AAC", &["AAC-LC", "MPEG-4 audio"], &[]),
    choice(
        "pcm",
        "Uncompressed (PCM)",
        &["Linear PCM", "LPCM", "WAV", "PCM", "Uncompressed audio"],
        &["pcm_s16le", "pcm_s24le", "pcm_s32le", "pcm_f32le"],
    ),
    choice(
        "pcm-24",
        "24-bit PCM",
        &["PCM 24-bit", "24-bit WAV", "24-bit uncompressed"],
        &["pcm_s24le"],
    ),
    choice(
        "pcm-16",
        "16-bit PCM",
        &["PCM 16-bit", "16-bit WAV"],
        &["pcm_s16le"],
    ),
    choice("mp3", "MP3", &["MPEG Layer 3"], &[]),
    choice("ac3", "Dolby Digital", &["AC-3", "AC3"], &[]),
    choice("flac", "FLAC", &[], &[]),
    choice("alac", "Apple Lossless", &["ALAC"], &[]),
];

const CHANNELS: &[Choice] = &[
    choice(
        "stereo",
        "Stereo",
        &["2.0", "2 channel", "two channel", "2ch", "L R"],
        &[],
    ),
    choice(
        "5.1",
        "5.1",
        &[
            "surround",
            "5.1 surround",
            "Dolby 5.1",
            "6 channel",
            "six channel",
            "L R C LFE Ls Rs",
        ],
        &["5.1", "5.1(side)"],
    ),
    choice(
        "7.1",
        "7.1",
        &["7.1 surround", "Dolby 7.1", "8 channel"],
        &[],
    ),
    choice("mono", "Mono", &["1.0", "1 channel", "one channel"], &[]),
];

const SAMPLE_RATES: &[Choice] = &[
    choice("48000", "48 kHz", &["48k", "48000 Hz"], &[]),
    choice("44100", "44.1 kHz", &["44.1k", "44100 Hz"], &[]),
    choice("96000", "96 kHz", &["96k", "96000 Hz"], &[]),
];

const fn field(
    field: Field,
    label: &'static str,
    also: &'static [&'static str],
    choices: &'static [Choice],
) -> FieldInfo {
    FieldInfo {
        field,
        label,
        also,
        choices,
    }
}

pub const FIELDS: &[FieldInfo] = &[
    field(
        Field::FileType,
        "File type",
        &["container", "wrapper", "file format"],
        FILE_TYPES,
    ),
    field(
        Field::VideoCodec,
        "Video codec",
        &["video format", "compression", "encoding"],
        VIDEO_CODECS,
    ),
    field(
        Field::AlsoAccepted,
        "Other video codecs they take",
        &["also accepted"],
        VIDEO_CODECS,
    ),
    field(
        Field::Resolution,
        "Resolution",
        &["frame size", "picture size", "dimensions"],
        RESOLUTIONS,
    ),
    field(
        Field::SmallestResolution,
        "Smallest resolution",
        &["minimum", "at least"],
        RESOLUTIONS,
    ),
    field(
        Field::LargestResolution,
        "Largest resolution",
        &["maximum", "up to"],
        RESOLUTIONS,
    ),
    field(
        Field::FrameRate,
        "Frame rate",
        &["fps", "frames per second"],
        FRAME_RATES,
    ),
    field(
        Field::Scan,
        "Scan",
        &["scanning method", "field order"],
        SCANS,
    ),
    field(
        Field::Bitrate,
        "Video bitrate",
        &["data rate", "Mbps", "Mbit/s"],
        &[],
    ),
    field(
        Field::FileSize,
        "Largest file size",
        &["maximum size", "GB"],
        &[],
    ),
    field(
        Field::AudioCodec,
        "Audio codec",
        &["sound format", "audio format"],
        AUDIO_CODECS,
    ),
    field(
        Field::Channels,
        "Audio channels",
        &["layout", "sound mix"],
        CHANNELS,
    ),
    field(
        Field::SampleRate,
        "Sample rate",
        &["sampling rate", "kHz"],
        SAMPLE_RATES,
    ),
    field(
        Field::Loudness,
        "Loudness",
        &["LUFS", "LKFS", "integrated loudness"],
        &[],
    ),
    field(
        Field::TruePeak,
        "Highest true peak",
        &["dBTP", "maximum peak"],
        &[],
    ),
];

pub fn choices(field: Field) -> &'static [Choice] {
    FIELDS
        .iter()
        .find(|f| f.field == field)
        .map_or(&[], |f| f.choices)
}

/// the common name for what a preset stores, or the stored value when it's
/// one we have no name for
pub fn name_of(field: Field, stored: &str) -> String {
    choices(field)
        .iter()
        .find(|c| c.id == stored || c.stored.contains(&stored))
        .map_or_else(|| stored.to_string(), |c| c.name.to_string())
}

/// the choices that stand for a preset's stored values, widest first, so
/// all four kinds of PCM read as one. a value with no name stays as it is
pub fn ids_of(field: Field, stored: &[String]) -> Vec<String> {
    let has = |v: &str| stored.iter().any(|s| s == v);
    let mut found: Vec<(usize, &Choice)> = Vec::new();
    for c in choices(field) {
        let covers = c.stores();
        let already = found
            .iter()
            .any(|(_, f)| covers.iter().all(|v| f.stores().contains(v)));
        if covers.iter().all(|v| has(v)) && !already {
            let at = stored.iter().position(|s| covers.contains(&s.as_str()));
            found.push((at.unwrap_or(0), c));
        }
    }
    let mut out: Vec<(usize, String)> = found.iter().map(|(at, c)| (*at, c.id.into())).collect();
    for (at, s) in stored.iter().enumerate() {
        if !found.iter().any(|(_, c)| c.stores().contains(&s.as_str())) {
            out.push((at, s.clone()));
        }
    }
    out.sort_by_key(|(at, _)| *at);
    out.into_iter().map(|(_, id)| id).collect()
}

pub fn stored_for(field: Field, id: &str) -> Vec<String> {
    match choices(field).iter().find(|c| c.id == id) {
        Some(c) => c.stores().into_iter().map(String::from).collect(),
        None => vec![id.to_string()],
    }
}

fn prores_kind(v: &VideoFacts) -> Option<&'static str> {
    match v.profile.as_deref()? {
        "HQ" => Some("prores-422-hq"),
        "Standard" => Some("prores-422"),
        "LT" => Some("prores-422-lt"),
        "4444" | "XQ" => Some("prores-4444"),
        "Proxy" => Some("prores-422-proxy"),
        _ => None,
    }
}

/// whether the picture is the codec a preset asks for. a ProRes that doesn't
/// say which kind it is gets the benefit of the doubt
pub fn codec_fits(wanted: &str, v: &VideoFacts) -> bool {
    if wanted.eq_ignore_ascii_case(&v.codec) {
        return true;
    }
    v.codec == "prores"
        && wanted.starts_with("prores-")
        && prores_kind(v).is_none_or(|k| k == wanted)
}

pub fn video_name(v: &VideoFacts) -> String {
    match (v.codec.as_str(), prores_kind(v)) {
        ("prores", Some("prores-422-proxy")) => "ProRes 422 Proxy".into(),
        ("prores", Some(kind)) => name_of(Field::VideoCodec, kind),
        ("prores", None) => "ProRes".into(),
        (codec, _) => name_of(Field::VideoCodec, codec),
    }
}
