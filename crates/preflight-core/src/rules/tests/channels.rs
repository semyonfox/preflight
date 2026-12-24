use super::*;

use crate::rules::balance::{centre_ranges, lean_is_even, room_tone};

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

    let mut any = master();
    any.audio.accepted_layouts.clear();
    assert_eq!(
        severities(&with(None, 6, &any, &surround), CheckId::ChannelLayout),
        vec![Severity::Info]
    );
    assert!(of(&with(None, 2, &any, &stereo), CheckId::ChannelLayout).is_empty());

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
    let mut odd = master();
    odd.audio.accepted_layouts.push("hexadecagonal".into());
    assert_eq!(
        severities(&with(None, 1, &odd, &mono), CheckId::ChannelLayout),
        vec![Severity::Warn]
    );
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

#[test]
fn quiet_corners_of_a_5_1_mix_are_not_problems() {
    let mut a = surround_analysis();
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
