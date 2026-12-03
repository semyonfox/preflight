//! what a festival or platform wants, as data. bundled presets live in
//! ../presets/*.toml and are compiled in with include_str!

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    /// kebab-case, what --preset takes, e.g. "galway-fleadh"
    pub id: String,
    pub name: String,
    /// one line for the destination picker, e.g. "ProRes or H.264, 1080p+"
    pub summary: Option<String>,
    /// where the spec came from, so a user can check it
    pub source: Option<String>,
    /// caveats: what the festival didn't publish and we assumed
    pub notes: Option<String>,
    pub video: VideoSpec,
    pub audio: AudioSpec,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VideoSpec {
    /// ffprobe codec_name values the spec prefers, e.g. ["prores"]
    pub preferred_codecs: Vec<String>,
    /// also acceptable besides the preferred ones. with both lists empty
    /// any codec passes; otherwise a codec in neither list fails
    pub accepted_codecs: Vec<String>,
    /// exact rates accepted; empty means any. 23.976 is not 24
    pub frame_rates: Vec<f64>,
    pub min_height: Option<u32>,
    pub progressive_only: bool,
    /// HDR (PQ or HLG) is only accepted when a spec says so
    pub allow_hdr: bool,
    /// played straight on a cinema projector, so the frame has to be one of
    /// the DCI ones: 1.85 flat or 2.39 scope, at 2K or 4K
    pub cinema_container: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AudioSpec {
    pub target_lufs: Option<f64>,
    /// ± around target_lufs; 1.0 if unset
    pub tolerance_lu: Option<f64>,
    pub max_true_peak_dbtp: Option<f64>,
    /// empty means any
    pub sample_rates: Vec<u32>,
    /// ffmpeg layout names, e.g. ["stereo", "5.1", "5.1(side)"]; empty
    /// means any
    pub accepted_layouts: Vec<String>,
    /// ffprobe codec_name values, e.g. ["pcm_s16le", "pcm_s24le"]; empty
    /// means any
    pub accepted_codecs: Vec<String>,
}

/// contract:
/// - bundled(): parses every TOML under ../presets via include_str!; a
///   malformed bundled file is a programming error and may panic, and a unit
///   test must parse all of them and check ids are unique and kebab-case
/// - load(): a bundled id first, then a filesystem path; otherwise
///   Error::UnknownPreset. a path that exists but can't be read, fails to
///   parse, has a key we don't know (a typo would silently drop a check) or
///   a number out of range is Error::Preset with the path and the reason
/// - codec and layout names are lowercased on load, so every comparison
///   downstream can be exact
/// - the five bundled presets to write (facts from the festivals' own
///   pages, caveats in `notes`):
///   - galway-fleadh — source https://filmfreeway.com/GalwayFilmFleadh.
///     prores preferred (422 / 422 LT), h264 accepted; 24 or 25 fps only;
///     min_height 1080; progressive. festival makes the DCP from your file.
///     loudness not published: assume −23 LUFS ±2, true peak −1 dBTP, say
///     so in notes. 48 kHz. stereo or 5.1. audio codecs any.
///   - cork — source https://corkfilmfest.org/submissions/. DCP for cinema
///     (festival will make one from ProRes), h264 1080p for online; so
///     prores preferred, h264 accepted; 24 or 25; min_height 1080; same
///     loudness assumption as above. 48 kHz. stereo or 5.1.
///   - online-screener — a judging/screener file: h264 or hevc accepted,
///     any frame rate, min_height 1080, progressive, no loudness target
///     (platforms normalise), true peak −1 dBTP, 48 kHz or 44.1 kHz,
///     stereo. notes: for the link you submit, not the exhibition copy.
///   - festival-master — the file a lab or festival turns into a DCP:
///     prores preferred, dnxhd/dnxhr accepted; 24 or 25; min_height 1080;
///     progressive; pcm codecs only (pcm_s16le, pcm_s24le, pcm_s32le,
///     pcm_f32le); 48 kHz; stereo, 5.1, 5.1(side); −23 LUFS ±1,
///     −1 dBTP. notes: there's no LUFS standard for cinema, −23 keeps you
///     consistent with other shorts and TV delivery; cinema mixes are
///     checked by ear in the room.
///   - cinema-screening — a file a cinema plays on its own projector, no
///     DCP: like cork but h264 and hevc accepted too, and cinema_container,
///     so the frame has to be DCI flat or scope (rules::cinema_fit)
pub fn bundled() -> Vec<Preset> {
    BUNDLED
        .iter()
        .map(|(file, text)| match parse(text) {
            Ok(preset) => preset,
            Err(e) => panic!("bundled preset {file} is malformed: {e}"),
        })
        .collect()
}

fn parse(text: &str) -> std::result::Result<Preset, String> {
    let mut p: Preset = toml::from_str(text).map_err(|e| e.to_string())?;
    let lower = |v: &mut Vec<String>| v.iter_mut().for_each(|s| *s = s.to_ascii_lowercase());
    lower(&mut p.video.preferred_codecs);
    lower(&mut p.video.accepted_codecs);
    lower(&mut p.audio.accepted_codecs);
    lower(&mut p.audio.accepted_layouts);
    // TOML can't write 24000/1001, and specs write it 23.98: snap the
    // 1000/1001 family to its exact value so a 23.976 film matches
    for r in &mut p.video.frame_rates {
        for base in [24.0, 30.0, 48.0, 60.0, 120.0] {
            let ntsc = base * 1000.0 / 1001.0;
            if (*r - ntsc).abs() < 0.01 {
                *r = ntsc;
            }
        }
    }
    check(&p)?;
    Ok(p)
}

/// numbers a rule would turn into nonsense: a target without its minus
/// sign, a tolerance of zero, a rate of nothing
fn check(p: &Preset) -> std::result::Result<(), String> {
    let a = &p.audio;
    if let Some(t) = a.target_lufs
        && !(-70.0..=0.0).contains(&t)
    {
        return Err(format!(
            "target_lufs = {t} is out of range: loudness targets are negative, for example -23"
        ));
    }
    if let Some(t) = a.tolerance_lu
        && !(t > 0.0 && t <= 20.0)
    {
        return Err(format!(
            "tolerance_lu = {t} is out of range: it's the ± around the target, for example 1"
        ));
    }
    if let Some(t) = a.max_true_peak_dbtp
        && !(-30.0..=3.0).contains(&t)
    {
        return Err(format!(
            "max_true_peak_dbtp = {t} is out of range: the usual limit is -1 or -2"
        ));
    }
    if let Some(r) = p
        .video
        .frame_rates
        .iter()
        .find(|r| !(**r > 0.0 && **r <= 1000.0))
    {
        return Err(format!("frame_rates has {r}, which isn't a frame rate"));
    }
    if a.sample_rates.contains(&0) {
        return Err("sample_rates has 0, which isn't a sample rate".into());
    }
    Ok(())
}

pub fn load(id_or_path: &str) -> Result<Preset> {
    if let Some(preset) = bundled().into_iter().find(|p| p.id == id_or_path) {
        return Ok(preset);
    }
    let path = Path::new(id_or_path);
    if !path.is_file() {
        return Err(Error::UnknownPreset(id_or_path.to_string()));
    }
    let fail = |cause: String| Error::Preset {
        path: path.display().to_string(),
        cause,
    };
    let text = fs::read_to_string(path).map_err(|e| fail(e.to_string()))?;
    parse(&text).map_err(fail)
}

const BUNDLED: &[(&str, &str)] = &[
    (
        "galway-fleadh.toml",
        include_str!("../presets/galway-fleadh.toml"),
    ),
    ("cork.toml", include_str!("../presets/cork.toml")),
    (
        "online-screener.toml",
        include_str!("../presets/online-screener.toml"),
    ),
    (
        "festival-master.toml",
        include_str!("../presets/festival-master.toml"),
    ),
    (
        "cinema-screening.toml",
        include_str!("../presets/cinema-screening.toml"),
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn presets_dir() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("presets")
    }

    fn is_kebab(s: &str) -> bool {
        !s.is_empty()
            && !s.starts_with('-')
            && !s.ends_with('-')
            && !s.contains("--")
            && s.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    }

    #[test]
    fn all_bundled_parse_with_kebab_unique_ids_matching_file_stem() {
        let presets = bundled();
        assert_eq!(presets.len(), 5);
        let mut ids: Vec<&str> = presets.iter().map(|p| p.id.as_str()).collect();
        for ((file, _), preset) in BUNDLED.iter().zip(&presets) {
            assert!(is_kebab(&preset.id), "{} is not kebab-case", preset.id);
            assert_eq!(file.strip_suffix(".toml"), Some(preset.id.as_str()));
            assert!(preset.source.as_deref().is_some_and(|s| !s.is_empty()));
            assert!(preset.notes.as_deref().is_some_and(|s| !s.is_empty()));
        }
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), presets.len(), "duplicate preset ids");
    }

    #[test]
    fn every_toml_in_presets_dir_is_bundled() {
        let mut on_disk: Vec<String> = fs::read_dir(presets_dir())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".toml"))
            .collect();
        on_disk.sort();
        let mut listed: Vec<String> = BUNDLED.iter().map(|(f, _)| f.to_string()).collect();
        listed.sort();
        assert_eq!(on_disk, listed);
    }

    // serde ignores unknown keys, so a typo like `min_heigth` would silently
    // drop a check. round-tripping through Preset must keep every key
    #[test]
    fn kebab_check_rejects_bad_ids() {
        assert!(is_kebab("galway-fleadh"));
        assert!(!is_kebab("Galway"));
        assert!(!is_kebab("galway_fleadh"));
        assert!(!is_kebab("-cork"));
        assert!(!is_kebab(""));
    }

    #[test]
    fn load_bundled_id() {
        let p = load("festival-master").unwrap();
        assert_eq!(p.id, "festival-master");
        assert_eq!(p.video.preferred_codecs, ["prores"]);
        assert_eq!(p.video.frame_rates, [24.0, 25.0, 30.0]);
        assert_eq!(p.audio.target_lufs, Some(-23.0));
        assert_eq!(p.audio.tolerance_lu, Some(1.0));
        assert_eq!(p.audio.sample_rates, [48000]);
        assert!(
            p.audio
                .accepted_codecs
                .iter()
                .all(|c| c.starts_with("pcm_"))
        );
    }

    #[test]
    fn spec_values_match_contract() {
        let fleadh = load("galway-fleadh").unwrap();
        assert_eq!(fleadh.video.accepted_codecs, ["h264"]);
        assert_eq!(fleadh.video.min_height, Some(1080));
        assert!(fleadh.video.progressive_only);
        assert_eq!(fleadh.audio.tolerance_lu, Some(2.0));
        assert_eq!(fleadh.audio.max_true_peak_dbtp, Some(-1.0));
        assert!(fleadh.audio.accepted_codecs.is_empty());

        let screener = load("online-screener").unwrap();
        assert!(screener.video.frame_rates.is_empty());
        assert_eq!(screener.audio.target_lufs, None);
        assert_eq!(screener.audio.sample_rates, [48000, 44100]);
        assert_eq!(screener.audio.accepted_layouts, ["stereo"]);
    }

    #[test]
    fn load_path_to_bundled_file() {
        let path = presets_dir().join("cork.toml");
        let p = load(path.to_str().unwrap()).unwrap();
        assert_eq!(p.id, "cork");
    }

    #[test]
    fn load_unknown_is_unknown_preset() {
        match load("nope") {
            Err(Error::UnknownPreset(id)) => assert_eq!(id, "nope"),
            other => panic!("expected UnknownPreset, got {other:?}"),
        }
    }

    #[test]
    fn load_malformed_path_is_preset_error_with_path() {
        let dir = std::env::temp_dir().join(format!("preflight-preset-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("broken.toml");
        fs::write(&path, "id = \"broken\"\nname = [unclosed\n").unwrap();
        let result = load(path.to_str().unwrap());
        fs::remove_dir_all(&dir).ok();
        match result {
            Err(Error::Preset { path: p, .. }) => assert_eq!(p, path.display().to_string()),
            other => panic!("expected Preset error, got {other:?}"),
        }
    }

    /// a custom file with `body` under a minimal valid header
    fn load_custom(name: &str, body: &str) -> Result<Preset> {
        let dir =
            std::env::temp_dir().join(format!("preflight-preset-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.toml"));
        fs::write(&path, format!("id = \"{name}\"\nname = \"x\"\n{body}")).unwrap();
        let result = load(path.to_str().unwrap());
        fs::remove_dir_all(&dir).ok();
        result
    }

    fn cause(r: Result<Preset>) -> String {
        match r {
            Err(Error::Preset { cause, .. }) => cause,
            other => panic!("expected a Preset error, got {other:?}"),
        }
    }

    #[test]
    fn a_misspelt_key_is_an_error_not_a_skipped_check() {
        let c = cause(load_custom("typo", "[video]\nmin_heigth = 2160\n[audio]\n"));
        assert!(c.contains("min_heigth"), "{c}");
    }

    #[test]
    fn numbers_a_rule_would_misread_are_refused() {
        let audio = |line: &str| load_custom("nums", &format!("[video]\n[audio]\n{line}\n"));
        assert!(cause(audio("target_lufs = 23")).contains("target_lufs"));
        assert!(cause(audio("target_lufs = nan")).contains("target_lufs"));
        assert!(cause(audio("tolerance_lu = -1")).contains("tolerance_lu"));
        assert!(cause(audio("tolerance_lu = 0")).contains("tolerance_lu"));
        assert!(cause(audio("max_true_peak_dbtp = nan")).contains("max_true_peak_dbtp"));
        assert!(cause(audio("sample_rates = [0]")).contains("sample_rates"));
        let fps = load_custom("fps", "[video]\nframe_rates = [0.0]\n[audio]\n");
        assert!(cause(fps).contains("frame_rates"));
        assert!(audio("target_lufs = -23\ntolerance_lu = 1").is_ok());
    }

    #[test]
    fn rates_written_like_a_spec_snap_to_the_exact_ntsc_rate() {
        let p = load_custom(
            "ntsc",
            "[video]\nframe_rates = [23.98, 29.97, 25.0]\n[audio]\n",
        )
        .unwrap();
        assert!((p.video.frame_rates[0] - 24000.0 / 1001.0).abs() < 1e-12);
        assert!((p.video.frame_rates[1] - 30000.0 / 1001.0).abs() < 1e-12);
        assert_eq!(p.video.frame_rates[2], 25.0);
    }

    #[test]
    fn codec_and_layout_names_are_lowercased() {
        let p = load_custom(
            "case",
            "[video]\npreferred_codecs = [\"ProRes\"]\n[audio]\naccepted_codecs = [\"PCM_S24LE\"]\naccepted_layouts = [\"Stereo\"]\n",
        )
        .unwrap();
        assert_eq!(p.video.preferred_codecs, ["prores"]);
        assert_eq!(p.audio.accepted_codecs, ["pcm_s24le"]);
        assert_eq!(p.audio.accepted_layouts, ["stereo"]);
    }

    #[test]
    fn a_file_that_isnt_text_names_the_preset() {
        let dir = std::env::temp_dir().join(format!("preflight-preset-bin-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("utf16.toml");
        fs::write(&path, [0xff, 0xfe, b'i', 0, b'd', 0]).unwrap();
        let result = load(path.to_str().unwrap());
        fs::remove_dir_all(&dir).ok();
        match result {
            Err(Error::Preset { path: p, .. }) => assert_eq!(p, path.display().to_string()),
            other => panic!("expected Preset error, got {other:?}"),
        }
    }
}
