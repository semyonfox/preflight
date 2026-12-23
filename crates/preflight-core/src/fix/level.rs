use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use crate::audio::loudness::LoudnessMeter;
use crate::layout::{self, ChannelRole};
use crate::preset::Preset;
use crate::preview::TempFile;
use crate::report::Report;
use crate::tools::{self, Tools};
use crate::types::{AudioFacts, CheckId};
use crate::{Error, Result};

use super::clock::{Clock, Step};
use super::names::film_stem;
use super::publish::{explain_io, run_tag};
use super::sound::AudioPlan;
use super::{FixId, active};

/// sample-peak limiter ceiling below the true-peak limit: the limiter can't
/// see the peaks between samples, so it needs headroom to land under
pub(super) const LIMITER_HEADROOM_DB: f64 = 0.8;
/// when gain leaves at least this much room under the limit, no limiter
pub(super) const PEAK_SAFETY_DB: f64 = 0.3;
/// what we aim peaks at when the preset sets a loudness target but no limit
pub(super) const DEFAULT_TRUE_PEAK: f64 = -1.0;
/// AAC reconstruction can put peaks about this far above a ceiling measured on the raw samples
const LOSSY_OVERSHOOT_DB: f64 = 1.0;

/// keep a balanced copy at the measured loudness if the mix already met the target
pub(super) fn keeps_loudness(report: &Report, preset: &Preset) -> bool {
    preset.audio.target_lufs.is_some()
        && active(report, CheckId::Loudness).is_none()
        && report
            .audio
            .as_ref()
            .is_some_and(|a| a.loudness.integrated_lufs.is_some())
}

const MEASURE_ROUNDS: usize = 4;
/// close enough to the target that another round isn't worth it
const LOUDNESS_SETTLED_LU: f64 = 0.2;

/// ADR-0002
#[allow(clippy::too_many_arguments)]
pub(super) fn set_level(
    tools: &Tools,
    report: &Report,
    stream: &AudioFacts,
    plan: &mut AudioPlan,
    ids: &[FixId],
    preset: &Preset,
    out: &Path,
    clock: &Clock,
    cancel: &AtomicBool,
) -> Result<()> {
    let src = report.file.path.as_path();
    let margin = if plan.codec == Some("aac") {
        LOSSY_OVERSHOOT_DB
    } else {
        0.0
    };
    let max_tp = preset.audio.max_true_peak_dbtp.unwrap_or(DEFAULT_TRUE_PEAK) - margin;
    let holds = ids.contains(&FixId::Balance) || ids.contains(&FixId::Downmix);
    let target = if ids.contains(&FixId::Loudness) {
        preset.audio.target_lufs
    } else if holds && keeps_loudness(report, preset) {
        report
            .audio
            .as_ref()
            .and_then(|a| a.loudness.integrated_lufs)
    } else {
        None
    };
    let measuring = |f: f64| clock.measuring(f);

    // keep the shaped sound from the first decode so later passes meter raw audio without decoding again
    let film = Sound::Film(src, stream.audio_index);
    let mut shaped: Option<TempFile> = None;
    // `meter` false when the numbers are known already and only the kept
    // sound is wanted
    let keep = |shaped: &mut Option<TempFile>, plan: &AudioPlan, meter: bool| -> Result<Measured> {
        let t = TempFile::at(shaped_path(out));
        let bare = AudioPlan {
            gain_db: 0.0,
            limit: None,
            ..plan.clone()
        };
        clock.start(Step::Measure, 0);
        let m = measure(
            tools,
            &film,
            stream,
            &bare,
            Some(&t.0),
            meter,
            &measuring,
            cancel,
        )?;
        *shaped = Some(t);
        Ok(m)
    };

    // with nothing reshaping the sound, the check already measured exactly
    // what a first pass would
    let checked = report
        .audio
        .as_ref()
        .filter(|a| a.audio_index == stream.audio_index && plan.shape.is_empty())
        .map(|a| Measured {
            integrated: a.loudness.integrated_lufs,
            true_peak: a.loudness.true_peak_dbtp,
        });
    let first = match checked {
        Some(m) => m,
        None => keep(&mut shaped, plan, true)?,
    };
    if let (Some(target), Some(integrated)) = (target, first.integrated) {
        plan.gain_db = target - integrated;
    }
    if first.true_peak + plan.gain_db <= max_tp - PEAK_SAFETY_DB {
        return Ok(());
    }
    if shaped.is_none() {
        keep(&mut shaped, plan, false)?;
    }
    let Some(shaped) = shaped else {
        return Ok(());
    };
    let decoded = Sound::Shaped(&shaped.0);
    let mut ceiling = max_tp - LIMITER_HEADROOM_DB;
    plan.limit = Some(db_to_lin(ceiling));
    for round in 1..=MEASURE_ROUNDS {
        // most settle on the second limited pass
        clock.start(Step::Measure, usize::from(round < 2));
        let m = measure(
            tools, &decoded, stream, plan, None, true, &measuring, cancel,
        )?;
        let mut settled = true;
        if let (Some(target), Some(integrated)) = (target, m.integrated) {
            let short = target - integrated;
            if short.abs() > LOUDNESS_SETTLED_LU {
                plan.gain_db += short;
                settled = false;
            }
        }
        if m.true_peak > max_tp - 0.1 {
            ceiling -= m.true_peak - (max_tp - 0.1) + 0.2;
            plan.limit = Some(db_to_lin(ceiling));
            settled = false;
        }
        if settled {
            break;
        }
    }
    Ok(())
}

