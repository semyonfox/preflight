use crate::audio::AudioAnalysis;
use crate::preset::Preset;
use crate::types::{AudioFacts, CheckId, FileFacts, Finding, Seconds, Severity};
use crate::vocab::{self, Field};

use super::codecs::codec_name;
use super::finding;
use super::text::{fmt_duration, plural};

/// the kind of file, by the ending people and upload forms go by. None when
/// the ending and what's inside don't agree on one we know
fn file_type(facts: &FileFacts) -> Option<String> {
    let ext = facts.path.extension()?.to_string_lossy().to_lowercase();
    let id = if ext == "m4v" { "mp4" } else { ext.as_str() };
    vocab::choices(Field::FileType)
        .iter()
        .any(|c| c.id == id)
        .then(|| id.to_string())
}

pub(super) fn file_type_accepted(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let field = Field::FileType;
    let types = &preset.file.types;
    let Some(is) = file_type(facts) else { return };
    if types.is_empty() || types.contains(&is) {
        return;
    }
    let wants = preset.wants(field);
    out.push(finding(
        CheckId::FileType,
        preset.severity(field, Severity::Fail),
        &preset.title(field, "File type not accepted", "The file type"),
        format!(
            "Your file is {} (.{is}). {}",
            vocab::name_of(field, &is),
            preset.asks_for(field, &wants)
        ),
        "An upload form can turn away a file type it doesn't list, whatever is inside it.",
        Some(format!(
            "Export again and choose {wants} as the format. Renaming the file doesn't change its type."
        )),
        vec![],
    ));
}

const GB: f64 = 1e9;
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

pub(super) fn file_size(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let field = Field::FileSize;
    let Some(max) = preset.file.max_gb else {
        return;
    };
    let bytes = facts.size_bytes as f64;
    if bytes <= max * GB {
        return;
    }
    // a computer that counts in 1024s still calls this one under the limit
    let borderline = bytes <= max * GIB;
    out.push(finding(
        CheckId::FileSize,
        preset.severity(
            field,
            if borderline {
                Severity::Warn
            } else {
                Severity::Fail
            },
        ),
        if borderline {
            "File is right at the size limit"
        } else {
            "File is too big"
        },
        format!(
            "Your file is {:.1} GB. {}",
            bytes / GB,
            preset.asks_for(field, &preset.wants(field))
        ),
        "The upload stops or is refused when a file is over the limit.",
        Some(
            "Export again at a lower bitrate, or in a smaller codec such as H.264 if they take it."
                .into(),
        ),
        vec![],
    ));
}

pub(super) fn multiple_streams(facts: &FileFacts, checked: &AudioFacts, out: &mut Vec<Finding>) {
    if facts.audio.len() <= 1 {
        return;
    }
    out.push(finding(
        CheckId::MultipleAudioStreams,
        Severity::Info,
        "Multiple audio streams",
        format!(
            "The file has {total} sound tracks. We checked track {} of {total} ({}, {}). The \
             others weren't checked.",
            checked.audio_index + 1,
            codec_name(&checked.codec),
            plural(usize::from(checked.channels), "channel", "channels"),
            total = facts.audio.len(),
        ),
        "Festivals usually play the first sound track, so make sure that's the main mix.",
        Some(
            "Drop extra tracks (stems, M&E) from the export unless the festival asked for them."
                .into(),
        ),
        vec![],
    ));
}

const AV_LENGTH_WARN: Seconds = 0.5;

/// sound that starts late is the sync card's business; this one compares
/// where the two end, both on the file's clock
pub(super) fn av_length(facts: &FileFacts, audio: &AudioAnalysis, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else { return };
    let Some(vd) = v.duration.filter(|d| *d > 0.0) else {
        return;
    };
    let first = v
        .start_time
        .into_iter()
        .chain(facts.audio.iter().filter_map(|a| a.start_time))
        .fold(f64::INFINITY, f64::min);
    let video_start = match (v.start_time, first.is_finite()) {
        (Some(s), true) => s - first,
        _ => 0.0,
    };
    let diff = audio.end() - (video_start + vd);
    // a track that's only shifted (same length, late start) or late but
    // trimmed to end with the picture is the sync card's business
    let lengths = audio.duration - vd;
    if diff.abs() <= AV_LENGTH_WARN || lengths.abs() <= AV_LENGTH_WARN {
        return;
    }
    let (which, by) = if diff < 0.0 {
        ("shorter", -diff)
    } else {
        ("longer", diff)
    };
    out.push(finding(
        CheckId::AudioVideoLength,
        Severity::Warn,
        "Sound and picture end at different times",
        format!(
            "The sound is {} {which} than the picture.",
            fmt_duration(by)
        ),
        if diff < 0.0 {
            "The end of the film plays in silence, or the sound cuts out before the credits finish."
        } else {
            "Sound carries on after the picture ends, which some players show as black."
        },
        Some("Trim sound and picture to end together and export the whole timeline.".into()),
        vec![],
    ));
}

