use std::io::{Cursor, Write};

use preflight_core::{sheet, vocab::Field};

use super::*;

fn docx_bytes(body: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file(
        "word/document.xml",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    write!(zip, r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>"#).unwrap();
    zip.finish().unwrap().into_inner()
}

#[test]
fn word_table_keeps_cells_on_one_line_and_runs_together() {
    let bytes = docx_bytes(
        r#"
      <w:tbl><w:tr>
        <w:tc><w:p><w:r><w:t>Frame rate</w:t></w:r></w:p></w:tc>
        <w:tc><w:p><w:r><w:t>24</w:t></w:r><w:r><w:t> or 25</w:t></w:r></w:p></w:tc>
      </w:tr><w:tr>
        <w:tc><w:p><w:r><w:t>Sound</w:t></w:r></w:p></w:tc>
        <w:tc><w:p><w:r><w:t>PCM</w:t></w:r></w:p><w:p><w:r><w:t>48 kHz</w:t></w:r></w:p></w:tc>
      </w:tr></w:tbl>
      <w:p><w:r><w:t>Title &amp; credits &#xE9;</w:t></w:r></w:p>
      <w:del><w:r><w:t>H.264</w:t></w:r></w:del>
    "#,
    );
    let text = docx::extract(&bytes).unwrap();
    assert!(text.contains("Frame rate \t24 or 25"), "{text:?}");
    assert!(text.contains("Sound \tPCM 48 kHz"), "{text:?}");
    assert!(text.contains("Title & credits é"));
    let reading = sheet::read(&text);
    assert_eq!(reading.picks[&Field::FrameRate], ["24", "25"]);
    assert_eq!(reading.picks[&Field::SampleRate], ["48000"]);
    assert!(!reading.picks.contains_key(&Field::VideoCodec));
}

#[test]
fn plain_text_preserves_unicode_and_lines_in_utf8_and_utf16() {
    let text = "Size: 1920×1080\r\nFrame rate: 25";
    assert_eq!(
        plain_text(text.as_bytes()).unwrap(),
        text.replace("\r\n", "\n")
    );
    for little in [true, false] {
        let mut bytes = if little {
            vec![255, 254]
        } else {
            vec![254, 255]
        };
        bytes.extend(text.encode_utf16().flat_map(|w| {
            if little {
                w.to_le_bytes()
            } else {
                w.to_be_bytes()
            }
        }));
        assert_eq!(plain_text(&bytes).unwrap(), text.replace("\r\n", "\n"));
    }
    assert!(plain_text(b"\0binary").is_err());
    assert!(plain_text(&[255, 254, 0]).is_err());
}

#[test]
fn broken_and_expanded_word_files_fail_with_a_paste_option() {
    assert_eq!(docx::extract(b"not a zip").unwrap_err(), BROKEN);
    assert_eq!(docx::extract(&docx_bytes("<w:p>")).unwrap_err(), BROKEN);
    assert_eq!(
        docx::extract(&docx_bytes("<!DOCTYPE x>")).unwrap_err(),
        BROKEN
    );
    let huge = docx_bytes(&"x".repeat(EXPANDED_LIMIT + 1));
    assert_eq!(docx::extract(&huge).unwrap_err(), TOO_LONG);
}

#[test]
fn locked_and_large_files_leave_pasting_available() {
    let dir = std::env::temp_dir().join(format!("preflight-sheet-files-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let locked = dir.join("locked.docx");
    std::fs::write(&locked, b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1").unwrap();
    assert_eq!(extract(&locked).unwrap_err(), LOCKED);
    let large = dir.join("large.pdf");
    std::fs::File::create(&large)
        .unwrap()
        .set_len(FILE_LIMIT as u64 + 1)
        .unwrap();
    assert_eq!(extract(&large).unwrap_err(), TOO_BIG);
    let long = dir.join("long.txt");
    std::fs::write(&long, "a".repeat(TEXT_LIMIT + 1)).unwrap();
    assert_eq!(extract(&long).unwrap_err(), TOO_LONG);
    let text = dir.join("rules.TXT");
    std::fs::write(&text, b"Frame rate: 25").unwrap();
    assert_eq!(extract(&text).unwrap(), "Frame rate: 25");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[cfg(unix)]
fn a_stuck_reader_is_stopped_and_a_broken_reader_offers_paste() {
    use std::process::Command;
    use std::time::{Duration, Instant};

    let mut stuck = Command::new("sh");
    stuck.args(["-c", "exec tail -f /dev/null"]);
    let start = Instant::now();
    let error = worker::read_command(stuck, Duration::from_millis(50)).unwrap_err();
    assert!(error.contains("took too long") && error.contains("Paste"));
    assert!(start.elapsed() < Duration::from_secs(2));
    let mut broken = Command::new("sh");
    broken.args(["-c", "exit 1"]);
    assert_eq!(
        worker::read_command(broken, Duration::from_secs(1)).unwrap_err(),
        BROKEN
    );
    let mut valid = Command::new("sh");
    valid.args(["-c", "printf '{\"Ok\":\"Frame rate: 25\"}'"]);
    assert_eq!(
        worker::read_command(valid, Duration::from_secs(1)).unwrap(),
        "Frame rate: 25"
    );
}
