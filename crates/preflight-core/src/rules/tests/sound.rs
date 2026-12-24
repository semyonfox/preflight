use super::*;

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
fn dropout_rules() {
    let mut a = stereo_analysis();
    a.dropouts.events = vec![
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
fn a_mix_the_meter_cant_place_is_not_called_silent() {
    let mut a = stereo_analysis();
    a.loudness.integrated_lufs = None;
    a.roles = vec![ChannelRole::Other, ChannelRole::Other];
    let out = run_audio(&master_facts(), &master(), &a);
    let l = of(&out, CheckId::Loudness);
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].severity, Severity::Warn);
    assert_eq!(l[0].title, "Loudness couldn't be measured");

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
