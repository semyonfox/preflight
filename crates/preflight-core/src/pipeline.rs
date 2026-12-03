//! the whole check in one call: probe, then sound and picture measured in
//! one read of the file (read.rs), then rules. the cli and the desktop app both go through here

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::audio::AudioAnalysis;
use crate::eta::{Meter, Rate};
use crate::picture::PictureAnalysis;
use crate::preset::Preset;
use crate::report::Report;
use crate::tools::Tools;
use crate::types::{AudioFacts, FileFacts, Finding};
use crate::{Error, Result, accel, layout, probe, read, rules};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Probe,
    /// the read, when there's no picture to look at
    Audio,
    /// the read: picture and sound go through together
    Picture,
    Rules,
    /// the fixer measuring its planned audio chain
    Measure,
    /// the fixer trying the graphics card on a few seconds of the picture
    Trial,
    /// the fixer writing the new file
    Fix,
    /// the fixed file being checked again
    Recheck,
}

#[derive(Debug, Clone, Copy)]
pub struct Progress {
    pub stage: Stage,
    /// 0..1 for the whole job, not just this stage. never goes backwards
    pub fraction: f64,
    /// seconds until the whole job is done, once there's enough to go on
    pub eta: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct Options<'a> {
    pub preset: &'a Preset,
    /// which audio stream, counting audio streams only
    pub audio_stream: usize,
    /// black/frozen/levels/interlace detection; skipped anyway with no video
    pub picture: bool,
    /// decode the picture on the graphics card when a trial says it's
    /// faster (accel.rs)
    pub gpu: bool,
}

impl<'a> Options<'a> {
    pub fn new(preset: &'a Preset) -> Self {
        Self {
            preset,
            audio_stream: 0,
            picture: true,
            gpu: true,
        }
    }
}

/// everything a check measures. none of it depends on the destination, so
/// judging the same film for somewhere else needs no new read
#[derive(Debug, Clone)]
pub struct Measurements {
    pub ffmpeg_version: String,
    pub facts: FileFacts,
    pub audio: Option<AudioAnalysis>,
    pub picture: Option<PictureAnalysis>,
    pub seconds: f64,
    /// the hardware decoder the picture went through, if any
    pub decoded_on: Option<String>,
}

impl From<Report> for Measurements {
    /// a report carries everything it was judged on, so it can be judged
    /// again for another destination
    fn from(r: Report) -> Self {
        Self {
            ffmpeg_version: r.ffmpeg_version,
            facts: r.file,
            audio: r.audio,
            picture: r.picture,
            seconds: r.check_seconds.unwrap_or(0.0),
            decoded_on: r.decoded_on,
        }
    }
}

/// the findings for a destination, from measurements already taken
pub fn judge(m: Measurements, preset: &Preset) -> Report {
    let findings = rules::evaluate(&m.facts, preset, m.audio.as_ref(), m.picture.as_ref());
    let mut report = Report::new(
        preset,
        m.ffmpeg_version,
        m.facts,
        m.audio,
        m.picture,
        findings,
    );
    report.check_seconds = Some(m.seconds);
    report.decoded_on = m.decoded_on;
    report
}

/// progress share of the probe step; the rest is the two analysers
const PROBE_SHARE: f64 = 0.02;

/// one analyser's progress. one that isn't running counts as finished
struct Pass {
    rate: Rate,
    running: bool,
}

impl Pass {
    fn new(running: bool) -> Self {
        Self {
            rate: Rate::default(),
            running,
        }
    }

    fn fraction(&self) -> f64 {
        if self.running {
            self.rate.fraction()
        } else {
            1.0
        }
    }

    fn left(&self) -> Option<f64> {
        if self.running {
            self.rate.left()
        } else {
            Some(0.0)
        }
    }
}

/// shorter than this with no sound is a still image, not a film
const STILL_SECONDS: f64 = 0.5;

/// a png or jpeg probes as one frame of video with no length. no length
/// alone isn't enough: a raw video stream has none either
fn is_still(facts: &FileFacts) -> bool {
    let Some(v) = &facts.video else { return false };
    let image = matches!(
        v.codec.as_str(),
        "png" | "mjpeg" | "bmp" | "tiff" | "webp" | "jpeg2000" | "jpegls" | "gif"
    );
    facts.audio.is_empty() && facts.duration < STILL_SECONDS && (facts.duration > 0.0 || image)
}

pub fn check(
    tools: &Tools,
    path: &Path,
    opts: &Options<'_>,
    progress: &(dyn Fn(Progress) + Sync),
    cancel: &AtomicBool,
) -> Result<Report> {
    let m = measure(tools, path, opts, progress, &|_| {}, cancel)?;
    Ok(judge(m, opts.preset))
}

