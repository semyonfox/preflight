use crate::audio::AudioAnalysis;
use crate::preset::Preset;
use crate::rules;
use crate::types::{AudioFacts, TimeRange, VideoFacts};

use super::FixId;
use super::level::db_to_lin_unclamped;
use super::timing::conform_target;

/// -3 dB: a sound played from two speakers at this gain each is as loud as
/// it was from one
const HALF_POWER: f64 = std::f64::consts::FRAC_1_SQRT_2;
const DEHUM_HARMONICS: u32 = 5;
const DEHUM_Q: f64 = 30.0;

pub(super) fn balance_gain(a: &AudioAnalysis) -> Option<(usize, f64)> {
    let st = a.channels.stereo.as_ref()?;
    let b = st.balance_db;
    b.is_finite()
        .then(|| (if b > 0.0 { st.right } else { st.left }, b.abs()))
}

pub(super) fn target_rate(preset: &Preset) -> u32 {
    let rates = &preset.audio.sample_rates;
    if rates.is_empty() || rates.contains(&48000) {
        48000
    } else {
        rates[0]
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct AudioPlan {
    pub(super) shape: Vec<String>,
    pub(super) gain_db: f64,
    pub(super) limit: Option<f64>,
    pub(super) codec: Option<&'static str>,
    pub(super) out_channels: u16,
    pub(super) out_rate: u32,
    pub(super) out_layout: Option<&'static str>,
}

impl AudioPlan {
    pub(super) fn filters(&self) -> Option<String> {
        let mut f = self.shape.clone();
        f.extend(self.level());
        (!f.is_empty()).then(|| f.join(","))
    }

    pub(super) fn level_filters(&self) -> Option<String> {
        let f = self.level();
        (!f.is_empty()).then(|| f.join(","))
    }

    fn level(&self) -> Vec<String> {
        let mut f = Vec::new();
        if self.gain_db.abs() >= 0.05 {
            f.push(format!("volume={:.2}dB", self.gain_db));
        }
        if let Some(limit) = self.limit {
            // level=0 stops alimiter normalising its output back up, and
            // latency=1 removes its lookahead delay so sync is kept
            f.push(format!(
                "alimiter=limit={limit:.5}:attack=5:release=50:level=0:latency=1"
            ));
        }
        f
    }
}

pub(super) fn shape_audio(
    ids: &[FixId],
    stream: &AudioFacts,
    preset: &Preset,
    video: Option<&VideoFacts>,
    audio: Option<&AudioAnalysis>,
) -> AudioPlan {
    let hum_hz = audio.and_then(|a| a.hum.mains_hz);
    let mut plan = AudioPlan {
        out_channels: stream.channels,
        out_rate: stream.sample_rate,
        ..AudioPlan::default()
    };
    if ids.contains(&FixId::RemoveDc) {
        // 8 Hz is far below anything audible: 0.1 dB down at 20 Hz
        plan.shape.push("highpass=f=8:poles=2".into());
    }
    if ids.contains(&FixId::Dehum)
        && let Some(hz) = hum_hz
    {
        // first in the chain, on the sound as recorded. Q 30 is about 2 Hz
        // wide at 50, narrow enough to miss a bass line
        for h in 1..=DEHUM_HARMONICS {
            plan.shape
                .push(format!("bandreject=f={}:width_type=q:w={DEHUM_Q}", hz * h));
        }
    }
    // both on the original channels and timeline, before anything resamples,
    // speeds up or folds down the sound
    if let Some(a) = audio
        && let Some(st) = &a.channels.stereo
        && let Some(layout) = pan_layout(stream)
    {
        if ids.contains(&FixId::Balance)
            && let Some((quiet, gain)) = balance_gain(a)
        {
            let louder = format!("{:.5}*c{quiet}", db_to_lin_unclamped(gain));
            plan.shape
                .push(pan(layout, stream.channels, &[(quiet, louder)]));
        }
        let tone = rules::centre_ranges(a);
        if ids.contains(&FixId::CentreOneSided) && !tone.is_empty() {
            // the stretches are on the file's clock (the pipeline put them
            // there), which is the clock the filter's t runs on too
            plan.shape.push(centre_stretches(
                &tone,
                (st.left, st.right),
                stream.channels,
                layout,
            ));
        }
    }
    if ids.contains(&FixId::Conform)
        && let Some(v) = video
        && let Some(to) = conform_target(v, preset)
    {
        // play the samples faster by the same ratio as the picture, then
        // bring the rate back: a clean speed change, no time-stretching
        let ratio = f64::from(to) / v.frame_rate.as_f64();
        let rate = (f64::from(stream.sample_rate) * ratio).round();
        plan.shape.push(format!(
            "asetrate={rate:.0},aresample={}",
            stream.sample_rate
        ));
    }
    if ids.contains(&FixId::SampleRate) {
        // the soxr resampler isn't in every build, swr at high precision is
        plan.out_rate = target_rate(preset);
        plan.shape.push(format!(
            "aresample={}:resampler=swr:filter_size=64:phase_shift=10:cutoff=0.97",
            plan.out_rate
        ));
    }
    let front = audio
        .and_then(|a| a.channels.stereo.as_ref())
        .map(|st| (st.left, st.right))
        .zip(pan_layout(stream));
    if let Some(((left, right), layout)) = front {
        // a sound moved from one speaker to two at -3 dB each is as loud
        // as it was, so filling a side doesn't change the loudness
        let rewrite: Option<[(usize, String); 2]> = if ids.contains(&FixId::FillRight) {
            Some([
                (left, format!("{HALF_POWER:.5}*c{left}")),
                (right, format!("{HALF_POWER:.5}*c{left}")),
            ])
        } else if ids.contains(&FixId::FillLeft) {
            Some([
                (left, format!("{HALF_POWER:.5}*c{right}")),
                (right, format!("{HALF_POWER:.5}*c{right}")),
            ])
        } else if ids.contains(&FixId::FlipPolarity) && ids.len() > 99 {
            Some([(left, format!("c{left}")), (right, format!("-1*c{right}"))])
        } else {
            None
        };
        if let Some(rewrite) = rewrite {
            plan.shape.push(pan(layout, stream.channels, &rewrite));
            if stream.channels == 2 {
                plan.out_layout = Some("stereo");
            }
        }
    }
    if ids.contains(&FixId::Upmix) {
        plan.shape.push(format!(
            "pan=stereo|c0={HALF_POWER:.5}*c0|c1={HALF_POWER:.5}*c0"
        ));
        plan.out_channels = 2;
        plan.out_layout = Some("stereo");
    } else if ids.contains(&FixId::Downmix) {
        // ITU-R BS.775 fold-down: centre and surrounds at -3 dB, no LFE
        plan.shape
            .push("pan=stereo|c0=c0+0.707*c2+0.707*c4|c1=c1+0.707*c2+0.707*c5".into());
        plan.out_channels = 2;
        plan.out_layout = Some("stereo");
    } else if ids.contains(&FixId::ChannelLayout) {
        let tag = if stream.channels == 6 {
            "5.1"
        } else {
            "stereo"
        };
        plan.shape.push(format!("aformat=channel_layouts={tag}"));
        plan.out_layout = Some(tag);
    }
    plan
}

/// a pan filter that rewrites some channels and passes the rest through
fn pan(layout: &str, channels: u16, rewrite: &[(usize, String)]) -> String {
    let channels: Vec<String> = (0..usize::from(channels))
        .map(|c| match rewrite.iter().find(|(i, _)| *i == c) {
            Some((_, expr)) => format!("c{c}={expr}"),
            None => format!("c{c}=c{c}"),
        })
        .collect();
    format!("pan={layout}|{}", channels.join("|"))
}

/// the layout name pan needs to write the stream's channels back as they were
fn pan_layout(stream: &AudioFacts) -> Option<&str> {
    match (stream.layout.as_deref(), stream.channels) {
        (Some(l), _) => Some(l),
        (None, 2) => Some("stereo"),
        (None, 6) => Some("5.1"),
        _ => None,
    }
}

const CENTRE_RAMP: f64 = 0.2;
/// gain samples for the centring fade: 256 is about 5 ms at 48 kHz, fine
/// enough that the steps can't be heard
const CENTRE_STEP_SAMPLES: u32 = 256;
/// and back to big frames after the fade, or everything downstream pays
/// its per-frame cost sixteen times over
const REGROUP_SAMPLES: u32 = 4096;

/// adds to each side what's missing from an even -3 dB mix of the two, faded
/// in only over the stretches, so the rest passes through untouched. ADR-0002
fn centre_stretches(
    stretches: &[TimeRange],
    (left, right): (usize, usize),
    channels: u16,
    layout: &str,
) -> String {
    let terms: Vec<String> = stretches
        .iter()
        .map(|r| {
            let from = r.start - CENTRE_RAMP / 2.0;
            let to = r.end + CENTRE_RAMP / 2.0;
            format!("clip((t-{from:.3})/{CENTRE_RAMP},0,1)*clip(({to:.3}-t)/{CENTRE_RAMP},0,1)")
        })
        .collect();
    let (half, rest) = (HALF_POWER, 1.0 - HALF_POWER);
    let merged = pan(
        layout,
        channels,
        &[
            (left, format!("c{left}+c{channels}")),
            (right, format!("c{right}+c{}", channels + 1)),
        ],
    );
    format!(
        "asplit=2[pf_orig][pf_diff];\
         [pf_diff]pan=stereo|c0={half:.5}*c{right}-{rest:.5}*c{left}|c1={half:.5}*c{left}-{rest:.5}*c{right},\
         asetnsamples=n={CENTRE_STEP_SAMPLES}:p=0,\
         volume=volume='min(1,{})':eval=frame,\
         asetnsamples=n={REGROUP_SAMPLES}:p=0[pf_ramp];\
         [pf_orig][pf_ramp]amerge=inputs=2,{merged}",
        terms.join("+")
    )
}
