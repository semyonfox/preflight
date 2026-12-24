use super::*;

use crate::rules::leader::Leader;

#[test]
fn tone_at_the_head_warns_for_a_screening_copy_and_informs_for_a_master() {
    let mut a = stereo_analysis();
    a.signals.tone = vec![TimeRange::new(0.0, 30.0)];
    let out = run_audio(&screener_facts(), &screener(), &a);
    assert_eq!(severities(&out, CheckId::TestTone), vec![Severity::Warn]);
    let out = run_audio(&master_facts(), &master(), &a);
    assert_eq!(severities(&out, CheckId::TestTone), vec![Severity::Info]);
    a.signals.tone = vec![TimeRange::new(300.0, 303.0)];
    assert!(
        of(
            &run_audio(&master_facts(), &master(), &a),
            CheckId::TestTone
        )
        .is_empty()
    );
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
    let out = run_audio(&master_facts(), &master(), &a);
    assert_eq!(severities(&out, CheckId::Leader), vec![Severity::Info]);
    a.signals.pops = vec![TimeRange::new(300.0, 300.04)];
    assert!(
        of(
            &run_audio(&screener_facts(), &screener(), &a),
            CheckId::Leader
        )
        .is_empty()
    );

    let mut a = stereo_analysis();
    a.dropouts.events = vec![event(0.0, 5.0, DropoutKind::DigitalSilence, 0.0)];
    let mut p = picture(vec![], vec![TimeRange::new(0.0, 5.0)]);
    p.last_frame = Some(DURATION - 0.04);
    let out = evaluate(&screener_facts(), &screener(), Some(&a), Some(&p));
    let l = of(&out, CheckId::Leader);
    assert_eq!(l.len(), 1, "{out:#?}");
    assert!(l[0].detail.contains("still card"), "{}", l[0].detail);
    a.dropouts.events.clear();
    let out = evaluate(&screener_facts(), &screener(), Some(&a), Some(&p));
    assert!(of(&out, CheckId::Leader).is_empty());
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