pub(super) fn db_to_lin_unclamped(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

pub(super) fn db_to_lin(db: f64) -> f64 {
    db_to_lin_unclamped(db).clamp(0.0625, 1.0)
}

pub(super) fn lin_to_db(lin: f64) -> f64 {
    20.0 * lin.max(1e-9).log10()
}

struct Measured {
    integrated: Option<f64>,
    true_peak: f64,
}

enum Sound<'a> {
    Film(&'a Path, usize),
    /// the shaped sound a pass already kept, raw f32 at the plan's rate and
    /// channels: only gain and limiter are left to apply
    Shaped(&'a Path),
}

/// beside the output, never in the temp folder: two hours of 5.1 is 8 GB,
/// and on many systems /tmp is memory
pub(super) fn shaped_path(out: &Path) -> PathBuf {
    let stem = film_stem(out);
    out.with_file_name(format!(".{stem}.{}.sound.partial.f32", run_tag()))
}

/// meter after shaping so the gain and limiter work on the mix the copy will actually carry
#[allow(clippy::too_many_arguments)]
fn measure(
    tools: &Tools,
    from: &Sound<'_>,
    stream: &AudioFacts,
    plan: &AudioPlan,
    keep: Option<&Path>,
    meter: bool,
    progress: &dyn Fn(f64),
    cancel: &AtomicBool,
) -> Result<Measured> {
    let channels = usize::from(plan.out_channels.max(1));
    let rate = plan.out_rate.max(1);
    // made before ffmpeg starts, so a folder that has gone fails cleanly
    let mut kept = match keep {
        Some(p) => Some(BufWriter::new(
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(p)
                .map_err(explain_io)?,
        )),
        None => None,
    };
    let mut cmd = tools::command(&tools.ffmpeg);
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error"]);
    let filters = match from {
        Sound::Film(src, index) => {
            cmd.arg("-i")
                .arg(tools::media_path(src))
                .arg("-map")
                .arg(format!("0:a:{index}"))
                .arg("-vn");
            plan.filters()
        }
        Sound::Shaped(raw) => {
            cmd.args(["-f", "f32le", "-ar"])
                .arg(rate.to_string())
                .arg("-ac")
                .arg(channels.to_string())
                .arg("-i")
                .arg(tools::media_path(raw));
            plan.level_filters()
        }
    };
    if let Some(f) = filters {
        cmd.arg("-af").arg(f);
    }
    cmd.args([
        "-ac",
        &channels.to_string(),
        "-f",
        "f32le",
        "-c:a",
        "pcm_f32le",
        "pipe:1",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let stderr = child.stderr.take();
    let drain = thread::spawn(move || stderr.map(tools::read_lossy).unwrap_or_default());

    let layout = plan.out_layout.or(stream.layout.as_deref());
    let roles: Vec<ChannelRole> = layout::channel_roles(layout, plan.out_channels);
    let mut meter = meter.then(|| LoudnessMeter::for_level(&roles, rate));
    let expected = stream.duration.unwrap_or(0.0) * f64::from(rate);
    let mut read = || -> Result<()> {
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| Error::Fix("no audio pipe".into()))?;
        let mut bytes = vec![0u8; 4096 * channels * 4];
        let mut samples = vec![0f32; 4096 * channels];
        let mut carry = 0usize;
        let mut frames_done = 0u64;
        let mut reported = 0.0;
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(Error::Cancelled);
            }
            let n = stdout.read(&mut bytes[carry..])?;
            if n == 0 {
                break;
            }
            if let Some(w) = kept.as_mut() {
                w.write_all(&bytes[carry..carry + n]).map_err(explain_io)?;
            }
            let have = carry + n;
            let frame_bytes = channels * 4;
            let whole = have / frame_bytes * frame_bytes;
            let count = whole / 4;
            if let Some(m) = meter.as_mut() {
                for (i, s) in samples.iter_mut().take(count).enumerate() {
                    let b = &bytes[i * 4..i * 4 + 4];
                    *s = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                }
                m.feed(Arc::from(&samples[..count]));
            }
            frames_done += (count / channels) as u64;
            if expected > 0.0 {
                // pipe reads come thousands of times a second
                let f = (frames_done as f64 / expected).min(1.0);
                if f - reported >= 0.002 {
                    reported = f;
                    progress(f);
                }
            }
            bytes.copy_within(whole..have, 0);
            carry = have - whole;
        }
        if let Some(w) = kept.as_mut() {
            w.flush().map_err(explain_io)?;
        }
        Ok(())
    };
    let result = read();
    if result.is_err() {
        // stopped early: ffmpeg is still going, and must not be left behind
        let _ = child.kill();
    }
    let status = child.wait()?;
    let err = drain.join().unwrap_or_default();
    result?;
    if !status.success() {
        return Err(Error::ToolFailed {
            tool: "ffmpeg",
            status: status.to_string(),
            stderr: err.trim().to_string(),
        });
    }
    let l = meter.map(LoudnessMeter::finish);
    Ok(Measured {
        integrated: l.as_ref().and_then(|l| l.integrated_lufs),
        true_peak: l.map_or(f64::NEG_INFINITY, |l| l.true_peak_dbtp),
    })
}
