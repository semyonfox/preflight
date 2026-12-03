//! turns measurements into findings. the only place thresholds meet prose

use std::cmp::{Ordering, Reverse};
use std::collections::BTreeMap;

use crate::audio::AudioAnalysis;
use crate::audio::channels::{self, OneSidedRange, SilentRange, StereoKind};
use crate::audio::clipping::{ClipKind, ClipRegion};
use crate::audio::dropouts::{Dropout, DropoutKind};
use crate::framing::Bars;
use crate::layout::{self, ChannelRole};
use crate::picture::PictureAnalysis;
use crate::preset::Preset;
use crate::types::{
    AudioFacts, CheckId, FileFacts, Finding, FrameRate, Seconds, Severity, TimeRange, VideoFacts,
    is_untagged, timecode,
};

/// a listed frame rate this close counts as a match
const FRAME_RATE_EXACT: f64 = 0.001;
/// this close is the 1000/1001 family (23.976 vs 24), a conform not a re-edit
const FRAME_RATE_NEAR: f64 = 0.1;
/// full-scale clipping this bad fails rather than warns
const CLIP_FAIL_SAMPLES: u64 = 100;
const CLIP_FAIL_REGIONS: usize = 3;
/// true peak more than this over the limit fails
const TRUE_PEAK_FAIL_OVER_DB: f64 = 1.0;
/// presets that set a target but no tolerance
const DEFAULT_TOLERANCE_LU: f64 = 1.0;
/// off target by more than this fails rather than warns
const LOUDNESS_FAIL_LU: f64 = 3.0;
const LOUDNESS_RANGE_INFO_LU: f64 = 20.0;
/// peaks above this mean there is sound, whatever the loudness reading
const SILENT_PEAK_DBFS: f64 = -70.0;
/// the loudness standard's shortest block
const LOUDNESS_MIN_SECONDS: Seconds = 0.4;
/// the widest shape films come in (Ultra Panavision is 2.76:1)
const SCOPE_WIDEST: f64 = 2.8;
const MONO_SUM_LOSS_WARN_DB: f64 = -6.0;
const BALANCE_WARN_DB: f64 = 3.0;
const BALANCE_FAIL_DB: f64 = 6.0;
/// a one-sided stretch whose quiet side is this quiet and this steady only
/// carries room tone. real room tone (a lecture hall, a classroom, a library
/// study room) moved 1.0 to 2.5 dB over 15 s; ambience with people in it,
/// and music, move more
const ROOM_TONE_MAX_DBFS: f64 = -45.0;
const ROOM_TONE_SPREAD_DB: f64 = 2.5;
/// a side under the −60 dBFS line but above this still has something on
/// it; at or below it is digital silence or dither, a muted track
const ROOM_TONE_MIN_DBFS: f64 = -90.0;
/// one-sided stretches on the side a leaning mix favours, covering this
/// share of the film, are the lean itself rather than scenes
const LEAN_COVERAGE: f64 = 0.5;
const CENTER_QUIET_RATIO: f64 = 0.1;
const FRONT_ACTIVE_RATIO: f64 = 0.2;
const LFE_HIGHBAND_WARN: f64 = 0.3;
const SURROUND_LOUD_DB: f64 = 3.0;
/// dropouts this close to the head or tail are the film starting or ending
const DROPOUT_EDGE: Seconds = 1.0;
const SILENCE_GAP_MIN: Seconds = 0.020;
/// a hole in sound that was already this quiet can't be heard (a fade's
/// last breath going to digital zero)
const DROPOUT_AUDIBLE_DBFS: f64 = -60.0;
const SILENCE_GAP_MAX: Seconds = 2.0;
/// a level drop this deep went below the noise floor of any real recording,
/// so the exact figure only reflects the analyser's floor for zero samples
const DROP_TO_SILENCE_DB: f64 = 100.0;
/// black or frozen picture this close to the head or tail is a leader or a
/// fade, not a gap
const PICTURE_EDGE: Seconds = 2.0;
/// slack for durations that are a whole number of analysis blocks
const EPSILON: Seconds = 1e-6;
/// ranges spelled out in a detail before "and N more"
const MAX_LISTED: usize = 5;

/// contract:
/// - output sorted by severity (Fail first), then first range start, then
///   title; file-level findings (no ranges) sort before timed ones within
///   a severity
/// - every timecode in `detail` comes from types::timecode with the video
///   frame rate (None when there's no video)
/// - channel names come from layout::role_name using audio.roles
/// - rules (CheckId → condition → severity):
///   - VideoCodec: no video → Fail. codec in preferred → nothing. in accepted
///     → Info "accepted but not preferred". in neither, when the preset
///     lists any codecs → Fail. preset lists none → nothing
///   - FrameRate: preset list empty → nothing. within 0.001 of a listed rate
///     → nothing. within 0.1 of one (23.976 vs 24, 29.97 vs 30) → Warn:
///     labs usually conform with a 0.1% speed change, confirm with the
///     festival. otherwise → Fail with fix: conform in the export settings
///   - Resolution: judged on the picture as it plays (shown_size). short
///     side < min_height → Fail, except a full-width landscape frame (long
///     side ≥ min_height·16/9, no wider than 2.8:1) → Info: a scope film at
///     1920x804 is HD in a wider shape. a DCI flat or scope frame under a
///     cinema_container preset says nothing
///   - CinemaContainer: cinema_container presets only. the picture inside
///     any bars (framing) picks flat (under 2.1:1) or scope, and the frame
///     width picks 2K or 4K (cinema_fit). a frame that isn't that size →
///     Warn, bars or not
///   - Interlaced: progressive_only and field_order not in
///     {None, "progressive", "unknown"} → Fail
///   - AudioCodec: no audio → Fail. accepted_codecs non-empty and codec not
///     listed → Fail (e.g. aac in a master). big-endian PCM matches its
///     little-endian name
///   - SampleRate: list non-empty and rate not listed → Fail, fix: resample
///     to 48 kHz in export settings
///   - ChannelLayout: accepted_layouts non-empty: layout untagged (None or
///     "unknown") → Warn "untagged, assumed <roles>"; tagged but not listed
///     → Fail. independently, untagged with 6 channels → Info naming the
///     assumed order
///   - MultipleAudioStreams: > 1 audio stream → Info saying which was
///     checked
///   - Clipping: FullScale regions: clipped_samples ≥ 100 or regions ≥ 3 →
///     Fail, else Warn; detail counts regions and names the worst (most
///     samples) with channel and timecode; ranges = all regions. FlatTop
///     regions → Warn "clipped before the mix, flat tops at X dBFS"
///   - TruePeak: max set and measured > max: over by > 1 dB → Fail, else
///     Warn; fix: true-peak limiter at the limit, or lower the master
///   - Loudness: target set: integrated None → Fail (silent?); off target by
///     more than tolerance: > 3 LU → Fail, else Warn; detail gives the
///     measured value, target and the dB to move; no target → Info with
///     the measured value
///   - LoudnessRange: range > 20 LU → Info (fine for cinema, TV often wants
///     ≤ 20)
///   - SilentChannel: silent_channels → Fail per channel; silent_ranges →
///     one Warn per channel listing its ranges
///   - ChannelCorrelation: PhaseInverted → Fail (mono speakers cancel it,
///     mono_sum_loss in detail); DualMono → Info; Stereo with
///     mono_sum_loss ≤ −6 → Warn partial cancellation
///   - ChannelBalance: |balance| > 6 → Fail, > 3 → Warn, detail says which
///     side is louder by how much; skipped when a front side is silent
///   - OneSided: one_sided stretches, unless they are the whole mix leaning
///     (balance beyond 3 dB, every stretch quiet on the side the balance
///     says, together ≥ 50% of the film), which ChannelBalance reports.
///     stretches whose quiet side is ≤ −45 dBFS with a spread ≤ 2.5 dB are
///     room tone → one Warn with Fix here, which also takes front silent
///     ranges that are only faint room tone (above −90 dBFS, spread ≤ 2.5)
///     instead of SilentChannel; the rest → one Warn that sends people to
///     the scene. each lists timecodes and how much quieter
///   - Surround (surround stats present): center_active_ratio < 0.1 while
///     some front channel's active_ratio ≥ 0.2 and the centre isn't silent
///     → Warn; lfe_highband_ratio > 0.3 → Warn mis-routed LFE;
///     surround_minus_front_db > 3 → Warn. a stat that wasn't measured
///     (no LFE, no surrounds) says nothing
///   - Dropouts: ignore events within 1.0 s of where the sound starts or
///     ends (AudioAnalysis start and end(), on the file's clock). DigitalSilence 20 ms–2 s → Warn possible gap,
///     over 2 s → Info intentional?; LevelDrop → Warn. one finding per kind
///     with count and worst, ranges = all events of that kind
///   - BlackFrames: "duration" is where the picture ends (a sound track
///     running on past it doesn't move the tail). ranges fully inside
///     (2.0 s, duration − 2.0 s) with digital silence over them → Warn gap
///     in the timeline, without → Info black mid-film; head/tail black →
///     Info with durations, or Warn when the head runs 10 s or more or the
///     tail 30 s or more (judges think the file is broken, festivals count
///     it in the running time)
///   - FrozenFrames: ranges inside the same body window → Info (a hold, or
///     a missing clip? never Fail: static shots are legitimate)
/// - unit tests build FileFacts/AudioAnalysis/PictureAnalysis by hand (all
///   fields are pub) and must cover every rule's trigger and non-trigger,
///   23.976 vs 24 → Warn not Fail, aac in festival-master → Fail,
///   short head/tail black → Info only, sort order, and that a clean file against
///   online-screener returns no Warn/Fail
pub fn evaluate(
    facts: &FileFacts,
    preset: &Preset,
    audio: Option<&AudioAnalysis>,
    picture: Option<&PictureAnalysis>,
) -> Vec<Finding> {
    let fps = facts.video.as_ref().map(|v| v.frame_rate);
    let mut out = Vec::new();

    video_codec(facts, preset, &mut out);
    frame_rate(facts, preset, &mut out);
    resolution(facts, preset, &mut out);
    cinema_container(facts, preset, picture, &mut out);
    interlaced(facts, preset, picture, &mut out);
    color(facts, preset, &mut out);
    pixel_aspect(facts, &mut out);
    orientation(facts, preset, &mut out);
    frame_size(facts, &mut out);
    playback(facts, preset, &mut out);
    fast_start(facts, preset, &mut out);
    alpha(facts, &mut out);
    subtitles(facts, preset, &mut out);

    // the stream the analysis ran on, or the first one when there's none
    let stream = audio
        .and_then(|a| facts.audio.iter().find(|s| s.audio_index == a.audio_index))
        .or(facts.audio.first());
    match stream {
        None => out.push(finding(
            CheckId::AudioCodec,
            Severity::Fail,
            "No audio stream",
            "There's no sound in this file.".into(),
            "A festival can't screen a film without its soundtrack.",
            Some(
                "Make sure audio is in the export: Resolve Deliver page > Audio > Export Audio. \
                 In Premiere, Export > Audio enabled."
                    .into(),
            ),
            vec![],
        )),
        Some(s) => {
            audio_codec(s, preset, &mut out);
            sample_rate(s, preset, &mut out);
            channel_layout(s, preset, audio, &mut out);
            multiple_streams(facts, s, &mut out);
        }
    }
    bitrate(facts, stream, &mut out);
    sound_sync(facts, stream, &mut out);

    if let Some(a) = audio {
        clipping(a, fps, &mut out);
        true_peak(a, preset, &mut out);
        loudness(a, preset, &mut out);
        loudness_range(a, &mut out);
        silent_channels(a, fps, &mut out);
        correlation(a, fps, &mut out);
        balance(a, &mut out);
        one_sided(a, fps, &mut out);
        surround(a, &mut out);
        dropouts(a, fps, &mut out);
        av_length(facts, a, &mut out);
        hum(a, &mut out);
        dc_offset(a, &mut out);
        test_tone(a, preset, facts.duration, fps, &mut out);
    }

    if let Some(p) = picture {
        let end = picture_end(p, facts);
        black_frames(p, audio, end, fps, &mut out);
        frozen_frames(p, end, fps, &mut out);
        levels(p, facts, fps, &mut out);
        combing(p, facts, &mut out);
        vfr(p, facts, &mut out);
        damage(p, facts, fps, &mut out);
        stray_frames(p, end, fps, &mut out);
        stutter(p, fps, &mut out);
        flashing(p, fps, &mut out);
        framing(p, &mut out);
    }
    leader(facts, preset, audio, picture, fps, &mut out);

    sort(&mut out);
    out
}

/// the report order: worst first, file-level before timed, then by time
pub fn sort(findings: &mut [Finding]) {
    findings.sort_by(|a, b| {
        Reverse(a.severity)
            .cmp(&Reverse(b.severity))
            .then_with(|| cmp_start(first_start(a), first_start(b)))
            .then_with(|| a.title.cmp(&b.title))
    });
}

fn finding(
    check: CheckId,
    severity: Severity,
    title: &str,
    detail: String,
    why: &str,
    fix: Option<String>,
    ranges: Vec<TimeRange>,
) -> Finding {
    Finding {
        check,
        severity,
        title: title.into(),
        detail,
        why: why.into(),
        fix,
        ranges,
    }
}

/// one decimal, the precision every level in a detail is printed at
fn round1(x: f64) -> f64 {
    if x.is_finite() {
        (x * 10.0).round() / 10.0
    } else {
        x
    }
}

fn first_start(f: &Finding) -> Option<Seconds> {
    f.ranges.iter().map(|r| r.start).min_by(f64::total_cmp)
}

/// None (file-level) before any time
fn cmp_start(a: Option<Seconds>, b: Option<Seconds>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
        (Some(x), Some(y)) => x.total_cmp(&y),
    }
}

fn listed(list: &[String], value: &str) -> bool {
    list.iter().any(|v| v.eq_ignore_ascii_case(value))
}

