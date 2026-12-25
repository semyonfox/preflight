use super::*;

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
    let out = evaluate(&master_facts(), &master(), None, Some(&p));
    assert!(
        severities(&out, CheckId::BlackFrames)
            .iter()
            .all(|s| *s == Severity::Info)
    );
}

#[test]
fn a_short_gap_warns_whether_or_not_the_sound_stops() {
    let short = |t: f64| TimeRange::new(t, t + 0.25);
    let mut m = motion_stats();
    m.short_black = vec![short(1.0), short(200.0), short(400.0)];
    let mut a = stereo_analysis();
    a.dropouts.events = vec![Dropout {
        range: short(400.0),
        kind: DropoutKind::DigitalSilence,
        depth_db: f64::INFINITY,
        reference_db: -20.0,
    }];
    let p = with_motion(m.clone());
    let out = evaluate(&master_facts(), &master(), Some(&a), Some(&p));
    let black = of(&out, CheckId::BlackFrames);
    assert_eq!(black.len(), 2, "{black:?}");
    assert!(black.iter().all(|f| f.severity == Severity::Warn));
    assert_eq!(black[0].title, "Short cut to black");
    assert_eq!(black[0].ranges, vec![short(200.0)]);
    assert_eq!(black[1].title, "Gap in the timeline");
    assert_eq!(black[1].ranges, vec![short(400.0)]);
    assert!(
        of(&out, CheckId::Dropouts).is_empty(),
        "one fault, one card"
    );

    m.short_black = (0..6).map(|i| short(100.0 + f64::from(i))).collect();
    let out = picture_only(&master_facts(), &master(), &with_motion(m));
    assert_eq!(severities(&out, CheckId::BlackFrames), vec![Severity::Info]);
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
    m.repeated_frames = 5_000;
    let out = picture_only(&master_facts(), &master(), &with_motion(m.clone()));
    assert_eq!(severities(&out, CheckId::Stutter), vec![Severity::Info]);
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
    let mut f = master_facts();
    f.duration = DURATION + 20.0;
    let p = picture(vec![TimeRange::new(DURATION - 5.0, DURATION)], vec![]);
    let out = picture_only(&f, &master(), &p);
    let b = of(&out, CheckId::BlackFrames);
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].title, "Black at head or tail");
}
