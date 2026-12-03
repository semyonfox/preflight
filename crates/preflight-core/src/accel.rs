//! decoding the picture on the graphics card, but only where that's faster.
//! it often isn't: a laptop's built-in graphics can take longer than the
//! processor, while a desktop graphics card can take a third off a check.
//! so rather than guess, a heavy film gets a short trial both ways.
//!
//! contract:
//! - only heavy films are tried: at least WORTH_PIXELS of picture (width ×
//!   height × frames, about five minutes of 1080p) in a codec graphics
//!   cards decode. lighter films check quickly on the processor and the
//!   trial would cost more than it could save
//! - the trial runs the check's own picture graph over TRIAL_SECONDS from a
//!   quarter of the way in, on the processor and on each hardware decoder
//!   this ffmpeg offers that suits the platform. speed is measured between
//!   ffmpeg's progress reports, so starting a decoder up doesn't count
//!   against it. a decoder wins only if it's WIN times faster and said
//!   nothing on stderr (at -v error, anything said is a problem)
//! - the verdict is kept per codec, frame size and pixel format for the
//!   rest of the session, so re-checking a fixed copy doesn't run the trial
//!   again (a card that decodes 8-bit 4:2:0 may not decode 10-bit 4:2:2)
//! - the trials watch the check's cancel flag and kill their ffmpeg when it
//!   is set; a cancelled trial leaves no verdict behind. a trial that makes
//!   no progress for STALL_SECONDS (a driver hanging at start-up) is killed
//!   and loses
//! - a hardware decoder can still give up part way through a film (Intel's
//!   does on damaged frames); the pipeline then reads it again on the
//!   processor

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::picture;
use crate::tools::{self, Tools};
use crate::types::FileFacts;

/// about five minutes of 1080p at 24 fps
const WORTH_PIXELS: f64 = 1920.0 * 1080.0 * 24.0 * 300.0;
const TRIAL_SECONDS: f64 = 12.0;
/// how much faster the graphics card has to be to be used
const WIN: f64 = 1.25;
/// a trial that reports nothing for this long has hung
const STALL_SECONDS: f64 = 20.0;

/// decoders graphics cards handle; ProRes only Apple's do
fn decodable(codec: &str) -> bool {
    matches!(codec, "h264" | "hevc" | "vp9" | "av1" | "mpeg2video")
        || (cfg!(target_os = "macos") && codec == "prores")
}

/// ffmpeg's names for hardware decoding, in the order worth trying
fn candidates() -> &'static [&'static str] {
    if cfg!(target_os = "macos") {
        &["videotoolbox"]
    } else if cfg!(target_os = "windows") {
        &["cuda", "d3d11va", "qsv"]
    } else {
        &["cuda", "vaapi", "qsv"]
    }
}

type Key = (String, u32, u32, Option<String>);

fn verdicts() -> &'static Mutex<HashMap<Key, Option<&'static str>>> {
    static V: OnceLock<Mutex<HashMap<Key, Option<&'static str>>>> = OnceLock::new();
    V.get_or_init(|| Mutex::new(HashMap::new()))
}

/// heavy enough, in a codec cards decode, for a trial to pay for itself
fn worth_trying(facts: &FileFacts) -> bool {
    facts.video.as_ref().is_some_and(|v| {
        let pixels =
            f64::from(v.width) * f64::from(v.height) * v.frame_rate.as_f64() * facts.duration;
        pixels >= WORTH_PIXELS && decodable(&v.codec)
    })
}

/// the hardware decoder to read this film with, if one is clearly faster.
/// returns None straight away once `cancel` is set
pub fn pick(
    tools: &Tools,
    path: &Path,
    facts: &FileFacts,
    cancel: &AtomicBool,
) -> Option<&'static str> {
    if !worth_trying(facts) {
        return None;
    }
    let v = facts.video.as_ref()?;
    let key = (v.codec.clone(), v.width, v.height, v.pix_fmt.clone());
    if let Some(known) = verdicts().lock().ok()?.get(&key) {
        return *known;
    }
    let offered = available(tools);
    let start = (facts.duration * 0.25).min((facts.duration - TRIAL_SECONDS).max(0.0));
    let verdict = speed(tools, path, start, None, cancel).and_then(|cpu| {
        candidates()
            .iter()
            .filter(|h| offered.iter().any(|o| o == *h))
            .filter_map(|h| speed(tools, path, start, Some(h), cancel).map(|s| (*h, s)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|(_, s)| *s >= WIN * cpu)
            .map(|(h, _)| h)
    });
    if cancel.load(Ordering::SeqCst) {
        return None;
    }
    if let Ok(mut v) = verdicts().lock() {
        v.insert(key, verdict);
    }
    verdict
}

