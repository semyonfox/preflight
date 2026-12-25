mod channels;
mod colour;
mod delivery;
mod frame;
mod leader;
mod picture;
mod sound;

use std::path::PathBuf;

use crate::audio::AudioAnalysis;
use crate::audio::channels::{
    ChannelStats, ChannelsResult, OneSidedRange, SilentRange, StereoKind, StereoStats,
    SurroundStats,
};
use crate::audio::clipping::{ClipKind, ClipRegion, ClippingResult};
use crate::audio::dropouts::{Dropout, DropoutKind, DropoutsResult};
use crate::audio::loudness::LoudnessResult;
use crate::layout::{self, ChannelRole};
use crate::picture::PictureAnalysis;
use crate::preset::{self, Preset};
use crate::rules::evaluate;
use crate::types::{
    AudioFacts, CheckId, FileFacts, Finding, FrameRate, Seconds, Severity, TimeRange, VideoFacts,
};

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

fn stretch(channel: usize, from: f64, to: f64, quiet: f64, spread: f64) -> OneSidedRange {
    OneSidedRange {
        channel,
        range: TimeRange::new(from, to),
        loud_dbfs: -25.0,
        quiet_dbfs: quiet,
        quiet_spread_db: spread,
    }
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
    let order: Vec<(Severity, &str)> = out.iter().map(|f| (f.severity, f.title.as_str())).collect();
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

fn motion_stats() -> crate::motion::MotionStats {
    crate::motion::MotionStats {
        frames: 14_400,
        stray_frames: vec![],
        stray_count: 0,
        short_black: vec![],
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
