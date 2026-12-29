mod docx;
#[cfg(test)]
mod tests;
pub(super) mod worker;

use std::io::Read;
use std::path::Path;

pub use worker::command_line;

const FILE_LIMIT: usize = 10 * 1024 * 1024;
const TEXT_LIMIT: usize = 256 * 1024;
const EXPANDED_LIMIT: usize = 8 * 1024 * 1024;
const TOO_BIG: &str =
    "That file is too big. Choose one under 10 MB, or paste the relevant rules below.";
const TOO_LONG: &str = "That document has too much text. Paste just the relevant rules below.";
const BROKEN: &str =
    "We couldn’t read that file. It may be damaged. Try another copy, or paste the rules below.";
const LOCKED: &str =
    "That file is password-protected. Save an unprotected copy, or paste the rules below.";

fn extract(path: &Path) -> Result<String, String> {
    let bytes = read_bytes(path)?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let text = match ext.as_str() {
        "docx" if bytes.starts_with(b"\xd0\xcf\x11\xe0") => return Err(LOCKED.into()),
        "docx" => docx::extract(&bytes)?,
        "txt" => plain_text(&bytes)?,
        _ => return Err("Choose a PDF, Word (.docx) or plain text (.txt) file. For an older .doc file, save it as .docx or paste the rules below.".into()),
    };
    if text.len() > TEXT_LIMIT {
        return Err(TOO_LONG.into());
    }
    if !text.chars().any(char::is_alphanumeric) {
        return Err("There’s no readable text in that file. Type or paste the rules below.".into());
    }
    Ok(text.trim().to_owned())
}

fn read_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let meta = path.metadata().map_err(|_| BROKEN)?;
    if !meta.is_file() {
        return Err(
            "Choose a PDF, Word (.docx) or plain text file, or paste the rules below.".into(),
        );
    }
    if meta.len() > FILE_LIMIT as u64 {
        return Err(TOO_BIG.into());
    }
    let file = std::fs::File::open(path).map_err(|_| BROKEN)?;
    let mut bytes = Vec::new();
    file.take(FILE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| BROKEN)?;
    if bytes.len() > FILE_LIMIT {
        return Err(TOO_BIG.into());
    }
    Ok(bytes)
}

fn plain_text(bytes: &[u8]) -> Result<String, String> {
    let text = if let Some(bytes) = bytes.strip_prefix(b"\xff\xfe") {
        utf16(bytes, u16::from_le_bytes)?
    } else if let Some(bytes) = bytes.strip_prefix(b"\xfe\xff") {
        utf16(bytes, u16::from_be_bytes)?
    } else {
        String::from_utf8(
            bytes
                .strip_prefix(b"\xef\xbb\xbf")
                .unwrap_or(bytes)
                .to_vec(),
        )
        .map_err(|_| "Save the text as UTF-8 or UTF-16, or paste the rules below.")?
    };
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n' | '\u{c}'))
    {
        return Err(BROKEN.into());
    }
    Ok(text.replace("\r\n", "\n").replace(['\r', '\u{c}'], "\n"))
}

fn utf16(bytes: &[u8], word: fn([u8; 2]) -> u16) -> Result<String, String> {
    if !bytes.len().is_multiple_of(2) {
        return Err(BROKEN.into());
    }
    let words: Vec<u16> = bytes.chunks_exact(2).map(|p| word([p[0], p[1]])).collect();
    String::from_utf16(&words).map_err(|_| BROKEN.into())
}
