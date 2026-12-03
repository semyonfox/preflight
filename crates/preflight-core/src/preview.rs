//! a frame and a few seconds of sound at a flagged moment, so people can see
//! and hear what a finding is about without opening their editor

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::tools::{self, Tools, run_checked};
use crate::types::Seconds;
use crate::{Error, Result};

/// sound starts this long before the flagged moment, so the ear has context
pub const AUDIO_LEAD: Seconds = 2.0;
pub const AUDIO_LENGTH: Seconds = 5.0;
const FRAME_WIDTH: u32 = 960;
/// the jump on the input lands near the moment (on a keyframe, for
/// MPEG-TS); the rest is decoded, so the frame is the one asked for
const SEEK_RUN_UP: Seconds = 5.0;

/// one jpeg of the first real video stream at `seconds`
pub fn frame_jpeg(tools: &Tools, path: &Path, seconds: Seconds) -> Result<Vec<u8>> {
    let t = clamp_time(seconds);
    let jump = (t - SEEK_RUN_UP).max(0.0);
    let out = run_checked(
        "ffmpeg",
        tools::command(&tools.ffmpeg)
            .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-ss"])
            .arg(format!("{jump:.3}"))
            .arg("-i")
            .arg(tools::media_path(path))
            .arg("-ss")
            .arg(format!("{:.3}", t - jump))
            .args([
                "-map",
                "0:V:0",
                "-frames:v",
                "1",
                "-vf",
                &format!("scale={FRAME_WIDTH}:-2"),
                "-q:v",
                "3",
                "-f",
                "image2pipe",
                "-c:v",
                "mjpeg",
                "pipe:1",
            ]),
    )?;
    if out.stdout.is_empty() {
        return Err(Error::Preview(format!("no frame at {t:.3} s")));
    }
    Ok(out.stdout)
}

/// a 16-bit stereo wav around `seconds`. written to a temp file rather than
/// a pipe so the header carries real sizes, which webviews need to play it
pub fn audio_wav(
    tools: &Tools,
    path: &Path,
    audio_index: usize,
    seconds: Seconds,
) -> Result<Vec<u8>> {
    let start = clamp_time(seconds - AUDIO_LEAD);
    let tmp = TempFile::new("wav");
    run_checked(
        "ffmpeg",
        tools::command(&tools.ffmpeg)
            .args([
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-ss",
            ])
            .arg(format!("{start:.3}"))
            .arg("-t")
            .arg(format!("{AUDIO_LENGTH:.3}"))
            .arg("-i")
            .arg(tools::media_path(path))
            .arg("-map")
            .arg(format!("0:a:{audio_index}"))
            .args(["-ac", "2", "-ar", "48000", "-c:a", "pcm_s16le", "-f", "wav"])
            .arg(&tmp.0),
    )?;
    Ok(std::fs::read(&tmp.0)?)
}

fn clamp_time(t: Seconds) -> Seconds {
    if t.is_finite() { t.max(0.0) } else { 0.0 }
}

/// removed on drop, so an error part way through leaves nothing behind
pub(crate) struct TempFile(pub(crate) PathBuf);

impl TempFile {
    /// a file at a chosen place, removed the same way
    pub(crate) fn at(path: PathBuf) -> Self {
        Self(path)
    }

    pub(crate) fn new(ext: &str) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let name = format!("preflight-{}-{n}.{ext}", std::process::id());
        Self(std::env::temp_dir().join(name))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
