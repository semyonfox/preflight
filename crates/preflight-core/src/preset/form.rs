use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::vocab::{self, FIELDS, Field};

use super::{Preset, Screen, size};

/// a preset as the edit screen holds it: choices by id, numbers by name
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Form {
    pub name: String,
    pub source: String,
    pub screen: Option<Screen>,
    pub reminders: Vec<String>,
    pub recommended: Vec<Field>,
    pub picks: BTreeMap<Field, Vec<String>>,
    pub numbers: Numbers,
    pub allow_hdr: bool,
    pub cinema_container: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Numbers {
    pub min_mbps: Option<f64>,
    pub max_mbps: Option<f64>,
    pub max_gb: Option<f64>,
    pub target_lufs: Option<f64>,
    pub tolerance_lu: Option<f64>,
    pub max_true_peak_dbtp: Option<f64>,
}

fn filled(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// a height from "1920x1080", or from a bare "400"
fn height(id: Option<&String>) -> Option<u32> {
    let id = id?;
    size(id).map(|(_, h)| h).or_else(|| id.parse().ok())
}

impl Form {
    pub fn of(p: &Preset) -> Self {
        let picks = FIELDS
            .iter()
            .map(|f| (f.field, vocab::ids_of(f.field, &p.stored(f.field))))
            .filter(|(_, ids)| !ids.is_empty())
            .collect();
        Self {
            name: p.name.clone(),
            source: p.source.clone().unwrap_or_default(),
            screen: p.screen,
            reminders: p.reminders.clone(),
            recommended: p.recommended.clone(),
            picks,
            numbers: Numbers {
                min_mbps: p.video.min_mbps,
                max_mbps: p.video.max_mbps,
                max_gb: p.file.max_gb,
                target_lufs: p.audio.target_lufs,
                tolerance_lu: p.audio.tolerance_lu,
                max_true_peak_dbtp: p.audio.max_true_peak_dbtp,
            },
            allow_hdr: p.video.allow_hdr,
            cinema_container: p.video.cinema_container,
        }
    }

    fn stored(&self, field: Field) -> Vec<String> {
        let mut out = Vec::new();
        for id in self.picks.get(&field).into_iter().flatten() {
            for v in vocab::stored_for(field, id) {
                if !out.contains(&v) {
                    out.push(v);
                }
            }
        }
        out
    }

    fn numeric<T: std::str::FromStr>(&self, field: Field) -> Vec<T> {
        self.stored(field)
            .iter()
            .filter_map(|v| v.parse().ok())
            .collect()
    }

    /// writes the form over `p`, leaving what the form doesn't show
    pub fn apply(&self, p: &mut Preset) {
        p.name = self.name.trim().to_string();
        p.source = filled(&self.source);
        p.screen = self.screen;
        p.reminders = self.reminders.iter().filter_map(|r| filled(r)).collect();
        p.recommended = self.recommended.clone();
        p.file.types = self.stored(Field::FileType);
        p.file.max_gb = self.numbers.max_gb;

        let v = &mut p.video;
        v.preferred_codecs = self.stored(Field::VideoCodec);
        v.accepted_codecs = self.stored(Field::AlsoAccepted);
        v.frame_sizes = self.stored(Field::Resolution);
        v.min_height = height(self.stored(Field::SmallestResolution).first());
        v.max_height = height(self.stored(Field::LargestResolution).first());
        v.frame_rates = self.numeric(Field::FrameRate);
        v.progressive_only = !self.stored(Field::Scan).is_empty();
        v.min_mbps = self.numbers.min_mbps;
        v.max_mbps = self.numbers.max_mbps;
        v.allow_hdr = self.allow_hdr;
        v.cinema_container = self.cinema_container;

        let a = &mut p.audio;
        a.accepted_codecs = self.stored(Field::AudioCodec);
        a.accepted_layouts = self.stored(Field::Channels);
        a.sample_rates = self.numeric(Field::SampleRate);
        // sheets write 23 LUFS and mean -23
        a.target_lufs = self.numbers.target_lufs.map(|t| -t.abs());
        a.tolerance_lu = self.numbers.tolerance_lu;
        a.max_true_peak_dbtp = self.numbers.max_true_peak_dbtp;
    }
}
