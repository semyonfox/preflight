use std::collections::BTreeMap;

use crate::audio::AudioAnalysis;
use crate::audio::channels::{self, StereoKind};
use crate::layout::{self, ChannelRole};
use crate::preset::Preset;
use crate::types::{AudioFacts, CheckId, Finding, FrameRate, Severity, TimeRange, is_untagged};
use crate::vocab::{Field, name_of};

use super::balance::faint_room_tone;
use super::finding;
use super::text::{
    capitalise, channel_label, channel_noun, channel_phrase, list_ranges, listed, plural, stretches,
};

const MONO_SUM_LOSS_WARN_DB: f64 = -6.0;
const CENTER_QUIET_RATIO: f64 = 0.1;
const FRONT_ACTIVE_RATIO: f64 = 0.2;
const LFE_HIGHBAND_WARN: f64 = 0.3;
const SURROUND_LOUD_DB: f64 = 3.0;

pub(super) fn channel_layout(
    stream: &AudioFacts,
    preset: &Preset,
    audio: Option<&AudioAnalysis>,
    out: &mut Vec<Finding>,
) {
    let roles = match audio {
        Some(a) => a.roles.clone(),
        None => layout::channel_roles(stream.layout.as_deref(), stream.channels),
    };
    let order = (0..roles.len())
        .map(|i| channel_label(&roles, i))
        .collect::<Vec<_>>()
        .join(", ");
    let accepted = &preset.audio.accepted_layouts;
    if !accepted.is_empty() {
        // PCM in MOV is often untagged, so the channel count still has to
        // fit one of the accepted layouts or a mono master would only warn
        let count_fits = accepted
            .iter()
            .map(|l| layout_channel_count(l))
            .collect::<Option<Vec<u16>>>()
            .is_none_or(|counts| counts.contains(&stream.channels));
        let tag = stream.layout.as_deref().filter(|t| !is_untagged(Some(t)));
        let wants = preset.wants(Field::Channels);
        let channels = plural(usize::from(stream.channels), "channel", "channels");
        let not_accepted = |delivered: String| {
            finding(
                CheckId::ChannelLayout,
                preset.severity(Field::Channels, Severity::Fail),
                &preset.title(
                    Field::Channels,
                    "Audio channels not accepted",
                    "The number of audio channels",
                ),
                format!("{delivered}. {}", preset.asks_for(Field::Channels, &wants)),
                "A layout the festival doesn't list gets downmixed by their system or rejected.",
                Some(format!(
                    "Deliver {wants}: in Resolve set the main bus format in Fairlight and pick that \
                     bus on the Deliver page. In Premiere use Export > Audio > Channels."
                )),
                vec![],
            )
        };
        match tag {
            None if !count_fits => out.push(not_accepted(format!(
                "{channels} with no layout tag, assumed to be {order}"
            ))),
            None => out.push(finding(
                CheckId::ChannelLayout,
                Severity::Warn,
                "Audio layout untagged",
                format!("{channels} with no layout tag, assumed to be {order}."),
                "Without a tag the festival's tools guess the speaker order, and a wrong guess \
                 puts dialogue in the wrong speaker.",
                Some(
                    "Export from a bus with a named format: Resolve Deliver page > Audio > \
                     Output Track 1 set to a Stereo or 5.1 bus. Premiere: Export > Audio > \
                     Channels, Stereo or 5.1."
                        .into(),
                ),
                vec![],
            )),
            Some(tag) if !listed(accepted, tag) => {
                out.push(not_accepted(format!(
                    "The sound is {} ({channels})",
                    name_of(Field::Channels, tag)
                )));
            }
            Some(_) => {}
        }
    }
    if is_untagged(stream.layout.as_deref()) && stream.channels == 6 {
        out.push(finding(
            CheckId::ChannelLayout,
            Severity::Info,
            "Assumed 5.1 channel order",
            format!(
                "6 untagged channels were read in the usual 5.1 order: {order}. If the mix was \
                 laid out another way (L C R Ls Rs LFE is common too), the surround checks are \
                 looking at the wrong speakers."
            ),
            "Six-channel files come in more than one channel order and only the tag says which.",
            Some(
                "Confirm the channel order with whoever mixed it and put it on the delivery sheet."
                    .into(),
            ),
            vec![],
        ));
    }
}

fn layout_channel_count(layout: &str) -> Option<u16> {
    match layout.to_ascii_lowercase().as_str() {
        "mono" => Some(1),
        "stereo" => Some(2),
        "2.1" | "3.0" => Some(3),
        "quad" | "4.0" => Some(4),
        "5.0" | "5.0(side)" => Some(5),
        "5.1" | "5.1(side)" => Some(6),
        "7.1" => Some(8),
        _ => None,
    }
}

