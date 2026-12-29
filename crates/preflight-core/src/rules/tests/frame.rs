use super::*;

use crate::framing::Bars;
use crate::rules::cinema::{Cinema, CinemaFit, cinema_fit};
use crate::rules::scan::PROGRESSIVE_LABEL_TITLE;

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
    assert!(
        of(&out, CheckId::Resolution)[0]
            .detail
            .contains("1280 x 720")
    );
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
fn alpha_channel_warns() {
    let mut f = master_facts();
    if let Some(v) = f.video.as_mut() {
        v.pix_fmt = Some("yuva444p10le".into());
    }
    let out = run_audio(&f, &master(), &stereo_analysis());
    assert_eq!(severities(&out, CheckId::Alpha), vec![Severity::Warn]);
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
    assert!(r[0].detail.contains("804 x 1920"), "{}", r[0].detail);

    if let Some(v) = f.video.as_mut() {
        (v.width, v.height) = (1080, 1920);
    }
    let out = run_audio(&f, &master(), &stereo_analysis());
    assert!(of(&out, CheckId::Resolution).is_empty());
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