/// `ffmpeg -hwaccels`, asked once
fn available(tools: &Tools) -> &'static [String] {
    static A: OnceLock<Vec<String>> = OnceLock::new();
    A.get_or_init(|| {
        let out = tools::command(&tools.ffmpeg)
            .args(["-hide_banner", "-hwaccels"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        out.map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .skip(1)
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
    })
}

/// seconds of film per second of wall clock through the picture graph,
/// between the first and last progress report; None if it went wrong, hung
/// or was cancelled
fn speed(
    tools: &Tools,
    path: &Path,
    start: f64,
    hw: Option<&str>,
    cancel: &AtomicBool,
) -> Option<f64> {
    if cancel.load(Ordering::SeqCst) {
        return None;
    }
    let mut cmd = tools::command(&tools.ffmpeg);
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-v",
        "error",
        "-stats_period",
        "0.2",
    ]);
    cmd.args(["-progress", "pipe:1"]);
    if let Some(h) = hw {
        cmd.args(["-hwaccel", h]);
    }
    cmd.args([
        "-ss",
        &format!("{start:.3}"),
        "-t",
        &format!("{TRIAL_SECONDS}"),
    ])
    .arg("-i")
    .arg(tools::media_path(path));
    for graph in picture::graphs() {
        cmd.arg("-filter_complex").arg(graph);
    }
    cmd.args(["-map", "[dout]", "-f", "null", "-"])
        .args(["-map", "[mout]", "-f", "null", "-"])
        .args(["-map", "[lout]", "-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().ok()?;
    let stderr = child.stderr.take();
    let complaints = std::thread::spawn(move || stderr.map(tools::read_lossy).unwrap_or_default());
    // the progress lines come off a thread, so this one can watch the
    // cancel flag and the clock while ffmpeg works
    let stdout = child.stdout.take();
    let (tx, rx) = channel::<f64>();
    let reader = std::thread::spawn(move || {
        for line in stdout.into_iter().flat_map(tools::lossy_lines) {
            if let Some(us) = line.strip_prefix("out_time_us=")
                && let Ok(us) = us.trim().parse::<f64>()
                && us > 0.0
                && tx.send(us / 1e6).is_err()
            {
                break;
            }
        }
    });
    let began = Instant::now();
    let mut heard = began;
    let mut first: Option<(f64, f64)> = None;
    let mut last: Option<(f64, f64)> = None;
    let mut stopped = false;
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(film) => {
                heard = Instant::now();
                let point = (began.elapsed().as_secs_f64(), film);
                first.get_or_insert(point);
                last = Some(point);
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if cancel.load(Ordering::SeqCst) || heard.elapsed().as_secs_f64() > STALL_SECONDS {
            let _ = child.kill();
            stopped = true;
            break;
        }
    }
    let ok = child.wait().ok()?.success();
    let _ = reader.join();
    if stopped {
        let _ = complaints.join();
        return None;
    }
    let said = complaints.join().unwrap_or_default();
    if !ok || !said.trim().is_empty() {
        return None;
    }
    let ((t0, f0), (t1, f1)) = (first?, last?);
    (t1 > t0 && f1 > f0).then(|| (f1 - f0) / (t1 - t0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film(codec: &str, width: u32, height: u32, secs: f64) -> FileFacts {
        FileFacts {
            path: "film.mov".into(),
            container: "mov".into(),
            size_bytes: 0,
            duration: secs,
            bit_rate: None,
            video: Some(crate::types::VideoFacts {
                stream_index: 0,
                codec: codec.into(),
                profile: None,
                width,
                height,
                frame_rate: crate::types::FrameRate { num: 24, den: 1 },
                display_aspect_ratio: None,
                pix_fmt: Some("yuv420p".into()),
                field_order: None,
                color_primaries: None,
                color_transfer: None,
                color_space: None,
                color_range: None,
                sample_aspect_ratio: None,
                r_frame_rate: None,
                duration: Some(secs),
                bit_rate: None,
                rotation: None,
                start_time: None,
                closed_captions: false,
            }),
            audio: vec![],
            fast_start: None,
            subtitles: vec![],
        }
    }

    #[test]
    fn only_heavy_films_in_codecs_cards_decode_are_tried() {
        // five minutes of 1080p is the line
        assert!(worth_trying(&film("h264", 1920, 1080, 300.0)));
        assert!(!worth_trying(&film("h264", 1920, 1080, 120.0)));
        assert!(worth_trying(&film("hevc", 3840, 2160, 90.0)));
        assert!(!worth_trying(&film("dnxhd", 3840, 2160, 3600.0)));
        assert!(!worth_trying(&film("rawvideo", 3840, 2160, 3600.0)));
    }

    #[test]
    fn a_cancelled_check_runs_no_trial_and_keeps_no_verdict() {
        let Ok(tools) = Tools::locate() else { return };
        let facts = film("h264", 3840, 2160, 3600.0);
        let cancel = AtomicBool::new(true);
        assert_eq!(
            pick(&tools, Path::new("missing.mov"), &facts, &cancel),
            None
        );
        let v = facts
            .video
            .as_ref()
            .map(|v| (v.codec.clone(), v.width, v.height, v.pix_fmt.clone()));
        let kept = verdicts()
            .lock()
            .map(|m| v.is_some_and(|k| m.contains_key(&k)));
        assert_eq!(kept.ok(), Some(false));
    }

    #[test]
    fn a_light_film_isnt_tried_at_all() {
        let Ok(tools) = Tools::locate() else { return };
        let facts = FileFacts {
            path: "short.mov".into(),
            container: "mov".into(),
            size_bytes: 0,
            duration: 10.0,
            bit_rate: None,
            video: None,
            audio: vec![],
            fast_start: None,
            subtitles: vec![],
        };
        assert_eq!(
            pick(
                &tools,
                Path::new("short.mov"),
                &facts,
                &AtomicBool::new(false)
            ),
            None
        );
    }
}