/// the measuring half of check. `first_look` gets the findings the probe
/// alone can show (codec, size, rate, shape, sound format) within a second,
/// while the long read is still going
pub fn measure(
    tools: &Tools,
    path: &Path,
    opts: &Options<'_>,
    progress: &(dyn Fn(Progress) + Sync),
    first_look: &(dyn Fn(Vec<Finding>) + Sync),
    cancel: &AtomicBool,
) -> Result<Measurements> {
    let meter = Meter::new(progress);
    meter.send(Stage::Probe, 0.0, None);
    let ffmpeg_version = tools.ffmpeg_version()?;
    let facts = probe::probe(tools, path)?;
    if is_still(&facts) {
        return Err(Error::NotAFilm(facts.path.display().to_string()));
    }
    if cancel.load(Ordering::SeqCst) {
        return Err(Error::Cancelled);
    }
    let stream = pick_audio(&facts, opts.audio_stream)?;
    let want_picture = opts.picture && facts.video.is_some();
    first_look(rules::evaluate(&facts, opts.preset, None, None));

    // the analysers run side by side and finish when the slower one does,
    // so that's the one the time left follows
    let passes = Mutex::new((Pass::new(stream.is_some()), Pass::new(want_picture)));
    let report = |audio: Option<f64>, pic: Option<f64>| {
        let Ok(mut p) = passes.lock() else { return };
        let now = meter.elapsed();
        if let Some(a) = audio {
            p.0.rate.push(now, a.clamp(0.0, 1.0));
        }
        if let Some(f) = pic {
            p.1.rate.push(now, f.clamp(0.0, 1.0));
        }
        let (a, f) = (&p.0, &p.1);
        let eta = a.left().zip(f.left()).map(|(a, f)| a.max(f));
        // one read does both, and the two stay within a point of each other,
        // so naming whichever is behind flips the label every second
        let stage = if f.running && f.fraction() < 1.0 {
            Stage::Picture
        } else {
            Stage::Audio
        };
        let guess = PROBE_SHARE + (1.0 - PROBE_SHARE) * a.fraction().min(f.fraction());
        meter.send(stage, guess, eta);
    };
    report(None, None);

    let duration = facts.duration;
    let roles = stream.map(|s| layout::channel_roles(s.layout.as_deref(), s.channels));
    let sound = stream
        .zip(roles.as_deref())
        .map(|(stream, roles)| read::Sound { stream, roles });
    let expected = stream.and_then(|s| s.duration).unwrap_or(duration);
    let hw = if opts.gpu && want_picture {
        accel::pick(tools, path, &facts, cancel)
    } else {
        None
    };
    if cancel.load(Ordering::SeqCst) {
        return Err(Error::Cancelled);
    }
    let read = |hw: Option<&str>| {
        read::film(
            tools,
            path,
            sound.as_ref().map(|s| read::Sound {
                stream: s.stream,
                roles: s.roles,
            }),
            want_picture,
            hw,
            duration,
            &|t| report(Some(fraction(t, expected)), None),
            &|t| report(None, Some(fraction(t, duration))),
            cancel,
        )
    };
    let (film, decoded_on) = match read(hw) {
        // a hardware decoder that gives up part way (Intel's does on
        // damaged frames) gets a second go on the processor
        Err(e) if hw.is_some() && !matches!(e, Error::Cancelled) => {
            if let Ok(mut p) = passes.lock() {
                *p = (Pass::new(stream.is_some()), Pass::new(want_picture));
            }
            (read(None)?, None)
        }
        r => (r?, hw.map(str::to_string)),
    };
    let mut film = film;
    // sound times onto the file's clock: ffmpeg moves the earliest stream
    // to zero, and a sound track that starts later starts that much later
    if let (Some(a), Some(s)) = (film.audio.as_mut(), stream) {
        let first = facts
            .video
            .as_ref()
            .and_then(|v| v.start_time)
            .into_iter()
            .chain(facts.audio.iter().filter_map(|x| x.start_time))
            .fold(f64::INFINITY, f64::min);
        if let Some(start) = s.start_time.filter(|_| first.is_finite()) {
            a.shift(start - first);
        }
    }

    meter.send(Stage::Rules, 0.99, Some(0.0));
    let m = Measurements {
        ffmpeg_version,
        facts,
        audio: film.audio,
        picture: film.picture,
        seconds: meter.elapsed(),
        decoded_on,
    };
    meter.done(Stage::Rules);
    Ok(m)
}

fn fraction(t: f64, total: f64) -> f64 {
    if total > 0.0 && t.is_finite() {
        (t / total).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// None when the file has no audio at all (rules report that); an index past
/// the end is the caller's mistake and an error
fn pick_audio(facts: &FileFacts, n: usize) -> Result<Option<&AudioFacts>> {
    if facts.audio.is_empty() {
        return Ok(None);
    }
    facts
        .audio
        .get(n)
        .map(Some)
        .ok_or(Error::AudioStreamOutOfRange {
            requested: n,
            available: facts.audio.len(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(codec: &str, duration: Option<&str>) -> FileFacts {
        let d = duration.map_or(String::new(), |d| format!(r#","duration":"{d}""#));
        let json = format!(
            r#"{{"streams":[{{"index":0,"codec_type":"video","codec_name":"{codec}","width":640,"height":360,"r_frame_rate":"25/1","avg_frame_rate":"25/1"}}],"format":{{"format_name":"x"{d}}}}}"#
        );
        probe::facts_from_json(Path::new("x"), json.as_bytes()).expect("facts")
    }

    #[test]
    fn a_still_is_an_image_with_no_length_not_any_film_without_one() {
        assert!(is_still(&facts("png", None)));
        assert!(is_still(&facts("mjpeg", Some("0.04"))));
        // a raw h264 stream has no duration at all, and is still a film
        assert!(!is_still(&facts("h264", None)));
        assert!(!is_still(&facts("mjpeg", Some("30.0"))));
    }
}