pub(super) fn silent_channels(a: &AudioAnalysis, fps: Option<FrameRate>, out: &mut Vec<Finding>) {
    let ch = &a.channels;
    let role = |c: usize| a.roles.get(c).copied().unwrap_or(ChannelRole::Other);
    for &channel in &ch.silent_channels {
        match role(channel) {
            ChannelRole::Lfe => {
                out.push(finding(
                    CheckId::SilentChannel,
                    Severity::Info,
                    "LFE channel is empty",
                    "The LFE (subwoofer) channel carries no sound for the whole film.".into(),
                    "Fine if the mix has no low effects. The main speakers still play the bass.",
                    None,
                    vec![],
                ));
                continue;
            }
            ChannelRole::LeftSurround
            | ChannelRole::RightSurround
            | ChannelRole::LeftBack
            | ChannelRole::RightBack => {
                out.push(finding(
                    CheckId::SilentChannel,
                    Severity::Warn,
                    &format!("Silent {}", channel_noun(&a.roles, channel)),
                    format!(
                        "{} is silent for the whole film.",
                        capitalise(&channel_phrase(&a.roles, channel))
                    ),
                    "A 5.1 file with empty surrounds is usually a stereo mix in a 5.1 wrapper, \
                     or surround tracks that weren't routed.",
                    Some("Route the surround tracks, or deliver the mix as stereo.".into()),
                    vec![],
                ));
                continue;
            }
            _ => {}
        }
        out.push(finding(
            CheckId::SilentChannel,
            Severity::Fail,
            &format!("Silent {}", channel_noun(&a.roles, channel)),
            format!(
                "{} is silent for the whole film while the others carry sound.",
                capitalise(&channel_phrase(&a.roles, channel))
            ),
            "A silent channel is usually a routing mistake, and that speaker stays quiet in the \
             cinema.",
            Some(
                if role(channel) == ChannelRole::Center {
                    "Route the dialogue to the centre channel (Fairlight: Bus Assign, Premiere: \
                     Audio Track Mixer), or deliver the mix as stereo."
                } else {
                    "Check the track routing (Fairlight: Bus Assign, Premiere: Audio Track \
                     Mixer). Mono dialogue panned hard to one side is the usual cause, so pan it \
                     centre."
                }
                .into(),
            ),
            vec![],
        ));
    }

    // surrounds, the centre and the LFE are silent for long stretches in any
    // real mix; one side of the front pair dropping out isn't
    let mut by_channel: BTreeMap<usize, Vec<TimeRange>> = BTreeMap::new();
    // faint room tone isn't a dropout: the one-sided rule reports it
    for s in ch
        .silent_ranges
        .iter()
        .filter(|s| is_front_side(a, s.channel))
        .filter(|s| !faint_room_tone(s))
    {
        by_channel.entry(s.channel).or_default().push(s.range);
    }
    for (channel, ranges) in by_channel {
        out.push(finding(
            CheckId::SilentChannel,
            Severity::Warn,
            &format!("{} drops out", capitalise(&channel_noun(&a.roles, channel))),
            format!(
                "{} goes silent while the others carry sound: {}.",
                capitalise(&channel_phrase(&a.roles, channel)),
                list_ranges(&ranges, fps)
            ),
            "A channel that cuts out mid-film is usually a muted track or a clip routed to one \
             side by mistake.",
            Some(
                "Check the timeline at those timecodes for a muted track, a clip with a channel \
                 disabled, or a pan automation jump."
                    .into(),
            ),
            ranges,
        ));
    }
}

pub(super) fn correlation(a: &AudioAnalysis, fps: Option<FrameRate>, out: &mut Vec<Finding>) {
    let Some(s) = &a.channels.stereo else {
        return;
    };
    // a whole film out of phase has its own card; stretches of it are what
    // the whole-film figure averages away
    let cancelling: Vec<TimeRange> = a.channels.out_of_phase.iter().map(|p| p.range).collect();
    if s.kind != StereoKind::PhaseInverted && !cancelling.is_empty() {
        out.push(finding(
            CheckId::ChannelCorrelation,
            Severity::Warn,
            "Out of phase in places",
            format!(
                "Left and right cancel each other in {}: {}.",
                stretches(cancelling.len()),
                list_ranges(&cancelling, fps)
            ),
            "Played in mono, on a phone, a laptop or some cinema systems, those moments go \
             thin or nearly vanish.",
            Some(
                "Look at those timecodes for a music cue or effect with a stereo widener on it, \
                 or a clip with one side polarity-flipped, and fix that clip."
                    .into(),
            ),
            cancelling,
        ));
    }
    match s.kind {
        StereoKind::PhaseInverted => out.push(finding(
            CheckId::ChannelCorrelation,
            Severity::Fail,
            "Left and right are out of phase",
            format!(
                "Correlation is {:.2}. Summed to mono the mix {}.",
                s.correlation,
                if s.mono_sum_loss_db <= channels::MONO_SUM_LOSS_FLOOR_DB {
                    format!(
                        "cancels out almost completely, {:.0} dB or more quieter",
                        -channels::MONO_SUM_LOSS_FLOOR_DB
                    )
                } else {
                    format!("drops by {:.1} dB", -s.mono_sum_loss_db)
                }
            ),
            "On a mono speaker, a phone or a TV downmix the sound cancels out and nearly \
             disappears.",
            Some(
                "Find the track with one side polarity-flipped and flip it back: Fairlight \
                 Inspector > Phase invert. In Premiere remove the Invert effect, or use Fill Left \
                 with Right for mono dialogue."
                    .into(),
            ),
            vec![],
        )),
        StereoKind::DualMono => out.push(finding(
            CheckId::ChannelCorrelation,
            Severity::Info,
            "Stereo is dual mono",
            format!(
                "Left and right carry the same signal (correlation {:.2}).",
                s.correlation
            ),
            "Fine for a dialogue-led short, but there's no stereo width, so check it's \
             intentional.",
            None,
            vec![],
        )),
        StereoKind::Stereo if s.mono_sum_loss_db <= MONO_SUM_LOSS_WARN_DB => out.push(finding(
            CheckId::ChannelCorrelation,
            Severity::Warn,
            "Partial phase cancellation",
            format!(
                "Summed to mono the mix drops by {:.1} dB (correlation {:.2}). Ordinary \
                     stereo drops about 3 dB.",
                -s.mono_sum_loss_db, s.correlation
            ),
            "Anyone hearing it in mono, on a phone or some TVs, gets a thinner, quieter mix.",
            Some(
                "Look for two mics on the same source out of alignment, or a stereo widener \
                     on the bus. Nudge or polarity-flip the offending track until the mono sum \
                     holds up."
                    .into(),
            ),
            vec![],
        )),
        StereoKind::Stereo => {}
    }
}

