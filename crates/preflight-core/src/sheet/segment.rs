use std::sync::LazyLock;

use crate::preset::{Numbers, size};
use crate::vocab::{FIELDS, Field};

use super::Why;
use super::numbers::{Bound, bound, rate_id, unit};
use super::reader::{Hit, Reader};
use super::tokens::{Segment, tokens};
use super::words::*;

/// how much a sheet wants a codec
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Codec {
    Preferred,
    Taken,
    Fallback,
}

/// what one line tells the next: "Audio:" on its own, or "We recommend:"
#[derive(Debug, Default)]
pub(super) struct Context {
    audio: bool,
    recommends: bool,
    /// a line that was only a field's name
    label: Option<Field>,
}

#[derive(Default)]
pub(super) struct Found {
    pub picks: Vec<(Field, String)>,
    pub codecs: Vec<(String, Codec)>,
    pub numbers: Numbers,
    pub recommends: bool,
    pub why: Option<Why>,
    pub rule: bool,
}

type Alias = (Vec<String>, Field, &'static str);

static ALIASES: LazyLock<Vec<Alias>> = LazyLock::new(|| {
    let mut all: Vec<Alias> = Vec::new();
    for f in FIELDS {
        // these three share their lists with another field
        if matches!(
            f.field,
            Field::AlsoAccepted | Field::SmallestResolution | Field::LargestResolution
        ) {
            continue;
        }
        for c in f.choices {
            // "PAL or NTSC" on a page means any television format, not a rate
            let names = std::iter::once(&c.name).chain(c.also);
            for name in names.filter(|n| !matches!(**n, "PAL" | "NTSC")) {
                let words = tokens(name).into_iter().map(|t| t.text).collect();
                all.push((words, f.field, c.id));
            }
        }
    }
    all
});

fn label(s: &Segment) -> Option<Field> {
    let text = format!(" {} ", words(s).join(" "));
    LABELS
        .iter()
        .find(|(l, _)| text.contains(&format!(" {l} ")))
        .map(|(_, f)| *f)
}

fn words<'a>(s: &'a Segment) -> Vec<&'a str> {
    s.tokens.iter().map(|t| t.text.as_str()).collect()
}

pub(super) fn read(s: &Segment, context: &mut Context) -> Found {
    let audio = s.tokens.iter().rev().find_map(|t| match t.text.as_str() {
        "audio" | "sound" => Some(true),
        "video" | "picture" | "image" => Some(false),
        _ => None,
    });
    let starts_audio = audio.unwrap_or(context.audio);
    let label = label(s).or(context.label);
    let mut r = Reader {
        s,
        claimed: vec![false; s.tokens.len()],
        hits: vec![],
        numbers: Numbers::default(),
        unchecked: false,
    };
    r.sizes();
    r.aliases(starts_audio || label == Some(Field::Channels));
    r.measures(starts_audio);
    r.rates(label);

    let refused = r.refused();
    let recommends_here = s.has(RECOMMEND);
    let mut found = Found {
        recommends: recommends_here || context.recommends,
        ..Found::default()
    };
    r.hits.sort_by_key(|h| h.from);
    let levels: Vec<Codec> = r.hits.iter().map(|h| r.level(h)).collect();
    let hits = std::mem::take(&mut r.hits);
    let mut any = r.numbers != Numbers::default();
    let mut dropped = false;
    let dcp = s.has(&["dcp", "dcps"]);
    let kinds = hits.iter().any(|h| h.id.starts_with("prores-"));
    let prefers = levels.contains(&Codec::Preferred);
    for (h, level) in hits.into_iter().zip(levels) {
        if refused[h.from] {
            dropped = true;
            continue;
        }
        // "4K needs a DCP" says nothing about the file
        if dcp && !matches!(h.field, Field::VideoCodec | Field::FileType) {
            continue;
        }
        any = true;
        if h.field == Field::VideoCodec {
            // "ProRes files, 422 HQ or 4444" names its kinds
            if h.id != "prores" || !kinds || prefers {
                found.codecs.push((h.id, level));
            }
        } else {
            found.picks.push((h.field, h.id));
        }
    }
    found.numbers = r.numbers.clone();

    let left = |i: usize| !r.claimed[i];
    let technical = (0..s.tokens.len())
        .any(|i| left(i) && (s.tokens[i].number.is_some() || TECHNICAL.contains(&s.word(i))));
    let bare = !any && s.tokens.len() <= 5 && s.tokens.iter().all(|t| t.number.is_none());
    let heading = bare && (s.text.ends_with(':') || r.is_label());
    found.rule = technical || dropped || r.unchecked;
    found.why = if dropped {
        Some(Why::Refuses)
    } else if dcp {
        Some(Why::Dcp)
    } else if heading {
        None
    } else if !any {
        Some(Why::NothingFound)
    } else if r.unchecked || (0..s.tokens.len()).any(|i| left(i) && r.stands_out(i)) {
        Some(Why::PartlyRead)
    } else {
        None
    };

    context.audio = starts_audio;
    context.label = label.filter(|_| heading);
    if s.text.ends_with(':') {
        context.recommends = recommends_here;
    }
    if s.ends_block {
        *context = Context {
            recommends: context.recommends && s.text.ends_with(':'),
            ..Context::default()
        };
    }
    found
}

