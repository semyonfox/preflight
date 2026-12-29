use std::path::{Path, PathBuf};

use crate::preset::Preset;
use crate::report::Report;

use super::output::{FileType, Output, SoundFormat, VideoFormat};
use super::{FixId, checked_stream};

/// where the fixed copy goes. never an existing file: " - fixed",
/// " - fixed 2", and so on
pub fn output_path(src: &Path, report: &Report, preset: &Preset) -> PathBuf {
    output_path_for(src, report, preset, &Output::default())
}

pub fn output_path_for(src: &Path, report: &Report, preset: &Preset, output: &Output) -> PathBuf {
    let ext = output_ext(src, report, preset, output);
    copy_named(src, output, "fixed", ext)
}

pub fn copy_path(report: &Report, preset: &Preset, ids: &[FixId], output: &Output) -> PathBuf {
    if ids.contains(&FixId::Convert) {
        convert_path(&report.file.path, output)
    } else {
        output_path_for(&report.file.path, report, preset, output)
    }
}

/// conversion names include the codec, so a converted copy is recognisable beside the original
pub fn convert_path(src: &Path, output: &Output) -> PathBuf {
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
    copy_named(src, output, label, if mp4 { "mp4" } else { "mov" })
}

/// a free name for a copy, "film - label.ext", beside the film or in the
/// chosen folder. copying a fixed copy again makes "x - fixed 2", not
/// "x - fixed - fixed"
fn copy_named(src: &Path, output: &Output, label: &str, ext: &str) -> PathBuf {
    let dir = output
        .folder
        .as_deref()
        .unwrap_or(src.parent().unwrap_or(Path::new(".")));
    let stem = film_stem(src);
    free_path(&dir.join(format!("{} - {label}.{ext}", base_stem(&stem))))
}

pub(super) fn film_stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "film".into())
}

pub(super) fn base_stem(stem: &str) -> &str {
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

pub(super) fn free_path(path: &Path) -> PathBuf {
    if !taken(path) {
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
        .find(|p| !taken(p))
        .unwrap_or_else(|| path.to_path_buf())
}

/// a broken symlink takes the name too: `exists` follows it and says no
fn taken(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

fn source_fits_mp4(report: &Report) -> bool {
    report
        .file
        .video
        .as_ref()
        .is_none_or(|v| matches!(v.codec.as_str(), "h264" | "hevc"))
}

/// mp4 only for a screener-style delivery that started as mp4; everything
/// else is mov, which takes PCM and ProRes as well as H.264
fn output_ext(src: &Path, report: &Report, preset: &Preset, output: &Output) -> &'static str {
    // ADR-0004
    let picture_fits =
        output.video.fits_mp4() || (output.video == VideoFormat::Auto && source_fits_mp4(report));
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
    // `container` still falls back to mov when a copied picture can't fit
    let types = &preset.file.types;
    let listed = |t: &str| types.iter().any(|x| x == t);
    let delivery = !preset.wants_prores() && output.sound != SoundFormat::Pcm;
    if listed("mp4") && delivery && !(listed("mov") && listed(&ext)) {
        return "mp4";
    }
    let screener = !preset.wants_prores() && !preset.accepts_pcm();
    let source_mp4 = matches!(ext.as_str(), "mp4" | "m4v");
    let pcm_audio = checked_stream(report).is_some_and(|s| s.codec.starts_with("pcm_"));
    if screener && source_mp4 && !pcm_audio && fits {
        "mp4"
    } else {
        "mov"
    }
}

/// whether the copy can be the mp4 `out` asks for: a mov path to use
/// instead when it can't, and whether it's an mp4 after all
pub(super) fn container(report: &Report, ids: &[FixId], out: &Path) -> (Option<PathBuf>, bool) {
    let reencodes = ids.iter().any(|i| i.reencodes_video());
    let copied_fits = source_fits_mp4(report);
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
