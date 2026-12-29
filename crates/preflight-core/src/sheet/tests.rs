use super::*;

fn picks(r: &Reading, field: Field) -> Vec<&str> {
    r.picks
        .get(&field)
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect()
}

#[track_caller]
fn line(text: &str, field: Field, want: &[&str]) {
    let r = read(text);
    assert_eq!(picks(&r, field), want, "{text:?} read as {r:?}");
}

#[test]
fn every_name_in_the_list_finds_its_own_choice() {
    for f in vocab::FIELDS {
        for c in f.choices {
            for name in [c.name].iter().chain(c.also) {
                let ids = match_field(f.field, name).ids;
                assert!(
                    ids.iter().any(|i| i == c.id),
                    "{:?} {name}: {ids:?}",
                    f.field
                );
            }
        }
    }
}

#[test]
fn one_codec_has_many_names() {
    for text in ["H.264", "h264", "AVC", "MPEG-4 Part 10", "x264", "H 264"] {
        line(text, Field::VideoCodec, &["h264"]);
    }
    for text in [
        "ProRes 422 HQ",
        "Apple ProRes HQ",
        "Pro Res 422 (HQ)",
        "ProRes422HQ",
    ] {
        line(text, Field::VideoCodec, &["prores-422-hq"]);
    }
    line(
        "ProRes 422 or 422 LT",
        Field::VideoCodec,
        &["prores-422", "prores-422-lt"],
    );
    line(
        "Apple ProRes files (422 HQ, 4444)",
        Field::VideoCodec,
        &["prores-422-hq", "prores-4444"],
    );
    line("Sound: uncompressed", Field::AudioCodec, &["pcm"]);
    line("PCM audio, 48kHz, 24-bit", Field::AudioCodec, &["pcm-24"]);
}

#[test]
fn frame_rates_however_they_are_written() {
    let film = ["23.976", "24", "25"];
    line(
        "23.98, 24 or 25 progressive frames per second",
        Field::FrameRate,
        &film,
    );
    line("Frame rate: 23,976 / 24 / 25", Field::FrameRate, &film);
    line("Frame rate:\n23.98p, 24p, 25p", Field::FrameRate, &film);
    line(
        "30 progressive frames per second",
        Field::Scan,
        &["progressive"],
    );
    line("1080p25", Field::FrameRate, &["25"]);
    line("24-30 fps", Field::FrameRate, &["24", "25", "29.97", "30"]);
    line(
        "up to 30 fps",
        Field::FrameRate,
        &["23.976", "24", "25", "29.97", "30"],
    );
    line("Films under 30 minutes, 25 fps", Field::FrameRate, &["25"]);
}

#[test]
fn a_size_is_exact_a_floor_or_a_ceiling() {
    line("Resolution: 1920×1080", Field::Resolution, &["1920x1080"]);
    line("at least 1080p", Field::SmallestResolution, &["1920x1080"]);
    line(
        "1920 x 1080 or higher",
        Field::SmallestResolution,
        &["1920x1080"],
    );
    line(
        "maximum resolution 1920x1080, 24 fps",
        Field::LargestResolution,
        &["1920x1080"],
    );
    line(
        "2K DCI",
        Field::Resolution,
        &["1998x1080", "2048x858", "2048x1080"],
    );
}

#[test]
fn numbers_keep_their_unit_and_their_side() {
    let n = |t: &str| read(t).numbers;
    assert_eq!(n("The file must not exceed 10 GB").max_gb, Some(10.0));
    assert_eq!(n("Max. file size: 500MB").max_gb, Some(0.5));
    let rate = |t: &str| (n(t).min_mbps, n(t).max_mbps);
    assert_eq!(rate("8-12 Mbit/s"), (Some(8.0), Some(12.0)));
    assert_eq!(rate("no more than 4,500 kbps"), (None, Some(4.5)));
    assert_eq!(rate("H.264, minimum 10 Mb/s"), (Some(10.0), None));
    assert_eq!(
        rate("about 20 megabits per second"),
        (Some(20.0), Some(20.0))
    );
    assert_eq!(rate("AAC, 320 kbps"), (None, None));
    let loud = n("Loudness: -23 LUFS ±1 LU, true peak below -2 dBTP");
    assert_eq!(loud.target_lufs, Some(-23.0));
    assert_eq!(loud.tolerance_lu, Some(1.0));
    assert_eq!(loud.max_true_peak_dbtp, Some(-2.0));
}

#[test]
fn what_they_refuse_never_becomes_what_they_ask_for() {
    let r = read("H.264 only. We do not accept ProRes or DVDs.");
    assert_eq!(picks(&r, Field::VideoCodec), ["h264"]);
    assert_eq!(r.leftovers[0].why, Why::Refuses);
    let r = read("MP4 files are fine but MOV files are not accepted");
    assert_eq!(picks(&r, Field::FileType), ["mp4"]);
}

#[test]
fn a_whole_paragraph() {
    let r = read(
        "Films selected should be sent as ProRes, ideally 422 or 422 LT, but H.264 is fine too. \
         24 or 25 fps. Maximum upload 10GB. Subtitles must be burned in.\n\n\
         We recommend:\nStereo or 5.1 surround at 48 kHz\n\nThe jury meets in July.",
    );
    assert_eq!(
        picks(&r, Field::VideoCodec),
        ["prores-422", "prores-422-lt"]
    );
    assert_eq!(picks(&r, Field::AlsoAccepted), ["prores", "h264"]);
    assert_eq!(picks(&r, Field::FrameRate), ["24", "25"]);
    assert_eq!(picks(&r, Field::Channels), ["stereo", "5.1"]);
    assert_eq!(r.numbers.max_gb, Some(10.0));
    assert_eq!(r.recommended, [Field::Channels, Field::SampleRate]);
    let left: Vec<(&str, bool)> = r
        .leftovers
        .iter()
        .map(|l| (l.text.as_str(), l.rule))
        .collect();
    assert_eq!(
        left,
        [
            ("Subtitles must be burned in.", true),
            ("The jury meets in July.", false)
        ]
    );
}

#[test]
fn a_dcp_and_a_word_in_passing_add_nothing() {
    let r = read(
        "Codec: Apple ProRes 422 or Apple ProRes 4444\n\
         HD (1920 x 1080). For 4K projection, the film must be delivered as a DCP.\n\
         Apple ProRes codecs have a native gamma of 2.2\n\
         PAL or NTSC, from 720x400 up to 1920x1080",
    );
    assert_eq!(picks(&r, Field::VideoCodec), ["prores-422", "prores-4444"]);
    assert_eq!(picks(&r, Field::Resolution), ["1920x1080"]);
    assert_eq!(picks(&r, Field::SmallestResolution), ["720x400"]);
    assert_eq!(picks(&r, Field::LargestResolution), ["1920x1080"]);
    assert!(picks(&r, Field::FrameRate).is_empty());
    assert_eq!(r.leftovers[0].why, Why::Dcp);
}