impl Reader<'_, '_> {
    fn resolution(&mut self, id: String, from: usize, to: usize) {
        let field = match bound(self.s, &self.claimed, from, to) {
            Bound::AtLeast => Field::SmallestResolution,
            Bound::AtMost => Field::LargestResolution,
            Bound::Exactly => Field::Resolution,
        };
        self.hit(field, id, from, to);
    }

    /// any "1998 x 1080", in our list or not
    fn sizes(&mut self) {
        for i in 1..self.s.tokens.len() {
            // the shape of every size in the list that isn't a cinema one
            if (self.s.word(i - 1), self.s.word(i)) == ("16", "9") {
                self.claim(i - 1, i + 1);
            }
        }
        for i in 0..self.s.tokens.len().saturating_sub(2) {
            if !matches!(self.s.word(i + 1), "x" | "by") {
                continue;
            }
            let id = format!("{}x{}", self.s.word(i), self.s.word(i + 2));
            if size(&id).is_some_and(|(w, h)| w >= 320 && h >= 240 && w <= 16384) {
                self.resolution(id, i, i + 3);
            }
        }
    }

    fn aliases(&mut self, audio: bool) {
        let s = self.s;
        let mut i = 0;
        while i < s.tokens.len() {
            let fits = |words: &[String]| {
                words.iter().enumerate().all(|(n, w)| {
                    s.word(i + n) == w && !self.claimed.get(i + n).is_some_and(|c| *c)
                })
            };
            let Some(len) = ALIASES
                .iter()
                .filter(|(w, ..)| fits(w))
                .map(|(w, ..)| w.len())
                .max()
            else {
                self.after_prores(i);
                self.uncompressed(i, audio);
                i += 1;
                continue;
            };
            let found: Vec<(Field, &str)> = ALIASES
                .iter()
                .filter(|(w, ..)| w.len() == len && fits(w))
                .map(|(_, f, id)| (*f, *id))
                .collect();
            let to = i + len;
            let measured = len == 1
                && s.tokens[i].number.is_some()
                && (unit(s, to).is_some() || COUNTS.contains(&s.word(to)));
            let layout = found[0].0 == Field::Channels && len == 1 && s.tokens[i].number.is_some();
            let version = layout && s.word(i).ends_with(".0") && !audio;
            if measured || version {
                i += 1;
                continue;
            }
            for (field, id) in found {
                if field == Field::Resolution {
                    // "2K" stands for three frames, and each asks afresh
                    self.claimed[i..to].fill(false);
                    self.resolution(id.into(), i, to);
                } else if field == Field::FrameRate {
                    let limit = bound(s, &self.claimed, i, to);
                    self.rate(id, limit, i, to);
                } else {
                    self.hit(field, id, i, to);
                }
            }
            if matches!(s.word(to - 1), "p" | "progressive") && s.tokens[i].number.is_some() {
                self.hits.push(Hit {
                    field: Field::Scan,
                    id: "progressive".into(),
                    from: i,
                    to,
                });
                // "1080p25"
                if let Some(rate) = s.tokens.get(to).and_then(|t| t.number).and_then(rate_id)
                    && s.gap(to).is_empty()
                {
                    self.hit(Field::FrameRate, rate, to, to + 1);
                }
            }
            i = to;
        }
    }

