use super::*;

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

fn levels_stats(below: f64, above: f64, darkest: u8, brightest: u8) -> crate::levels::LevelsStats {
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
fn a_dark_film_is_not_washed_out() {
    let file = facts(Some(video("prores", 25, 1)), vec![]);
    // a terminal recording or a night-time film: grey blacks, dim whites
    let p = with_levels(levels_stats(0.0, 0.0, 33, 136));
    let f = evaluate(&file, &master(), None, Some(&p));
    assert!(checks(&f, CheckId::VideoLevels).is_empty(), "{f:#?}");
}
