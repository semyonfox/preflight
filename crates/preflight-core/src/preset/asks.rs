use serde::Serialize;

use crate::vocab::{self, FIELDS, Field};

use super::{Preset, size};

#[derive(Debug, Clone, Serialize)]
pub struct Named {
    pub name: String,
    pub also: Vec<&'static str>,
}

/// one line of a preset as a person reads it. nothing in `names` or `text`
/// means the festival doesn't state it
#[derive(Debug, Clone, Serialize)]
pub struct Ask {
    pub field: Field,
    pub label: &'static str,
    pub names: Vec<Named>,
    pub text: Option<String>,
    pub recommended: bool,
}

pub(crate) fn number(n: f64) -> String {
    let s = format!("{n:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn or(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

/// "1920 x 1080" for 1080, the way sheets write it, or the bare height
pub(crate) fn height_name(height: u32) -> String {
    vocab::choices(Field::Resolution)
        .iter()
        .find(|c| size(c.id).is_some_and(|(w, h)| h == height && w * 9 == h * 16))
        .map_or_else(|| format!("{height} lines"), |c| c.name.to_string())
}

impl Preset {
    /// what a preset stores for a field you pick from a list
    pub(super) fn stored(&self, field: Field) -> Vec<String> {
        let height = |h: Option<u32>| {
            h.map(|h| {
                vocab::choices(Field::Resolution)
                    .iter()
                    .find(|c| c.name == height_name(h))
                    .map_or_else(|| h.to_string(), |c| c.id.to_string())
            })
            .into_iter()
            .collect()
        };
        match field {
            Field::FileType => self.file.types.clone(),
            Field::VideoCodec => self.video.preferred_codecs.clone(),
            Field::AlsoAccepted => self.video.accepted_codecs.clone(),
            Field::Resolution => self.video.frame_sizes.clone(),
            Field::SmallestResolution => height(self.video.min_height),
            Field::LargestResolution => height(self.video.max_height),
            Field::FrameRate => self.video.frame_rates.iter().map(|r| number(*r)).collect(),
            Field::Scan if self.video.progressive_only => vec!["progressive".into()],
            Field::AudioCodec => self.audio.accepted_codecs.clone(),
            Field::Channels => self.audio.accepted_layouts.clone(),
            Field::SampleRate => self
                .audio
                .sample_rates
                .iter()
                .map(ToString::to_string)
                .collect(),
            _ => vec![],
        }
    }

    pub(crate) fn prefers_codecs(&self) -> String {
        or(&self.names(Field::VideoCodec))
    }

    fn names(&self, field: Field) -> Vec<String> {
        vocab::ids_of(field, &self.stored(field))
            .iter()
            .map(|id| vocab::name_of(field, id))
            .collect()
    }

    /// what the festival asks for in one field, for a sentence
    pub(crate) fn wants(&self, field: Field) -> String {
        match field {
            Field::VideoCodec => {
                let mut all = self.names(Field::VideoCodec);
                for n in self.names(Field::AlsoAccepted) {
                    if !all.contains(&n) {
                        all.push(n);
                    }
                }
                or(&all)
            }
            Field::FrameRate => {
                let rates: Vec<String> =
                    self.video.frame_rates.iter().map(|r| number(*r)).collect();
                format!("{} fps", or(&rates))
            }
            _ => match self.limits(field) {
                Some(text) => text,
                None => or(&self.names(field)),
            },
        }
    }

    fn limits(&self, field: Field) -> Option<String> {
        let (v, a) = (&self.video, &self.audio);
        match field {
            Field::Resolution if v.cinema_container => {
                Some("a cinema frame, 1.85 flat or 2.39 scope".into())
            }
            Field::Resolution => match (v.min_height, v.max_height) {
                (None, None) => None,
                (Some(min), None) => Some(format!("at least {}", height_name(min))),
                (None, Some(max)) => Some(format!("{} at most", height_name(max))),
                (Some(min), Some(max)) => Some(format!(
                    "at least {} and at most {}",
                    height_name(min),
                    height_name(max)
                )),
            },
            Field::Bitrate => match (v.min_mbps, v.max_mbps) {
                (None, None) => None,
                (Some(a), Some(b)) if a == b => Some(format!("about {} Mb/s", number(a))),
                (Some(a), Some(b)) => Some(format!("{} to {} Mb/s", number(a), number(b))),
                (Some(a), None) => Some(format!("at least {} Mb/s", number(a))),
                (None, Some(b)) => Some(format!("{} Mb/s at most", number(b))),
            },
            Field::FileSize => self
                .file
                .max_gb
                .map(|gb| format!("a file no bigger than {} GB", number(gb))),
            Field::Loudness => a.target_lufs.map(|t| match a.tolerance_lu {
                Some(tol) => format!("{} LUFS, give or take {}", number(t), number(tol)),
                None => format!("{} LUFS", number(t)),
            }),
            Field::TruePeak => a
                .max_true_peak_dbtp
                .map(|p| format!("peaks no higher than {} dBTP", number(p))),
            _ => None,
        }
    }
}

pub fn asks(preset: &Preset) -> Vec<Ask> {
    FIELDS
        .iter()
        .filter(|f| {
            !matches!(
                f.field,
                Field::SmallestResolution | Field::LargestResolution
            )
        })
        .map(|f| Ask {
            field: f.field,
            label: f.label,
            names: vocab::ids_of(f.field, &preset.stored(f.field))
                .iter()
                .map(|id| Named {
                    name: vocab::name_of(f.field, id),
                    also: f
                        .choices
                        .iter()
                        .find(|c| c.id == id)
                        .map(|c| c.also.iter().take(3).copied().collect())
                        .unwrap_or_default(),
                })
                .collect(),
            text: preset.limits(f.field),
            recommended: preset.only_recommends(f.field),
        })
        .filter(|a| a.field != Field::AlsoAccepted || !a.names.is_empty())
        .collect()
}