    /// "ProRes 422 or 422 LT", where the second one leaves out the name
    fn after_prores(&mut self, i: usize) {
        if !self.hits.iter().any(|h| h.id.starts_with("prores")) {
            return;
        }
        let (id, len) = match (self.s.word(i), self.s.word(i + 1)) {
            ("422", "lt") => ("prores-422-lt", 2),
            ("422", _) => ("prores-422", 1),
            ("lt", _) => ("prores-422-lt", 1),
            ("hq", _) => ("prores-422-hq", 1),
            ("4444", "xq") => ("prores-4444", 2),
            ("4444", _) => ("prores-4444", 1),
            _ => return,
        };
        self.hit(Field::VideoCodec, id, i, i + len);
    }

    fn uncompressed(&mut self, i: usize, audio: bool) {
        if self.s.word(i) == "uncompressed" && !self.claimed[i] {
            if audio {
                self.hit(Field::AudioCodec, "pcm", i, i + 1);
            } else {
                self.hit(Field::VideoCodec, "uncompressed", i, i + 1);
            }
        }
    }

    /// which tokens sit in something the festival says it doesn't take
    fn refused(&self) -> Vec<bool> {
        let s = self.s;
        let n = s.tokens.len();
        let mut out = vec![false; n];
        for i in 0..n {
            let not = NOT.contains(&s.word(i)) && !self.claimed[i];
            if !not || LIMITS.contains(&s.word(i + 1)) || i > 0 && s.word(i - 1) == "if" {
                continue;
            }
            let turns = |j: &usize| s.word(*j) == "but" || s.gap(*j).contains([';', '(', ')']);
            if (i + 1..n.min(i + 4)).any(|j| TAKEN.contains(&s.word(j))) {
                let from = (0..=i).rev().find(turns).unwrap_or(0);
                out[from..i].fill(true);
            } else {
                let to = (i + 1..n).find(turns).unwrap_or(n);
                out[i..to].fill(true);
            }
        }
        out
    }

    /// reads the words between the commas around a codec
    fn level(&self, h: &Hit) -> Codec {
        let s = self.s;
        let edge = |i: usize| s.gap(i).contains([',', ';', ':']) || s.word(i) == "but";
        let from = (1..=h.from).rev().find(|i| edge(*i)).unwrap_or(0);
        let mut to = (h.to..s.tokens.len())
            .find(|i| edge(*i))
            .unwrap_or(s.tokens.len());
        // "ProRes preferred, H.264 accepted" but not "preferred: ProRes"
        if to > h.to
            && let Some(next) = self.hits.iter().find(|o| o.from >= h.to && o.from < to)
        {
            to = next.from;
        }
        let near = |list: &[&str]| (from..to).any(|i| list.contains(&s.word(i)));
        let before = (0..h.from).any(|i| PREFER.contains(&s.word(i)));
        let other = |i: usize| FALLBACK.contains(&s.word(i)) || s.word(i) == "but";
        let turned = (0..to).any(other);
        if near(PREFER) || before && !turned && s.text.contains(':') {
            Codec::Preferred
        } else if near(FALLBACK) {
            Codec::Fallback
        } else {
            Codec::Taken
        }
    }

    fn is_label(&self) -> bool {
        FIELDS.iter().any(|f| {
            [f.label].iter().chain(f.also).any(|l| {
                let l: Vec<String> = tokens(l).into_iter().map(|t| t.text).collect();
                l.iter().map(String::as_str).eq(words(self.s))
            })
        }) || self.s.tokens.len() <= 2
    }

    /// a word or number nobody claimed that could change what a rule means
    fn stands_out(&self, i: usize) -> bool {
        let w = self.s.word(i);
        let label = matches!(
            w,
            "codec" | "bitrate" | "resolution" | "loudness" | "aspect" | "ratio" | "i"
        ) || w == "bit" && self.s.word(i + 1) == "rate";
        self.s.tokens[i].number.is_some() || TECHNICAL.contains(&w) && !label
    }
}
