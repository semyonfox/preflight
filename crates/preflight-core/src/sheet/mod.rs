//! reads a festival's technical sheet, pasted as text, into the fields of a
//! preset. it only matches words and numbers: what it doesn't understand is
//! handed back, never guessed at

mod numbers;
mod reader;
mod segment;
#[cfg(test)]
mod tests;
mod tokens;
mod words;

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::preset::Numbers;
use crate::vocab::{self, Field};

use self::segment::{Codec, Context};
use self::tokens::{segments, tokens};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Why {
    /// nothing in it matched a field
    NothingFound,
    /// some of it filled a field, the rest is for a person to read
    PartlyRead,
    /// says what they don't take, and a preset lists what they do
    Refuses,
    /// another line already gave a different number
    Differs,
    /// about a DCP, which isn't what a preset checks
    Dcp,
}

#[derive(Debug, Clone, Serialize)]
pub struct Leftover {
    pub text: String,
    pub why: Why,
    /// has a number or a technical word in it, so it may be a rule
    pub rule: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Reading {
    pub picks: BTreeMap<Field, Vec<String>>,
    pub numbers: Numbers,
    pub recommended: Vec<Field>,
    /// the ones that look like rules first
    pub leftovers: Vec<Leftover>,
}

pub fn read(text: &str) -> Reading {
    let mut out = Reading::default();
    let mut context = Context::default();
    let mut codecs: Vec<(String, Codec)> = Vec::new();
    let (mut asked, mut suggested) = (BTreeSet::new(), BTreeSet::new());
    for s in segments(text) {
        let found = segment::read(&s, &mut context);
        let mut fields: Vec<Field> = found
            .picks
            .iter()
            .map(|(f, _)| match f {
                Field::SmallestResolution | Field::LargestResolution => Field::Resolution,
                f => *f,
            })
            .collect();
        for (field, id) in found.picks {
            let ids = out.picks.entry(field).or_default();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        if !found.codecs.is_empty() {
            fields.push(Field::VideoCodec);
        }
        codecs.extend(found.codecs);
        let mut why = found.why;
        for (field, slot, value) in found.numbers.slots(&mut out.numbers) {
            fields.push(field);
            match slot {
                Some(had) if *had != value => why = Some(Why::Differs),
                _ => *slot = Some(value),
            }
        }
        if found.recommends {
            suggested.extend(fields);
        } else {
            asked.extend(fields);
        }
        if let Some(why) = why {
            out.leftovers.push(Leftover {
                text: s.text.to_string(),
                why,
                rule: found.rule,
            });
        }
    }
    if let Some(rates) = out.picks.get_mut(&Field::FrameRate) {
        let rate = |id: &String| id.parse().unwrap_or(0.0);
        rates.sort_by(|a, b| f64::total_cmp(&rate(a), &rate(b)));
    }
    sort_codecs(codecs, &mut out.picks);
    one_kind_of_pcm(&mut out.picks);
    out.recommended = suggested.difference(&asked).copied().collect();
    out.leftovers.sort_by_key(|l| !l.rule);
    out
}

impl Numbers {
    /// each number that was read, beside the place it goes
    fn slots(self, into: &mut Numbers) -> Vec<(Field, &mut Option<f64>, f64)> {
        [
            (Field::Bitrate, &mut into.min_mbps, self.min_mbps),
            (Field::Bitrate, &mut into.max_mbps, self.max_mbps),
            (Field::FileSize, &mut into.max_gb, self.max_gb),
            (Field::Loudness, &mut into.target_lufs, self.target_lufs),
            (Field::Loudness, &mut into.tolerance_lu, self.tolerance_lu),
            (
                Field::TruePeak,
                &mut into.max_true_peak_dbtp,
                self.max_true_peak_dbtp,
            ),
        ]
        .into_iter()
        .filter_map(|(field, slot, value)| Some((field, slot, value?)))
        .collect()
    }
}

/// "ideally ProRes, else H.264": the ones they'd rather have, then the rest
fn sort_codecs(found: Vec<(String, Codec)>, picks: &mut BTreeMap<Field, Vec<String>>) {
    let best = [Codec::Preferred, Codec::Taken, Codec::Fallback]
        .into_iter()
        .find(|level| found.iter().any(|(_, l)| l == level));
    let (mut main, mut also) = (Vec::new(), Vec::new());
    for (id, level) in found {
        let list = if Some(level) == best {
            &mut main
        } else {
            &mut also
        };
        if !list.contains(&id) {
            list.push(id);
        }
    }
    also.retain(|id| !main.contains(id));
    // "ProRes" in passing, on a page that names the kinds it takes
    if main.iter().any(|id| id.starts_with("prores-")) {
        main.retain(|id| id != "prores");
    }
    for (field, ids) in [(Field::VideoCodec, main), (Field::AlsoAccepted, also)] {
        if !ids.is_empty() {
            picks.insert(field, ids);
        }
    }
}

/// "PCM, 24-bit" means only 24-bit
fn one_kind_of_pcm(picks: &mut BTreeMap<Field, Vec<String>>) {
    if let Some(ids) = picks.get_mut(&Field::AudioCodec)
        && ids.iter().any(|i| i.starts_with("pcm-"))
    {
        ids.retain(|i| i != "pcm");
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Matches {
    /// what the text says, ready to add
    pub ids: Vec<String>,
    /// what it could turn into, best first
    pub suggestions: Vec<String>,
}

fn compact(text: &str) -> String {
    tokens(text).into_iter().map(|t| t.text).collect()
}

/// what someone typed or pasted into one field
pub fn match_field(field: Field, text: &str) -> Matches {
    let typed = compact(text);
    if typed.is_empty() {
        return Matches::default();
    }
    let mut ranked: Vec<(u8, &str)> = vocab::choices(field)
        .iter()
        .filter_map(|c| {
            let names = [c.id, c.name].into_iter().chain(c.also.iter().copied());
            names
                .map(compact)
                .filter_map(|n| match n {
                    n if n == typed => Some(0),
                    n if n.starts_with(&typed) => Some(1),
                    n if n.contains(&typed) => Some(2),
                    _ => None,
                })
                .min()
                .map(|rank| (rank, c.id))
        })
        .collect();
    ranked.sort_by_key(|(rank, _)| *rank);

    let same: &[Field] = match field {
        Field::VideoCodec | Field::AlsoAccepted => &[Field::VideoCodec, Field::AlsoAccepted],
        Field::Resolution | Field::SmallestResolution | Field::LargestResolution => &[
            Field::Resolution,
            Field::SmallestResolution,
            Field::LargestResolution,
        ],
        _ => &[field],
    };
    let label = vocab::FIELDS
        .iter()
        .find(|f| f.field == field)
        .map_or("", |f| f.label);
    let found = read(&format!("{label}: {text}"));
    let mut ids: Vec<String> = same
        .iter()
        .filter_map(|f| found.picks.get(f))
        .flatten()
        .cloned()
        .collect();
    // "2K" is the name of three frames, and all three count
    let exact = ranked.iter().filter(|(rank, _)| *rank == 0);
    let exact: Vec<String> = exact.map(|(_, id)| (*id).to_string()).collect();
    if !exact.is_empty() {
        ids = exact;
    }
    Matches {
        ids,
        suggestions: ranked.into_iter().map(|(_, id)| id.to_string()).collect(),
    }
}
