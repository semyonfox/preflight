use std::io::{Cursor, Read};

use quick_xml::{Reader, events::Event};

use super::{BROKEN, EXPANDED_LIMIT, LOCKED, TEXT_LIMIT, TOO_LONG};

pub(super) fn extract(bytes: &[u8]) -> Result<String, String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| BROKEN)?;
    if zip.len() > 2048 {
        return Err(TOO_LONG.into());
    }
    let mut xml = String::new();
    let document = zip.by_name("word/document.xml").map_err(|e| match e {
        zip::result::ZipError::UnsupportedArchive(zip::result::ZipError::PASSWORD_REQUIRED) => {
            LOCKED
        }
        _ => BROKEN,
    })?;
    if document.size() > EXPANDED_LIMIT as u64 {
        return Err(TOO_LONG.into());
    }
    document
        .take(EXPANDED_LIMIT as u64 + 1)
        .read_to_string(&mut xml)
        .map_err(|_| BROKEN)?;
    if xml.len() > EXPANDED_LIMIT {
        return Err(TOO_LONG.into());
    }
    read_xml(&xml)
}

fn read_xml(xml: &str) -> Result<String, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut text = String::new();
    let (mut depth, mut body, mut cell, mut hidden, mut content) = (0, false, 0, 0, false);
    let mut saw_body = false;
    loop {
        match reader.read_event().map_err(|_| BROKEN)? {
            Event::Start(e) => {
                depth += 1;
                if depth > 128 {
                    return Err(TOO_LONG.into());
                }
                match e.local_name().as_ref() {
                    "body" => {
                        body = true;
                        saw_body = true;
                    }
                    "tc" => cell += 1,
                    "del" | "moveFrom" => hidden += 1,
                    "t" => content = body && hidden == 0,
                    "tab" if body && hidden == 0 => text.push('\t'),
                    "br" | "cr" if body && hidden == 0 => {
                        text.push(if cell > 0 { ' ' } else { '\n' })
                    }
                    _ => {}
                }
            }
            Event::End(e) => {
                depth -= 1;
                match e.local_name().as_ref() {
                    "body" => body = false,
                    "tc" => {
                        cell -= 1;
                        text.push('\t');
                    }
                    "tr" => {
                        text.push('\n');
                    }
                    "p" if body && hidden == 0 => text.push(if cell > 0 { ' ' } else { '\n' }),
                    "t" => content = false,
                    "del" | "moveFrom" => hidden -= 1,
                    _ => {}
                }
            }
            Event::Text(e) if content => text.push_str(&e.xml10_content()),
            Event::CData(e) if content => text.push_str(&e.xml10_content()),
            Event::GeneralRef(e) if content => {
                if let Some(c) = e.resolve_char_ref().map_err(|_| BROKEN)? {
                    text.push(c);
                } else {
                    text.push_str(quick_xml::escape::resolve_xml_entity(&e).ok_or(BROKEN)?);
                }
            }
            Event::DocType(_) => return Err(BROKEN.into()),
            Event::Eof => break,
            _ => {}
        }
        if text.len() > TEXT_LIMIT {
            return Err(TOO_LONG.into());
        }
    }
    if depth != 0 || !saw_body {
        return Err(BROKEN.into());
    }
    Ok(text.lines().map(str::trim).collect::<Vec<_>>().join("\n"))
}