fn or_list<T: ToString>(items: &[T]) -> String {
    let items: Vec<String> = items.iter().map(T::to_string).collect();
    match items.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

fn fmt_rate(rate: f64) -> String {
    let s = format!("{rate:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn fmt_khz(hz: u32) -> String {
    format!("{} kHz", fmt_rate(f64::from(hz) / 1000.0))
}

fn fmt_duration(s: Seconds) -> String {
    if s < 1.0 {
        format!("{:.0} ms", s * 1000.0)
    } else {
        format!("{s:.1} s")
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

fn fmt_range(r: &TimeRange, fps: Option<FrameRate>) -> String {
    format!("{}–{}", timecode(r.start, fps), timecode(r.end, fps))
}

fn list_ranges(ranges: &[TimeRange], fps: Option<FrameRate>) -> String {
    let mut s: Vec<String> = ranges
        .iter()
        .take(MAX_LISTED)
        .map(|r| fmt_range(r, fps))
        .collect();
    if ranges.len() > MAX_LISTED {
        s.push(format!("and {} more", ranges.len() - MAX_LISTED));
    }
    s.join(", ")
}

/// "left" for named speakers, "channel 3" when the layout gives no name
fn channel_label(roles: &[ChannelRole], channel: usize) -> String {
    match roles.get(channel) {
        Some(ChannelRole::Other) | None => format!("channel {}", channel + 1),
        Some(role) => layout::role_name(*role).to_string(),
    }
}

/// "left channel" or "channel 3"
fn channel_noun(roles: &[ChannelRole], channel: usize) -> String {
    match roles.get(channel) {
        Some(ChannelRole::Other) | None => format!("channel {}", channel + 1),
        Some(role) => format!("{} channel", layout::role_name(*role)),
    }
}

/// "the left channel" or "channel 3", to drop into a sentence
fn channel_phrase(roles: &[ChannelRole], channel: usize) -> String {
    match roles.get(channel) {
        Some(ChannelRole::Other) | None => format!("channel {}", channel + 1),
        Some(role) => format!("the {} channel", layout::role_name(*role)),
    }
}

fn codec_fix(codec: &str) -> String {
    match codec {
        "prores" => "Resolve Deliver page: Format QuickTime, Codec Apple ProRes 422 HQ. \
                     Premiere: Export > Format QuickTime, Video Codec Apple ProRes 422 HQ."
            .into(),
        "dnxhd" => "Resolve Deliver page: Format QuickTime or MXF OP1A, Codec DNxHR HQ. \
                    Premiere: Export > Format QuickTime, Video Codec DNxHR/DNxHD."
            .into(),
        "h264" => "Resolve Deliver page: Format MP4, Codec H.264. \
                   Premiere: Export > Format H.264."
            .into(),
        "hevc" => "Resolve Deliver page: Format MP4, Codec H.265. \
                   Premiere: Export > Format HEVC (H.265)."
            .into(),
        other => format!("Re-export with the {other} codec."),
    }
}

fn video_codec(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else {
        out.push(finding(
            CheckId::VideoCodec,
            Severity::Fail,
            "No video stream",
            "There's no picture in this file.".into(),
            "A festival can't screen a file without picture.",
            Some(
                "Make sure video is in the export: Resolve Deliver page > Video > Export Video. \
                 In Premiere, Export > Video enabled."
                    .into(),
            ),
            vec![],
        ));
        return;
    };
    let spec = &preset.video;
    if listed(&spec.preferred_codecs, &v.codec) {
        return;
    }
    let target = spec
        .preferred_codecs
        .first()
        .or(spec.accepted_codecs.first());
    let Some(target) = target else {
        return;
    };
    if listed(&spec.accepted_codecs, &v.codec) {
        // with nothing preferred, accepted is all there is to say
        if spec.preferred_codecs.is_empty() {
            return;
        }
        out.push(finding(
            CheckId::VideoCodec,
            Severity::Info,
            "Video codec accepted but not preferred",
            format!(
                "Video is {}. {} accepts it but prefers {}.",
                codec_name(&v.codec),
                preset.name,
                or_list(&names(&spec.preferred_codecs))
            ),
            "They'll take it, but the preferred codec is what their lab is set up for.",
            Some(codec_fix(target)),
            vec![],
        ));
    } else {
        let wanted: Vec<String> = spec
            .preferred_codecs
            .iter()
            .chain(&spec.accepted_codecs)
            .cloned()
            .collect();
        out.push(finding(
            CheckId::VideoCodec,
            Severity::Fail,
            "Video codec not accepted",
            format!(
                "Video is {}. {} wants {}.",
                codec_name(&v.codec),
                preset.name,
                or_list(&names(&wanted))
            ),
            "A file in the wrong codec gets rejected, or re-encoded by someone else at a cost \
             to quality.",
            Some(codec_fix(target)),
            vec![],
        ));
    }
}

fn frame_rate(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else {
        return;
    };
    let rates = &preset.video.frame_rates;
    let actual = v.frame_rate.as_f64();
    let Some(nearest) = rates
        .iter()
        .copied()
        .min_by(|a, b| (a - actual).abs().total_cmp(&(b - actual).abs()))
    else {
        return;
    };
    let diff = (nearest - actual).abs();
    if diff <= FRAME_RATE_EXACT {
        return;
    }
    let wanted = or_list(&rates.iter().map(|r| fmt_rate(*r)).collect::<Vec<_>>());
    let detail = format!(
        "Video runs at {} fps ({}/{}). {} lists {wanted} fps.",
        v.frame_rate, v.frame_rate.num, v.frame_rate.den, preset.name
    );
    let export = "Resolve Deliver page > Video > Frame rate (the timeline frame rate has to \
                  match). Premiere: Export > Video > Frame Rate.";
    if diff <= FRAME_RATE_NEAR {
        out.push(finding(
            CheckId::FrameRate,
            Severity::Warn,
            "Frame rate is close but not exact",
            detail,
            "Labs usually conform this with a 0.1% speed change, but confirm with the festival \
             before you send it.",
            Some(format!(
                "Ask the festival whether {} fps is fine. If not, export at {} fps: {export}",
                v.frame_rate,
                fmt_rate(nearest)
            )),
            vec![],
        ));
    } else {
        out.push(finding(
            CheckId::FrameRate,
            Severity::Fail,
            "Frame rate not accepted",
            detail,
            "A frame rate the festival doesn't list stutters on their playback system or gets \
             the film rejected.",
            Some(format!(
                "Conform to {wanted} fps in the export settings: {export}"
            )),
            vec![],
        ));
    }
}

fn resolution(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let (Some(v), Some(min)) = (&facts.video, preset.video.min_height) else {
        return;
    };
    // the picture as it plays: a phone clip stored sideways is judged the
    // way it shows, and an upright one by its short side, the "lines"
    let (w, h) = v.shown_size();
    let (long, short) = (w.max(h), w.min(h));
    if short >= min || (preset.video.cinema_container && Cinema::of_frame(w, h).is_some()) {
        return;
    }
    // a scope film at full width (1920x804, 1920x818) is HD in a wider
    // shape; what a spec's "1080 lines" rules out is a smaller frame. no
    // film is wider than 2.8:1, so a flatter frame is just small, and a
    // vertical one isn't a scope film at all
    let full_width = u64::from(min) * 16 / 9;
    if w > h && u64::from(long) >= full_width && f64::from(long) <= SCOPE_WIDEST * f64::from(short)
    {
        out.push(finding(
            CheckId::Resolution,
            Severity::Info,
            "Wide frame without letterbox",
            format!("Video is {w}x{h}: full width, shorter than {min} because of the wide shape."),
            "Most festivals take this as it is. A few want wide films letterboxed inside \
             1920x1080, so check their spec.",
            None,
            vec![],
        ));
        return;
    }
    out.push(finding(
        CheckId::Resolution,
        Severity::Fail,
        "Resolution too low",
        format!(
            "Video is {w}x{h}. {} needs at least {min} lines.",
            preset.name
        ),
        "A low-resolution file gets upscaled for the big screen and looks soft.",
        Some(
            "Export at 1920x1080 or larger: Resolve Deliver page > Video > Resolution. \
             Premiere: Export > Video > Frame Size. Re-render from the source rather than \
             upscaling a small export."
                .into(),
        ),
        vec![],
    ));
}

/// the two shapes a cinema screen is masked to
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cinema {
    Flat,
    Scope,
}

/// a picture this wide or wider goes in the scope frame: the geometric
/// middle of 1.85 and 2.39, so each shape goes to the nearer one
const SCOPE_FROM: f64 = 2.1;
/// a picture within this of the frame's shape is scaled to fill it, cutting
/// at most this much off two sides. that also takes off the slivers of bar
/// the framing analyser's small frames can't see
const FILL_WITHIN: f64 = 0.03;
/// wider than this is a 4K source; anything up to it goes in a 2K frame
const WIDE_4K: u32 = 2560;

impl Cinema {
    pub(crate) fn ratio(self) -> &'static str {
        match self {
            Cinema::Flat => "1.85:1 flat",
            Cinema::Scope => "2.39:1 scope",
        }
    }

    pub(crate) fn size(self, four_k: bool) -> (u32, u32) {
        match (self, four_k) {
            (Cinema::Flat, false) => (1998, 1080),
            (Cinema::Flat, true) => (3996, 2160),
            (Cinema::Scope, false) => (2048, 858),
            (Cinema::Scope, true) => (4096, 1716),
        }
    }

    /// the shape of a frame that's already one of the DCI ones
    pub(crate) fn of_frame(w: u32, h: u32) -> Option<Cinema> {
        [Cinema::Flat, Cinema::Scope]
            .into_iter()
            .find(|c| [false, true].iter().any(|&k| c.size(k) == (w, h)))
    }
}

/// where a picture goes in a cinema frame, shared by the card and the fix
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CinemaFit {
    /// the black bars to crop, as fractions of the frame
    pub bars: Bars,
    /// the picture inside the bars, in pixels as it plays
    pub picture: (u32, u32),
    pub shape: Cinema,
    pub size: (u32, u32),
    /// scale to cover the frame and trim the overhang, instead of fitting
    /// inside it with thin black bars
    pub fill: bool,
}

pub(crate) fn cinema_fit(v: &VideoFacts, picture: Option<&PictureAnalysis>) -> CinemaFit {
    let (w, h) = v.shown_size();
    let bars = picture
        .and_then(|p| p.framing.as_ref())
        .and_then(|f| f.bars)
        .unwrap_or(Bars {
            top: 0.0,
            bottom: 0.0,
            left: 0.0,
            right: 0.0,
        });
    let pw = (f64::from(w) * (1.0 - bars.left - bars.right))
        .round()
        .max(1.0);
    let ph = (f64::from(h) * (1.0 - bars.top - bars.bottom))
        .round()
        .max(1.0);
    let shape = if pw / ph >= SCOPE_FROM {
        Cinema::Scope
    } else {
        Cinema::Flat
    };
    let size = shape.size(w > WIDE_4K);
    let frame = f64::from(size.0) / f64::from(size.1);
    CinemaFit {
        bars,
        picture: (pw as u32, ph as u32),
        shape,
        size,
        fill: ((pw / ph) / frame - 1.0).abs() <= FILL_WITHIN,
    }
}

fn cinema_container(
    facts: &FileFacts,
    preset: &Preset,
    picture: Option<&PictureAnalysis>,
    out: &mut Vec<Finding>,
) {
    let Some(v) = &facts.video else {
        return;
    };
    if !preset.video.cinema_container {
        return;
    }
    let fit = cinema_fit(v, picture);
    let (w, h) = v.shown_size();
    if (w, h) == fit.size {
        return;
    }
    let (pw, ph) = fit.picture;
    let shape = |w: u32, h: u32| format!("{:.2}:1", f64::from(w) / f64::from(h));
    let b = fit.bars;
    let sides = match (b.top + b.bottom >= 0.01, b.left + b.right >= 0.01) {
        (true, true) => Some("on all four sides"),
        (true, false) => Some("at the top and bottom"),
        (false, true) => Some("at the sides"),
        (false, false) => None,
    };
    let what = match sides {
        Some(sides) => format!(
            "Video is {w}x{h} with black bars {sides}, so the picture itself is about {pw}x{ph} ({}).",
            shape(pw, ph)
        ),
        None => format!("Video is {w}x{h} ({}).", shape(w, h)),
    };
    let (sw, sh) = fit.size;
    let (fw, fh) = Cinema::Flat.size(sw > 2048);
    let (cw, ch) = Cinema::Scope.size(sw > 2048);
    out.push(finding(
        CheckId::CinemaContainer,
        Severity::Warn,
        "Doesn't fit the cinema's frame",
        format!(
            "{what} A cinema projector plays 1.85:1 flat at {fw}x{fh} or 2.39:1 scope at {cw}x{ch}. \
             This picture belongs in {} at {sw}x{sh}.",
            fit.shape.ratio()
        ),
        "The projector shows the whole frame, bars and all, so your film plays smaller than \
         the screen with black around it, or the cinema has to rescale it.",
        Some(format!(
            "Export at {sw}x{sh}, with the picture scaled to fill the width and any baked-in \
             bars cropped off."
        )),
        vec![],
    ));
}

pub(crate) const PROGRESSIVE_LABEL_TITLE: &str = "Labelled interlaced, picture is progressive";
/// frames idet has to decide before its verdict outweighs the label
const PROGRESSIVE_MIN_DECIDED: u64 = 100;
/// at most this share of decided frames interlaced and it's progressive
const PROGRESSIVE_MAX_FIELDS: f64 = 0.02;

fn interlaced(
    facts: &FileFacts,
    preset: &Preset,
    picture: Option<&PictureAnalysis>,
    out: &mut Vec<Finding>,
) {
    let Some(v) = &facts.video else {
        return;
    };
    let Some(order) = v.field_order.as_deref() else {
        return;
    };
    if !preset.video.progressive_only || matches!(order, "progressive" | "unknown") {
        return;
    }
    // the read looked at the frames themselves: a progressive picture with
    // an interlaced label needs the label fixed, and deinterlacing it would
    // only soften it
    if let Some(i) = picture.and_then(|p| p.interlace) {
        let fields = i.tff + i.bff;
        let decided = fields + i.progressive;
        if decided >= PROGRESSIVE_MIN_DECIDED
            && (fields as f64) <= PROGRESSIVE_MAX_FIELDS * decided as f64
        {
            out.push(finding(
                CheckId::Interlaced,
                Severity::Warn,
                PROGRESSIVE_LABEL_TITLE,
                format!(
                    "The file says the picture is interlaced, but {:.0}% of its frames are \
                     progressive.",
                    i.progressive as f64 * 100.0 / decided as f64
                ),
                "A lab or player that trusts the label deinterlaces a picture that doesn't \
                 need it, which softens it.",
                Some(
                    "Export with the field order set to progressive (Resolve: untick Field \
                     rendering. Premiere: Field Order, Progressive), or click Fix here to \
                     relabel it."
                        .into(),
                ),
                vec![],
            ));
            return;
        }
    }
    out.push(finding(
        CheckId::Interlaced,
        Severity::Fail,
        "Interlaced video",
        format!(
            "The picture is interlaced, {}. {} wants progressive.",
            match order {
                "tt" | "bt" => "top field first",
                "bb" | "tb" => "bottom field first",
                _ => "field order unclear",
            },
            preset.name
        ),
        "Projectors and screens are all progressive, so interlaced picture shows combing on \
         movement.",
        Some(
            "Export progressive: Resolve Deliver page > Video > Advanced Settings, untick \
             Field rendering. Premiere: Export > Video > Field Order, Progressive."
                .into(),
        ),
        vec![],
    ));
}

/// QuickTime's big-endian PCM (in24, twos) is the same sound as the
/// little-endian codec a preset lists
fn little_endian(codec: &str) -> Option<String> {
    let base = codec.strip_prefix("pcm_")?.strip_suffix("be")?;
    Some(format!("pcm_{base}le"))
}

fn audio_codec(stream: &AudioFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let accepted = &preset.audio.accepted_codecs;
    let same = little_endian(&stream.codec);
    if accepted.is_empty()
        || listed(accepted, &stream.codec)
        || same.is_some_and(|c| listed(accepted, &c))
    {
        return;
    }
    let fix = if accepted.iter().all(|c| c.starts_with("pcm_")) {
        "Export uncompressed audio: Resolve Deliver page > Audio > Codec Linear PCM, 24 bit. \
         Premiere: Export > Audio > Audio Format Uncompressed."
            .to_string()
    } else {
        format!("Re-export with the audio as {}.", or_list(accepted))
    };
    out.push(finding(
        CheckId::AudioCodec,
        Severity::Fail,
        "Audio codec not accepted",
        format!(
            "Audio is {}. {} accepts {}.",
            codec_name(&stream.codec),
            preset.name,
            or_list(&names(accepted))
        ),
        "The wrong audio codec gets the file rejected, and lossy audio like AAC can't get its \
         detail back when the master is made.",
        Some(fix),
        vec![],
    ));
}

fn sample_rate(stream: &AudioFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let rates = &preset.audio.sample_rates;
    let Some(&target) = rates.first() else {
        return;
    };
    if rates.contains(&stream.sample_rate) {
        return;
    }
    let wanted: Vec<String> = rates.iter().map(|r| fmt_khz(*r)).collect();
    out.push(finding(
        CheckId::SampleRate,
        Severity::Fail,
        "Audio sample rate not accepted",
        format!(
            "Audio is {}. {} accepts {}.",
            fmt_khz(stream.sample_rate),
            preset.name,
            or_list(&wanted)
        ),
        "A different sample rate gets converted by the festival's tools, which can drift out \
         of sync or add artefacts.",
        Some(format!(
            "Resample to {} in the export settings: Resolve Deliver page > Audio > Sample Rate. \
             Premiere: Export > Audio > Sample Rate.",
            fmt_khz(target)
        )),
        vec![],
    ));
}

fn channel_layout(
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
        // "unknown" is ffprobe saying there's no tag
        let tag = stream.layout.as_deref().filter(|t| !is_untagged(Some(t)));
        match tag {
            None if !count_fits => out.push(finding(
                CheckId::ChannelLayout,
                Severity::Fail,
                "Audio layout not accepted",
                format!(
                    "{} with no layout tag, assumed to be {order}. {} accepts {}.",
                    plural(usize::from(stream.channels), "channel", "channels"),
                    preset.name,
                    or_list(accepted)
                ),
                "A layout the festival doesn't list gets downmixed by their system or rejected.",
                Some(format!(
                    "Deliver {}: in Resolve set the main bus format in Fairlight and pick that \
                     bus on the Deliver page. In Premiere use Export > Audio > Channels.",
                    or_list(accepted)
                )),
                vec![],
            )),
            None => out.push(finding(
                CheckId::ChannelLayout,
                Severity::Warn,
                "Audio layout untagged",
                format!(
                    "{} with no layout tag, assumed to be {order}.",
                    plural(usize::from(stream.channels), "channel", "channels")
                ),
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
            Some(tag) if !listed(accepted, tag) => out.push(finding(
                CheckId::ChannelLayout,
                Severity::Fail,
                "Audio layout not accepted",
                format!(
                    "Audio is {tag} ({}). {} accepts {}.",
                    plural(usize::from(stream.channels), "channel", "channels"),
                    preset.name,
                    or_list(accepted)
                ),
                "A layout the festival doesn't list gets downmixed by their system or rejected.",
                Some(format!(
                    "Deliver {}: in Resolve set the main bus format in Fairlight and pick that \
                     bus on the Deliver page. In Premiere use Export > Audio > Channels.",
                    or_list(accepted)
                )),
                vec![],
            )),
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

/// channels in an ffmpeg layout name; None for names we don't know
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

fn multiple_streams(facts: &FileFacts, checked: &AudioFacts, out: &mut Vec<Finding>) {
    if facts.audio.len() <= 1 {
        return;
    }
    out.push(finding(
        CheckId::MultipleAudioStreams,
        Severity::Info,
        "Multiple audio streams",
        format!(
            "The file has {total} sound tracks. We checked track {} of {total} ({}, {}). The \
             others weren't checked.",
            checked.audio_index + 1,
            codec_name(&checked.codec),
            plural(usize::from(checked.channels), "channel", "channels"),
            total = facts.audio.len(),
        ),
        "Festivals usually play the first sound track, so make sure that's the main mix.",
        Some(
            "Drop extra tracks (stems, M&E) from the export unless the festival asked for them."
                .into(),
        ),
        vec![],
    ));
}

/// most samples, earliest on ties
fn worst_region<'a>(regions: &[&'a ClipRegion]) -> Option<&'a ClipRegion> {
    regions
        .iter()
        .copied()
        .reduce(|best, r| if r.samples > best.samples { r } else { best })
}

fn clipping(a: &AudioAnalysis, fps: Option<FrameRate>, out: &mut Vec<Finding>) {
    let regions = &a.clipping.regions;
    let full: Vec<&ClipRegion> = regions
        .iter()
        .filter(|r| r.kind == ClipKind::FullScale)
        .collect();
    if let Some(worst) = worst_region(&full) {
        // clipped_samples also counts flat tops, so the full-scale share is
        // summed from the regions
        let samples: u64 = full.iter().map(|r| u64::from(r.samples)).sum();
        let severity = if samples >= CLIP_FAIL_SAMPLES || full.len() >= CLIP_FAIL_REGIONS {
            Severity::Fail
        } else {
            Severity::Warn
        };
        out.push(finding(
            CheckId::Clipping,
            severity,
            "Audio clipping",
            format!(
                "{} at full scale, {} in all. The worst is on {}, {}, with {}.",
                plural(full.len(), "clipped region", "clipped regions"),
                plural(samples as usize, "clipped sample", "clipped samples"),
                channel_phrase(&a.roles, worst.channel),
                fmt_range(&worst.range, fps),
                plural(worst.samples as usize, "clipped sample", "clipped samples")
            ),
            "Clipped audio is distorted for good, and a cinema sound system makes it more \
             obvious, not less.",
            Some(
                "Turn those moments down with clip gain, then in Fairlight add a limiter on the \
                 main bus with true peak -1 dBTP. In Premiere add a Hard Limiter to the Mix \
                 track."
                    .into(),
            ),
            full.iter().map(|r| r.range).collect(),
        ));
    }

    let flat: Vec<&ClipRegion> = regions
        .iter()
        .filter(|r| r.kind == ClipKind::FlatTop)
        .collect();
    if let Some(worst) = worst_region(&flat) {
        out.push(finding(
            CheckId::Clipping,
            Severity::Warn,
            "Clipped before the mix",
            format!(
                "{} with flat tops at {:.1} dBFS, below full scale: it clipped at recording or \
                 in an earlier render and was turned down afterwards. The worst is at {} on {}.",
                plural(flat.len(), "region", "regions"),
                worst.level_dbfs,
                timecode(worst.range.start, fps),
                channel_phrase(&a.roles, worst.channel)
            ),
            "Turning clipped audio down doesn't remove the distortion, it's still audible.",
            Some(
                "Swap in an alternate take for those lines, or repair them with a de-clipper \
                 (Audition's DeClipper, iZotope RX De-clip) before the mix."
                    .into(),
            ),
            flat.iter().map(|r| r.range).collect(),
        ));
    }
}

fn true_peak(a: &AudioAnalysis, preset: &Preset, out: &mut Vec<Finding>) {
    let Some(max) = preset.audio.max_true_peak_dbtp else {
        return;
    };
    let peak = round1(a.loudness.true_peak_dbtp);
    if peak <= max {
        return;
    }
    let over = peak - max;
    out.push(finding(
        CheckId::TruePeak,
        if over > TRUE_PEAK_FAIL_OVER_DB {
            Severity::Fail
        } else {
            Severity::Warn
        },
        "True peak over the limit",
        format!(
            "True peak reaches {peak:.1} dBTP, {over:.1} dB over the {max:.1} dBTP limit for {}.",
            preset.name
        ),
        "Peaks over the limit clip when the file is converted for the cinema or encoded for \
         streaming.",
        Some(format!(
            "Fairlight: add a limiter on the main bus with true peak {max:.1} dBTP, or lower the \
             master by {over:.1} dB. Premiere: add a Hard Limiter to the Mix track a little \
             under {max:.1} dB, or lower the mix."
        )),
        vec![],
    ));
}

/// why a mix has no loudness reading: three different things, of which
/// only one is a silent soundtrack
enum Unmeasured {
    /// no channel the loudness standard counts: an unusual layout read as
    /// plain numbered channels, or only an LFE
    Layout,
    /// shorter than the 400 ms the measurement needs
    TooShort,
    Silent,
}

fn unmeasured(a: &AudioAnalysis) -> Unmeasured {
    let counted = a
        .roles
        .iter()
        .any(|r| !matches!(r, ChannelRole::Lfe | ChannelRole::Other));
    let sound = a
        .channels
        .per_channel
        .iter()
        .any(|c| c.peak_dbfs > SILENT_PEAK_DBFS);
    if !counted && sound {
        Unmeasured::Layout
    } else if a.duration < LOUDNESS_MIN_SECONDS && sound {
        Unmeasured::TooShort
    } else {
        Unmeasured::Silent
    }
}

fn loudness(a: &AudioAnalysis, preset: &Preset, out: &mut Vec<Finding>) {
    let measured = a.loudness.integrated_lufs;
    if measured.is_none() {
        let why = match unmeasured(a) {
            Unmeasured::Silent => None,
            Unmeasured::Layout => Some((
                "Loudness couldn't be measured",
                "The sound tracks aren't labelled as speakers the loudness standard knows (left, \
                 right, centre, surrounds), so there's nothing to measure them against.",
                Some(
                    "Export the mix as stereo or 5.1 so each channel is labelled, then check again."
                        .to_string(),
                ),
            )),
            Unmeasured::TooShort => Some((
                "Too short to measure loudness",
                "Loudness is measured over 400 ms at a time, and this film is shorter than that.",
                None,
            )),
        };
        if let Some((title, detail, fix)) = why {
            let severity = if preset.audio.target_lufs.is_some() && fix.is_some() {
                Severity::Warn
            } else {
                Severity::Info
            };
            out.push(finding(
                CheckId::Loudness,
                severity,
                title,
                detail.into(),
                "The festival's loudness check can't be confirmed until it can be measured.",
                fix,
                vec![],
            ));
            return;
        }
    }
    let Some(target) = preset.audio.target_lufs else {
        let detail = match measured {
            Some(m) => format!(
                "Integrated loudness is {m:.1} LUFS. {} sets no target.",
                preset.name
            ),
            None => "The mix is silent or close to it, so there's no loudness to measure.".into(),
        };
        out.push(finding(
            CheckId::Loudness,
            Severity::Info,
            "Loudness",
            detail,
            "Platforms normalise playback, so this is for reference.",
            None,
            vec![],
        ));
        return;
    };
    let Some(m) = measured else {
        out.push(finding(
            CheckId::Loudness,
            Severity::Fail,
            "No measurable loudness",
            format!(
                "The mix is silent or close to it. {} wants {target:.1} LUFS.",
                preset.name
            ),
            "A silent soundtrack is almost always a routing or export mistake.",
            Some(
                "Check the audio made it into the export: Resolve Deliver page > Audio > Export \
                 Audio with the main bus selected. In Premiere, Export > Audio enabled."
                    .into(),
            ),
            vec![],
        ));
        return;
    };
    let tolerance = preset.audio.tolerance_lu.unwrap_or(DEFAULT_TOLERANCE_LU);
    // judged on the value we print, so "-22.0 against -23 ±1" never warns
    let m = round1(m);
    let diff = m - target;
    if diff.abs() <= tolerance {
        return;
    }
    let (title, direction) = if diff > 0.0 {
        ("Mix is too loud", "down")
    } else {
        ("Mix is too quiet", "up")
    };
    out.push(finding(
        CheckId::Loudness,
        if diff.abs() > LOUDNESS_FAIL_LU {
            Severity::Fail
        } else {
            Severity::Warn
        },
        title,
        format!(
            "Integrated loudness is {m:.1} LUFS against a target of {target:.1} LUFS \
             ±{tolerance:.1} LU. Turn the whole mix {direction} by {:.1} dB.{}",
            diff.abs(),
            // only a channel the loudness standard counts: an empty LFE
            // doesn't lower the reading
            if diff < 0.0
                && a.channels.silent_channels.iter().any(|&c| {
                    !matches!(
                        a.roles.get(c),
                        None | Some(ChannelRole::Lfe | ChannelRole::Other)
                    )
                })
            {
                " A silent channel is part of why it reads quiet, so fix that first and check \
                 again."
            } else {
                ""
            }
        ),
        "Festivals play shorts back to back at one volume, so a mix off target stands out next \
         to the others.",
        Some(format!(
            "Resolve Deliver page > Audio > Normalize Audio Levels, target {target:.1} LUFS, or \
             move the Fairlight main bus fader {direction} {:.1} dB. Premiere: Export > Effects > \
             Loudness Normalization, target {target:.1} LUFS. Check the true peak again after.",
            diff.abs()
        )),
        vec![],
    ));
}

fn loudness_range(a: &AudioAnalysis, out: &mut Vec<Finding>) {
    let Some(lra) = a.loudness.range_lu else {
        return;
    };
    if lra <= LOUDNESS_RANGE_INFO_LU {
        return;
    }
    out.push(finding(
        CheckId::LoudnessRange,
        Severity::Info,
        "Wide loudness range",
        format!("Loudness range is {lra:.1} LU."),
        "Wide dynamics are fine in a cinema, but TV and online delivery often want 20 LU or \
         less.",
        None,
        vec![],
    ));
}

fn silent_channels(a: &AudioAnalysis, fps: Option<FrameRate>, out: &mut Vec<Finding>) {
    let ch = &a.channels;
    let role = |c: usize| a.roles.get(c).copied().unwrap_or(ChannelRole::Other);
    for &channel in &ch.silent_channels {
        match role(channel) {
            // plenty of 5.1 mixes have nothing for the subwoofer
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
        .filter(|s| matches!(role(s.channel), ChannelRole::Left | ChannelRole::Right))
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

fn capitalise(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn correlation(a: &AudioAnalysis, fps: Option<FrameRate>, out: &mut Vec<Finding>) {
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
                // the analyser clamps a total cancellation at its floor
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
fn front_side_silent(a: &AudioAnalysis) -> bool {
    a.channels.stereo.as_ref().is_some_and(|s| {
        let silent = &a.channels.silent_channels;
        silent.contains(&s.left) || silent.contains(&s.right)
    })
}

fn balance(a: &AudioAnalysis, out: &mut Vec<Finding>) {
    let Some(s) = &a.channels.stereo else {
        return;
    };
    let b = s.balance_db;
    if front_side_silent(a) || !b.is_finite() || b.abs() <= BALANCE_WARN_DB {
        return;
    }
    let (louder, quieter) = if b > 0.0 {
        ("left", "right")
    } else {
        ("right", "left")
    };
    // only stretches quiet on the side the whole mix leans away from add to
    // the lean; ones quiet on the other side work against it
    let quiet_channel = if b > 0.0 { s.right } else { s.left };
    let scenes = if !one_sided_scenes(a)
        .iter()
        .any(|r| r.channel == quiet_channel)
    {
        ""
    } else {
        " Some of that comes from the stretches where one side is much quieter, listed \
         separately."
    };
    out.push(finding(
        CheckId::ChannelBalance,
        if b.abs() > BALANCE_FAIL_DB {
            Severity::Fail
        } else {
            Severity::Warn
        },
        &format!("Mix leans {louder}"),
        format!(
            "The {louder} channel is {:.1} dB louder than the {quieter} across the film.{scenes}",
            b.abs()
        ),
        "An off-centre mix pulls dialogue to one side of the screen.",
        Some(
            "Check the pan on each track (Fairlight mixer, Premiere Audio Track Mixer). Mono \
             dialogue should sit centre."
                .into(),
        ),
        vec![],
    ));
}

/// the quiet side of a one-sided stretch only carries room tone, so
/// centring the stretch loses nothing
pub(crate) fn room_tone(r: &OneSidedRange) -> bool {
    r.quiet_dbfs <= ROOM_TONE_MAX_DBFS && r.quiet_spread_db <= ROOM_TONE_SPREAD_DB
}

/// the one-sided finding the centring fix takes care of
pub(crate) const ROOM_TONE_TITLE: &str = "Sound on one side in places";
/// the orientation finding the upright fix takes care of
pub(crate) const TURNED_TITLE: &str = "Picture is stored turned";

/// a front side under the −60 dBFS line that still carries steady noise:
/// room tone too quiet to count as sound, not a muted track
fn faint_room_tone(s: &SilentRange) -> bool {
    s.level_dbfs > ROOM_TONE_MIN_DBFS && s.spread_db <= ROOM_TONE_SPREAD_DB
}

fn front_faint_room_tone(a: &AudioAnalysis) -> Vec<&SilentRange> {
    a.channels
        .silent_ranges
        .iter()
        .filter(|s| {
            matches!(
                a.roles.get(s.channel),
                Some(ChannelRole::Left | ChannelRole::Right)
            ) && faint_room_tone(s)
        })
        .collect()
}

/// where one side only has room tone, faint or not: the stretches the
/// centring fix plays in the middle, sorted
pub(crate) fn centre_ranges(a: &AudioAnalysis) -> Vec<TimeRange> {
    let mut ranges: Vec<TimeRange> = one_sided_scenes(a)
        .into_iter()
        .filter(|r| room_tone(r))
        .map(|r| r.range)
        .chain(front_faint_room_tone(a).into_iter().map(|s| s.range))
        .collect();
    ranges.sort_by(|a, b| a.start.total_cmp(&b.start));
    ranges
}

/// one-sided stretches to report as scenes. empty when they are the whole
/// mix leaning one way, which the balance rule reports instead
pub(crate) fn one_sided_scenes(a: &AudioAnalysis) -> Vec<&OneSidedRange> {
    let stretches = &a.channels.one_sided;
    let Some(s) = &a.channels.stereo else {
        return Vec::new();
    };
    let quieter = if s.balance_db > 0.0 { s.right } else { s.left };
    let covered: Seconds = stretches.iter().map(|r| r.range.duration()).sum();
    let lean = s.balance_db.abs() > BALANCE_WARN_DB
        && stretches.iter().all(|r| r.channel == quieter)
        && covered >= LEAN_COVERAGE * a.duration;
    if lean {
        Vec::new()
    } else {
        stretches.iter().collect()
    }
}

/// the lean is even across the film, so turning one side up all the way
/// through fixes it. not when it comes from particular scenes or a side
/// that drops out: those would end up leaning the other way
pub(crate) fn lean_is_even(a: &AudioAnalysis) -> bool {
    let dropouts = a.channels.silent_ranges.iter().any(|r| {
        matches!(
            a.roles.get(r.channel),
            Some(ChannelRole::Left | ChannelRole::Right)
        )
    });
    a.channels.stereo.is_some()
        && !front_side_silent(a)
        && !dropouts
        && one_sided_scenes(a).is_empty()
}

/// one item per stretch, "00:01:00:00–00:01:12:00 (right 18 dB quieter)"
fn list_stretches(items: &[(TimeRange, String)], fps: Option<FrameRate>) -> String {
    let mut s: Vec<String> = items
        .iter()
        .take(MAX_LISTED)
        .map(|(r, note)| format!("{} ({note})", fmt_range(r, fps)))
        .collect();
    if items.len() > MAX_LISTED {
        s.push(format!("and {} more", items.len() - MAX_LISTED));
    }
    s.join(", ")
}

fn quieter_by(r: &OneSidedRange, roles: &[ChannelRole]) -> (TimeRange, String) {
    (
        r.range,
        format!(
            "{} {:.0} dB quieter",
            channel_label(roles, r.channel),
            r.loud_dbfs - r.quiet_dbfs
        ),
    )
}

/// "one stretch", "3 stretches"
fn stretches(n: usize) -> String {
    if n == 1 {
        "one stretch".into()
    } else {
        format!("{n} stretches")
    }
}

fn one_sided(a: &AudioAnalysis, fps: Option<FrameRate>, out: &mut Vec<Finding>) {
    let (tone, other): (Vec<&OneSidedRange>, Vec<&OneSidedRange>) =
        one_sided_scenes(a).into_iter().partition(|r| room_tone(r));
    let mut tone: Vec<(TimeRange, String)> =
        tone.into_iter().map(|r| quieter_by(r, &a.roles)).collect();
    tone.extend(front_faint_room_tone(a).into_iter().map(|s| {
        (
            s.range,
            format!(
                "{} only faint room tone",
                channel_label(&a.roles, s.channel)
            ),
        )
    }));
    tone.sort_by(|x, y| x.0.start.total_cmp(&y.0.start));
    let other: Vec<(TimeRange, String)> =
        other.into_iter().map(|r| quieter_by(r, &a.roles)).collect();
    let ranges = |v: &[(TimeRange, String)]| v.iter().map(|(r, _)| *r).collect::<Vec<_>>();
    if !tone.is_empty() {
        out.push(finding(
            CheckId::OneSided,
            Severity::Warn,
            ROOM_TONE_TITLE,
            format!(
                "In {} one speaker carries the sound and the other only quiet room tone: {}.",
                stretches(tone.len()),
                list_stretches(&tone, fps)
            ),
            "The sound comes from one side of the screen, so people sitting on the other side \
             of the room barely hear it.",
            Some(
                "Pan those clips to the centre, or let Fix here play those stretches in the \
                 middle."
                    .into(),
            ),
            ranges(&tone),
        ));
    }
    if !other.is_empty() {
        out.push(finding(
            CheckId::OneSided,
            Severity::Warn,
            "One side much quieter in places",
            format!(
                "In {} one side is 10 dB or more quieter than the other: {}.",
                stretches(other.len()),
                list_stretches(&other, fps)
            ),
            "If it's dialogue, it comes from one side of the screen and people on the other \
             side barely hear it. Fine if it's a deliberate effect or music panned that way.",
            Some(
                "Go to each timecode and check the pan and channel settings of the clips there. \
                 Dialogue belongs in the centre."
                    .into(),
            ),
            ranges(&other),
        ));
    }
}

fn surround(a: &AudioAnalysis, out: &mut Vec<Finding>) {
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

/// highest key, earliest on ties
fn worst_event<'a>(events: &[&'a Dropout], key: fn(&Dropout) -> f64) -> Option<&'a Dropout> {
    events
        .iter()
        .copied()
        .reduce(|best, e| if key(e) > key(best) { e } else { best })
}

fn dropouts(a: &AudioAnalysis, fps: Option<FrameRate>, out: &mut Vec<Finding>) {
    let body: Vec<&Dropout> =
        a.dropouts
            .events
            .iter()
            .filter(|e| {
                e.range.start >= a.start + DROPOUT_EDGE && e.range.end <= a.end() - DROPOUT_EDGE
            })
            // falling silent from a whisper is a fade ending, not a hole
            .filter(|e| e.reference_db >= DROPOUT_AUDIBLE_DBFS)
            // a countdown's silence either side of its sync beep is the leader's
            // card, not a hole in the film
            .filter(|e| {
                !a.signals.pops.iter().any(|p| {
                    e.range.start <= p.end + LEADER_GAP && e.range.end >= p.start - LEADER_GAP
                })
            })
            .collect();
    let silences = |keep: fn(Seconds) -> bool| -> Vec<&Dropout> {
        body.iter()
            .copied()
            .filter(|e| e.kind == DropoutKind::DigitalSilence && keep(e.range.duration()))
            .collect()
    };
    let gaps = silences(|d| (SILENCE_GAP_MIN - EPSILON..=SILENCE_GAP_MAX).contains(&d));
    let long = silences(|d| d > SILENCE_GAP_MAX);
    let drops: Vec<&Dropout> = body
        .iter()
        .copied()
        .filter(|e| e.kind == DropoutKind::LevelDrop)
        .collect();

    let longest = |e: &Dropout| e.range.duration();
    let ranges = |events: &[&Dropout]| events.iter().map(|e| e.range).collect::<Vec<_>>();

    if let Some(worst) = worst_event(&gaps, longest) {
        out.push(finding(
            CheckId::Dropouts,
            Severity::Warn,
            "Possible gap in the audio",
            if gaps.len() == 1 {
                format!(
                    "{} of digital silence mid-film, at {}.",
                    fmt_duration(worst.range.duration()),
                    timecode(worst.range.start, fps)
                )
            } else {
                format!(
                    "{} holes of digital silence mid-film. The longest is {} at {}.",
                    gaps.len(),
                    fmt_duration(worst.range.duration()),
                    timecode(worst.range.start, fps)
                )
            },
            "A sudden hole of pure digital silence is usually a missing clip or a render gap, \
             and it's obvious in a quiet cinema.",
            Some(
                "Scrub to each timecode and fill the gap: extend the clip, crossfade across it, \
                 or lay room tone under it."
                    .into(),
            ),
            ranges(&gaps),
        ));
    }
    if let Some(worst) = worst_event(&long, longest) {
        out.push(finding(
            CheckId::Dropouts,
            Severity::Info,
            "Long digital silence",
            if long.len() == 1 {
                format!(
                    "{} of digital silence at {}. Check it's intentional.",
                    fmt_duration(worst.range.duration()),
                    timecode(worst.range.start, fps)
                )
            } else {
                format!(
                    "{} stretches of digital silence over 2 s. The longest is {} at {}. Check \
                     they're intentional.",
                    long.len(),
                    fmt_duration(worst.range.duration()),
                    timecode(worst.range.start, fps)
                )
            },
            "Pure digital silence sounds like the audio has cut out. Most films keep room tone \
             under quiet moments.",
            Some("If it isn't a deliberate silence, lay room tone under it.".into()),
            ranges(&long),
        ));
    }
    if let Some(worst) = worst_event(&drops, |e| e.depth_db) {
        let depth = if worst.depth_db.is_finite() && worst.depth_db < DROP_TO_SILENCE_DB {
            format!("by {:.0} dB", worst.depth_db)
        } else {
            "to silence".to_string()
        };
        let at = timecode(worst.range.start, fps);
        out.push(finding(
            CheckId::Dropouts,
            Severity::Warn,
            "Audio drops out",
            if drops.len() == 1 {
                format!(
                    "At {at} the level falls {depth} for {} and comes straight back.",
                    fmt_duration(worst.range.duration())
                )
            } else {
                format!(
                    "{} sudden drops where the level falls by 40 dB or more and comes straight \
                     back. The deepest falls {depth} at {at}.",
                    drops.len()
                )
            },
            "A brief deep drop is usually a wireless mic hit or a missing clip.",
            Some(
                "Scrub to each timecode. Patch it from an alternate take or the backup recorder, \
                 or crossfade across the hole."
                    .into(),
            ),
            ranges(&drops),
        ));
    }
}

fn in_body(r: &TimeRange, duration: Seconds) -> bool {
    r.start > PICTURE_EDGE && r.end < duration - PICTURE_EDGE
}

/// black and silent at the same time is what an empty stretch of timeline
/// renders as; black with sound is a fade or a dark shot
fn black_frames(
    p: &PictureAnalysis,
    audio: Option<&AudioAnalysis>,
    duration: Seconds,
    fps: Option<FrameRate>,
    out: &mut Vec<Finding>,
) {
    let (body, edges): (Vec<TimeRange>, Vec<TimeRange>) =
        p.black.iter().partition(|r| in_body(r, duration));
    let silences: Vec<TimeRange> = audio
        .map(|a| {
            a.dropouts
                .events
                .iter()
                .filter(|e| e.kind == DropoutKind::DigitalSilence)
                .map(|e| e.range)
                .collect()
        })
        .unwrap_or_default();
    let (gaps, fades): (Vec<TimeRange>, Vec<TimeRange>) = body
        .into_iter()
        .partition(|r| silences.iter().any(|s| overlap(r, s) > 0.0));
    if !gaps.is_empty() {
        out.push(finding(
            CheckId::BlackFrames,
            Severity::Warn,
            "Gap in the timeline",
            format!(
                "Picture and sound both drop out together, {}: {}.",
                plural(gaps.len(), "time", "times"),
                list_ranges(&gaps, fps)
            ),
            "Black with total silence mid-film is almost always an empty gap between clips, \
             and a cinema audience notices it.",
            Some("Close the gap or put the missing clip back at those timecodes.".into()),
            gaps,
        ));
    }
    if !fades.is_empty() {
        out.push(finding(
            CheckId::BlackFrames,
            Severity::Info,
            "Black mid-film",
            format!(
                "{} with sound still playing: {}.",
                plural(fades.len(), "stretch of black", "stretches of black"),
                list_ranges(&fades, fps)
            ),
            "Usually a fade to black between scenes. Check it's one you meant.",
            None,
            fades,
        ));
    }
    if !edges.is_empty() {
        let head = |r: &TimeRange| r.start <= PICTURE_EDGE;
        let parts: Vec<String> = edges
            .iter()
            .map(|r| {
                let place = if head(r) { "head" } else { "tail" };
                format!(
                    "{} at the {place} ({})",
                    fmt_duration(r.duration()),
                    fmt_range(r, fps)
                )
            })
            .collect();
        let long_head = edges.iter().any(|r| head(r) && r.duration() >= LONG_HEAD);
        let long_tail = edges.iter().any(|r| !head(r) && r.duration() >= LONG_TAIL);
        if long_head || long_tail {
            let at = match (long_head, long_tail) {
                (true, true) => "start and end",
                (true, false) => "start",
                _ => "end",
            };
            const HEAD_WHY: &str = "Judges pressing play see nothing for a long time and may \
                                    think the file is broken. Festival players also use the \
                                    first frames for the thumbnail.";
            const TAIL_WHY: &str = "A long stretch of black after the credits makes the film \
                                    look longer than it is, and some festivals count it in the \
                                    running time.";
            out.push(finding(
                CheckId::BlackFrames,
                Severity::Warn,
                &format!("Long black at the {at}"),
                format!("Black {}.", parts.join(", ")),
                match (long_head, long_tail) {
                    (true, true) => "Judges pressing play see nothing for a long time, and the \
                                     black after the credits makes the film look longer than it \
                                     is.",
                    (true, false) => HEAD_WHY,
                    _ => TAIL_WHY,
                },
                Some("Trim the timeline's In and Out points to a second or two of black at each end.".into()),
                edges,
            ));
            return;
        }
        out.push(finding(
            CheckId::BlackFrames,
            Severity::Info,
            "Black at head or tail",
            format!("Black {}.", parts.join(", ")),
            "Black at the start and end is normal. Some festivals ask for a set length, so \
             check their spec.",
            None,
            edges,
        ));
    }
}

/// where the picture stops: the video stream's own length, or its last
/// frame, before the container's, which a longer sound track stretches
fn picture_end(p: &PictureAnalysis, facts: &FileFacts) -> Seconds {
    let stream = facts
        .video
        .as_ref()
        .and_then(|v| v.duration)
        .filter(|d| *d > 0.0);
    let last = p.last_frame.map(|t| {
        let frame = facts
            .video
            .as_ref()
            .map_or(0.0, |v| 1.0 / v.frame_rate.as_f64().max(1.0));
        t + frame
    });
    stream.or(last).unwrap_or(facts.duration)
}

/// black at the very start this long looks like a broken file
const LONG_HEAD: Seconds = 10.0;
/// a credits tail with this much black after it
const LONG_TAIL: Seconds = 30.0;

fn overlap(a: &TimeRange, b: &TimeRange) -> Seconds {
    (a.end.min(b.end) - a.start.max(b.start)).max(0.0)
}

/// held shots and stills are part of film language, so a freeze is only
/// ever a note; black is frozen too, and black_frames already covers it
fn frozen_frames(
    p: &PictureAnalysis,
    duration: Seconds,
    fps: Option<FrameRate>,
    out: &mut Vec<Finding>,
) {
    let body: Vec<TimeRange> = p
        .frozen
        .iter()
        .copied()
        .filter(|r| in_body(r, duration))
        .filter(|r| {
            let black: Seconds = p.black.iter().map(|b| overlap(r, b)).sum();
            black < r.duration() * 0.5
        })
        .collect();
    if body.is_empty() {
        return;
    }
    let longest = body.iter().map(TimeRange::duration).fold(0.0, f64::max);
    out.push(finding(
        CheckId::FrozenFrames,
        Severity::Info,
        "Picture holds still",
        format!(
            "{} where the picture doesn't change for 2 s or more, the longest {}: {}.",
            plural(body.len(), "stretch", "stretches"),
            fmt_duration(longest),
            list_ranges(&body, fps)
        ),
        "Fine for a held shot or a still. Check none of them is a clip that failed to render.",
        None,
        body,
    ));
}

/// bits per pixel per frame below which h.264 starts to show blocks in
/// shadows and smeared motion; 1080p25 at 0.08 is about 4 Mb/s
const BPP_WARN_H264: f64 = 0.08;
/// how much bitrate each codec needs compared with h.264 for the same look
const CODEC_EFFICIENCY: [(&str, f64); 6] = [
    ("h264", 1.0),
    ("hevc", 0.6),
    ("av1", 0.5),
    ("vp9", 0.6),
    ("mpeg4", 1.6),
    ("mpeg2video", 2.0),
];
/// aac below this per channel is audibly squeezed (128 kb/s for stereo)
const AAC_LOW_BPS_PER_CHANNEL: u64 = 64_000;
/// share of picture frames past both black and white that reads as full
/// range content behind a video-range label
const FULL_RANGE_LOOK: f64 = 0.2;
/// share of picture frames past black or white worth a mention
const LEVELS_INFO: f64 = 0.05;
const LEVELS_WARN: f64 = 0.2;
/// levels squeezed twice put black near 30 and white near 219 (8-bit). the
/// whites matter as much as the blacks: a dark or low-key film has lifted
/// blacks too, but its brightest parts sit far below 200
const WASHED_BLACK: std::ops::RangeInclusive<u8> = 26..=42;
const WASHED_WHITE: std::ops::RangeInclusive<u8> = 200..=224;
/// fewer sampled picture frames than this and the levels say nothing
const LEVELS_MIN_FRAMES: u32 = 10;
/// share of frames idet calls interlaced in a file labelled progressive
const COMBING_RATIO: f64 = 0.2;
const COMBING_MIN_FRAMES: u64 = 25;
/// share of frames with a different duration from their neighbours
const VFR_RATIO: f64 = 0.02;
/// frame durations spread by more than this share of the average vary for
/// real, not by timestamp rounding (one tick of 41 ms is 2.4%)
const VFR_SPREAD: f64 = 0.1;
/// average rate this far from the base rate, when there's no spread
const VFR_RATE_MISMATCH: f64 = 1e-4;
/// share of the film the hum has to run through, and how far above the
/// sound around it, before it's worth a warning
const HUM_WARN_PRESENCE: f64 = 0.5;
const HUM_INFO_PRESENCE: f64 = 0.25;
const HUM_MIN_STRENGTH_DB: f64 = 12.0;

fn hum(a: &AudioAnalysis, out: &mut Vec<Finding>) {
    let h = &a.hum;
    let Some(hz) = h.mains_hz else { return };
    if h.presence < HUM_INFO_PRESENCE || h.strength_db < HUM_MIN_STRENGTH_DB {
        return;
    }
    let warn = h.presence >= HUM_WARN_PRESENCE;
    out.push(finding(
        CheckId::Hum,
        if warn { Severity::Warn } else { Severity::Info },
        &format!("Mains hum at {hz} Hz"),
        format!(
            "A steady {hz} Hz buzz with its harmonics runs through {:.0}% of the film, about {:.0} dB above the sound around it.",
            h.presence * 100.0,
            h.strength_db
        ),
        "Hum comes from lights and cables on set, and a cinema's subwoofer makes it impossible to miss.",
        Some(if warn {
            "Run a de-hum filter on the dialogue, or click Fix here.".into()
        } else {
            "If you can hear it, run a de-hum filter on the dialogue.".into()
        }),
        vec![],
    ));
}

/// pixels this close to square are square
const PIXEL_ASPECT_TOLERANCE: f64 = 0.01;

/// sound and picture lengths further apart than this get a mention
const AV_LENGTH_WARN: Seconds = 0.5;

pub(crate) fn video_bitrate(facts: &FileFacts, v: &VideoFacts) -> Option<u64> {
    if let Some(b) = v.bit_rate.filter(|b| *b > 0) {
        return Some(b);
    }
    // mkv and webm don't state a video bitrate: take the file's and
    // subtract the audio
    let total = facts.bit_rate.filter(|b| *b > 0)?;
    let audio: u64 = facts.audio.iter().filter_map(|a| a.bit_rate).sum();
    total.checked_sub(audio).filter(|b| *b > 0)
}

fn bitrate(facts: &FileFacts, audio: Option<&AudioFacts>, out: &mut Vec<Finding>) {
    if let Some(v) = &facts.video {
        if v.codec == "prores" && v.profile.as_deref().is_some_and(|p| p.contains("Proxy")) {
            out.push(finding(
                CheckId::Bitrate,
                Severity::Warn,
                "ProRes Proxy is an editing format",
                "The picture is ProRes Proxy, the smallest ProRes, made for editing rather than delivery.".into(),
                "On a cinema screen Proxy shows soft detail and blocky shadows.",
                Some("Export again as ProRes 422 HQ, or 422 if the file size matters.".into()),
                vec![],
            ));
        }
        let factor = CODEC_EFFICIENCY
            .iter()
            .find(|(c, _)| *c == v.codec)
            .map(|(_, f)| *f);
        let fps = v.frame_rate.as_f64();
        if let (Some(factor), Some(bps)) = (factor, video_bitrate(facts, v))
            && fps > 0.0
            && v.width > 0
            && v.height > 0
        {
            let pixels_per_second = f64::from(v.width) * f64::from(v.height) * fps;
            let bpp = bps as f64 / pixels_per_second;
            let floor = BPP_WARN_H264 * factor;
            if bpp < floor {
                let expect = (floor * pixels_per_second / 1e6).ceil();
                out.push(finding(
                    CheckId::Bitrate,
                    Severity::Warn,
                    "Low bitrate for the picture size",
                    format!(
                        "The picture is {:.1} Mb/s for {}×{} at {} fps in {}. For this size we'd expect at least {expect:.0} Mb/s.",
                        bps as f64 / 1e6,
                        v.width,
                        v.height,
                        fmt_rate(fps),
                        codec_name(&v.codec),
                    ),
                    "Low bitrate shows as blocky shadows, banding in skies and smeared motion on a big screen.",
                    Some(format!("Export again at {expect:.0} Mb/s or more, or as ProRes.")),
                    vec![],
                ));
            }
        }
    }
    if let Some(a) = audio
        && a.codec == "aac"
        && let Some(b) = a.bit_rate
    {
        let floor = AAC_LOW_BPS_PER_CHANNEL * u64::from(a.channels.max(1));
        if b < floor {
            // what clears the floor, and never less than the usual 320
            let advise = (floor.max(320_000) / 1000).div_ceil(32) * 32;
            out.push(finding(
                CheckId::AudioBitrate,
                Severity::Warn,
                "Sound is heavily compressed",
                format!(
                    "The AAC sound is {} kb/s for {}. We'd expect at least {} kb/s.",
                    b / 1000,
                    plural(usize::from(a.channels), "channel", "channels"),
                    floor / 1000
                ),
                "Squeezed AAC makes music swirl and sibilants hiss, which a cinema system shows up.",
                Some(format!(
                    "Export the sound at {advise} kb/s or more, or as uncompressed PCM."
                )),
                vec![],
            ));
        }
    }
}

/// the name an export menu uses for an ffmpeg codec id
fn codec_name(codec: &str) -> &str {
    match codec {
        "h264" => "H.264",
        "hevc" => "H.265",
        "av1" => "AV1",
        "vp9" => "VP9",
        "mpeg4" => "MPEG-4",
        "mpeg2video" => "MPEG-2",
        "prores" => "ProRes",
        "dnxhd" => "DNxHD/DNxHR",
        "v210" => "uncompressed 10-bit (v210)",
        "aac" => "AAC",
        "mp3" => "MP3",
        "ac3" => "Dolby Digital (AC-3)",
        "eac3" => "Dolby Digital Plus",
        "opus" => "Opus",
        "flac" => "FLAC",
        "alac" => "Apple Lossless",
        "pcm_s16le" | "pcm_s16be" => "16-bit PCM",
        "pcm_s24le" | "pcm_s24be" => "24-bit PCM",
        "pcm_s32le" | "pcm_s32be" => "32-bit PCM",
        "pcm_f32le" | "pcm_f32be" => "32-bit float PCM",
        other => other,
    }
}

/// menu names for a list of codec ids, each named once
fn names(codecs: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in codecs {
        let n = codec_name(c).to_string();
        if !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

fn hdr_transfer(t: Option<&str>) -> bool {
    matches!(t, Some("smpte2084" | "arib-std-b67"))
}

fn color(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else { return };
    let prim = v.color_primaries.as_deref();
    let trc = v.color_transfer.as_deref();
    let space = v.color_space.as_deref();

    if hdr_transfer(trc) {
        if !preset.video.allow_hdr {
            let kind = if trc == Some("smpte2084") {
                "HDR10 (PQ)"
            } else {
                "HLG"
            };
            out.push(finding(
                CheckId::Hdr,
                Severity::Fail,
                "HDR picture in an SDR delivery",
                format!("The picture is {kind} HDR. This delivery expects standard dynamic range (Rec.709)."),
                "HDR played on a normal projector or screen looks grey and flat, or blown out.",
                Some("Grade or export for Rec.709 SDR.".into()),
                vec![],
            ));
        }
        return;
    }

    let tags = [prim, trc, space];
    let missing = tags.iter().filter(|t| is_untagged(**t)).count();
    // a master goes to a lab, where a guess is a risk; a screener is watched
    // in a browser that assumes Rec.709 for HD anyway
    let master = listed(&preset.video.preferred_codecs, "prores");
    if missing == 3 {
        out.push(finding(
            CheckId::ColorTags,
            if master { Severity::Warn } else { Severity::Info },
            "Colour isn't labelled",
            "The file doesn't say which colour standard it uses (primaries, transfer and matrix are all untagged).".into(),
            "Without labels each player guesses, so the same file can look darker or more washed out on different screens.",
            Some(if master {
                "Export with Rec.709 colour tags, or click Fix here to add them.".into()
            } else {
                "Export with Rec.709 colour tags.".into()
            }),
            vec![],
        ));
    } else if missing > 0 {
        let names = ["primaries", "transfer", "matrix"];
        let gaps: Vec<&str> = tags
            .iter()
            .zip(names)
            .filter(|(t, _)| is_untagged(**t))
            .map(|(_, n)| n)
            .collect();
        out.push(finding(
            CheckId::ColorTags,
            Severity::Info,
            "Colour is only partly labelled",
            format!(
                "The {} {} untagged.",
                or_list(&gaps).replace(" or ", " and "),
                if gaps.len() == 1 { "is" } else { "are" }
            ),
            "Players fill the gap with a guess, usually the right one for HD.",
            None,
            vec![],
        ));
    }

    let sd = |t: Option<&str>| matches!(t, Some("bt470bg" | "smpte170m" | "bt470m"));
    if v.height >= 720 && (sd(prim) || sd(space)) {
        out.push(finding(
            CheckId::ColorTags,
            Severity::Warn,
            "SD colour labels on an HD picture",
            format!(
                "The picture is {}×{} but labelled with standard-definition colour ({}).",
                v.width,
                v.height,
                [prim, space]
                    .into_iter()
                    .flatten()
                    .find(|t| sd(Some(t)))
                    .unwrap_or("bt601")
            ),
            "Players that trust the label shift reds and greens slightly compared with your grade.",
            Some("Export with Rec.709 colour, which is what HD uses.".into()),
            vec![],
        ));
    }
    if prim == Some("bt2020") {
        out.push(finding(
            CheckId::ColorTags,
            Severity::Warn,
            "Wide-gamut colour in an SDR file",
            "The picture is labelled Rec.2020 colour without HDR.".into(),
            "Projectors and players that expect Rec.709 show it duller, or with skin tones off.",
            Some("Export with Rec.709 colour unless the festival asked for Rec.2020.".into()),
            vec![],
        ));
    }
    if full_range(v) {
        out.push(finding(
            CheckId::VideoRange,
            Severity::Warn,
            "Full-range levels",
            format!(
                "The picture is labelled full range ({}). Films are normally delivered in video range.",
                v.color_range.as_deref().filter(|r| *r == "pc").map_or_else(|| v.pix_fmt.clone().unwrap_or_default(), |_| "pc".to_string())
            ),
            "Many players and projectors don't honour the label, so shadows go crushed or the picture looks flat.",
            Some("Export with video (limited) levels, or click Fix here to convert.".into()),
            vec![],
        ));
    }
}

fn full_range(v: &VideoFacts) -> bool {
    v.color_range.as_deref() == Some("pc")
        || v.pix_fmt.as_deref().is_some_and(|p| p.starts_with("yuvj"))
}

fn pixel_aspect(facts: &FileFacts, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else { return };
    let Some(sar) = v.sample_aspect_ratio.as_deref() else {
        return;
    };
    // scaling leaves ratios like 1636:1635 behind, which no player shows
    let ratio = sar.split_once(':').and_then(|(n, d)| {
        let (n, d) = (n.parse::<f64>().ok()?, d.parse::<f64>().ok()?);
        (n > 0.0 && d > 0.0).then_some(n / d)
    });
    match ratio {
        Some(r) if (r - 1.0).abs() > PIXEL_ASPECT_TOLERANCE => {}
        _ => return,
    }
    out.push(finding(
        CheckId::PixelAspect,
        Severity::Warn,
        "Non-square pixels",
        format!(
            "The pixels are {sar} rather than square, so the {}×{} picture is meant to be stretched to {}.",
            v.width,
            v.height,
            v.display_aspect_ratio.as_deref().unwrap_or("another shape")
        ),
        "Some players and lab tools ignore the stretch and show the picture squashed.",
        Some("Export with square pixels, or click Fix here.".into()),
        vec![],
    ));
}

/// sound that starts late is the sync card's business; this one compares
/// where the two end, both on the file's clock
fn av_length(facts: &FileFacts, audio: &AudioAnalysis, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else { return };
    let Some(vd) = v.duration.filter(|d| *d > 0.0) else {
        return;
    };
    let first = v
        .start_time
        .into_iter()
        .chain(facts.audio.iter().filter_map(|a| a.start_time))
        .fold(f64::INFINITY, f64::min);
    let video_start = match (v.start_time, first.is_finite()) {
        (Some(s), true) => s - first,
        _ => 0.0,
    };
    let diff = audio.end() - (video_start + vd);
    // a track that's only shifted (same length, late start) or late but
    // trimmed to end with the picture is the sync card's business
    let lengths = audio.duration - vd;
    if diff.abs() <= AV_LENGTH_WARN || lengths.abs() <= AV_LENGTH_WARN {
        return;
    }
    let (which, by) = if diff < 0.0 {
        ("shorter", -diff)
    } else {
        ("longer", diff)
    };
    out.push(finding(
        CheckId::AudioVideoLength,
        Severity::Warn,
        "Sound and picture end at different times",
        format!(
            "The sound is {} {which} than the picture.",
            fmt_duration(by)
        ),
        if diff < 0.0 {
            "The end of the film plays in silence, or the sound cuts out before the credits finish."
        } else {
            "Sound carries on after the picture ends, which some players show as black."
        },
        Some("Trim sound and picture to end together and export the whole timeline.".into()),
        vec![],
    ));
}

fn levels(p: &PictureAnalysis, facts: &FileFacts, fps: Option<FrameRate>, out: &mut Vec<Finding>) {
    let Some(l) = &p.levels else { return };
    if l.picture_frames < LEVELS_MIN_FRAMES {
        return;
    }
    let flagged_full = facts.video.as_ref().is_some_and(full_range);
    if flagged_full {
        // the content is meant to use the whole range; VideoRange covers it
        return;
    }
    if l.below_ratio >= FULL_RANGE_LOOK && l.above_ratio >= FULL_RANGE_LOOK {
        out.push(finding(
            CheckId::VideoLevels,
            Severity::Warn,
            "Levels look like full range",
            format!(
                "Across the film the picture goes below video black (in {:.0}% of the shots with picture in them) and above video white ({:.0}%), which is what full-range footage looks like when it's labelled as normal video.",
                l.below_ratio * 100.0,
                l.above_ratio * 100.0
            ),
            "Players will crush the shadows and clip the highlights compared with what you graded.",
            Some("Check the export's data levels setting (Video, not Full).".into()),
            l.out_of_range.clone(),
        ));
        return;
    }
    if WASHED_BLACK.contains(&l.darkest) && WASHED_WHITE.contains(&l.brightest) {
        out.push(finding(
            CheckId::VideoLevels,
            Severity::Warn,
            "Picture looks washed out",
            format!(
                "The darkest parts never go below {} and the brightest never above {} (video black is 16, white 235). That's the usual sign of levels being converted twice.",
                l.darkest, l.brightest
            ),
            "Blacks show as dark grey and the whole picture looks flat on every screen. Ignore this if you graded a faded look on purpose.",
            Some("Check the export's data levels setting, and that clips weren't interpreted as full range.".into()),
            vec![],
        ));
        return;
    }
    let worst = l.below_ratio.max(l.above_ratio);
    if worst >= LEVELS_INFO {
        let (side, ranges) = match (l.below_ratio >= LEVELS_INFO, l.above_ratio >= LEVELS_INFO) {
            (true, true) => ("below black and above white", &l.out_of_range),
            (true, false) => ("below video black", &l.below_ranges),
            _ => ("above video white", &l.above_ranges),
        };
        out.push(finding(
            CheckId::VideoLevels,
            if worst >= LEVELS_WARN {
                Severity::Warn
            } else {
                Severity::Info
            },
            "Some shots go past black or white",
            format!(
                "Parts of the picture go {side} in {:.0}% of the shots with picture in them: {}.",
                worst * 100.0,
                list_ranges(ranges, fps)
            ),
            "Anything past the legal range gets clipped by the projector, so detail there is lost.",
            None,
            ranges.clone(),
        ));
    }
}

fn combing(p: &PictureAnalysis, facts: &FileFacts, out: &mut Vec<Finding>) {
    let Some(i) = &p.interlace else { return };
    let labelled_interlaced = facts
        .video
        .as_ref()
        .and_then(|v| v.field_order.as_deref())
        .is_some_and(|o| matches!(o, "tt" | "bb" | "tb" | "bt"));
    if labelled_interlaced {
        // Interlaced already covers a file that says so
        return;
    }
    let fields = i.tff + i.bff;
    let decided = fields + i.progressive;
    if fields < COMBING_MIN_FRAMES || decided == 0 {
        return;
    }
    let ratio = fields as f64 / decided as f64;
    if ratio >= COMBING_RATIO {
        out.push(finding(
            CheckId::Combing,
            Severity::Warn,
            "Hidden interlacing",
            format!(
                "The file says it's progressive, but {:.0}% of frames look interlaced.",
                ratio * 100.0
            ),
            "Interlaced frames show comb-like lines on moving edges on any modern screen or projector.",
            Some("Deinterlace the source clips in your editor, or click Fix here.".into()),
            vec![],
        ));
    }
}

fn vfr(p: &PictureAnalysis, facts: &FileFacts, out: &mut Vec<Finding>) {
    let Some(ratio) = p.vfr_ratio else { return };
    if ratio <= VFR_RATIO {
        return;
    }
    // containers with millisecond timestamps (mkv, webm) make a steady
    // 23.976 alternate 41 and 42 ms, which vfrdet counts as variable
    let really_varies = match p.vfr_spread {
        Some(spread) => spread > VFR_SPREAD,
        // older ffmpeg leaves the spread out; a real variable rate shows as
        // an average that disagrees with the stream's base rate
        None => facts.video.as_ref().is_some_and(|v| {
            v.r_frame_rate.is_some_and(|r| {
                let r = r.as_f64();
                r > 0.0 && ((v.frame_rate.as_f64() - r) / r).abs() > VFR_RATE_MISMATCH
            })
        }),
    };
    if !really_varies {
        return;
    }
    out.push(finding(
        CheckId::VariableFrameRate,
        Severity::Warn,
        "Frame rate changes during the film",
        format!(
            "{:.0}% of frames don't last as long as the ones around them. Phones and screen recorders do this.",
            ratio * 100.0
        ),
        "Labs, DCP tools and some players need one steady rate, or the picture drifts out of sync with the sound.",
        Some("Convert to a constant frame rate, or click Fix here.".into()),
        vec![],
    ));
}

// the file-level and edit-level no-nos added after the first set: shapes
// and labels that projectors get wrong, damage, and things left in the edit

/// cinema destinations (ProRes or PCM) bounce some things a web link shrugs at
/// the usual ISO 639-2 tags, in words
fn language_name(tag: &str) -> &str {
    match tag {
        "eng" => "English",
        "gle" => "Irish",
        "fra" | "fre" => "French",
        "deu" | "ger" => "German",
        "spa" => "Spanish",
        "ita" => "Italian",
        "por" => "Portuguese",
        "pol" => "Polish",
        "nld" | "dut" => "Dutch",
        "ara" => "Arabic",
        "zho" | "chi" => "Chinese",
        "jpn" => "Japanese",
        "ukr" => "Ukrainian",
        other => other,
    }
}

/// soft subtitles and captions: a DCP and most festival players only show
/// what's in the picture. burnt-in subtitles can't be seen from here, so
/// only the separate tracks are mentioned
fn subtitles(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let tracks = &facts.subtitles;
    let captions = facts.video.as_ref().is_some_and(|v| v.closed_captions);
    if tracks.is_empty() && !captions {
        return;
    }
    let languages: Vec<&str> = tracks
        .iter()
        .filter_map(|t| t.language.as_deref())
        .map(language_name)
        .collect();
    let mut parts = Vec::new();
    if !tracks.is_empty() {
        let mut p = plural(tracks.len(), "subtitle track", "subtitle tracks");
        if !languages.is_empty() {
            p.push_str(&format!(" ({})", languages.join(", ")));
        }
        parts.push(p);
    }
    if captions {
        parts.push("closed captions inside the picture stream".to_string());
    }
    let cinema = for_cinema(preset);
    out.push(finding(
        CheckId::Subtitles,
        if cinema {
            Severity::Warn
        } else {
            Severity::Info
        },
        "Subtitles are a separate track",
        format!("The file carries {}.", parts.join(" and ")),
        if cinema {
            "A DCP and most festival players only show subtitles that are part of the \
             picture, so these won't appear on the screen."
        } else {
            "Some screening platforms ignore subtitle tracks, so judges may not see them."
        },
        Some(
            "If the film needs subtitles, burn them into the picture when you export, or \
             send an .srt file if the festival asks for one."
                .into(),
        ),
        vec![],
    ));
}

fn for_cinema(preset: &Preset) -> bool {
    preset.video.preferred_codecs.iter().any(|c| c == "prores")
        || preset
            .audio
            .accepted_codecs
            .iter()
            .any(|c| c.starts_with("pcm_"))
}

fn orientation(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else { return };
    if let Some(turn) = v.rotation {
        let (sw, sh) = v.shown_size();
        let how = if turn == 180 {
            "upside down, with a label telling players to turn it over".to_string()
        } else {
            format!(
                "on its side ({}x{}), with a label telling players to give it a quarter turn to {sw}x{sh}",
                v.width, v.height
            )
        };
        out.push(finding(
            CheckId::Orientation,
            Severity::Warn,
            TURNED_TITLE,
            format!("The file keeps the picture {how}."),
            "Phones save video this way. Your computer turns it back, but projection, DCP and \
             upload tools often ignore the label, and the film plays sideways.",
            Some(
                "Click Fix here to write it the right way up, or export it again from your editor."
                    .into(),
            ),
            vec![],
        ));
    }
    let (w, h) = v.shown_size();
    if h > w {
        out.push(finding(
            CheckId::Orientation,
            if for_cinema(preset) {
                Severity::Fail
            } else {
                Severity::Warn
            },
            "Vertical video",
            format!("The picture is {w}x{h}, taller than it is wide."),
            "Cinema screens and festival players are wide. A vertical film shows as a thin strip \
             with black either side, and many festivals don't take it.",
            Some(
                "Re-frame the edit on a horizontal 16:9 timeline. If vertical is the point, check \
                 the festival accepts it and how they want it delivered."
                    .into(),
            ),
            vec![],
        ));
    }
}

fn frame_size(facts: &FileFacts, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else { return };
    if v.width % 2 == 0 && v.height % 2 == 0 {
        return;
    }
    out.push(finding(
        CheckId::FrameSize,
        Severity::Warn,
        "Odd frame size",
        format!("The picture is {}x{}.", v.width, v.height),
        "Video sizes are even numbers. Labs, DCP tools and many players crop a line, stretch the \
         picture or refuse the file when they're not.",
        Some("Export at a standard size such as 1920x1080, or click Fix here to add the missing line.".into()),
        vec![],
    ));
}

/// H.264 or HEVC in a flavour most players can't decode in hardware
fn exotic_delivery(v: &VideoFacts) -> Option<&'static str> {
    if !matches!(v.codec.as_str(), "h264" | "hevc") {
        return None;
    }
    let pix = v.pix_fmt.as_deref().unwrap_or("");
    let profile = v.profile.as_deref().unwrap_or("").to_ascii_lowercase();
    if pix.contains("444") || profile.contains("4:4:4") {
        Some("4:4:4")
    } else if pix.contains("422") || profile.contains("4:2:2") {
        Some("4:2:2")
    } else if v.codec == "h264" && (pix.contains("10") || profile.contains("high 10")) {
        Some("10-bit")
    } else if pix.contains("12") {
        Some("12-bit")
    } else {
        None
    }
}

fn playback(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else { return };
    let Some(kind) = exotic_delivery(v) else {
        return;
    };
    // a master destination already fails the codec itself
    if for_cinema(preset) && !listed(&preset.video.accepted_codecs, &v.codec) {
        return;
    }
    let codec = if v.codec == "h264" { "H.264" } else { "HEVC" };
    out.push(finding(
        CheckId::Playback,
        Severity::Warn,
        &format!("{kind} {codec} won't play everywhere"),
        format!(
            "This is {kind} {codec}{}. Browsers, QuickTime and most festival viewing portals \
             only play 8-bit 4:2:0.",
            v.profile
                .as_deref()
                .map(|p| format!(" ({p} profile)"))
                .unwrap_or_default()
        ),
        "Judges may get a black screen or an error instead of your film.",
        Some("Export H.264 at 8-bit 4:2:0 (the normal setting), or click Fix here.".into()),
        vec![],
    ));
}

fn fast_start(facts: &FileFacts, preset: &Preset, out: &mut Vec<Finding>) {
    if for_cinema(preset) || facts.fast_start != Some(false) {
        return;
    }
    // Vimeo, YouTube and FilmFreeway re-encode what they're given, so this
    // only bites when the file itself is played from a link
    out.push(finding(
        CheckId::FastStart,
        Severity::Info,
        "Slow to start when played from a link",
        "The file's index sits at the end, after the picture and sound.".into(),
        "Upload sites re-encode the file, so they don't mind. But if you share the file itself \
         (Dropbox, Drive, your own site), a player has to download all of it before it can start.",
        Some("Fix can move the index to the front in seconds, or tick Fast Start / Web optimised when exporting.".into()),
        vec![],
    ));
}

/// sound and picture starting this far apart don't line up everywhere
const SYNC_WARN: Seconds = 0.1;

fn sound_sync(facts: &FileFacts, stream: Option<&AudioFacts>, out: &mut Vec<Finding>) {
    let (Some(v), Some(a)) = (&facts.video, stream) else {
        return;
    };
    let (Some(vs), Some(as_)) = (v.start_time, a.start_time) else {
        return;
    };
    let diff = as_ - vs;
    // a frame's worth or two is the AAC encoder's priming, nobody hears it
    let frame = 1.0 / v.frame_rate.as_f64().max(1.0);
    if diff.abs() < SYNC_WARN.max(2.0 * frame) {
        return;
    }
    let (which, by) = if diff > 0.0 {
        ("after", diff)
    } else {
        ("before", -diff)
    };
    out.push(finding(
        CheckId::SoundSync,
        Severity::Warn,
        "Sound and picture don't start together",
        format!("The sound is set to start {} {which} the picture.", fmt_duration(by)),
        "Good players use the timestamps and stay in sync, but upload sites, DCP tools and \
         editors often line both up at zero, and the whole film plays out of sync.",
        Some("Export again from your editor's timeline rather than re-wrapping the file in another tool.".into()),
        vec![],
    ));
}

fn alpha(facts: &FileFacts, out: &mut Vec<Finding>) {
    let Some(v) = &facts.video else { return };
    let pix = v.pix_fmt.as_deref().unwrap_or("");
    let has_alpha = pix.starts_with("yuva")
        || pix.starts_with("gbrap")
        || pix.starts_with("ya")
        || ["rgba", "bgra", "argb", "abgr", "rgba64", "bgra64"]
            .iter()
            .any(|p| pix.starts_with(p));
    if !has_alpha {
        return;
    }
    out.push(finding(
        CheckId::Alpha,
        Severity::Warn,
        "Picture has a transparency layer",
        format!("The video carries an alpha channel ({pix})."),
        "Festivals and labs don't use transparency. Some tools show transparent parts as black, \
         others as white or a checkerboard, and the file is much bigger.",
        Some("Export without alpha: ProRes 422 HQ rather than ProRes 4444, and turn off Export Alpha.".into()),
        vec![],
    ));
}

/// damage worse than this many decoder errors fails outright
const DAMAGE_FAIL_ERRORS: u64 = 10;
/// the picture ending this much earlier than the file says is a cut-off file
const SHORT_BY: Seconds = 1.0;
const SHORT_SHARE: f64 = 0.02;

fn damage(p: &PictureAnalysis, facts: &FileFacts, fps: Option<FrameRate>, out: &mut Vec<Finding>) {
    let d = &p.damage;
    // the picture's own length; the container's is the longest stream, and
    // a sound track running on past the picture isn't a cut-off file
    let expected = facts
        .video
        .as_ref()
        .and_then(|v| v.duration)
        .filter(|d| *d > 0.0);
    let stops = expected.and_then(|expected| {
        p.last_frame
            .filter(|&last| expected - last > SHORT_BY.max(SHORT_SHARE * expected))
    });
    if d.partial_file || stops.is_some() {
        let detail = match stops {
            Some(last) => format!(
                "The picture stops at {}, but the file says it runs to {}.",
                timecode(last, fps),
                timecode(expected.unwrap_or(facts.duration), fps)
            ),
            None => "The file says part of the film's data is missing.".into(),
        };
        out.push(finding(
            CheckId::Damage,
            Severity::Fail,
            "File is incomplete",
            detail,
            "The export or the copy stopped before it finished, so the end of the film is missing.",
            Some(
                "Export again and let it finish, or copy the file again from the original drive."
                    .into(),
            ),
            stops
                .map(|s| vec![TimeRange::new(s, expected.unwrap_or(facts.duration))])
                .unwrap_or_default(),
        ));
    }
    // a file that stops short trips the decoder where it stops; the
    // incomplete card already says so
    let cut_short = d.partial_file || stops.is_some();
    let worth = |errors: u64| errors > 0 && !(cut_short && errors <= 2);
    let severity = |errors: u64| {
        if errors >= DAMAGE_FAIL_ERRORS {
            Severity::Fail
        } else {
            Severity::Warn
        }
    };
    if worth(d.errors) {
        out.push(finding(
            CheckId::Damage,
            severity(d.errors),
            "Damaged frames",
            format!(
                "The decoder hit {} while reading the picture, first around {}.",
                plural(d.errors as usize, "bad frame", "bad frames"),
                timecode(d.at.first().copied().unwrap_or(0.0), fps)
            ),
            "Damaged frames show as smears, blocks or a freeze, and some players stop altogether.",
            Some("Export again. If it comes back at the same moment, check the source clip there. If you copied the file, copy it again.".into()),
            merge_points(&d.at, 1.0),
        ));
    }
    if worth(d.sound_errors) {
        out.push(finding(
            CheckId::Damage,
            severity(d.sound_errors),
            "Damaged sound",
            format!(
                "The sound decoder hit {}, first around {}.",
                plural(d.sound_errors as usize, "bad stretch", "bad stretches"),
                timecode(d.sound_at.first().copied().unwrap_or(0.0), fps)
            ),
            "Damaged sound plays as a click, a gap or a burst of noise, and some players mute \
             the rest of the track.",
            Some("Export again. If it comes back at the same moment, check the source audio there. If you copied the file, copy it again.".into()),
            merge_points(&d.sound_at, 1.0),
        ));
    }
}

/// times within `gap` of each other as one range each
fn merge_points(at: &[Seconds], gap: Seconds) -> Vec<TimeRange> {
    let mut out: Vec<TimeRange> = Vec::new();
    for &t in at {
        match out.last_mut() {
            Some(last) if t - last.end <= gap => last.end = last.end.max(t + 0.04),
            _ => out.push(TimeRange::new(t, t + 0.04)),
        }
    }
    out
}

/// more stray frames than this is a style (strobe, fast montage)
const STRAY_STYLE: usize = 5;

fn stray_frames(
    p: &PictureAnalysis,
    duration: Seconds,
    fps: Option<FrameRate>,
    out: &mut Vec<Finding>,
) {
    let Some(m) = &p.motion else { return };
    let frame = fps.map_or(0.04, |f| 1.0 / f.as_f64().max(1.0));
    let ranges: Vec<TimeRange> = m
        .stray_frames
        .iter()
        .map(|&t| TimeRange::new(t, t + frame))
        .filter(|r| in_body(r, duration))
        // a strobe is all flashes; the flashing card covers it
        .filter(|r| {
            !m.flashing
                .iter()
                .any(|f| r.start >= f.start - 0.5 && r.start <= f.end + 0.5)
        })
        .collect();
    if ranges.is_empty() {
        return;
    }
    // only the strays left after the strobe and edge filters: a lightning
    // sequence mustn't turn one real leftover frame into "deliberate"
    let dropped = m.stray_frames.len().saturating_sub(ranges.len());
    let kept = m.stray_count.saturating_sub(dropped);
    let style = kept > STRAY_STYLE;
    out.push(finding(
        CheckId::StrayFrames,
        if style { Severity::Info } else { Severity::Warn },
        if style { "Lots of single-frame flashes" } else { "Single stray frame" },
        if style {
            format!(
                "{} frames don't match the frames either side, for example at {}. With this many it looks deliberate.",
                kept,
                list_ranges(&ranges[..ranges.len().min(3)], fps)
            )
        } else {
            format!(
                "A frame that doesn't match the shots either side: {}.",
                list_ranges(&ranges, fps)
            )
        },
        "One leftover frame from a trim shows up as a flash. Audiences notice it even when they \
         can't say what it was. If it's a deliberate flash, ignore this.",
        Some("Click the timecode to see it, then delete that frame in your timeline.".into()),
        ranges,
    ));
}

/// moving frames needed before repeats mean anything, about ten seconds
const STUTTER_MIN_MOVING: u64 = 240;
const STUTTER_WARN: f64 = 0.02;
/// past this it's animation on twos or a half-rate source
const STUTTER_HALF: f64 = 0.3;

fn stutter(p: &PictureAnalysis, fps: Option<FrameRate>, out: &mut Vec<Finding>) {
    let Some(m) = &p.motion else { return };
    let Some(ratio) = m.repeat_ratio() else {
        return;
    };
    if m.moving_frames < STUTTER_MIN_MOVING || ratio < STUTTER_WARN {
        return;
    }
    let frame = fps.map_or(0.04, |f| 1.0 / f.as_f64().max(1.0));
    let ranges: Vec<TimeRange> = m
        .repeat_examples
        .iter()
        .map(|&t| TimeRange::new(t, t + frame))
        .collect();
    if ratio > STUTTER_HALF {
        out.push(finding(
            CheckId::Stutter,
            Severity::Info,
            "Frames repeat in pairs",
            format!(
                "{:.0}% of the frames in moving shots repeat the frame before.",
                ratio * 100.0
            ),
            "That's how animation on twos or threes looks, or footage at a lower frame rate \
             than the timeline (24 fps clips on a 60 fps timeline). Fine if it's the look you \
             wanted.",
            None,
            ranges,
        ));
        return;
    }
    // a gap of one is repeats side by side, which says nothing about the
    // pattern; the share does
    let every = m
        .repeat_every
        .filter(|e| *e >= 2)
        .unwrap_or_else(|| (1.0 / ratio).round().max(2.0) as u32);
    out.push(finding(
        CheckId::Stutter,
        Severity::Warn,
        "Motion stutters",
        format!(
            "About 1 in every {every} frames repeats the one before it in moving shots, for example at {}.",
            list_ranges(&ranges[..ranges.len().min(3)], fps)
        ),
        "That happens when footage at one frame rate is dropped onto a timeline at another \
         (24 fps clips on a 25 or 30 fps timeline). Every pan and walk judders.",
        Some("Set the timeline to the footage's frame rate, or retime the clips properly instead of letting the editor repeat frames.".into()),
        ranges,
    ));
}

fn flashing(p: &PictureAnalysis, fps: Option<FrameRate>, out: &mut Vec<Finding>) {
    let Some(m) = &p.motion else { return };
    if m.flashing.is_empty() {
        return;
    }
    out.push(finding(
        CheckId::Flashing,
        Severity::Warn,
        "Rapid flashing",
        format!(
            "The picture flashes more than three times a second: {}.",
            list_ranges(&m.flashing, fps)
        ),
        "Flashing this fast can trigger seizures in people with photosensitive epilepsy. \
         Festivals and broadcasters ask for a warning card, or for it to be slowed or dimmed.",
        Some("Slow or soften the flashes, or put a photosensitivity warning before the film and tell the festival.".into()),
        m.flashing.clone(),
    ));
}

/// bars this big on both axes is a windowbox
const WINDOWBOX: f64 = 0.04;
/// side bars this big on their own are a pillarbox
const PILLARBOX: f64 = 0.08;

fn framing(p: &PictureAnalysis, out: &mut Vec<Finding>) {
    let Some(b) = p.framing.as_ref().and_then(|f| f.bars) else {
        return;
    };
    let tb = b.top + b.bottom;
    let lr = b.left + b.right;
    if tb >= WINDOWBOX && lr >= WINDOWBOX {
        out.push(finding(
            CheckId::Framing,
            Severity::Warn,
            "Black bars on all four sides",
            format!(
                "The picture sits inside a black frame: {:.0}% of the height at the top and bottom, {:.0}% of the width at the sides.",
                tb * 100.0,
                lr * 100.0
            ),
            "Every screen shows your film smaller than it should be, and a cinema shows a black \
             border around it.",
            Some(
                "Usually the export size doesn't match the timeline, or letterboxed footage was \
                 fitted into a different shape. Export at the timeline's size, and scale clips \
                 to fill the frame."
                    .into(),
            ),
            vec![],
        ));
    } else if lr >= PILLARBOX && tb < 0.01 {
        out.push(finding(
            CheckId::Framing,
            Severity::Info,
            "Black bars at the sides",
            format!("Black bars take {:.0}% of the width.", lr * 100.0),
            "That's 4:3 or vertical footage inside a wide frame. Fine if it's the look. If not, \
             scale the clips to fill.",
            None,
            vec![],
        ));
    }
}

/// a DC offset this far from zero (-40 dBFS) is a fault, not a mix choice
const DC_WARN: f64 = 0.01;

fn dc_offset(a: &AudioAnalysis, out: &mut Vec<Finding>) {
    let shifted: Vec<(usize, f64)> = a
        .signals
        .dc_offset
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, dc)| dc.abs() >= DC_WARN)
        .collect();
    let Some(&(worst, dc)) = shifted
        .iter()
        .max_by(|x, y| x.1.abs().total_cmp(&y.1.abs()))
    else {
        return;
    };
    let names: Vec<String> = shifted
        .iter()
        .map(|(c, _)| channel_label(&a.roles, *c))
        .collect();
    let which = if shifted.len() == a.signals.dc_offset.len() && shifted.len() > 1 {
        "every channel".to_string()
    } else {
        format!("the {}", or_list(&names).replace(" or ", " and "))
    };
    out.push(finding(
        CheckId::DcOffset,
        Severity::Warn,
        "Sound is shifted off centre (DC offset)",
        format!(
            "The waveform on {which} sits off zero, by up to {:.1}% ({:.0} dBFS on the {}).",
            dc.abs() * 100.0,
            20.0 * dc.abs().log10(),
            channel_label(&a.roles, worst)
        ),
        "An offset usually comes from a faulty audio interface or plugin. It wastes headroom and \
         makes a click wherever the sound is cut.",
        Some("Click Fix here, or put a DC offset or low-cut filter on that track.".into()),
        vec![],
    ));
}

/// how far into the film a leader can run, at most a quarter of a short
const LEADER_EDGE: Seconds = 20.0;
const LEADER_EDGE_SHARE: f64 = 0.25;
/// a held card this long with no sound under it is a slate
const SLATE_MIN: Seconds = 3.0;

/// a countdown's sync beep (2-pop) near either end, or a still card with no
/// sound at the head (a slate): festivals want the film's first frame at
/// the start of the file. like bars and tone, a lab master may carry one by
/// arrangement
/// what a leader left in a film is made of, found once for the card and
/// the fix that trims it
pub(crate) struct Leader {
    /// what's there and how to say it, sorted by start
    head: Vec<(TimeRange, String)>,
    tail: Vec<(TimeRange, String)>,
    /// black that runs on from the leader into the film, or up to its end
    black: Vec<TimeRange>,
    duration: Seconds,
}

/// black to keep before the film when the leader's cut off
const LEADER_KEEP_BLACK: Seconds = 1.0;
/// black this close to the leader is part of it
const LEADER_GAP: Seconds = 0.5;

impl Leader {
    pub(crate) fn find(
        facts: &FileFacts,
        audio: Option<&AudioAnalysis>,
        picture: Option<&PictureAnalysis>,
        fps: Option<FrameRate>,
    ) -> Option<Self> {
        let a = audio?;
        let duration = picture.map_or(facts.duration, |p| picture_end(p, facts));
        let edge = LEADER_EDGE.min(duration * LEADER_EDGE_SHARE);
        let mut head: Vec<(TimeRange, String)> = Vec::new();
        let mut tail: Vec<(TimeRange, String)> = Vec::new();
        for r in &a.signals.pops {
            let what = format!("a sync beep at {}", timecode(r.start, fps));
            if r.start <= edge {
                head.push((*r, what));
            } else if r.end >= duration - edge {
                tail.push((*r, what));
            }
        }
        let silences: Vec<TimeRange> = a
            .dropouts
            .events
            .iter()
            .filter(|e| e.kind == DropoutKind::DigitalSilence)
            .map(|e| e.range)
            .collect();
        for r in picture.map(|p| p.frozen.as_slice()).unwrap_or_default() {
            let black: Seconds = picture
                .map(|p| p.black.iter().map(|b| overlap(r, b)).sum())
                .unwrap_or(0.0);
            let silent: Seconds = silences.iter().map(|s| overlap(r, s)).sum();
            if r.start <= PICTURE_EDGE
                && r.duration() >= SLATE_MIN
                && black < r.duration() * 0.5
                && silent >= r.duration() * 0.8
            {
                head.push((
                    *r,
                    format!(
                        "a still card with no sound for {} ({})",
                        fmt_duration(r.duration()),
                        fmt_range(r, fps)
                    ),
                ));
            }
        }
        if head.is_empty() && tail.is_empty() {
            return None;
        }
        head.sort_by(|x, y| x.0.start.total_cmp(&y.0.start));
        Some(Self {
            head,
            tail,
            black: picture.map(|p| p.black.clone()).unwrap_or_default(),
            duration,
        })
    }

    /// whether black follows the head leader, a second of which is kept
    pub(crate) fn black_after_head(&self) -> bool {
        self.film_start()
            .zip(self.head.iter().map(|(r, _)| r.end).reduce(f64::max))
            .is_some_and(|(start, end)| start > end)
    }

    /// whether black comes before the tail leader, a second of which is
    /// kept
    pub(crate) fn black_before_tail(&self) -> bool {
        self.film_end()
            .zip(self.tail.iter().map(|(r, _)| r.start).reduce(f64::min))
            .is_some_and(|(end, start)| end < start)
    }

    /// where the film itself starts, after the head leader and all but a
    /// second of the black that follows it
    pub(crate) fn film_start(&self) -> Option<Seconds> {
        let end = self.head.iter().map(|(r, _)| r.end).reduce(f64::max)?;
        let black = self
            .black
            .iter()
            .find(|b| b.start <= end + LEADER_GAP && b.end > end)
            .map_or(end, |b| b.end - LEADER_KEEP_BLACK);
        Some(end.max(black))
    }

    /// where the film ends, before the tail leader and all but a second of
    /// the black before it
    pub(crate) fn film_end(&self) -> Option<Seconds> {
        let start = self.tail.iter().map(|(r, _)| r.start).reduce(f64::min)?;
        let black = self
            .black
            .iter()
            .find(|b| b.end >= start - LEADER_GAP && b.start < start)
            .map_or(start, |b| b.start + LEADER_KEEP_BLACK);
        Some(start.min(black).min(self.duration))
    }
}

fn leader(
    facts: &FileFacts,
    preset: &Preset,
    audio: Option<&AudioAnalysis>,
    picture: Option<&PictureAnalysis>,
    fps: Option<FrameRate>,
    out: &mut Vec<Finding>,
) {
    let Some(l) = Leader::find(facts, audio, picture, fps) else {
        return;
    };
    let mut parts = Vec::new();
    if let Some(start) = l.film_start() {
        let items: Vec<&str> = l.head.iter().map(|(_, w)| w.as_str()).collect();
        parts.push(format!(
            "At the start: {}. The film itself seems to start at {}.",
            items.join(", "),
            timecode(start, fps)
        ));
    }
    if let Some(end) = l.film_end() {
        let items: Vec<&str> = l.tail.iter().map(|(_, w)| w.as_str()).collect();
        parts.push(format!(
            "At the end: {}. The film itself seems to end at {}.",
            items.join(", "),
            timecode(end, fps)
        ));
    }
    let master = preset
        .audio
        .accepted_codecs
        .iter()
        .any(|c| c.starts_with("pcm_"));
    out.push(finding(
        CheckId::Leader,
        if master {
            Severity::Info
        } else {
            Severity::Warn
        },
        "Leader left in",
        parts.join(" "),
        if master {
            "Some labs want a countdown with a sync beep on a master, most festivals don't. \
             Check their spec."
        } else {
            "Festivals want the film's first frame at the start of the file, and a sync beep \
             played in a cinema or on a judge's laptop is a classic complaint."
        },
        Some(
            "Move the timeline's In point to the film's first frame (and the Out point to its \
             last) and export again, or click Fix here."
                .into(),
        ),
        l.head.iter().chain(&l.tail).map(|(r, _)| *r).collect(),
    ));
}

/// line-up tone this close to the head or tail is bars and tone left in
const TONE_EDGE: Seconds = 120.0;
const TONE_EDGE_SHARE: f64 = 0.2;

fn test_tone(
    a: &AudioAnalysis,
    preset: &Preset,
    duration: Seconds,
    fps: Option<FrameRate>,
    out: &mut Vec<Finding>,
) {
    let ranges: Vec<TimeRange> = a
        .signals
        .tone
        .iter()
        .copied()
        // a fifth of a short film at most: in a three-minute short, 120 s
        // would make the whole film its head and tail
        .filter(|r| {
            let edge = TONE_EDGE.min(duration * TONE_EDGE_SHARE);
            r.start <= edge || r.end >= duration - edge
        })
        .collect();
    // tone from start to end is a test file, not a film with tone left in
    let toned: Seconds = a.signals.tone.iter().map(TimeRange::duration).sum();
    if ranges.is_empty() || toned >= 0.9 * a.duration {
        return;
    }
    // a lab master can carry bars and tone by arrangement; a screening copy can't
    let master = preset
        .audio
        .accepted_codecs
        .iter()
        .any(|c| c.starts_with("pcm_"));
    out.push(finding(
        CheckId::TestTone,
        if master { Severity::Info } else { Severity::Warn },
        "Test tone left in",
        format!("1 kHz line-up tone at {}.", list_ranges(&ranges, fps)),
        if master {
            "Some labs want bars and tone at the head of a master, most festivals don't. Check \
             their spec."
        } else {
            "In a cinema or on a judge's laptop that's a loud beep before (or after) your film."
        },
        Some("Move the timeline's In point past the bars and tone (or Out point before them) and export again.".into()),
        ranges,
    ));
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::audio::channels::{
        ChannelStats, ChannelsResult, OneSidedRange, SilentRange, StereoStats, SurroundStats,
    };
    use crate::audio::clipping::ClippingResult;
    use crate::audio::dropouts::DropoutsResult;
    use crate::audio::loudness::LoudnessResult;
    use crate::preset;
    use crate::types::VideoFacts;

    const DURATION: Seconds = 600.0;

    fn video(codec: &str, num: u32, den: u32) -> VideoFacts {
        VideoFacts {
            stream_index: 0,
            codec: codec.into(),
            profile: None,
            width: 1920,
            height: 1080,
            frame_rate: FrameRate { num, den },
            display_aspect_ratio: Some("16:9".into()),
            pix_fmt: Some("yuv422p10le".into()),
            field_order: Some("progressive".into()),
            color_primaries: Some("bt709".into()),
            color_transfer: Some("bt709".into()),
            color_space: Some("bt709".into()),
            color_range: Some("tv".into()),
            sample_aspect_ratio: Some("1:1".into()),
            r_frame_rate: Some(FrameRate { num, den }),
            duration: Some(DURATION),
            bit_rate: None,
            rotation: None,
            start_time: None,
            closed_captions: false,
        }
    }

    fn stream(audio_index: usize, codec: &str, layout: Option<&str>, channels: u16) -> AudioFacts {
        AudioFacts {
            stream_index: audio_index + 1,
            audio_index,
            codec: codec.into(),
            sample_rate: 48000,
            channels,
            layout: layout.map(Into::into),
            bits_per_sample: Some(24),
            bit_rate: None,
            duration: Some(DURATION),
            start_time: None,
        }
    }

    fn facts(video: Option<VideoFacts>, audio: Vec<AudioFacts>) -> FileFacts {
        FileFacts {
            path: PathBuf::from("film.mov"),
            container: "mov,mp4,m4a,3gp,3g2,mj2".into(),
            size_bytes: 1 << 30,
            bit_rate: None,
            duration: DURATION,
            video,
            audio,
            fast_start: None,
            subtitles: vec![],
        }
    }

    fn master_facts() -> FileFacts {
        facts(
            Some(video("prores", 24, 1)),
            vec![stream(0, "pcm_s24le", Some("stereo"), 2)],
        )
    }

    fn screener_facts() -> FileFacts {
        let mut v = video("h264", 25, 1);
        v.pix_fmt = Some("yuv420p".into());
        v.profile = Some("High".into());
        facts(Some(v), vec![stream(0, "aac", Some("stereo"), 2)])
    }

    fn channel(channel: usize, role: ChannelRole) -> ChannelStats {
        ChannelStats {
            channel,
            role,
            rms_dbfs: -30.0,
            peak_dbfs: -6.0,
            active_ratio: 0.9,
        }
    }

    fn stereo_analysis() -> AudioAnalysis {
        let roles = vec![ChannelRole::Left, ChannelRole::Right];
        AudioAnalysis {
            audio_index: 0,
            sample_rate: 48000,
            channel_count: 2,
            start: 0.0,
            duration: DURATION,
            clipping: ClippingResult {
                regions: vec![],
                clipped_samples: 0,
            },
            loudness: LoudnessResult {
                integrated_lufs: Some(-23.0),
                range_lu: Some(8.0),
                true_peak_dbtp: -2.0,
                true_peak_per_channel_dbtp: vec![-2.0, -2.5],
                sample_peak_dbfs: -2.5,
                short_term: vec![],
            },
            channels: ChannelsResult {
                per_channel: roles
                    .iter()
                    .enumerate()
                    .map(|(i, r)| channel(i, *r))
                    .collect(),
                silent_channels: vec![],
                silent_ranges: vec![],
                one_sided: vec![],
                out_of_phase: vec![],
                stereo: Some(StereoStats {
                    left: 0,
                    right: 1,
                    correlation: 0.3,
                    balance_db: 0.5,
                    mono_sum_loss_db: -2.5,
                    kind: StereoKind::Stereo,
                }),
                surround: None,
            },
            dropouts: DropoutsResult { events: vec![] },
            hum: crate::audio::hum::HumResult {
                mains_hz: None,
                presence: 0.0,
                strength_db: 0.0,
                level_dbfs: f64::NEG_INFINITY,
            },
            signals: crate::audio::signals::SignalsResult {
                dc_offset: vec![],
                tone: vec![],
                pops: vec![],
            },
            roles,
        }
    }

    fn surround_analysis() -> AudioAnalysis {
        let roles = layout::channel_roles(Some("5.1"), 6);
        let mut a = stereo_analysis();
        a.channel_count = 6;
        a.channels.per_channel = roles
            .iter()
            .enumerate()
            .map(|(i, r)| channel(i, *r))
            .collect();
        a.channels.surround = Some(SurroundStats {
            center_active_ratio: 0.8,
            lfe_highband_ratio: Some(0.05),
            surround_minus_front_db: Some(-6.0),
        });
        a.roles = roles;
        a
    }

    fn picture(black: Vec<TimeRange>, frozen: Vec<TimeRange>) -> PictureAnalysis {
        PictureAnalysis {
            black,
            frozen,
            interlace: None,
            vfr_ratio: None,
            vfr_spread: None,
            levels: None,
            framing: None,
            motion: None,
            damage: Default::default(),
            last_frame: None,
        }
    }

    fn master() -> Preset {
        preset::load("festival-master").expect("bundled preset")
    }

    fn screener() -> Preset {
        preset::load("online-screener").expect("bundled preset")
    }

    fn of(findings: &[Finding], check: CheckId) -> Vec<&Finding> {
        findings.iter().filter(|f| f.check == check).collect()
    }

    fn severities(findings: &[Finding], check: CheckId) -> Vec<Severity> {
        of(findings, check).iter().map(|f| f.severity).collect()
    }

    fn run_audio(facts: &FileFacts, preset: &Preset, audio: &AudioAnalysis) -> Vec<Finding> {
        evaluate(facts, preset, Some(audio), None)
    }

    fn clip(start: Seconds, channel: usize, kind: ClipKind, samples: u32) -> ClipRegion {
        ClipRegion {
            range: TimeRange::new(start, start + 0.01),
            channel,
            kind,
            samples,
            level_dbfs: if kind == ClipKind::FullScale {
                0.0
            } else {
                -6.0
            },
        }
    }

    #[test]
    fn clean_master_has_no_findings() {
        let f = evaluate(
            &master_facts(),
            &master(),
            Some(&stereo_analysis()),
            Some(&picture(vec![], vec![])),
        );
        assert!(f.is_empty(), "{f:#?}");
    }

    #[test]
    fn clean_screener_has_no_warn_or_fail() {
        let mut a = stereo_analysis();
        a.loudness.integrated_lufs = Some(-16.0);
        let p = picture(vec![TimeRange::new(0.0, 1.5)], vec![]);
        let f = evaluate(&screener_facts(), &screener(), Some(&a), Some(&p));
        assert!(f.iter().all(|f| f.severity == Severity::Info), "{f:#?}");
        assert_eq!(severities(&f, CheckId::Loudness), vec![Severity::Info]);
        assert!(of(&f, CheckId::Loudness)[0].detail.contains("-16.0 LUFS"));
    }

    #[test]
    fn video_codec_rules() {
        let p = master();
        let a = stereo_analysis();
        let with = |codec: &str| {
            let mut f = master_facts();
            f.video = Some(video(codec, 24, 1));
            run_audio(&f, &p, &a)
        };
        assert!(of(&with("prores"), CheckId::VideoCodec).is_empty());
        assert!(of(&with("PRORES"), CheckId::VideoCodec).is_empty());
        assert_eq!(
            severities(&with("dnxhd"), CheckId::VideoCodec),
            vec![Severity::Info]
        );
        let h264 = with("h264");
        assert_eq!(severities(&h264, CheckId::VideoCodec), vec![Severity::Fail]);
        let fix = of(&h264, CheckId::VideoCodec)[0]
            .fix
            .clone()
            .unwrap_or_default();
        assert!(fix.contains("ProRes"), "{fix}");

        let mut open = p.clone();
        open.video.preferred_codecs.clear();
        open.video.accepted_codecs.clear();
        let mut f = master_facts();
        f.video = Some(video("mpeg4", 24, 1));
        assert!(of(&run_audio(&f, &open, &a), CheckId::VideoCodec).is_empty());

        let mut no_video = master_facts();
        no_video.video = None;
        let f = run_audio(&no_video, &open, &a);
        assert_eq!(severities(&f, CheckId::VideoCodec), vec![Severity::Fail]);
        assert!(of(&f, CheckId::FrameRate).is_empty());
    }

    #[test]
    fn frame_rate_rules() {
        let a = stereo_analysis();
        let with = |num, den, p: &Preset| {
            let mut f = master_facts();
            f.video = Some(video("prores", num, den));
            severities(&run_audio(&f, p, &a), CheckId::FrameRate)
        };
        assert!(with(24, 1, &master()).is_empty());
        assert!(with(25, 1, &master()).is_empty());
        assert_eq!(with(24000, 1001, &master()), vec![Severity::Warn]);
        assert!(with(30, 1, &master()).is_empty());
        assert_eq!(with(30000, 1001, &master()), vec![Severity::Warn]);
        assert_eq!(with(50, 1, &master()), vec![Severity::Fail]);
        assert!(with(30000, 1001, &screener()).is_empty());

        let mut f = master_facts();
        f.video = Some(video("prores", 50, 1));
        let out = run_audio(&f, &master(), &a);
        let fail = of(&out, CheckId::FrameRate)[0];
        assert!(fail.detail.contains("50 fps"), "{}", fail.detail);
        assert!(fail.detail.contains("24, 25 or 30"), "{}", fail.detail);
        assert!(fail.fix.as_deref().unwrap_or("").contains("Deliver page"));
    }

    #[test]
    fn resolution_rule() {
        let a = stereo_analysis();
        let mut f = master_facts();
        if let Some(v) = f.video.as_mut() {
            v.width = 1280;
            v.height = 720;
        }
        let out = run_audio(&f, &master(), &a);
        assert_eq!(severities(&out, CheckId::Resolution), vec![Severity::Fail]);
        assert!(of(&out, CheckId::Resolution)[0].detail.contains("1280x720"));
        assert!(
            of(
                &run_audio(&master_facts(), &master(), &a),
                CheckId::Resolution
            )
            .is_empty()
        );
    }

    #[test]
    fn interlaced_rule() {
        let a = stereo_analysis();
        let with = |order: Option<&str>, p: &Preset| {
            let mut f = master_facts();
            if let Some(v) = f.video.as_mut() {
                v.field_order = order.map(Into::into);
            }
            severities(&run_audio(&f, p, &a), CheckId::Interlaced)
        };
        assert_eq!(with(Some("tt"), &master()), vec![Severity::Fail]);
        let mut f = master_facts();
        if let Some(v) = f.video.as_mut() {
            v.field_order = Some("bb".into());
        }
        let out = run_audio(&f, &master(), &a);
        let detail = &of(&out, CheckId::Interlaced)[0].detail;
        assert!(detail.contains("bottom field first"), "{detail}");
        assert_eq!(with(Some("bb"), &master()), vec![Severity::Fail]);
        assert!(with(Some("progressive"), &master()).is_empty());
        assert!(with(Some("unknown"), &master()).is_empty());
        assert!(with(None, &master()).is_empty());
        let mut lax = master();
        lax.video.progressive_only = false;
        assert!(with(Some("tt"), &lax).is_empty());
    }

    #[test]
    fn audio_codec_rules() {
        let a = stereo_analysis();
        let mut f = master_facts();
        f.audio = vec![stream(0, "aac", Some("stereo"), 2)];
        let out = run_audio(&f, &master(), &a);
        assert_eq!(severities(&out, CheckId::AudioCodec), vec![Severity::Fail]);
        // in the name an export menu uses
        assert!(
            of(&out, CheckId::AudioCodec)[0]
                .detail
                .contains("Audio is AAC.")
        );
        assert!(
            of(&out, CheckId::AudioCodec)[0]
                .fix
                .as_deref()
                .unwrap_or("")
                .contains("Linear PCM")
        );
        assert!(
            of(
                &run_audio(&master_facts(), &master(), &a),
                CheckId::AudioCodec
            )
            .is_empty()
        );
        assert!(
            of(
                &run_audio(&screener_facts(), &screener(), &a),
                CheckId::AudioCodec
            )
            .is_empty()
        );

        let mut silent_film = master_facts();
        silent_film.audio.clear();
        let out = evaluate(&silent_film, &master(), None, None);
        assert_eq!(severities(&out, CheckId::AudioCodec), vec![Severity::Fail]);
        assert!(of(&out, CheckId::SampleRate).is_empty());
    }

    #[test]
    fn sample_rate_rule() {
        let a = stereo_analysis();
        let mut f = master_facts();
        f.audio[0].sample_rate = 44100;
        let out = run_audio(&f, &master(), &a);
        assert_eq!(severities(&out, CheckId::SampleRate), vec![Severity::Fail]);
        let s = of(&out, CheckId::SampleRate)[0];
        assert!(s.detail.contains("44.1 kHz"), "{}", s.detail);
        assert!(s.fix.as_deref().unwrap_or("").contains("48 kHz"));

        let mut f = screener_facts();
        f.audio[0].sample_rate = 44100;
        assert!(of(&run_audio(&f, &screener(), &a), CheckId::SampleRate).is_empty());
    }

    #[test]
    fn channel_layout_rules() {
        let stereo = stereo_analysis();
        let surround = surround_analysis();
        let with = |layout: Option<&str>, channels, p: &Preset, a: &AudioAnalysis| {
            let mut f = master_facts();
            f.audio = vec![stream(0, "pcm_s24le", layout, channels)];
            run_audio(&f, p, a)
        };
        assert!(
            of(
                &with(Some("stereo"), 2, &master(), &stereo),
                CheckId::ChannelLayout
            )
            .is_empty()
        );
        assert!(
            of(
                &with(Some("5.1(side)"), 6, &master(), &surround),
                CheckId::ChannelLayout
            )
            .is_empty()
        );

        let untagged = with(None, 2, &master(), &stereo);
        assert_eq!(
            severities(&untagged, CheckId::ChannelLayout),
            vec![Severity::Warn]
        );
        assert!(
            of(&untagged, CheckId::ChannelLayout)[0]
                .detail
                .contains("left, right")
        );

        assert_eq!(
            severities(
                &with(Some("quad"), 4, &master(), &stereo),
                CheckId::ChannelLayout
            ),
            vec![Severity::Fail]
        );
        assert_eq!(
            severities(
                &with(Some("5.1"), 6, &screener(), &surround),
                CheckId::ChannelLayout
            ),
            vec![Severity::Fail]
        );

        let six = with(None, 6, &master(), &surround);
        let mut sev = severities(&six, CheckId::ChannelLayout);
        sev.sort();
        assert_eq!(sev, vec![Severity::Info, Severity::Warn]);
        let info = of(&six, CheckId::ChannelLayout)
            .into_iter()
            .find(|f| f.severity == Severity::Info)
            .map(|f| f.detail.clone())
            .unwrap_or_default();
        assert!(
            info.contains("left, right, centre, LFE, left surround, right surround"),
            "{info}"
        );

        // the 6-channel note stands on its own when the preset takes any layout
        let mut any = master();
        any.audio.accepted_layouts.clear();
        assert_eq!(
            severities(&with(None, 6, &any, &surround), CheckId::ChannelLayout),
            vec![Severity::Info]
        );
        assert!(of(&with(None, 2, &any, &stereo), CheckId::ChannelLayout).is_empty());

        // untagged mono can't be any of stereo, 5.1 or 5.1(side)
        let mut mono = stereo_analysis();
        mono.roles = vec![ChannelRole::Mono];
        mono.channel_count = 1;
        let untagged_mono = with(None, 1, &master(), &mono);
        assert_eq!(
            severities(&untagged_mono, CheckId::ChannelLayout),
            vec![Severity::Fail]
        );
        assert!(
            of(&untagged_mono, CheckId::ChannelLayout)[0]
                .detail
                .contains("1 channel with no layout tag, assumed to be mono"),
        );
        // a layout name we can't count leaves only the tagging warning
        let mut odd = master();
        odd.audio.accepted_layouts.push("hexadecagonal".into());
        assert_eq!(
            severities(&with(None, 1, &odd, &mono), CheckId::ChannelLayout),
            vec![Severity::Warn]
        );
    }

    #[test]
    fn multiple_streams_checks_the_analysed_one() {
        let mut f = master_facts();
        f.audio.push(stream(1, "aac", Some("stereo"), 2));
        let mut a = stereo_analysis();
        a.audio_index = 1;
        let out = run_audio(&f, &master(), &a);
        assert_eq!(
            severities(&out, CheckId::MultipleAudioStreams),
            vec![Severity::Info]
        );
        let m = of(&out, CheckId::MultipleAudioStreams)[0];
        // counted from 1 for people, and nothing only the command line has
        assert!(m.detail.contains("track 2 of 2"), "{}", m.detail);
        assert!(!m.detail.contains("--") && !m.fix.as_deref().unwrap_or("").contains("--"));
        assert!(m.detail.contains("AAC"), "{}", m.detail);
        // the second stream is the aac one, so the codec rule follows it
        assert_eq!(severities(&out, CheckId::AudioCodec), vec![Severity::Fail]);

        let out = run_audio(&master_facts(), &master(), &stereo_analysis());
        assert!(of(&out, CheckId::MultipleAudioStreams).is_empty());
    }

    #[test]
    fn clipping_rules() {
        let with = |regions: Vec<ClipRegion>| {
            let mut a = stereo_analysis();
            a.clipping.clipped_samples = regions.iter().map(|r| u64::from(r.samples)).sum();
            a.clipping.regions = regions;
            run_audio(&master_facts(), &master(), &a)
        };
        assert!(of(&with(vec![]), CheckId::Clipping).is_empty());

        let one_small = with(vec![clip(10.0, 0, ClipKind::FullScale, 10)]);
        assert_eq!(
            severities(&one_small, CheckId::Clipping),
            vec![Severity::Warn]
        );

        let one_big = with(vec![clip(10.0, 0, ClipKind::FullScale, 150)]);
        assert_eq!(
            severities(&one_big, CheckId::Clipping),
            vec![Severity::Fail]
        );

        let three = with(vec![
            clip(10.0, 0, ClipKind::FullScale, 5),
            clip(20.0, 1, ClipKind::FullScale, 9),
            clip(30.0, 0, ClipKind::FullScale, 5),
        ]);
        let c = of(&three, CheckId::Clipping);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].severity, Severity::Fail);
        assert_eq!(c[0].ranges.len(), 3);
        assert!(c[0].detail.contains("3 clipped regions"), "{}", c[0].detail);
        // worst is the 9-sample region on the right at 20 s, 24 fps
        assert!(c[0].detail.contains("00:00:20:00"), "{}", c[0].detail);
        assert!(c[0].detail.contains("the right channel"), "{}", c[0].detail);
        assert!(
            c[0].detail.contains("19 clipped samples in all"),
            "{}",
            c[0].detail
        );
        assert!(
            c[0].detail.contains("with 9 clipped samples"),
            "{}",
            c[0].detail
        );

        // 90 full-scale samples plus flat tops: the flat tops don't push it
        // over the fail line
        let mixed = with(vec![
            clip(10.0, 0, ClipKind::FullScale, 90),
            clip(40.0, 1, ClipKind::FlatTop, 400),
            clip(50.0, 1, ClipKind::FlatTop, 300),
        ]);
        let c = of(&mixed, CheckId::Clipping);
        assert_eq!(c.len(), 2);
        assert!(c.iter().all(|f| f.severity == Severity::Warn));
        let flat = c
            .iter()
            .find(|f| f.title == "Clipped before the mix")
            .expect("flat top finding");
        assert!(flat.detail.contains("-6.0 dBFS"), "{}", flat.detail);
        assert_eq!(flat.ranges.len(), 2);
    }

    #[test]
    fn true_peak_rules() {
        let with = |tp: f64| {
            let mut a = stereo_analysis();
            a.loudness.true_peak_dbtp = tp;
            severities(
                &run_audio(&master_facts(), &master(), &a),
                CheckId::TruePeak,
            )
        };
        assert!(with(-1.0).is_empty());
        assert!(with(f64::NEG_INFINITY).is_empty());
        assert_eq!(with(-0.5), vec![Severity::Warn]);
        assert_eq!(with(0.0), vec![Severity::Warn]);
        assert_eq!(with(0.5), vec![Severity::Fail]);

        let mut no_limit = master();
        no_limit.audio.max_true_peak_dbtp = None;
        let mut a = stereo_analysis();
        a.loudness.true_peak_dbtp = 3.0;
        assert!(
            of(
                &run_audio(&master_facts(), &no_limit, &a),
                CheckId::TruePeak
            )
            .is_empty()
        );
    }

    #[test]
    fn loudness_rules() {
        let with = |lufs: Option<f64>, p: &Preset| {
            let mut a = stereo_analysis();
            a.loudness.integrated_lufs = lufs;
            run_audio(&master_facts(), p, &a)
        };
        let m = master();
        assert!(of(&with(Some(-23.0), &m), CheckId::Loudness).is_empty());
        assert!(of(&with(Some(-22.0), &m), CheckId::Loudness).is_empty());

        let loud = with(Some(-21.5), &m);
        assert_eq!(severities(&loud, CheckId::Loudness), vec![Severity::Warn]);
        let l = of(&loud, CheckId::Loudness)[0];
        assert!(l.detail.contains("-21.5 LUFS"), "{}", l.detail);
        assert!(l.detail.contains("-23.0 LUFS"), "{}", l.detail);
        assert!(l.detail.contains("down by 1.5 dB"), "{}", l.detail);

        assert_eq!(
            severities(&with(Some(-18.0), &m), CheckId::Loudness),
            vec![Severity::Fail]
        );
        let quiet = with(Some(-27.0), &m);
        assert_eq!(severities(&quiet, CheckId::Loudness), vec![Severity::Fail]);
        assert!(
            of(&quiet, CheckId::Loudness)[0]
                .detail
                .contains("up by 4.0 dB")
        );
        assert_eq!(
            severities(&with(None, &m), CheckId::Loudness),
            vec![Severity::Fail]
        );

        // no tolerance in the preset means ±1
        let mut loose = m.clone();
        loose.audio.tolerance_lu = None;
        assert_eq!(
            severities(&with(Some(-21.5), &loose), CheckId::Loudness),
            vec![Severity::Warn]
        );
        loose.audio.tolerance_lu = Some(2.0);
        assert!(of(&with(Some(-21.5), &loose), CheckId::Loudness).is_empty());

        assert_eq!(
            severities(&with(Some(-14.0), &screener()), CheckId::Loudness),
            vec![Severity::Info]
        );
        assert_eq!(
            severities(&with(None, &screener()), CheckId::Loudness),
            vec![Severity::Info]
        );
    }

    #[test]
    fn loudness_range_rule() {
        let with = |lra: Option<f64>| {
            let mut a = stereo_analysis();
            a.loudness.range_lu = lra;
            severities(
                &run_audio(&master_facts(), &master(), &a),
                CheckId::LoudnessRange,
            )
        };
        assert_eq!(with(Some(25.0)), vec![Severity::Info]);
        assert!(with(Some(20.0)).is_empty());
        assert!(with(None).is_empty());
    }

    #[test]
    fn silent_channel_rules() {
        let mut a = stereo_analysis();
        a.channels.silent_channels = vec![1];
        let out = run_audio(&master_facts(), &master(), &a);
        assert_eq!(
            severities(&out, CheckId::SilentChannel),
            vec![Severity::Fail]
        );
        assert_eq!(
            of(&out, CheckId::SilentChannel)[0].title,
            "Silent right channel"
        );

        let mut a = stereo_analysis();
        a.channels.silent_ranges = vec![
            SilentRange {
                channel: 0,
                range: TimeRange::new(10.0, 20.0),
                level_dbfs: -120.0,
                spread_db: 0.0,
            },
            SilentRange {
                channel: 1,
                range: TimeRange::new(15.0, 22.0),
                level_dbfs: -120.0,
                spread_db: 0.0,
            },
            SilentRange {
                channel: 0,
                range: TimeRange::new(100.0, 110.0),
                level_dbfs: -120.0,
                spread_db: 0.0,
            },
        ];
        let out = run_audio(&master_facts(), &master(), &a);
        let s = of(&out, CheckId::SilentChannel);
        assert_eq!(s.len(), 2);
        assert!(s.iter().all(|f| f.severity == Severity::Warn));
        let left = s
            .iter()
            .find(|f| f.title == "Left channel drops out")
            .expect("left finding");
        assert_eq!(left.ranges.len(), 2);
        assert!(
            left.detail.contains("00:00:10:00–00:00:20:00"),
            "{}",
            left.detail
        );

        assert!(
            of(
                &run_audio(&master_facts(), &master(), &stereo_analysis()),
                CheckId::SilentChannel
            )
            .is_empty()
        );
    }

    #[test]
    fn unnamed_channels_get_numbers() {
        let mut a = stereo_analysis();
        a.roles = vec![ChannelRole::Other; 4];
        a.channels.silent_channels = vec![2];
        let mut f = master_facts();
        f.audio = vec![stream(0, "pcm_s24le", None, 4)];
        let out = run_audio(&f, &master(), &a);
        let s = of(&out, CheckId::SilentChannel)[0];
        assert_eq!(s.title, "Silent channel 3");
        assert!(s.detail.starts_with("Channel 3 is silent"), "{}", s.detail);
    }

    #[test]
    fn correlation_rules() {
        let with = |kind: StereoKind, loss: f64| {
            let mut a = stereo_analysis();
            if let Some(s) = a.channels.stereo.as_mut() {
                s.kind = kind;
                s.mono_sum_loss_db = loss;
            }
            run_audio(&master_facts(), &master(), &a)
        };
        let inverted = with(StereoKind::PhaseInverted, -45.0);
        assert_eq!(
            severities(&inverted, CheckId::ChannelCorrelation),
            vec![Severity::Fail]
        );
        assert!(
            of(&inverted, CheckId::ChannelCorrelation)[0]
                .detail
                .contains("45.0 dB")
        );
        // the analyser clamps total cancellation at −60, which isn't a reading
        let total = with(StereoKind::PhaseInverted, -60.0);
        let detail = &of(&total, CheckId::ChannelCorrelation)[0].detail;
        assert!(detail.contains("cancels out almost completely"), "{detail}");
        assert!(!detail.contains("60.0 dB"), "{detail}");
        assert_eq!(
            severities(
                &with(StereoKind::DualMono, 0.0),
                CheckId::ChannelCorrelation
            ),
            vec![Severity::Info]
        );
        assert_eq!(
            severities(&with(StereoKind::Stereo, -8.0), CheckId::ChannelCorrelation),
            vec![Severity::Warn]
        );
        assert_eq!(
            severities(&with(StereoKind::Stereo, -6.0), CheckId::ChannelCorrelation),
            vec![Severity::Warn]
        );
        assert!(of(&with(StereoKind::Stereo, -3.0), CheckId::ChannelCorrelation).is_empty());
    }

    #[test]
    fn balance_rules() {
        let with = |b: f64| {
            let mut a = stereo_analysis();
            if let Some(s) = a.channels.stereo.as_mut() {
                s.balance_db = b;
            }
            run_audio(&master_facts(), &master(), &a)
        };
        let left = with(4.0);
        assert_eq!(
            severities(&left, CheckId::ChannelBalance),
            vec![Severity::Warn]
        );
        assert!(
            of(&left, CheckId::ChannelBalance)[0]
                .detail
                .contains("left channel is 4.0 dB louder than the right")
        );
        let right = with(-7.0);
        assert_eq!(
            severities(&right, CheckId::ChannelBalance),
            vec![Severity::Fail]
        );
        assert_eq!(
            of(&right, CheckId::ChannelBalance)[0].title,
            "Mix leans right"
        );
        assert!(of(&with(2.0), CheckId::ChannelBalance).is_empty());
        assert!(of(&with(-3.0), CheckId::ChannelBalance).is_empty());
        // a dead right channel reads ~94 dB quieter against the analyser's
        // floor; the silent channel rule reports that, not this one
        let mut dead_right = stereo_analysis();
        dead_right.channels.silent_channels = vec![1];
        if let Some(s) = dead_right.channels.stereo.as_mut() {
            s.balance_db = 94.0;
        }
        let out = run_audio(&master_facts(), &master(), &dead_right);
        assert!(of(&out, CheckId::ChannelBalance).is_empty());
        assert_eq!(
            severities(&out, CheckId::SilentChannel),
            vec![Severity::Fail]
        );
    }

    fn stretch(channel: usize, from: f64, to: f64, quiet: f64, spread: f64) -> OneSidedRange {
        OneSidedRange {
            channel,
            range: TimeRange::new(from, to),
            loud_dbfs: -25.0,
            quiet_dbfs: quiet,
            quiet_spread_db: spread,
        }
    }

    #[test]
    fn one_sided_rules() {
        let with = |stretches: Vec<OneSidedRange>, balance: f64| {
            let mut a = stereo_analysis();
            a.channels.one_sided = stretches;
            if let Some(s) = a.channels.stereo.as_mut() {
                s.balance_db = balance;
            }
            a
        };
        let tone = stretch(1, 60.0, 80.0, -55.0, 1.0);
        let music = stretch(0, 120.0, 130.0, -30.0, 18.0);
        assert!(room_tone(&tone) && !room_tone(&music));
        // real room tone moved up to 2.5 dB over 15 s, a quiet score more
        assert!(room_tone(&stretch(1, 0.0, 10.0, -50.0, 2.4)));
        assert!(!room_tone(&stretch(1, 0.0, 10.0, -50.0, 4.0)));

        let a = with(vec![tone.clone()], 0.5);
        let out = run_audio(&master_facts(), &master(), &a);
        let f = of(&out, CheckId::OneSided);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].severity, Severity::Warn);
        assert_eq!(f[0].title, "Sound on one side in places");
        assert!(
            f[0].detail.contains("(right 30 dB quieter)"),
            "{}",
            f[0].detail
        );
        assert_eq!(f[0].ranges.len(), 1);

        let out = run_audio(&master_facts(), &master(), &with(vec![music.clone()], 0.5));
        let f = of(&out, CheckId::OneSided);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].title, "One side much quieter in places");
        assert!(
            f[0].detail.contains("(left 5 dB quieter)"),
            "{}",
            f[0].detail
        );

        let both = run_audio(
            &master_facts(),
            &master(),
            &with(vec![tone.clone(), music], 0.5),
        );
        assert_eq!(
            severities(&both, CheckId::OneSided),
            vec![Severity::Warn, Severity::Warn]
        );

        // scenes on one side drag the whole-film balance with them: the lean
        // is reported, but evening out the whole film would be wrong
        let scenes = with(vec![tone.clone()], 4.0);
        let out = run_audio(&master_facts(), &master(), &scenes);
        let lean = of(&out, CheckId::ChannelBalance);
        assert!(
            lean[0].detail.contains("Some of that comes from"),
            "{}",
            lean[0].detail
        );
        assert!(!lean_is_even(&scenes));

        // most of the film quiet on the right is the mix leaning, said once
        let whole = with(
            vec![
                stretch(1, 0.0, 200.0, -40.0, 12.0),
                stretch(1, 210.0, 420.0, -40.0, 12.0),
            ],
            12.0,
        );
        let out = run_audio(&master_facts(), &master(), &whole);
        assert!(of(&out, CheckId::OneSided).is_empty());
        assert_eq!(
            severities(&out, CheckId::ChannelBalance),
            vec![Severity::Fail]
        );
        assert!(lean_is_even(&whole));

        // room tone too faint to count as sound joins the room-tone stretches
        // rather than reading as the side dropping out; digital zero doesn't
        let mut faint = with(vec![tone.clone()], 0.5);
        faint.channels.silent_ranges = vec![
            SilentRange {
                channel: 1,
                range: TimeRange::new(200.0, 215.0),
                level_dbfs: -68.0,
                spread_db: 1.2,
            },
            SilentRange {
                channel: 0,
                range: TimeRange::new(300.0, 310.0),
                level_dbfs: -120.0,
                spread_db: 0.0,
            },
        ];
        let out = run_audio(&master_facts(), &master(), &faint);
        let f = of(&out, CheckId::OneSided);
        assert_eq!(f.len(), 1, "{f:?}");
        assert!(f[0].detail.starts_with("In 2 stretches"), "{}", f[0].detail);
        assert!(
            f[0].detail.contains("(right only faint room tone)"),
            "{}",
            f[0].detail
        );
        let drops = of(&out, CheckId::SilentChannel);
        assert_eq!(drops.len(), 1, "{drops:?}");
        assert_eq!(drops[0].title, "Left channel drops out");
        let centre = centre_ranges(&faint);
        assert_eq!(centre.len(), 2);
        assert_eq!((centre[0].start, centre[1].start), (60.0, 200.0));

        // a right channel dropping out mid-film skews the balance too
        let mut dropout = with(vec![], 5.0);
        dropout.channels.silent_ranges = vec![SilentRange {
            channel: 1,
            range: TimeRange::new(100.0, 200.0),
            level_dbfs: -120.0,
            spread_db: 0.0,
        }];
        assert!(!lean_is_even(&dropout));
        assert!(lean_is_even(&with(vec![], 5.0)));
    }

    #[test]
    fn surround_rules() {
        let f = facts(
            Some(video("prores", 24, 1)),
            vec![stream(0, "pcm_s24le", Some("5.1"), 6)],
        );
        let with = |edit: fn(&mut AudioAnalysis)| {
            let mut a = surround_analysis();
            edit(&mut a);
            severities(&run_audio(&f, &master(), &a), CheckId::Surround)
        };
        assert!(with(|_| {}).is_empty());
        assert_eq!(
            with(|a| {
                if let Some(s) = a.channels.surround.as_mut() {
                    s.center_active_ratio = 0.05;
                }
            }),
            vec![Severity::Warn]
        );
        // a quiet centre with quiet fronts is a sparse film, not a routing bug
        assert!(
            with(|a| {
                if let Some(s) = a.channels.surround.as_mut() {
                    s.center_active_ratio = 0.05;
                }
                for c in &mut a.channels.per_channel {
                    c.active_ratio = 0.1;
                }
            })
            .is_empty()
        );
        assert_eq!(
            with(|a| {
                if let Some(s) = a.channels.surround.as_mut() {
                    s.lfe_highband_ratio = Some(0.5);
                }
            }),
            vec![Severity::Warn]
        );
        assert_eq!(
            with(|a| {
                if let Some(s) = a.channels.surround.as_mut() {
                    s.surround_minus_front_db = Some(4.0);
                }
            }),
            vec![Severity::Warn]
        );
        // a dead left channel drags the front average to the silence floor
        assert!(
            with(|a| {
                if let Some(s) = a.channels.surround.as_mut() {
                    s.surround_minus_front_db = Some(47.0);
                }
                a.channels.silent_channels = vec![0];
            })
            .is_empty()
        );
    }

    fn event(start: Seconds, end: Seconds, kind: DropoutKind, depth_db: f64) -> Dropout {
        Dropout {
            range: TimeRange::new(start, end),
            kind,
            depth_db,
            reference_db: -20.0,
        }
    }

    #[test]
    fn dropout_rules() {
        let mut a = stereo_analysis();
        a.dropouts.events = vec![
            // head and tail are the film starting and ending
            event(0.0, 0.5, DropoutKind::DigitalSilence, 0.0),
            event(0.9, 1.2, DropoutKind::LevelDrop, 45.0),
            event(599.5, 600.0, DropoutKind::DigitalSilence, f64::INFINITY),
            event(100.0, 100.1, DropoutKind::DigitalSilence, f64::INFINITY),
            event(150.0, 150.02, DropoutKind::DigitalSilence, f64::INFINITY),
            event(200.0, 203.0, DropoutKind::DigitalSilence, f64::INFINITY),
            event(300.0, 300.05, DropoutKind::LevelDrop, 50.0),
            event(400.0, 400.3, DropoutKind::DigitalSilence, f64::INFINITY),
        ];
        let out = run_audio(&master_facts(), &master(), &a);
        let d = of(&out, CheckId::Dropouts);
        assert_eq!(d.len(), 3, "{d:#?}");

        let gaps = d
            .iter()
            .find(|f| f.title == "Possible gap in the audio")
            .expect("gap finding");
        assert_eq!(gaps.severity, Severity::Warn);
        assert_eq!(gaps.ranges.len(), 3);
        assert!(gaps.detail.contains("3 holes"), "{}", gaps.detail);
        assert!(
            gaps.detail.contains("300 ms at 00:06:40:00"),
            "{}",
            gaps.detail
        );

        let long = d
            .iter()
            .find(|f| f.title == "Long digital silence")
            .expect("long silence finding");
        assert_eq!(long.severity, Severity::Info);
        assert_eq!(long.ranges, vec![TimeRange::new(200.0, 203.0)]);

        let drops = d
            .iter()
            .find(|f| f.title == "Audio drops out")
            .expect("level drop finding");
        assert_eq!(drops.severity, Severity::Warn);
        assert_eq!(drops.ranges.len(), 1);
        assert!(drops.detail.contains("50 dB"), "{}", drops.detail);

        let mut edges_only = stereo_analysis();
        edges_only.dropouts.events = vec![
            event(0.0, 0.5, DropoutKind::DigitalSilence, 0.0),
            event(599.5, 600.0, DropoutKind::DigitalSilence, f64::INFINITY),
        ];
        assert!(
            of(
                &run_audio(&master_facts(), &master(), &edges_only),
                CheckId::Dropouts
            )
            .is_empty()
        );
    }

    #[test]
    fn single_dropouts_read_naturally() {
        let mut a = stereo_analysis();
        a.dropouts.events = vec![
            event(100.0, 100.1, DropoutKind::DigitalSilence, f64::INFINITY),
            event(200.0, 203.0, DropoutKind::DigitalSilence, f64::INFINITY),
            event(300.0, 300.05, DropoutKind::LevelDrop, 50.0),
        ];
        let out = run_audio(&master_facts(), &master(), &a);
        let detail = |title: &str| {
            of(&out, CheckId::Dropouts)
                .into_iter()
                .find(|f| f.title == title)
                .map(|f| f.detail.clone())
                .unwrap_or_default()
        };
        assert_eq!(
            detail("Possible gap in the audio"),
            "100 ms of digital silence mid-film, at 00:01:40:00."
        );
        assert_eq!(
            detail("Long digital silence"),
            "3.0 s of digital silence at 00:03:20:00. Check it's intentional."
        );
        assert_eq!(
            detail("Audio drops out"),
            "At 00:05:00:00 the level falls by 50 dB for 50 ms and comes straight back."
        );
    }

    #[test]
    fn drop_to_zero_is_not_given_a_depth() {
        // a 15 ms run of exact zeros is a LevelDrop measured against the
        // analyser's -200 dB stand-in for zero
        let mut a = stereo_analysis();
        a.dropouts.events = vec![
            event(100.0, 100.015, DropoutKind::LevelDrop, 177.0),
            event(300.0, 300.05, DropoutKind::LevelDrop, 50.0),
        ];
        let out = run_audio(&master_facts(), &master(), &a);
        let d = of(&out, CheckId::Dropouts);
        assert_eq!(d.len(), 1);
        assert!(d[0].detail.contains("2 sudden drops"), "{}", d[0].detail);
        assert!(
            d[0].detail
                .contains("The deepest falls to silence at 00:01:40:00"),
            "{}",
            d[0].detail
        );
        assert!(!d[0].detail.contains("177"), "{}", d[0].detail);
    }

    #[test]
    fn quiet_because_of_a_silent_channel_says_so() {
        let mut a = stereo_analysis();
        a.loudness.integrated_lufs = Some(-26.0);
        let out = run_audio(&master_facts(), &master(), &a);
        let l = &of(&out, CheckId::Loudness)[0].detail;
        assert!(!l.contains("silent channel"), "{l}");

        a.channels.silent_channels = vec![1];
        let out = run_audio(&master_facts(), &master(), &a);
        let l = &of(&out, CheckId::Loudness)[0].detail;
        assert!(l.contains("up by 3.0 dB"), "{l}");
        assert!(l.contains("A silent channel is part of why"), "{l}");
    }

    #[test]
    fn head_and_tail_black_is_info_only() {
        let p = picture(
            vec![
                TimeRange::new(0.0, 1.5),
                TimeRange::new(1.5, 3.0),
                TimeRange::new(597.0, 600.0),
            ],
            vec![],
        );
        let out = evaluate(
            &master_facts(),
            &master(),
            Some(&stereo_analysis()),
            Some(&p),
        );
        assert_eq!(severities(&out, CheckId::BlackFrames), vec![Severity::Info]);
        let b = of(&out, CheckId::BlackFrames)[0];
        assert_eq!(b.ranges.len(), 3);
        assert!(b.detail.contains("1.5 s at the head"), "{}", b.detail);
        assert!(b.detail.contains("3.0 s at the tail"), "{}", b.detail);
    }

    #[test]
    fn black_with_sound_is_a_fade_and_black_with_silence_is_a_gap() {
        let p = picture(
            vec![
                TimeRange::new(0.0, 1.0),
                TimeRange::new(300.0, 301.0),
                TimeRange::new(400.0, 400.5),
            ],
            vec![],
        );
        let mut a = stereo_analysis();
        a.dropouts.events = vec![Dropout {
            range: TimeRange::new(400.1, 400.3),
            kind: DropoutKind::DigitalSilence,
            depth_db: f64::INFINITY,
            reference_db: -20.0,
        }];
        let out = evaluate(&master_facts(), &master(), Some(&a), Some(&p));
        let black = of(&out, CheckId::BlackFrames);
        let gap = black
            .iter()
            .find(|f| f.severity == Severity::Warn)
            .expect("gap");
        assert_eq!(gap.title, "Gap in the timeline");
        assert_eq!(gap.ranges, vec![TimeRange::new(400.0, 400.5)]);
        let fade = black
            .iter()
            .find(|f| f.title == "Black mid-film")
            .expect("fade");
        assert_eq!(fade.severity, Severity::Info);
        assert_eq!(fade.ranges, vec![TimeRange::new(300.0, 301.0)]);
        assert!(
            fade.detail.contains("00:05:00:00–00:05:01:00"),
            "{}",
            fade.detail
        );
        // without any sound analysed, black is never called a gap
        let out = evaluate(&master_facts(), &master(), None, Some(&p));
        assert!(
            severities(&out, CheckId::BlackFrames)
                .iter()
                .all(|s| *s == Severity::Info)
        );
    }

    #[test]
    fn frozen_frames_rules() {
        let p = picture(
            vec![],
            vec![
                TimeRange::new(0.0, 3.0),
                TimeRange::new(120.0, 125.0),
                TimeRange::new(596.0, 600.0),
            ],
        );
        let out = evaluate(
            &master_facts(),
            &master(),
            Some(&stereo_analysis()),
            Some(&p),
        );
        assert_eq!(
            severities(&out, CheckId::FrozenFrames),
            vec![Severity::Info]
        );
        assert_eq!(
            of(&out, CheckId::FrozenFrames)[0].ranges,
            vec![TimeRange::new(120.0, 125.0)]
        );
        assert!(
            of(&out, CheckId::FrozenFrames)[0]
                .detail
                .contains("longest 5.0 s")
        );

        // a freeze that is really black is left to the black rule
        let both = picture(
            vec![TimeRange::new(119.0, 126.0)],
            vec![TimeRange::new(120.0, 125.0)],
        );
        let out = evaluate(
            &master_facts(),
            &master(),
            Some(&stereo_analysis()),
            Some(&both),
        );
        assert!(of(&out, CheckId::FrozenFrames).is_empty());

        let edges = picture(vec![], vec![TimeRange::new(0.0, 3.0)]);
        let out = evaluate(
            &master_facts(),
            &master(),
            Some(&stereo_analysis()),
            Some(&edges),
        );
        assert!(of(&out, CheckId::FrozenFrames).is_empty());
    }

    #[test]
    fn timecodes_follow_the_video_rate() {
        let mut a = stereo_analysis();
        a.clipping.regions = vec![clip(1.52, 0, ClipKind::FullScale, 4)];
        let mut f = master_facts();
        f.video = Some(video("prores", 25, 1));
        let out = run_audio(&f, &master(), &a);
        assert!(
            of(&out, CheckId::Clipping)[0]
                .detail
                .contains("00:00:01:13")
        );

        f.video = None;
        let out = run_audio(&f, &master(), &a);
        assert!(
            of(&out, CheckId::Clipping)[0]
                .detail
                .contains("00:00:01.520")
        );
    }

    #[test]
    fn sorted_by_severity_then_start_then_title() {
        let mut f = master_facts();
        f.audio = vec![stream(0, "aac", Some("stereo"), 2)];
        let mut a = stereo_analysis();
        a.loudness.integrated_lufs = Some(-15.0);
        a.loudness.range_lu = Some(25.0);
        a.clipping.regions = vec![clip(50.0, 0, ClipKind::FullScale, 200)];
        a.channels.silent_ranges = vec![SilentRange {
            channel: 1,
            range: TimeRange::new(400.0, 410.0),
            level_dbfs: -120.0,
            spread_db: 0.0,
        }];
        let p = picture(
            vec![TimeRange::new(0.0, 1.0), TimeRange::new(300.0, 301.0)],
            vec![TimeRange::new(100.0, 104.0)],
        );
        let out = evaluate(&f, &master(), Some(&a), Some(&p));
        let order: Vec<(Severity, &str)> =
            out.iter().map(|f| (f.severity, f.title.as_str())).collect();
        assert_eq!(
            order,
            vec![
                (Severity::Fail, "Audio codec not accepted"),
                (Severity::Fail, "Mix is too loud"),
                (Severity::Fail, "Audio clipping"),
                (Severity::Warn, "Right channel drops out"),
                (Severity::Info, "Wide loudness range"),
                (Severity::Info, "Black at head or tail"),
                (Severity::Info, "Picture holds still"),
                (Severity::Info, "Black mid-film"),
            ]
        );
    }
    // the checks added for bitrate, colour, levels, interlace and timing

    fn checks(findings: &[Finding], check: CheckId) -> Vec<&Finding> {
        findings.iter().filter(|f| f.check == check).collect()
    }

    fn run_video(v: VideoFacts, preset: &Preset) -> Vec<Finding> {
        evaluate(
            &facts(Some(v), vec![stream(0, "pcm_s24le", Some("stereo"), 2)]),
            preset,
            None,
            None,
        )
    }

    #[test]
    fn low_h264_bitrate_warns_and_a_healthy_one_doesnt() {
        let mut v = video("h264", 25, 1);
        v.bit_rate = Some(3_000_000);
        let f = run_video(v.clone(), &screener());
        let b = checks(&f, CheckId::Bitrate);
        assert_eq!(b.len(), 1, "{f:#?}");
        assert_eq!(b[0].severity, Severity::Warn);
        assert!(
            b[0].detail.contains("3.0 Mb/s") && b[0].detail.contains("at least 5 Mb/s"),
            "{}",
            b[0].detail
        );
        v.bit_rate = Some(12_000_000);
        assert!(checks(&run_video(v, &screener()), CheckId::Bitrate).is_empty());
    }

    #[test]
    fn hevc_gets_more_slack_than_h264() {
        let mut v = video("hevc", 25, 1);
        v.bit_rate = Some(3_000_000);
        assert!(checks(&run_video(v, &screener()), CheckId::Bitrate).is_empty());
    }

    #[test]
    fn bitrate_falls_back_to_the_container_minus_audio() {
        let mut v = video("h264", 25, 1);
        v.bit_rate = None;
        let mut file = facts(Some(v), vec![stream(0, "aac", Some("stereo"), 2)]);
        file.bit_rate = Some(3_320_000);
        file.audio[0].bit_rate = Some(320_000);
        let f = evaluate(&file, &screener(), None, None);
        let b = checks(&f, CheckId::Bitrate);
        assert_eq!(b.len(), 1, "{f:#?}");
        assert!(b[0].detail.contains("3.0 Mb/s"), "{}", b[0].detail);
    }

    #[test]
    fn prores_proxy_is_flagged_and_hq_is_not() {
        let mut v = video("prores", 25, 1);
        v.profile = Some("Proxy".into());
        assert_eq!(
            checks(&run_video(v.clone(), &master()), CheckId::Bitrate).len(),
            1
        );
        v.profile = Some("HQ".into());
        assert!(checks(&run_video(v, &master()), CheckId::Bitrate).is_empty());
    }

    #[test]
    fn squeezed_aac_warns() {
        let mut a = stream(0, "aac", Some("stereo"), 2);
        a.bit_rate = Some(96_000);
        let f = evaluate(
            &facts(Some(video("h264", 25, 1)), vec![a]),
            &screener(),
            None,
            None,
        );
        assert_eq!(checks(&f, CheckId::AudioBitrate).len(), 1, "{f:#?}");
        // its own check, so the guide is about the sound, not the picture
        assert!(checks(&f, CheckId::Bitrate).is_empty(), "{f:#?}");
    }

    #[test]
    fn aac_advice_clears_the_floor_for_five_one() {
        let mut a = stream(0, "aac", Some("5.1"), 6);
        a.bit_rate = Some(256_000);
        let f = evaluate(
            &facts(Some(video("h264", 25, 1)), vec![a]),
            &screener(),
            None,
            None,
        );
        let b = checks(&f, CheckId::AudioBitrate);
        let fix = b[0].fix.clone().unwrap_or_default();
        assert!(fix.contains("384 kb/s"), "{fix}");
    }

    #[test]
    fn hdr_fails_an_sdr_delivery() {
        let mut v = video("prores", 25, 1);
        v.color_transfer = Some("smpte2084".into());
        v.color_primaries = Some("bt2020".into());
        let f = run_video(v, &master());
        let h = checks(&f, CheckId::Hdr);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].severity, Severity::Fail);
        assert!(h[0].detail.contains("PQ"));
        // the Rec.2020 note would be noise next to the HDR failure
        assert!(checks(&f, CheckId::ColorTags).is_empty(), "{f:#?}");
    }

    #[test]
    fn untagged_colour_warns_a_master_and_informs_a_screener() {
        let mut v = video("prores", 25, 1);
        v.color_primaries = None;
        v.color_transfer = None;
        v.color_space = None;
        let f = run_video(v.clone(), &master());
        assert_eq!(checks(&f, CheckId::ColorTags)[0].severity, Severity::Warn);
        v.codec = "h264".into();
        let f = run_video(v, &screener());
        assert_eq!(checks(&f, CheckId::ColorTags)[0].severity, Severity::Info);
    }

    #[test]
    fn partly_tagged_colour_names_the_gaps() {
        let mut v = video("prores", 25, 1);
        v.color_transfer = None;
        v.color_space = None;
        let f = run_video(v, &master());
        let c = checks(&f, CheckId::ColorTags);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].severity, Severity::Info);
        assert_eq!(c[0].detail, "The transfer and matrix are untagged.");
    }

    #[test]
    fn sd_matrix_on_hd_and_wide_gamut_sdr_warn() {
        let mut v = video("prores", 25, 1);
        v.color_space = Some("smpte170m".into());
        let f = run_video(v, &master());
        let c = checks(&f, CheckId::ColorTags);
        assert_eq!(c.len(), 1);
        assert!(c[0].detail.contains("smpte170m"), "{}", c[0].detail);

        let mut v = video("prores", 25, 1);
        v.color_primaries = Some("bt2020".into());
        let f = run_video(v, &master());
        assert!(
            checks(&f, CheckId::ColorTags)
                .iter()
                .any(|c| c.title.contains("Wide-gamut"))
        );
    }

    #[test]
    fn full_range_label_warns() {
        let mut v = video("h264", 25, 1);
        v.color_range = Some("pc".into());
        let f = run_video(v, &screener());
        assert_eq!(checks(&f, CheckId::VideoRange).len(), 1);
        let mut v = video("mjpeg", 25, 1);
        v.color_range = None;
        v.pix_fmt = Some("yuvj420p".into());
        assert_eq!(
            checks(&run_video(v, &screener()), CheckId::VideoRange).len(),
            1
        );
    }

    #[test]
    fn non_square_pixels_warn() {
        let mut v = video("prores", 25, 1);
        v.width = 1440;
        v.sample_aspect_ratio = Some("4:3".into());
        let f = run_video(v, &master());
        let p = checks(&f, CheckId::PixelAspect);
        assert_eq!(p.len(), 1);
        assert!(
            p[0].detail.contains("1440×1080") && p[0].detail.contains("16:9"),
            "{}",
            p[0].detail
        );
        let mut v = video("prores", 25, 1);
        v.sample_aspect_ratio = Some("0:1".into());
        assert!(checks(&run_video(v, &master()), CheckId::PixelAspect).is_empty());
    }

    #[test]
    fn sound_shorter_than_picture_warns() {
        let file = facts(
            Some(video("prores", 25, 1)),
            vec![stream(0, "pcm_s24le", Some("stereo"), 2)],
        );
        let mut a = stereo_analysis();
        a.duration = DURATION - 3.2;
        let f = evaluate(&file, &master(), Some(&a), None);
        let l = checks(&f, CheckId::AudioVideoLength);
        assert_eq!(l.len(), 1, "{f:#?}");
        assert!(l[0].detail.contains("3.2 s shorter"), "{}", l[0].detail);
        a.duration = DURATION - 0.02;
        let f = evaluate(&file, &master(), Some(&a), None);
        assert!(checks(&f, CheckId::AudioVideoLength).is_empty());
    }

    fn levels_stats(
        below: f64,
        above: f64,
        darkest: u8,
        brightest: u8,
    ) -> crate::levels::LevelsStats {
        crate::levels::LevelsStats {
            frames: 200,
            picture_frames: 180,
            below_ratio: below,
            above_ratio: above,
            out_of_range: if below > 0.0 || above > 0.0 {
                vec![TimeRange::new(10.0, 12.5), TimeRange::new(40.0, 41.0)]
            } else {
                vec![]
            },
            // the dark shot and the bright one are different stretches
            below_ranges: if below > 0.0 {
                vec![TimeRange::new(40.0, 41.0)]
            } else {
                vec![]
            },
            above_ranges: if above > 0.0 {
                vec![TimeRange::new(10.0, 12.5)]
            } else {
                vec![]
            },
            darkest,
            brightest,
        }
    }

    #[test]
    fn a_finding_about_one_side_lists_only_that_sides_shots() {
        let file = facts(Some(video("prores", 25, 1)), vec![]);
        let p = with_levels(levels_stats(0.02, 0.08, 16, 235));
        let out = evaluate(&file, &master(), None, Some(&p));
        let f = checks(&out, CheckId::VideoLevels);
        assert_eq!(f.len(), 1, "{f:?}");
        assert!(f[0].detail.contains("above video white"), "{}", f[0].detail);
        assert_eq!(f[0].ranges, vec![TimeRange::new(10.0, 12.5)]);
    }

    fn with_levels(l: crate::levels::LevelsStats) -> PictureAnalysis {
        let mut p = picture(vec![], vec![]);
        p.levels = Some(l);
        p
    }

    #[test]
    fn full_range_content_behind_a_video_label_warns() {
        let file = facts(Some(video("prores", 25, 1)), vec![]);
        let p = with_levels(levels_stats(0.6, 0.5, 0, 255));
        let f = evaluate(&file, &master(), None, Some(&p));
        let l = checks(&f, CheckId::VideoLevels);
        assert_eq!(l.len(), 1);
        assert!(l[0].title.contains("full range"));
        // a file that says full range is meant to use it
        let mut v = video("prores", 25, 1);
        v.color_range = Some("pc".into());
        let f = evaluate(&facts(Some(v), vec![]), &master(), None, Some(&p));
        assert!(checks(&f, CheckId::VideoLevels).is_empty());
    }

    #[test]
    fn washed_out_levels_warn() {
        let file = facts(Some(video("prores", 25, 1)), vec![]);
        let p = with_levels(levels_stats(0.0, 0.0, 30, 219));
        let f = evaluate(&file, &master(), None, Some(&p));
        let l = checks(&f, CheckId::VideoLevels);
        assert_eq!(l.len(), 1);
        assert!(
            l[0].detail.contains("30") && l[0].detail.contains("219"),
            "{}",
            l[0].detail
        );
        let p = with_levels(levels_stats(0.0, 0.0, 16, 235));
        let f = evaluate(&file, &master(), None, Some(&p));
        assert!(checks(&f, CheckId::VideoLevels).is_empty());
    }

    #[test]
    fn a_few_hot_shots_are_info_and_many_warn() {
        let file = facts(Some(video("prores", 25, 1)), vec![]);
        let f = evaluate(
            &file,
            &master(),
            None,
            Some(&with_levels(levels_stats(0.0, 0.08, 16, 250))),
        );
        let l = checks(&f, CheckId::VideoLevels);
        assert_eq!(l[0].severity, Severity::Info);
        assert!(l[0].detail.contains("above video white"), "{}", l[0].detail);
        assert_eq!(l[0].ranges.len(), 1);
        let f = evaluate(
            &file,
            &master(),
            None,
            Some(&with_levels(levels_stats(0.0, 0.3, 16, 250))),
        );
        assert_eq!(checks(&f, CheckId::VideoLevels)[0].severity, Severity::Warn);
    }

    #[test]
    fn too_few_samples_say_nothing_about_levels() {
        let file = facts(Some(video("prores", 25, 1)), vec![]);
        let mut l = levels_stats(0.6, 0.6, 0, 255);
        l.picture_frames = 4;
        let f = evaluate(&file, &master(), None, Some(&with_levels(l)));
        assert!(checks(&f, CheckId::VideoLevels).is_empty());
    }

    #[test]
    fn hidden_interlacing_warns_only_when_labelled_progressive() {
        let file = facts(Some(video("prores", 25, 1)), vec![]);
        let mut p = picture(vec![], vec![]);
        p.interlace = Some(crate::picture::FieldStats {
            tff: 900,
            bff: 0,
            progressive: 100,
            undetermined: 50,
        });
        let f = evaluate(&file, &master(), None, Some(&p));
        let c = checks(&f, CheckId::Combing);
        assert_eq!(c.len(), 1);
        assert!(c[0].detail.contains("90%"), "{}", c[0].detail);
        p.interlace = Some(crate::picture::FieldStats {
            tff: 10,
            bff: 0,
            progressive: 2000,
            undetermined: 50,
        });
        assert!(
            checks(
                &evaluate(&file, &master(), None, Some(&p)),
                CheckId::Combing
            )
            .is_empty()
        );
        let mut v = video("prores", 25, 1);
        v.field_order = Some("tt".into());
        p.interlace = Some(crate::picture::FieldStats {
            tff: 900,
            bff: 0,
            progressive: 100,
            undetermined: 50,
        });
        let f = evaluate(&facts(Some(v), vec![]), &master(), None, Some(&p));
        assert!(checks(&f, CheckId::Combing).is_empty());
        assert_eq!(checks(&f, CheckId::Interlaced).len(), 1);
    }

    #[test]
    fn variable_frame_rate_needs_a_real_spread() {
        let file = facts(Some(video("h264", 30, 1)), vec![]);
        let run = |ratio: f64, spread: Option<f64>| {
            let mut p = picture(vec![], vec![]);
            p.vfr_ratio = Some(ratio);
            p.vfr_spread = spread;
            checks(
                &evaluate(&file, &screener(), None, Some(&p)),
                CheckId::VariableFrameRate,
            )
            .len()
        };
        // a phone: 19..38 ms frames
        assert_eq!(run(0.1, Some(0.68)), 1);
        // an mkv at 23.976: 41/42 ms rounding
        assert_eq!(run(0.58, Some(0.024)), 0);
        assert_eq!(run(0.01, Some(0.68)), 0);
        // no spread from older ffmpeg: fall back on the average vs base rate
        assert_eq!(run(0.3, None), 0);
        let mut v = video("h264", 226200, 7543);
        v.r_frame_rate = Some(FrameRate { num: 30, den: 1 });
        let mut p = picture(vec![], vec![]);
        p.vfr_ratio = Some(0.3);
        let f = evaluate(&facts(Some(v), vec![]), &screener(), None, Some(&p));
        assert_eq!(checks(&f, CheckId::VariableFrameRate).len(), 1);
    }

    #[test]
    fn quiet_corners_of_a_5_1_mix_are_not_problems() {
        let mut a = surround_analysis();
        // lfe (3) and left surround (4) silent in places, lfe silent throughout
        a.channels.silent_channels = vec![3];
        a.channels.silent_ranges = vec![
            SilentRange {
                channel: 4,
                range: TimeRange::new(10.0, 20.0),
                level_dbfs: -120.0,
                spread_db: 0.0,
            },
            SilentRange {
                channel: 2,
                range: TimeRange::new(30.0, 40.0),
                level_dbfs: -120.0,
                spread_db: 0.0,
            },
            SilentRange {
                channel: 0,
                range: TimeRange::new(50.0, 55.0),
                level_dbfs: -120.0,
                spread_db: 0.0,
            },
        ];
        let file = facts(
            Some(video("prores", 25, 1)),
            vec![stream(0, "pcm_s24le", Some("5.1"), 6)],
        );
        let out = evaluate(&file, &master(), Some(&a), None);
        let silent = of(&out, CheckId::SilentChannel);
        let lfe = silent
            .iter()
            .find(|f| f.title.contains("LFE"))
            .expect("lfe note");
        assert_eq!(lfe.severity, Severity::Info);
        let drops: Vec<&&Finding> = silent
            .iter()
            .filter(|f| f.title.contains("drops out"))
            .collect();
        assert_eq!(drops.len(), 1, "{silent:#?}");
        assert_eq!(drops[0].ranges, vec![TimeRange::new(50.0, 55.0)]);
    }

    #[test]
    fn printed_levels_decide() {
        let mut a = stereo_analysis();
        a.loudness.integrated_lufs = Some(-21.96);
        let out = run_audio(&master_facts(), &master(), &a);
        assert!(of(&out, CheckId::Loudness).is_empty(), "{out:#?}");
        a.loudness.true_peak_dbtp = -0.96;
        let out = run_audio(&master_facts(), &master(), &a);
        assert!(of(&out, CheckId::TruePeak).is_empty(), "{out:#?}");
    }

    #[test]
    fn mono_aac_floor_is_per_channel() {
        let mut m = stream(0, "aac", Some("mono"), 1);
        m.bit_rate = Some(96_000);
        let f = evaluate(
            &facts(Some(video("h264", 25, 1)), vec![m.clone()]),
            &screener(),
            None,
            None,
        );
        assert!(checks(&f, CheckId::AudioBitrate).is_empty(), "{f:#?}");
        m.bit_rate = Some(28_000);
        let f = evaluate(
            &facts(Some(video("h264", 25, 1)), vec![m]),
            &screener(),
            None,
            None,
        );
        let b = checks(&f, CheckId::AudioBitrate);
        assert!(b[0].detail.contains("for 1 channel."), "{}", b[0].detail);
    }

    #[test]
    fn holes_in_inaudible_sound_are_ignored() {
        let mut a = stereo_analysis();
        a.dropouts.events = vec![Dropout {
            range: TimeRange::new(300.0, 300.05),
            kind: DropoutKind::LevelDrop,
            depth_db: 100.0,
            reference_db: -86.0,
        }];
        let out = run_audio(&master_facts(), &master(), &a);
        assert!(of(&out, CheckId::Dropouts).is_empty(), "{out:#?}");
        a.dropouts.events[0].reference_db = -30.0;
        let out = run_audio(&master_facts(), &master(), &a);
        assert_eq!(of(&out, CheckId::Dropouts).len(), 1);
    }

    #[test]
    fn steady_hum_warns_and_occasional_hum_is_a_note() {
        let mut a = stereo_analysis();
        a.hum = crate::audio::hum::HumResult {
            mains_hz: Some(50),
            presence: 0.8,
            strength_db: 25.0,
            level_dbfs: -45.0,
        };
        let out = run_audio(&master_facts(), &master(), &a);
        let h = of(&out, CheckId::Hum);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].severity, Severity::Warn);
        assert!(
            h[0].title.contains("50 Hz") && h[0].detail.contains("80%"),
            "{h:#?}"
        );
        a.hum.presence = 0.3;
        assert_eq!(
            severities(&run_audio(&master_facts(), &master(), &a), CheckId::Hum),
            vec![Severity::Info]
        );
        a.hum.presence = 0.1;
        assert!(of(&run_audio(&master_facts(), &master(), &a), CheckId::Hum).is_empty());
        a.hum.presence = 0.9;
        a.hum.strength_db = 8.0;
        assert!(of(&run_audio(&master_facts(), &master(), &a), CheckId::Hum).is_empty());
    }

    #[test]
    fn a_dark_film_is_not_washed_out() {
        let file = facts(Some(video("prores", 25, 1)), vec![]);
        // a terminal recording or a night-time film: grey blacks, dim whites
        let p = with_levels(levels_stats(0.0, 0.0, 33, 136));
        let f = evaluate(&file, &master(), None, Some(&p));
        assert!(checks(&f, CheckId::VideoLevels).is_empty(), "{f:#?}");
    }

    #[test]
    fn full_width_scope_is_a_note_not_a_failure() {
        let mut v = video("prores", 24, 1);
        v.height = 818;
        let f = run_video(v, &master());
        let r = checks(&f, CheckId::Resolution);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].severity, Severity::Info);
        let mut v = video("prores", 24, 1);
        v.width = 1280;
        v.height = 720;
        assert_eq!(
            checks(&run_video(v, &master()), CheckId::Resolution)[0].severity,
            Severity::Fail
        );
    }

    #[test]
    fn nearly_square_pixels_are_square() {
        let mut v = video("prores", 25, 1);
        v.sample_aspect_ratio = Some("1636:1635".into());
        assert!(checks(&run_video(v, &master()), CheckId::PixelAspect).is_empty());
    }

    fn motion_stats() -> crate::motion::MotionStats {
        crate::motion::MotionStats {
            frames: 14_400,
            stray_frames: vec![],
            stray_count: 0,
            moving_frames: 10_000,
            repeated_frames: 0,
            repeat_every: None,
            repeat_examples: vec![],
            flashing: vec![],
        }
    }

    fn with_motion(m: crate::motion::MotionStats) -> PictureAnalysis {
        let mut p = picture(vec![], vec![]);
        p.motion = Some(m);
        p.last_frame = Some(DURATION - 0.04);
        p
    }

    fn picture_only(facts: &FileFacts, preset: &Preset, p: &PictureAnalysis) -> Vec<Finding> {
        evaluate(facts, preset, Some(&stereo_analysis()), Some(p))
    }

    #[test]
    fn vertical_video_fails_for_cinema_and_warns_for_a_link() {
        let mut f = master_facts();
        if let Some(v) = f.video.as_mut() {
            (v.width, v.height) = (1080, 1920);
        }
        let out = run_audio(&f, &master(), &stereo_analysis());
        assert_eq!(severities(&out, CheckId::Orientation), vec![Severity::Fail]);
        let out = run_audio(&f, &screener(), &stereo_analysis());
        assert_eq!(severities(&out, CheckId::Orientation), vec![Severity::Warn]);
        // a vertical 1080x1920 still clears "at least 1080 lines": only the
        // orientation card says why it's wrong
        assert!(of(&out, CheckId::Resolution).is_empty());
    }

    #[test]
    fn a_phone_clip_stored_sideways_is_flagged_and_judged_as_shown() {
        let mut f = master_facts();
        if let Some(v) = f.video.as_mut() {
            v.rotation = Some(90);
        }
        let out = run_audio(&f, &master(), &stereo_analysis());
        let o = of(&out, CheckId::Orientation);
        // stored 1920x1080 and turned: shown as a vertical picture
        assert_eq!(o.len(), 2, "{o:?}");
        assert!(
            o.iter()
                .any(|f| f.title.starts_with("Picture is stored turned"))
        );
        assert!(o.iter().any(|f| f.title == "Vertical video"));
    }

    #[test]
    fn odd_sizes_warn() {
        let mut f = master_facts();
        if let Some(v) = f.video.as_mut() {
            v.width = 1919;
        }
        let out = run_audio(&f, &master(), &stereo_analysis());
        assert_eq!(severities(&out, CheckId::FrameSize), vec![Severity::Warn]);
        assert!(
            of(
                &run_audio(&master_facts(), &master(), &stereo_analysis()),
                CheckId::FrameSize
            )
            .is_empty()
        );
    }

    #[test]
    fn ten_bit_h264_warns_for_a_link_but_eight_bit_does_not() {
        let mut f = screener_facts();
        if let Some(v) = f.video.as_mut() {
            v.pix_fmt = Some("yuv420p10le".into());
            v.profile = Some("High 10".into());
        }
        let out = run_audio(&f, &screener(), &stereo_analysis());
        let p = of(&out, CheckId::Playback);
        assert_eq!(p.len(), 1);
        assert!(p[0].title.starts_with("10-bit H.264"), "{}", p[0].title);
        let out = run_audio(&screener_facts(), &screener(), &stereo_analysis());
        assert!(of(&out, CheckId::Playback).is_empty());
    }

    #[test]
    fn index_at_the_end_only_matters_for_a_link() {
        let mut f = screener_facts();
        f.fast_start = Some(false);
        let out = run_audio(&f, &screener(), &stereo_analysis());
        assert_eq!(severities(&out, CheckId::FastStart), vec![Severity::Info]);
        let mut m = master_facts();
        m.fast_start = Some(false);
        assert!(
            of(
                &run_audio(&m, &master(), &stereo_analysis()),
                CheckId::FastStart
            )
            .is_empty()
        );
    }

    #[test]
    fn sound_starting_late_warns_but_aac_priming_does_not() {
        let mut f = screener_facts();
        if let Some(v) = f.video.as_mut() {
            v.start_time = Some(0.0);
        }
        f.audio[0].start_time = Some(-0.021);
        assert!(
            of(
                &run_audio(&f, &screener(), &stereo_analysis()),
                CheckId::SoundSync
            )
            .is_empty()
        );
        f.audio[0].start_time = Some(0.5);
        let out = run_audio(&f, &screener(), &stereo_analysis());
        let s = of(&out, CheckId::SoundSync);
        assert_eq!(s.len(), 1);
        assert!(s[0].detail.contains("500 ms after"), "{}", s[0].detail);
    }

    #[test]
    fn alpha_channel_warns() {
        let mut f = master_facts();
        if let Some(v) = f.video.as_mut() {
            v.pix_fmt = Some("yuva444p10le".into());
        }
        let out = run_audio(&f, &master(), &stereo_analysis());
        assert_eq!(severities(&out, CheckId::Alpha), vec![Severity::Warn]);
    }

    #[test]
    fn a_film_that_stops_early_fails_and_a_few_decoder_errors_warn() {
        let mut p = with_motion(motion_stats());
        p.last_frame = Some(300.0);
        let out = picture_only(&master_facts(), &master(), &p);
        let d = of(&out, CheckId::Damage);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].severity, Severity::Fail);
        assert!(d[0].title.contains("incomplete"));

        let mut p = with_motion(motion_stats());
        p.damage.errors = 3;
        p.damage.at = vec![120.0, 120.04, 300.0];
        let out = picture_only(&master_facts(), &master(), &p);
        let d = of(&out, CheckId::Damage);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].severity, Severity::Warn);
        assert_eq!(
            d[0].ranges.len(),
            2,
            "nearby errors merge: {:?}",
            d[0].ranges
        );

        p.damage.errors = 40;
        let out = picture_only(&master_facts(), &master(), &p);
        assert_eq!(severities(&out, CheckId::Damage), vec![Severity::Fail]);

        // a bad stretch of sound is its own card, not damaged frames
        let mut p = with_motion(motion_stats());
        p.damage.sound_errors = 1;
        p.damage.sound_at = vec![42.0];
        let out = picture_only(&master_facts(), &master(), &p);
        let d = of(&out, CheckId::Damage);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].title, "Damaged sound");
        assert_eq!(d[0].severity, Severity::Warn);
    }

    #[test]
    fn a_stray_frame_warns_and_many_read_as_style() {
        let mut m = motion_stats();
        m.stray_frames = vec![100.0];
        m.stray_count = 1;
        let out = picture_only(&master_facts(), &master(), &with_motion(m.clone()));
        assert_eq!(severities(&out, CheckId::StrayFrames), vec![Severity::Warn]);
        m.stray_frames = (0..20).map(|i| 100.0 + f64::from(i)).collect();
        m.stray_count = 20;
        let out = picture_only(&master_facts(), &master(), &with_motion(m.clone()));
        assert_eq!(severities(&out, CheckId::StrayFrames), vec![Severity::Info]);
        // one in the first second is a leader, not the edit
        m.stray_frames = vec![0.5];
        m.stray_count = 1;
        let out = picture_only(&master_facts(), &master(), &with_motion(m));
        assert!(of(&out, CheckId::StrayFrames).is_empty());
    }

    #[test]
    fn repeats_from_a_frame_rate_conversion_warn() {
        let mut m = motion_stats();
        m.repeated_frames = 2_000;
        m.repeat_every = Some(5);
        m.repeat_examples = vec![10.0, 20.0];
        let out = picture_only(&master_facts(), &master(), &with_motion(m.clone()));
        let s = of(&out, CheckId::Stutter);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].severity, Severity::Warn);
        assert!(s[0].detail.contains("1 in every 5"), "{}", s[0].detail);
        // half the frames: animation on twos
        m.repeated_frames = 5_000;
        let out = picture_only(&master_facts(), &master(), &with_motion(m.clone()));
        assert_eq!(severities(&out, CheckId::Stutter), vec![Severity::Info]);
        // a held frame here and there is nothing
        m.repeated_frames = 50;
        let out = picture_only(&master_facts(), &master(), &with_motion(m));
        assert!(of(&out, CheckId::Stutter).is_empty());
    }

    #[test]
    fn flashing_warns() {
        let mut m = motion_stats();
        m.flashing = vec![TimeRange::new(40.0, 43.0)];
        let out = picture_only(&master_facts(), &master(), &with_motion(m));
        assert_eq!(severities(&out, CheckId::Flashing), vec![Severity::Warn]);
    }

    #[test]
    fn windowbox_warns_pillarbox_informs_letterbox_is_fine() {
        let at = |top: f64, left: f64| {
            let mut p = with_motion(motion_stats());
            p.framing = Some(crate::framing::FramingStats {
                judged: 100,
                bars: Some(crate::framing::Bars {
                    top,
                    bottom: top,
                    left,
                    right: left,
                }),
            });
            severities(
                &picture_only(&master_facts(), &master(), &p),
                CheckId::Framing,
            )
        };
        assert_eq!(at(0.05, 0.05), vec![Severity::Warn]);
        assert_eq!(at(0.0, 0.125), vec![Severity::Info]);
        assert!(at(0.12, 0.0).is_empty());
    }

    fn cinema_case(w: u32, h: u32, top: f64, left: f64) -> (Vec<Finding>, CinemaFit) {
        let mut f = master_facts();
        if let Some(v) = f.video.as_mut() {
            v.width = w;
            v.height = h;
        }
        let mut p = with_motion(motion_stats());
        p.framing = Some(crate::framing::FramingStats {
            judged: 100,
            bars: Some(Bars {
                top,
                bottom: top,
                left,
                right: left,
            }),
        });
        let cinema = preset::load("cinema-screening").expect("bundled preset");
        let fit = cinema_fit(f.video.as_ref().unwrap(), Some(&p));
        (picture_only(&f, &cinema, &p), fit)
    }

    #[test]
    fn letterboxed_uhd_goes_to_4k_scope_and_fills_it() {
        // a 2.39 picture letterboxed in UHD, bars measured a touch thin the
        // way the small analysis frames see them
        let (out, fit) = cinema_case(3840, 2160, 0.125, 0.0);
        assert_eq!(
            severities(&out, CheckId::CinemaContainer),
            vec![Severity::Warn]
        );
        let card = &of(&out, CheckId::CinemaContainer)[0];
        assert!(card.detail.contains("top and bottom"), "{}", card.detail);
        assert!(card.detail.contains("4096x1716"), "{}", card.detail);
        assert_eq!(
            (fit.shape, fit.size, fit.fill),
            (Cinema::Scope, (4096, 1716), true)
        );
    }

    #[test]
    fn plain_16_9_goes_in_flat_with_side_bars() {
        let (out, fit) = cinema_case(1920, 1080, 0.0, 0.0);
        assert_eq!(
            severities(&out, CheckId::CinemaContainer),
            vec![Severity::Warn]
        );
        assert_eq!(
            (fit.shape, fit.size, fit.fill),
            (Cinema::Flat, (1998, 1080), false)
        );
    }

    #[test]
    fn dci_frames_pass_and_skip_the_wide_frame_note() {
        for (w, h) in [(3996, 2160), (4096, 1716), (1998, 1080), (2048, 858)] {
            let (out, _) = cinema_case(w, h, 0.0, 0.0);
            assert!(of(&out, CheckId::CinemaContainer).is_empty(), "{w}x{h}");
            assert!(of(&out, CheckId::Resolution).is_empty(), "{w}x{h}");
        }
    }

    #[test]
    fn scope_letterboxed_in_the_flat_frame_still_warns() {
        // 3996x2160 with a 2.39 picture inside: 1672 of 2160 lines
        let (out, fit) = cinema_case(3996, 2160, 0.113, 0.0);
        assert_eq!(
            severities(&out, CheckId::CinemaContainer),
            vec![Severity::Warn]
        );
        assert_eq!(fit.size, (4096, 1716));
    }

    #[test]
    fn cinema_frame_is_only_checked_for_cinema_presets() {
        let mut f = master_facts();
        if let Some(v) = f.video.as_mut() {
            v.width = 3840;
            v.height = 2160;
        }
        let out = picture_only(&f, &master(), &with_motion(motion_stats()));
        assert!(of(&out, CheckId::CinemaContainer).is_empty());
    }

    #[test]
    fn long_black_at_the_start_warns() {
        let p = picture(vec![TimeRange::new(0.0, 14.0)], vec![]);
        let out = evaluate(
            &master_facts(),
            &master(),
            Some(&stereo_analysis()),
            Some(&p),
        );
        let b = of(&out, CheckId::BlackFrames);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].severity, Severity::Warn);
        assert_eq!(b[0].title, "Long black at the start");
    }

    #[test]
    fn dc_offset_warns_with_the_channel() {
        let mut a = stereo_analysis();
        a.signals.dc_offset = vec![0.03, 0.0];
        let out = run_audio(&master_facts(), &master(), &a);
        let d = of(&out, CheckId::DcOffset);
        assert_eq!(d.len(), 1);
        assert!(d[0].detail.contains("left"), "{}", d[0].detail);
        a.signals.dc_offset = vec![0.002, 0.0];
        assert!(
            of(
                &run_audio(&master_facts(), &master(), &a),
                CheckId::DcOffset
            )
            .is_empty()
        );
    }

    #[test]
    fn tone_at_the_head_warns_for_a_screening_copy_and_informs_for_a_master() {
        let mut a = stereo_analysis();
        a.signals.tone = vec![TimeRange::new(0.0, 30.0)];
        let out = run_audio(&screener_facts(), &screener(), &a);
        assert_eq!(severities(&out, CheckId::TestTone), vec![Severity::Warn]);
        let out = run_audio(&master_facts(), &master(), &a);
        assert_eq!(severities(&out, CheckId::TestTone), vec![Severity::Info]);
        // a 1 kHz tone mid-film is the film's business
        a.signals.tone = vec![TimeRange::new(300.0, 303.0)];
        assert!(
            of(
                &run_audio(&master_facts(), &master(), &a),
                CheckId::TestTone
            )
            .is_empty()
        );
        // and a soundtrack that's tone all the way through is a test file
        a.signals.tone = vec![TimeRange::new(0.0, a.duration)];
        assert!(
            of(
                &run_audio(&master_facts(), &master(), &a),
                CheckId::TestTone
            )
            .is_empty()
        );
    }

    #[test]
    fn a_mix_the_meter_cant_place_is_not_called_silent() {
        let mut a = stereo_analysis();
        a.loudness.integrated_lufs = None;
        a.roles = vec![ChannelRole::Other, ChannelRole::Other];
        let out = run_audio(&master_facts(), &master(), &a);
        let l = of(&out, CheckId::Loudness);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].severity, Severity::Warn);
        assert_eq!(l[0].title, "Loudness couldn't be measured");

        // the same layout with nothing in it really is silent
        for c in &mut a.channels.per_channel {
            c.peak_dbfs = -90.0;
        }
        let out = run_audio(&master_facts(), &master(), &a);
        assert_eq!(
            of(&out, CheckId::Loudness)[0].title,
            "No measurable loudness"
        );

        let mut short = stereo_analysis();
        short.loudness.integrated_lufs = None;
        short.duration = 0.3;
        let out = run_audio(&master_facts(), &master(), &short);
        let l = of(&out, CheckId::Loudness);
        assert_eq!(l[0].severity, Severity::Info);
        assert_eq!(l[0].title, "Too short to measure loudness");
    }

    #[test]
    fn an_empty_lfe_is_not_blamed_for_a_quiet_mix() {
        let mut a = surround_analysis();
        a.loudness.integrated_lufs = Some(-30.0);
        let lfe = a.roles.iter().position(|r| *r == ChannelRole::Lfe);
        a.channels.silent_channels = lfe.into_iter().collect();
        let mut f = master_facts();
        f.audio = vec![stream(0, "pcm_s24le", Some("5.1"), 6)];
        let out = run_audio(&f, &master(), &a);
        let l = &of(&out, CheckId::Loudness)[0].detail;
        assert!(l.contains("up by 7.0 dB"), "{l}");
        assert!(!l.contains("silent channel"), "{l}");
    }

    #[test]
    fn sound_that_starts_late_is_timed_from_its_own_start() {
        let mut f = master_facts();
        if let Some(v) = f.video.as_mut() {
            v.start_time = Some(0.0);
        }
        f.audio[0].start_time = Some(2.0);
        let mut a = stereo_analysis();
        a.start = 2.0;
        a.duration = DURATION - 2.0;
        // a hole right where the sound begins is its first second, not the film's
        a.dropouts.events = vec![event(2.2, 2.5, DropoutKind::DigitalSilence, f64::INFINITY)];
        let out = run_audio(&f, &master(), &a);
        assert!(of(&out, CheckId::AudioVideoLength).is_empty(), "{out:#?}");
        assert!(of(&out, CheckId::Dropouts).is_empty(), "{out:#?}");
        // the late start itself is the sync card's to report
        assert_eq!(of(&out, CheckId::SoundSync).len(), 1);

        a.duration = DURATION - 5.0;
        let out = run_audio(&f, &master(), &a);
        let l = of(&out, CheckId::AudioVideoLength);
        assert_eq!(l.len(), 1);
        assert!(l[0].detail.contains("shorter"), "{}", l[0].detail);
    }

    #[test]
    fn a_picture_with_no_length_of_its_own_is_not_called_incomplete() {
        // matroska keeps stream lengths in a tag; without it the container's
        // length is the sound's, which can run on past the picture
        let mut f = master_facts();
        if let Some(v) = f.video.as_mut() {
            v.duration = None;
        }
        let mut p = with_motion(motion_stats());
        p.last_frame = Some(300.0);
        let out = picture_only(&f, &master(), &p);
        assert!(of(&out, CheckId::Damage).is_empty(), "{out:#?}");
    }

    #[test]
    fn one_real_stray_frame_next_to_a_strobe_still_warns() {
        let mut m = motion_stats();
        m.flashing = vec![TimeRange::new(300.0, 302.0)];
        m.stray_frames = std::iter::once(100.0)
            .chain((0..10).map(|i| 300.0 + f64::from(i) * 0.2))
            .collect();
        m.stray_count = 11;
        let out = picture_only(&master_facts(), &master(), &with_motion(m));
        let s = of(&out, CheckId::StrayFrames);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].severity, Severity::Warn);
        assert_eq!(s[0].ranges.len(), 1);
    }

    #[test]
    fn tone_in_a_short_film_counts_only_near_its_ends() {
        let mut f = master_facts();
        f.duration = 180.0;
        let mut a = stereo_analysis();
        a.duration = 180.0;
        a.signals.tone = vec![TimeRange::new(60.0, 62.0)];
        assert!(of(&run_audio(&f, &screener(), &a), CheckId::TestTone).is_empty());
        a.signals.tone = vec![TimeRange::new(0.0, 10.0)];
        assert_eq!(
            severities(&run_audio(&f, &screener(), &a), CheckId::TestTone),
            vec![Severity::Warn]
        );
    }

    #[test]
    fn resolution_is_judged_on_the_picture_as_shown() {
        // stored 1920x804 and turned a quarter: a small vertical picture,
        // not a scope film
        let mut f = master_facts();
        if let Some(v) = f.video.as_mut() {
            (v.width, v.height) = (1920, 804);
            v.rotation = Some(90);
        }
        let out = run_audio(&f, &master(), &stereo_analysis());
        let r = of(&out, CheckId::Resolution);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].severity, Severity::Fail);
        assert!(r[0].detail.contains("804x1920"), "{}", r[0].detail);

        // stored upright and turned back to landscape is plain HD
        if let Some(v) = f.video.as_mut() {
            (v.width, v.height) = (1080, 1920);
        }
        let out = run_audio(&f, &master(), &stereo_analysis());
        assert!(of(&out, CheckId::Resolution).is_empty());
    }

    #[test]
    fn long_black_at_both_ends_is_one_card() {
        let p = picture(
            vec![TimeRange::new(0.0, 14.0), TimeRange::new(560.0, 600.0)],
            vec![],
        );
        let out = picture_only(&master_facts(), &master(), &p);
        let b = of(&out, CheckId::BlackFrames);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].severity, Severity::Warn);
        assert_eq!(b[0].title, "Long black at the start and end");
        assert_eq!(b[0].ranges.len(), 2);
    }

    #[test]
    fn black_at_the_end_of_the_picture_is_tail_black() {
        // the sound runs 20 s past the picture, so the container is longer
        let mut f = master_facts();
        f.duration = DURATION + 20.0;
        let p = picture(vec![TimeRange::new(DURATION - 5.0, DURATION)], vec![]);
        let out = picture_only(&f, &master(), &p);
        let b = of(&out, CheckId::BlackFrames);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].title, "Black at head or tail");
    }

    #[test]
    fn big_endian_pcm_is_uncompressed_too() {
        let mut f = master_facts();
        f.audio[0].codec = "pcm_s24be".into();
        let out = run_audio(&f, &master(), &stereo_analysis());
        assert!(of(&out, CheckId::AudioCodec).is_empty(), "{out:#?}");
        f.audio[0].codec = "aac".into();
        let out = run_audio(&f, &master(), &stereo_analysis());
        assert_eq!(severities(&out, CheckId::AudioCodec), vec![Severity::Fail]);
    }

    #[test]
    fn a_cancelling_stretch_warns_with_its_timecodes() {
        let mut a = stereo_analysis();
        a.channels.out_of_phase = vec![crate::audio::channels::PhaseRange {
            range: TimeRange::new(100.0, 110.0),
            correlation: -0.9,
        }];
        let out = run_audio(&master_facts(), &master(), &a);
        let c = of(&out, CheckId::ChannelCorrelation);
        assert_eq!(c.len(), 1, "{c:#?}");
        assert_eq!(c[0].title, "Out of phase in places");
        assert_eq!(c[0].ranges, vec![TimeRange::new(100.0, 110.0)]);
        // the whole film inverted says so once
        if let Some(s) = a.channels.stereo.as_mut() {
            s.kind = StereoKind::PhaseInverted;
            s.correlation = -0.99;
        }
        let out = run_audio(&master_facts(), &master(), &a);
        assert_eq!(
            severities(&out, CheckId::ChannelCorrelation),
            vec![Severity::Fail]
        );
    }

    #[test]
    fn soft_subtitles_warn_for_cinema_and_note_for_a_link() {
        let mut f = master_facts();
        assert!(
            of(
                &run_audio(&f, &master(), &stereo_analysis()),
                CheckId::Subtitles
            )
            .is_empty()
        );
        f.subtitles = vec![crate::types::SubtitleFacts {
            stream_index: 2,
            codec: "mov_text".into(),
            language: Some("eng".into()),
        }];
        let out = run_audio(&f, &master(), &stereo_analysis());
        let s = of(&out, CheckId::Subtitles);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].severity, Severity::Warn);
        assert!(
            s[0].detail.contains("1 subtitle track (English)"),
            "{}",
            s[0].detail
        );
        let out = run_audio(&f, &screener(), &stereo_analysis());
        assert_eq!(severities(&out, CheckId::Subtitles), vec![Severity::Info]);

        // captions inside the picture count too
        let mut f = screener_facts();
        if let Some(v) = f.video.as_mut() {
            v.closed_captions = true;
        }
        let out = run_audio(&f, &master(), &stereo_analysis());
        assert!(
            of(&out, CheckId::Subtitles)[0]
                .detail
                .contains("closed captions")
        );
    }

    #[test]
    fn a_progressive_picture_labelled_interlaced_is_relabelled_not_deinterlaced() {
        let mut f = master_facts();
        if let Some(v) = f.video.as_mut() {
            v.field_order = Some("tt".into());
        }
        let mut p = picture(vec![], vec![]);
        p.interlace = Some(crate::picture::FieldStats {
            tff: 1,
            bff: 0,
            progressive: 900,
            undetermined: 40,
        });
        let out = picture_only(&f, &master(), &p);
        let i = of(&out, CheckId::Interlaced);
        assert_eq!(i.len(), 1);
        assert_eq!(i[0].title, PROGRESSIVE_LABEL_TITLE);
        assert_eq!(i[0].severity, Severity::Warn);
        // real interlacing, or no look at the frames, is still a fail
        p.interlace = Some(crate::picture::FieldStats {
            tff: 600,
            bff: 0,
            progressive: 300,
            undetermined: 40,
        });
        let out = picture_only(&f, &master(), &p);
        assert_eq!(severities(&out, CheckId::Interlaced), vec![Severity::Fail]);
        let out = run_audio(&f, &master(), &stereo_analysis());
        assert_eq!(severities(&out, CheckId::Interlaced), vec![Severity::Fail]);
    }

    #[test]
    fn a_two_pop_or_a_slate_at_the_head_is_a_leader() {
        let mut a = stereo_analysis();
        a.signals.pops = vec![TimeRange::new(6.0, 6.04)];
        let out = run_audio(&screener_facts(), &screener(), &a);
        let l = of(&out, CheckId::Leader);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].severity, Severity::Warn);
        assert!(
            l[0].detail.contains("sync beep at 00:00:06:00"),
            "{}",
            l[0].detail
        );
        // a lab master may want one
        let out = run_audio(&master_facts(), &master(), &a);
        assert_eq!(severities(&out, CheckId::Leader), vec![Severity::Info]);
        // a beep in the middle of the film is the film's business
        a.signals.pops = vec![TimeRange::new(300.0, 300.04)];
        assert!(
            of(
                &run_audio(&screener_facts(), &screener(), &a),
                CheckId::Leader
            )
            .is_empty()
        );

        // a still card with digital silence under it
        let mut a = stereo_analysis();
        a.dropouts.events = vec![event(0.0, 5.0, DropoutKind::DigitalSilence, 0.0)];
        let mut p = picture(vec![], vec![TimeRange::new(0.0, 5.0)]);
        p.last_frame = Some(DURATION - 0.04);
        let out = evaluate(&screener_facts(), &screener(), Some(&a), Some(&p));
        let l = of(&out, CheckId::Leader);
        assert_eq!(l.len(), 1, "{out:#?}");
        assert!(l[0].detail.contains("still card"), "{}", l[0].detail);
        // with sound under it, it's a held opening shot
        a.dropouts.events.clear();
        let out = evaluate(&screener_facts(), &screener(), Some(&a), Some(&p));
        assert!(of(&out, CheckId::Leader).is_empty());
    }

    #[test]
    fn a_shifted_sound_track_is_one_card_not_two() {
        // the same length as the picture, half a second late
        let mut f = master_facts();
        if let Some(v) = f.video.as_mut() {
            v.start_time = Some(0.0);
        }
        f.audio[0].start_time = Some(0.5);
        let mut a = stereo_analysis();
        a.start = 0.5;
        let out = run_audio(&f, &master(), &a);
        assert!(of(&out, CheckId::AudioVideoLength).is_empty(), "{out:#?}");
        assert_eq!(of(&out, CheckId::SoundSync).len(), 1);
    }

    #[test]
    fn a_leader_cut_keeps_a_second_of_the_black_after_it() {
        let mut a = stereo_analysis();
        a.signals.pops = vec![TimeRange::new(6.0, 6.04)];
        let mut p = picture(vec![TimeRange::new(6.04, 8.0)], vec![]);
        p.last_frame = Some(DURATION - 0.04);
        let f = screener_facts();
        let l = Leader::find(&f, Some(&a), Some(&p), None).expect("a leader");
        assert!((l.film_start().unwrap_or(0.0) - 7.0).abs() < 1e-9);
        assert_eq!(l.film_end(), None);
        // with no black after it, straight after the beep
        let p = picture(vec![], vec![]);
        let l = Leader::find(&f, Some(&a), Some(&p), None).expect("a leader");
        assert!((l.film_start().unwrap_or(0.0) - 6.04).abs() < 1e-9);
        // a tail beep after black ends the film a second into that black
        a.signals.pops = vec![TimeRange::new(DURATION - 3.0, DURATION - 2.96)];
        let p = picture(vec![TimeRange::new(DURATION - 6.0, DURATION - 3.0)], vec![]);
        let l = Leader::find(&f, Some(&a), Some(&p), None).expect("a leader");
        assert!((l.film_end().unwrap_or(0.0) - (DURATION - 5.0)).abs() < 1e-9);
    }

    #[test]
    fn the_silence_round_a_sync_beep_is_the_leader_not_a_gap() {
        let mut a = stereo_analysis();
        a.signals.pops = vec![TimeRange::new(6.0, 6.04)];
        a.dropouts.events = vec![
            event(4.0, 6.0, DropoutKind::DigitalSilence, f64::INFINITY),
            event(6.04, 7.5, DropoutKind::DigitalSilence, f64::INFINITY),
            event(300.0, 300.5, DropoutKind::DigitalSilence, f64::INFINITY),
        ];
        let out = run_audio(&screener_facts(), &screener(), &a);
        let d = of(&out, CheckId::Dropouts);
        assert_eq!(d.len(), 1, "{d:#?}");
        assert_eq!(d[0].ranges, vec![TimeRange::new(300.0, 300.5)]);
    }
}
