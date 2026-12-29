use super::{Preset, parse};

macro_rules! presets {
    ($($id:literal),* $(,)?) => {
        pub(super) const BUNDLED: &[(&str, &str)] =
            &[$((concat!($id, ".toml"), include_str!(concat!("../../presets/", $id, ".toml")))),*];
    };
}

presets![
    "berlinale-screener",
    "berlinale-prores",
    "cannes-shorts",
    "venice-screener",
    "galway-fleadh",
    "cork",
    "cork-online",
    "filmfreeway",
    "vimeo",
    "online-screener",
    "festival-master",
    "cinema-screening",
];

pub fn bundled() -> Vec<Preset> {
    BUNDLED
        .iter()
        .map(|(file, text)| match parse(text) {
            Ok(preset) => preset,
            Err(e) => panic!("bundled preset {file} is malformed: {e}"),
        })
        .collect()
}