/// a dead side reads as the analyser's silence floor, a meaningless 90-odd
/// dB lean, and the silent channel rule already reports it
pub(super) fn is_front_side(a: &AudioAnalysis, channel: usize) -> bool {
    matches!(
        a.roles.get(channel),
        Some(ChannelRole::Left | ChannelRole::Right)
    )
}

pub(super) fn front_side_silent(a: &AudioAnalysis) -> bool {
    a.channels.stereo.as_ref().is_some_and(|s| {
        let silent = &a.channels.silent_channels;
        silent.contains(&s.left) || silent.contains(&s.right)
    })
}

pub(super) fn surround(a: &AudioAnalysis, out: &mut Vec<Finding>) {
    let Some(s) = &a.channels.surround else {
        return;
    };
    let fronts_active = a.channels.per_channel.iter().any(|c| {
        matches!(c.role, ChannelRole::Left | ChannelRole::Right)
            && c.active_ratio >= FRONT_ACTIVE_RATIO
    });
    // a centre with nothing on it at all has its own card already
    let centre_silent = layout::index_of(&a.roles, ChannelRole::Center)
        .is_some_and(|c| a.channels.silent_channels.contains(&c));
    if s.center_active_ratio < CENTER_QUIET_RATIO && fronts_active && !centre_silent {
        out.push(finding(
            CheckId::Surround,
            Severity::Warn,
            "Centre channel nearly empty",
            format!(
                "The centre carries sound for {:.0}% of the film while left and right are busy. \
                 In a 5.1 mix dialogue normally lives in the centre.",
                s.center_active_ratio * 100.0
            ),
            "The centre speaker anchors voices to the screen. Without it dialogue drifts for \
             anyone sitting off to one side.",
            Some(
                "Pan dialogue to C in the Fairlight 5.1 panner, or route it to the centre \
                 channel in Premiere's Audio Track Mixer. Also check the channel order."
                    .into(),
            ),
            vec![],
        ));
    }
    if let Some(ratio) = s.lfe_highband_ratio.filter(|r| *r > LFE_HIGHBAND_WARN) {
        out.push(finding(
            CheckId::Surround,
            Severity::Warn,
            "LFE carries full-range sound",
            format!(
                "{:.0}% of the LFE energy is above 120 Hz. A proper LFE is almost all below it.",
                ratio * 100.0
            ),
            "The subwoofer can't play that, and it usually means a full-range channel was \
             routed to the LFE by mistake.",
            Some(
                "Check the channel order and the LFE sends. Only send low effects there and \
                 low-pass the LFE bus at 120 Hz."
                    .into(),
            ),
            vec![],
        ));
    }
    let Some(d) = s.surround_minus_front_db else {
        return;
    };
    // a dead front or surround channel drags its side down to the silence
    // floor, and the silent channel rule already reports it
    let level_channel_silent = a.channels.silent_channels.iter().any(|&c| {
        matches!(
            a.roles.get(c),
            Some(
                ChannelRole::Left
                    | ChannelRole::Right
                    | ChannelRole::LeftSurround
                    | ChannelRole::RightSurround
                    | ChannelRole::LeftBack
                    | ChannelRole::RightBack
            )
        )
    });
    if !level_channel_silent && d.is_finite() && d > SURROUND_LOUD_DB {
        out.push(finding(
            CheckId::Surround,
            Severity::Warn,
            "Surrounds louder than the fronts",
            format!("The surround channels average {d:.1} dB louder than left and right."),
            "Surrounds that outweigh the screen usually mean swapped channels or a mis-routed \
             bus, and the audience sits closer to them than to the screen.",
            Some(
                "Check the channel order first (swapped L/R and Ls/Rs pairs are common), then \
                 bring the surround bus down."
                    .into(),
            ),
            vec![],
        ));
    }
}
