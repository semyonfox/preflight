//! one decode pass, every audio analyser fed the same chunks

pub mod channels;
pub mod clipping;
pub mod dropouts;
pub mod hum;
pub mod loudness;
pub mod signals;

use serde::Serialize;

use self::channels::{ChannelAnalyser, ChannelsResult};
use self::clipping::{ClippingDetector, ClippingResult};
use self::dropouts::{DropoutDetector, DropoutsResult};
use self::hum::{HumDetector, HumResult};
use self::loudness::{LoudnessMeter, LoudnessResult};
use self::signals::{SignalsAnalyser, SignalsResult};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::thread;

use crate::decode::FrameSource;
use crate::layout::ChannelRole;
use crate::types::{Seconds, TimeRange};
use crate::{Error, Result};

/// frames per chunk handed to the analysers; ~85 ms at 48 kHz
pub const CHUNK_FRAMES: usize = 4096;
/// chunks the loudness meter may fall behind by, about a second and a half
const LOUDNESS_QUEUE: usize = 16;

#[derive(Debug, Clone, Serialize)]
pub struct AudioAnalysis {
    pub audio_index: usize,
    pub sample_rate: u32,
    pub channel_count: u16,
    pub roles: Vec<ChannelRole>,
    /// where the first sample sits on the file's clock, the one every
    /// timecode is shown in. 0 until the pipeline shifts it there
    #[serde(default)]
    pub start: Seconds,
    /// seconds of audio actually decoded
    pub duration: Seconds,
    pub clipping: ClippingResult,
    pub loudness: LoudnessResult,
    pub channels: ChannelsResult,
    pub dropouts: DropoutsResult,
    pub hum: HumResult,
    pub signals: SignalsResult,
}

impl AudioAnalysis {
    /// the analysers count from the first sample; the picture, and every
    /// timecode a viewer sees, count from the start of the file. a sound
    /// track that starts late or early is moved onto the file's clock here,
    /// once, so findings, previews and the black-with-silence pairing agree
    pub fn shift(&mut self, by: Seconds) {
        if by == 0.0 || !by.is_finite() {
            return;
        }
        let move_by = |r: &mut TimeRange| {
            r.start += by;
            r.end += by;
        };
        self.start += by;
        self.clipping
            .regions
            .iter_mut()
            .for_each(|r| move_by(&mut r.range));
        self.channels
            .silent_ranges
            .iter_mut()
            .for_each(|r| move_by(&mut r.range));
        self.channels
            .one_sided
            .iter_mut()
            .for_each(|r| move_by(&mut r.range));
        self.channels
            .out_of_phase
            .iter_mut()
            .for_each(|r| move_by(&mut r.range));
        self.dropouts
            .events
            .iter_mut()
            .for_each(|e| move_by(&mut e.range));
        self.signals.tone.iter_mut().for_each(move_by);
        self.signals.pops.iter_mut().for_each(move_by);
        self.loudness.short_term.iter_mut().for_each(|p| p.t += by);
    }

    /// where the sound ends on the file's clock
    pub fn end(&self) -> Seconds {
        self.start + self.duration
    }
}

/// pulls interleaved f32 frames from the reader and feeds every analyser the
/// same chunk, then finishes the reader so a failed ffmpeg surfaces as an
/// error rather than a short film
pub fn analyse(
    reader: impl FrameSource,
    audio_index: usize,
    roles: &[ChannelRole],
    lossy: bool,
) -> Result<AudioAnalysis> {
    analyse_with(
        reader,
        audio_index,
        roles,
        lossy,
        &mut |_| {},
        &AtomicBool::new(false),
    )
}

/// analyse, reporting seconds decoded after each chunk and stopping with
/// Error::Cancelled once `cancel` is set (dropping the reader kills ffmpeg)
/// `lossy` says whether the sound went through a lossy codec, which
/// smears clipping (clipping::lossy_codec)
pub fn analyse_with(
    mut reader: impl FrameSource,
    audio_index: usize,
    roles: &[ChannelRole],
    lossy: bool,
    progress: &mut dyn FnMut(Seconds),
    cancel: &AtomicBool,
) -> Result<AudioAnalysis> {
    let channels = reader.channels();
    let sample_rate = reader.sample_rate();
    assert_eq!(
        roles.len(),
        channels,
        "roles must match decoded channel count"
    );

    let mut clipping = ClippingDetector::new(channels, sample_rate, lossy);
    let mut chans = ChannelAnalyser::new(roles, sample_rate);
    let mut dropouts = DropoutDetector::new(channels, sample_rate);
    let mut hum = HumDetector::new(channels, sample_rate);
    let mut signals = SignalsAnalyser::new(channels, sample_rate);

    // loudness with true peak is over half the work here, so it gets a
    // thread of its own and the rest share this one
    let (to_meter, chunks) = sync_channel::<Arc<[f32]>>(LOUDNESS_QUEUE);
    let mut buf = vec![0f32; CHUNK_FRAMES * channels];
    let mut frames_total: u64 = 0;
    let loudness = thread::scope(|s| -> Result<LoudnessResult> {
        let meter = s.spawn(move || {
            let mut m = LoudnessMeter::new(roles, sample_rate);
            for chunk in chunks {
                m.feed(chunk);
            }
            m.finish()
        });
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let frames = reader.read_frames(&mut buf)?;
            if frames == 0 {
                break;
            }
            let chunk: Arc<[f32]> = Arc::from(&buf[..frames * channels]);
            // the meter only hangs up by panicking, which join passes on
            let _ = to_meter.send(chunk.clone());
            clipping.feed(&chunk);
            chans.feed(&chunk);
            dropouts.feed(&chunk);
            hum.feed(&chunk);
            signals.feed(&chunk);
            frames_total += frames as u64;
            progress(frames_total as f64 / f64::from(sample_rate.max(1)));
        }
        drop(to_meter);
        // a panic in the meter is a bug; let it surface as one
        Ok(meter
            .join()
            .unwrap_or_else(|p| std::panic::resume_unwind(p)))
    })?;
    reader.finish()?;

    Ok(AudioAnalysis {
        audio_index,
        sample_rate,
        channel_count: channels as u16,
        roles: roles.to_vec(),
        start: 0.0,
        duration: frames_total as f64 / f64::from(sample_rate),
        clipping: clipping.finish(),
        loudness,
        channels: chans.finish(),
        dropouts: dropouts.finish(),
        hum: hum.finish(),
        signals: signals.finish(),
    })
}
