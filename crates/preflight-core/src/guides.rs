//! how to fix each finding by hand, per editing app. the text lives in
//! guides.toml so it can be edited without touching code

use std::collections::BTreeMap;
use std::sync::OnceLock;

use crate::types::CheckId;

/// steps per editor id: "resolve", "premiere", "finalcut", "capcut", "other"
pub type Guide = BTreeMap<String, Vec<String>>;

pub const EDITORS: [&str; 5] = ["resolve", "premiere", "finalcut", "capcut", "other"];

/// display names, in the order a report lists them
pub const EDITOR_NAMES: [(&str, &str); 5] = [
    ("resolve", "DaVinci Resolve"),
    ("premiere", "Premiere Pro"),
    ("finalcut", "Final Cut Pro"),
    ("capcut", "CapCut"),
    ("other", "Any other app"),
];

const SOURCE: &str = include_str!("../guides.toml");

fn all() -> &'static BTreeMap<CheckId, Guide> {
    static GUIDES: OnceLock<BTreeMap<CheckId, Guide>> = OnceLock::new();
    GUIDES.get_or_init(|| {
        // the file is compiled in and covered by the tests below, so a parse
        // failure here is a build mistake, not a runtime condition
        toml::from_str(SOURCE).unwrap_or_default()
    })
}

pub fn guide(check: CheckId) -> Option<&'static Guide> {
    all().get(&check)
}

/// the steps for one editor, falling back to the generic ones
pub fn steps(check: CheckId, editor: &str) -> &'static [String] {
    guide(check)
        .and_then(|g| g.get(editor).or_else(|| g.get("other")))
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_parses_with_known_checks_and_editors() {
        let parsed: BTreeMap<CheckId, Guide> =
            toml::from_str(SOURCE).expect("guides.toml must parse");
        for (check, guide) in &parsed {
            for (editor, steps) in guide {
                assert!(
                    EDITORS.contains(&editor.as_str()),
                    "{check:?} has unknown editor {editor}"
                );
                assert!(!steps.is_empty(), "{check:?}/{editor} is empty");
                for s in steps {
                    assert!(
                        s.ends_with('.') || s.ends_with(')'),
                        "{check:?}/{editor}: {s}"
                    );
                }
            }
        }
    }

    // these checks only ever raise Info, and Info cards show no steps, so a
    // guide for them would be text nobody reads
    const INFO_ONLY: [CheckId; 4] = [
        CheckId::FastStart,
        CheckId::MultipleAudioStreams,
        CheckId::LoudnessRange,
        CheckId::FrozenFrames,
    ];

    #[test]
    fn every_check_has_a_guide_for_every_editor() {
        for check in CheckId::ALL {
            if INFO_ONLY.contains(&check) {
                assert!(guide(check).is_none(), "{check:?} is Info-only");
                continue;
            }
            let g = guide(check).unwrap_or_else(|| panic!("no guide for {check:?}"));
            for e in EDITORS {
                assert!(g.contains_key(e), "{check:?} has no {e} steps");
            }
        }
    }

    #[test]
    fn unknown_editor_falls_back_to_other() {
        assert_eq!(
            steps(CheckId::Loudness, "vegas"),
            steps(CheckId::Loudness, "other")
        );
        assert!(!steps(CheckId::Loudness, "resolve").is_empty());
    }
}
