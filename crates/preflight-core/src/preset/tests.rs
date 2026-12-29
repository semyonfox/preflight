use super::bundled::BUNDLED;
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
    assert_eq!(presets.len(), 12);
    let mut ids: Vec<&str> = presets.iter().map(|p| p.id.as_str()).collect();
    for ((file, _), preset) in BUNDLED.iter().zip(&presets) {
        assert!(is_kebab(&preset.id), "{} is not kebab-case", preset.id);
        assert_eq!(file.strip_suffix(".toml"), Some(preset.id.as_str()));
        let published = matches!(preset.kind, Kind::Festival | Kind::Upload);
        assert_eq!(
            published,
            preset.source.is_some() && preset.read_on.is_some() && preset.covers.is_some(),
            "{}: rules from a festival say where and when they were read",
            preset.id
        );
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

fn load_custom(name: &str, body: &str) -> Result<Preset> {
    let dir = std::env::temp_dir().join(format!("preflight-preset-{name}-{}", std::process::id()));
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

#[test]
fn a_bundled_preset_survives_the_edit_screen() {
    for p in bundled() {
        let mut back = p.clone();
        Form::of(&p).apply(&mut back);
        let text = |p: &Preset| toml::to_string(p).unwrap();
        assert_eq!(
            parse(&text(&back)).map(|b| text(&b)),
            Ok(text(&p)),
            "{}",
            p.id
        );
    }
}

#[test]
fn your_presets_stay_in_their_folder_and_keep_their_names() {
    let dir = std::env::temp_dir().join(format!("preflight-library-{}", std::process::id()));
    let library = Library::new(dir.join("presets"));
    let form = |name: &str| Form {
        name: name.into(),
        ..Form::of(&load("cannes-shorts").unwrap())
    };
    let saved = library.save(&form("Féile na gCloch"), None).unwrap();
    assert!(saved.id.starts_with("my-"));
    assert!(library.save(&form("Féile na gCloch"), None).is_err());
    let shared = dir.join("shared.toml");
    library.export(&saved.id, &shared).unwrap();
    let copy = library.import(&shared).unwrap();
    assert_eq!(copy.name, "Féile na gCloch (2)");
    assert_eq!(copy.video.preferred_codecs, saved.video.preferred_codecs);
    assert!(library.load("my-../../x").is_err());
    assert!(library.delete("cannes-shorts").is_err());
    library.delete(&saved.id).unwrap();
    assert_eq!(library.list().len(), 1);
    fs::remove_dir_all(&dir).ok();
}
