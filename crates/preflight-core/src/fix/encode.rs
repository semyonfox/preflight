use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use crate::report::Report;
use crate::tools::{self, Tools};
use crate::types::AudioFacts;
use crate::{Error, Result};

use super::picture::VideoPlan;
use super::publish::TOO_LARGE;
use super::sound::AudioPlan;
use super::sound_codec::{aac_args, carried_codec};

#[allow(clippy::too_many_arguments)]
pub(super) fn encode(
    tools: &Tools,
    report: &Report,
    stream: Option<&AudioFacts>,
    audio: Option<&AudioPlan>,
    video: Option<&VideoPlan>,
    picture_from: Option<&Path>,
    trim: Option<(f64, Option<f64>)>,
    partial: &Path,
    mp4: bool,
    faststart: bool,
    conform: Option<f64>,
    progress: &dyn Fn(f64),
    cancel: &AtomicBool,
) -> Result<()> {
    let mut cmd = tools::command(&tools.ffmpeg);
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostats",
        "-progress",
        "pipe:2",
        "-y",
    ]);
    if let Some(v) = video.filter(|_| picture_from.is_none()) {
        cmd.args(v.device_args());
    }
    cmd.arg("-i").arg(tools::media_path(&report.file.path));
    if let Some(p) = picture_from {
        cmd.arg("-i").arg(tools::media_path(p));
    }
    cmd.args(["-map_metadata", "0"]);

    if let Some(v) = video {
        if picture_from.is_some() {
            cmd.args(["-map", "1:V:0", "-c:v", "copy"]);
        } else {
            cmd.args(["-map", "0:V:0"]);
        }
        match v.encode_args() {
            _ if picture_from.is_some() => {}
            Some(args) => {
                cmd.args(args);
            }
            None => {
                cmd.args(["-c:v", "copy"]);
                if v.tag_bt709 {
                    // the container tag covers mov players, the bitstream
                    // tag covers everything that reads the h.264/hevc header
                    match v.codec.as_str() {
                        "h264" => {
                            cmd.args(["-bsf:v", "h264_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1"]);
                        }
                        "hevc" => {
                            cmd.args(["-bsf:v", "hevc_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1"]);
                        }
                        _ => {}
                    }
                }
            }
        }
        cmd.args(v.colour_args());
    }

    // ADR-0004
    let lossless = |cmd: &mut Command, a: &AudioFacts| {
        let n = a.audio_index;
        if mp4 {
            aac_args(cmd, n, a.channels);
        } else {
            cmd.arg(format!("-c:a:{n}")).arg("pcm_s24le");
        }
    };
    if !report.file.audio.is_empty() {
        cmd.args(["-map", "0:a", "-c:a", "copy"]);
        for a in &report.file.audio {
            if stream.is_some_and(|s| s.audio_index == a.audio_index) && audio.is_some() {
                continue;
            }
            let n = a.audio_index;
            if let Some(ratio) = conform {
                let rate = (f64::from(a.sample_rate) * ratio).round();
                cmd.arg(format!("-filter:a:{n}"))
                    .arg(format!("asetrate={rate:.0},aresample={}", a.sample_rate));
                lossless(&mut cmd, a);
                continue;
            }
            if carried_codec(a, mp4).is_some() {
                lossless(&mut cmd, a);
            }
        }
    }
    if let (Some(stream), Some(plan)) = (stream, audio) {
        let n = stream.audio_index;
        let codec = plan.codec.unwrap_or("pcm_s24le");
        if codec == "aac" {
            aac_args(&mut cmd, n, plan.out_channels);
        } else {
            cmd.arg(format!("-c:a:{n}")).arg(codec);
        }
        if let Some(f) = plan.filters() {
            cmd.arg(format!("-filter:a:{n}")).arg(f);
        }
        if let Some(layout) = plan.out_layout {
            cmd.arg(format!("-ch_layout:a:{n}")).arg(layout);
        }
    }
    // as output options, so the filters still see the film's own clock
    // (the centring stretches are timed on it) and only the writing skips
    if let Some((start, length)) = trim {
        cmd.arg("-ss").arg(format!("{start:.3}"));
        if let Some(length) = length {
            cmd.arg("-t").arg(format!("{length:.3}"));
        }
    }
    // putting the index first means reading the written file back and
    // rewriting it, so only where a link could play it
    if faststart {
        cmd.args(["-movflags", "+faststart"]);
    }
    if mp4 {
        cmd.args(["-f", "mp4"]);
    } else {
        cmd.args(["-f", "mov"]);
    }
    cmd.arg(tools::media_path(partial))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn()?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| Error::Fix("no progress pipe".into()))?;
    // lines come off a thread, so cancel works even while ffmpeg is silent
    // (moving the index to the front rewrites the whole file without a word)
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let reader = thread::spawn(move || {
        for line in tools::lossy_lines(stderr) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let duration = report.file.duration.max(0.001);
    let mut errors = Vec::new();
    loop {
        match rx.recv_timeout(std::time::Duration::from_millis(200)) {
            Ok(line) => {
                if let Some(us) = line.strip_prefix("out_time_us=") {
                    if let Ok(us) = us.trim().parse::<f64>() {
                        progress((us / 1e6 / duration).clamp(0.0, 1.0));
                    }
                } else if !line.contains('=') || line.starts_with('[') {
                    errors.push(line);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err(Error::Cancelled);
        }
    }
    let status = child.wait()?;
    let _ = reader.join();
    let said = errors.join("\n");
    if said.contains("File too large") {
        return Err(Error::Fix(TOO_LARGE.into()));
    }
    if !status.success() {
        return Err(Error::ToolFailed {
            tool: "ffmpeg",
            status: status.to_string(),
            stderr: said,
        });
    }
    // ffmpeg exits happily after reading a file cut short under it. one the
    // check already found incomplete is read as far as it goes, as before
    let known = report
        .picture
        .as_ref()
        .is_some_and(|p| p.damage.partial_file);
    if said.contains("partial file") && !known {
        return Err(Error::Fix(
            "the original couldn't be read to the end while the copy was made. Check it's still all there and try again".into(),
        ));
    }
    Ok(())
}
