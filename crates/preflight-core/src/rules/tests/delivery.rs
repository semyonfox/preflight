use super::*;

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
fn audio_codec_rules() {
    let a = stereo_analysis();
    let mut f = master_facts();
    f.audio = vec![stream(0, "aac", Some("stereo"), 2)];
    let out = run_audio(&f, &master(), &a);
    assert_eq!(severities(&out, CheckId::AudioCodec), vec![Severity::Fail]);
    assert!(
        of(&out, CheckId::AudioCodec)[0]
            .detail
            .contains("The sound is AAC.")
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
    assert_eq!(severities(&out, CheckId::AudioCodec), vec![Severity::Fail]);

    let out = run_audio(&master_facts(), &master(), &stereo_analysis());
    assert!(of(&out, CheckId::MultipleAudioStreams).is_empty());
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
fn a_shifted_sound_track_is_one_card_not_two() {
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
fn a_festivals_own_words_decide_what_fails() {
    let a = stereo_analysis();
    let galway = preset::load("galway-fleadh").unwrap();
    let mut f = master_facts();
    let codec = |f: &mut FileFacts, codec: &str, profile: &str| {
        let v = f.video.as_mut().unwrap();
        (v.codec, v.profile) = (codec.into(), Some(profile.into()));
        severities(&run_audio(f, &galway, &a), CheckId::VideoCodec)
    };
    assert_eq!(codec(&mut f, "prores", "LT"), vec![]);
    assert_eq!(codec(&mut f, "prores", "HQ"), vec![Severity::Info]);
    assert_eq!(codec(&mut f, "mpeg2video", "Main"), vec![Severity::Fail]);

    let berlinale = preset::load("berlinale-screener").unwrap();
    f.path = "film.mov".into();
    f.size_bytes = 10_500_000_000;
    let out = run_audio(&f, &berlinale, &a);
    assert_eq!(severities(&out, CheckId::FileType), vec![Severity::Fail]);
    // 10 GB counted in 1024s is 10.7
    assert_eq!(severities(&out, CheckId::FileSize), vec![Severity::Warn]);
    f.size_bytes = 11_000_000_000;
    let out = run_audio(&f, &berlinale, &a);
    assert_eq!(severities(&out, CheckId::FileSize), vec![Severity::Fail]);
    // only suggested, so a different sample rate is no failure
    f.audio[0].sample_rate = 44100;
    let out = run_audio(&f, &berlinale, &a);
    assert_eq!(severities(&out, CheckId::SampleRate), vec![Severity::Info]);
}