/// the usual ISO 639-2 tags, in words
fn language_name(tag: &str) -> &str {
    match tag {
        "eng" => "English",
        "gle" => "Irish",
        "fra" | "fre" => "French",
        "deu" | "ger" => "German",
        "spa" => "Spanish",
        "ita" => "Italian",
        "por" => "Portuguese",
        "pol" => "Polish",
        "nld" | "dut" => "Dutch",
        "ara" => "Arabic",
        "zho" | "chi" => "Chinese",
        "jpn" => "Japanese",
        "ukr" => "Ukrainian",
        other => other,
    }
}

/// burnt-in text survives DCP conversion. a soft track needs separate handling
pub(super) fn subtitles(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let tracks = &facts.subtitles;
    let captions = facts.video.as_ref().is_some_and(|v| v.closed_captions);
    if tracks.is_empty() && !captions {
        return;
    }
    let languages: Vec<&str> = tracks
        .iter()
        .filter_map(|t| t.language.as_deref())
        .map(language_name)
        .collect();
    let mut parts = Vec::new();
    if !tracks.is_empty() {
        let mut p = plural(tracks.len(), "subtitle track", "subtitle tracks");
        if !languages.is_empty() {
            p.push_str(&format!(" ({})", languages.join(", ")));
        }
        parts.push(p);
    }
    if captions {
        parts.push("closed captions inside the picture stream".to_string());
    }
    let cinema = preset.for_cinema();
    out.push(finding(
        CheckId::Subtitles,
        if cinema {
            Severity::Warn
        } else {
            Severity::Info
        },
        "Subtitles are a separate track",
        format!("The file carries {}.", parts.join(" and ")),
        if cinema {
            "A DCP and most festival players only show subtitles that are part of the \
             picture, so these won't appear on the screen."
        } else {
            "Some screening platforms ignore subtitle tracks, so judges may not see them."
        },
        Some(
            "If the film needs subtitles, burn them into the picture when you export, or \
             send an .srt file if the festival asks for one."
                .into(),
        ),
        vec![],
    ));
}

pub(super) fn fast_start(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    if preset.for_cinema() || facts.fast_start != Some(false) {
        return;
    }
    // Vimeo, YouTube and FilmFreeway re-encode what they're given, so this
    // only bites when the file itself is played from a link
    out.push(finding(
        CheckId::FastStart,
        Severity::Info,
        "Slow to start when played from a link",
        "The file's index sits at the end, after the picture and sound.".into(),
        "Upload sites re-encode the file, so they don't mind. But if you share the file itself \
         (Dropbox, Drive, your own site), a player has to download all of it before it can start.",
        Some("Fix can move the index to the front in seconds, or tick Fast Start / Web optimised when exporting.".into()),
        vec![],
    ));
}

const SYNC_WARN: Seconds = 0.1;

pub(super) fn sound_sync(facts: &FileFacts, stream: Option<&AudioFacts>, out: &mut Vec<Finding>) {
    let (Some(v), Some(a)) = (&facts.video, stream) else {
        return;
    };
    let (Some(vs), Some(as_)) = (v.start_time, a.start_time) else {
        return;
    };
    let diff = as_ - vs;
    // a frame's worth or two is the AAC encoder's priming, nobody hears it
    let frame = 1.0 / v.frame_rate.as_f64().max(1.0);
    if diff.abs() < SYNC_WARN.max(2.0 * frame) {
        return;
    }
    let (which, by) = if diff > 0.0 {
        ("after", diff)
    } else {
        ("before", -diff)
    };
    out.push(finding(
        CheckId::SoundSync,
        Severity::Warn,
        "Sound and picture don't start together",
        format!("The sound is set to start {} {which} the picture.", fmt_duration(by)),
        "Good players use the timestamps and stay in sync, but upload sites, DCP tools and \
         editors often line both up at zero, and the whole film plays out of sync.",
        Some("Export again from your editor's timeline rather than re-wrapping the file in another tool.".into()),
        vec![],
    ));
}
