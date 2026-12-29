use std::ops::Range;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Token {
    /// lowercase, with a decimal point whatever the sheet used
    pub text: String,
    pub number: Option<f64>,
    /// where it sits in the pasted text
    pub at: Range<usize>,
}

/// one sentence or line, with the text it came from
pub(super) struct Segment<'a> {
    pub text: &'a str,
    pub tokens: Vec<Token>,
    pub ends_block: bool,
}

impl Segment<'_> {
    /// what stands between a token and the one before it
    pub fn gap(&self, i: usize) -> &str {
        match i.checked_sub(1).and_then(|p| self.tokens.get(p)) {
            Some(prev) => &self.text[prev.at.end..self.tokens[i].at.start],
            None => "",
        }
    }

    pub fn word(&self, i: usize) -> &str {
        self.tokens.get(i).map_or("", |t| t.text.as_str())
    }

    pub fn has(&self, words: &[&str]) -> bool {
        self.tokens.iter().any(|t| words.contains(&t.text.as_str()))
    }
}

/// a comma in "23,98" is a decimal point, in "48,000" it's nothing, and in
/// "24,25" it's a comma
fn joins(before: &str, after: &str) -> Option<&'static str> {
    let digits = after.chars().take_while(char::is_ascii_digit).count();
    let next = &after[..digits];
    if matches!(
        (before, next),
        ("23", "98" | "976") | ("29", "97") | ("59", "94")
    ) {
        Some(".")
    } else if digits == 3 && before.len() <= 3 {
        Some("")
    } else {
        None
    }
}

/// splits where letters meet digits, so "H.264", "h264" and "H 264" are the
/// same two tokens
pub(super) fn tokens(text: &str) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::new();
    let mut i = 0;
    while let Some(c) = text[i..].chars().next() {
        let start = i;
        let mut word = String::new();
        if c.is_ascii_digit() {
            while let Some(c) = text[i..].chars().next() {
                let after = &text[i + c.len_utf8()..];
                if c.is_ascii_digit() {
                    word.push(c);
                } else if c == '.'
                    && !word.contains('.')
                    && after.starts_with(|n: char| n.is_ascii_digit())
                {
                    word.push('.');
                } else if c == ','
                    && let Some(joint) = joins(&word, after)
                {
                    word.push_str(joint);
                } else {
                    break;
                }
                i += c.len_utf8();
            }
        } else if c.is_alphabetic() {
            while let Some(c) = text[i..].chars().next() {
                if c.is_alphabetic() {
                    word.extend(c.to_lowercase());
                } else if !matches!(c, '\'' | '\u{2019}') {
                    break;
                }
                i += c.len_utf8();
            }
        } else {
            i += c.len_utf8();
            if !matches!(c, '×' | '*') {
                continue;
            }
            word.push('x');
        }
        if word == "res"
            && let Some(pro) = out.last_mut().filter(|t| t.text == "pro")
        {
            pro.text = "prores".into();
            pro.at.end = i;
            continue;
        }
        out.push(Token {
            number: word.parse().ok().filter(|_| c.is_ascii_digit()),
            text: word,
            at: start..i,
        });
    }
    out
}

const SHORTENED: &[&str] = &[
    "max", "min", "approx", "eg", "g", "ie", "e", "incl", "vs", "no", "rec",
];

fn ends_sentence(before: &str, after: &str) -> bool {
    let last = before
        .rsplit(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap_or_default()
        .to_lowercase();
    after.starts_with(char::is_whitespace) && !SHORTENED.contains(&last.as_str())
}

pub(super) fn segments(text: &str) -> Vec<Segment<'_>> {
    let mut out: Vec<Segment> = Vec::new();
    for line in text.split('\n') {
        if line.trim().is_empty() {
            if let Some(last) = out.last_mut() {
                last.ends_block = true;
            }
            continue;
        }
        let mut start = 0;
        for (i, c) in line.char_indices() {
            let end = i + c.len_utf8();
            let split = matches!(c, ';' | '•' | '●')
                || matches!(c, '.' | '!' | '?') && ends_sentence(&line[..i], &line[end..]);
            if split {
                push(&mut out, &line[start..end]);
                start = end;
            }
        }
        push(&mut out, &line[start..]);
    }
    out
}

fn push<'a>(out: &mut Vec<Segment<'a>>, text: &'a str) {
    let text = text
        .trim()
        .trim_start_matches(['•', '●', '○', '▪', '-', '*', '–', '·'])
        .trim_end_matches(['•', '●', ';'])
        .trim();
    let tokens = tokens(text);
    if !tokens.is_empty() {
        out.push(Segment {
            text,
            tokens,
            ends_block: false,
        });
    }
}
