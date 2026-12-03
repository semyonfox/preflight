//! the proof the tool works: real files through ffprobe and ffmpeg, judged
//! against festival-master. these never skip, a missing ffmpeg is a failure

mod common;

use common::*;
use preflight_core::probe;
use preflight_core::types::{CheckId, FrameRate, Severity, Verdict};

// the picture rules treat the first and last 2 s as head and tail, so in a
// 6 s fixture mid-film black has to sit inside 2–4 s
const BLACK_MID: &str = "drawbox=enable='between(t,2.5,3.5)':x=0:y=0:w=iw:h=ih:c=black:t=fill";

fn clean() -> std::path::PathBuf {
    fixture("clean.mov", &MASTER, |t| {
        let s = sine(t, AMP_23);
        [s, s]
    })
}

#[test]
fn probe_reads_prores_master() {
    let path = clean();
    let facts = ok(probe::probe(&tools(), &path), "probe");
    let Some(v) = facts.video.as_ref() else {
        panic!("clean.mov has no video stream: {facts:?}");
    };
    assert_eq!(v.codec, "prores");
    assert_eq!((v.width, v.height), (1920, 1080));
    assert_eq!(v.frame_rate, FrameRate { num: 25, den: 1 });
    assert_eq!(facts.audio.len(), 1, "audio streams: {:?}", facts.audio);
    let a = &facts.audio[0];
    assert_eq!(a.codec, "pcm_s24le");
    assert_eq!(a.sample_rate, 48_000);
    assert_eq!(a.channels, 2);
    assert_eq!(a.audio_index, 0);
    assert!(
        (facts.duration - 6.0).abs() < 0.1,
        "duration {}",
        facts.duration
    );
}

#[test]
fn clean_master_passes() {
    let report = check(&clean());
    assert_eq!(
        report.verdict,
        Verdict::Pass,
        "report:\n{}",
        report.to_text()
    );
    let Some(audio) = report.audio.as_ref() else {
        panic!("report has no audio analysis");
    };
    let Some(lufs) = audio.loudness.integrated_lufs else {
        panic!("no integrated loudness for a −23 dBFS sine");
    };
    assert!((lufs + 23.0).abs() <= 0.3, "integrated {lufs} LUFS");
    let tp = audio.loudness.true_peak_dbtp;
    assert!((tp + 23.0).abs() <= 0.3, "true peak {tp} dBTP");
}

#[test]
fn hard_clipped_audio_fails() {
    let path = fixture("clipped.mov", &MASTER, |t| {
        let s = sine(t, 2.0);
        [s, s]
    });
    let report = check(&path);
    expect_finding(&report, CheckId::Clipping, Severity::Fail);
    expect_finding(&report, CheckId::TruePeak, Severity::Fail);
}

#[test]
fn silent_right_channel_fails() {
    let path = fixture("right_silent.mov", &MASTER, |t| [sine(t, AMP_23), 0.0]);
    let report = check(&path);
    let f = expect_finding(&report, CheckId::SilentChannel, Severity::Fail);
    assert!(f.detail.contains("right"), "detail: {}", f.detail);
}

#[test]
fn phase_inverted_stereo_fails() {
    let path = fixture("phase.mov", &MASTER, |t| {
        let s = sine(t, AMP_23);
        [s, -s]
    });
    let report = check(&path);
    expect_finding(&report, CheckId::ChannelCorrelation, Severity::Fail);
}

#[test]
fn audio_gap_and_black_frames_warn() {
    let video = Video {
        filter: Some(BLACK_MID),
        ..MASTER
    };
    // fixtures are cached by name, so a changed recipe needs a new name
    let path = fixture("gap_mid_black.mov", &video, |t| {
        let s = if (3.0..3.1).contains(&t) {
            0.0
        } else {
            sine(t, AMP_23)
        };
        [s, s]
    });
    let report = check(&path);

    let gap = expect_finding(&report, CheckId::Dropouts, Severity::Warn);
    assert!(
        gap.ranges.iter().any(|r| (2.95..=3.05).contains(&r.start)),
        "dropout ranges: {:?}",
        gap.ranges
    );

    let black = expect_finding(&report, CheckId::BlackFrames, Severity::Warn);
    assert!(
        black
            .ranges
            .iter()
            .any(|r| (r.start - 2.5).abs() <= 0.1 && (r.end - 3.5).abs() <= 0.1),
        "black ranges: {:?}",
        black.ranges
    );
}

#[test]
fn quiet_mix_fails_loudness() {
    let path = fixture("quiet.mov", &MASTER, |t| {
        let s = sine(t, db_to_amp(-45.0));
        [s, s]
    });
    let report = check(&path);
    expect_finding(&report, CheckId::Loudness, Severity::Fail);
}

#[test]
fn web_export_fails_codecs_and_rate() {
    let video = Video {
        rate: 50,
        filter: None,
        codec_args: &["-c:v", "mpeg4", "-c:a", "aac"],
    };
    let path = fixture("wrong.mp4", &video, |t| {
        let s = sine(t, AMP_23);
        [s, s]
    });
    let report = check(&path);
    expect_finding(&report, CheckId::FrameRate, Severity::Fail);
    expect_finding(&report, CheckId::VideoCodec, Severity::Fail);
    expect_finding(&report, CheckId::AudioCodec, Severity::Fail);
}

#[test]
fn a_still_picture_is_turned_away_politely() {
    let dir = fixture_dir();
    let png = dir.join("still.png");
    if !png.is_file() {
        let res = std::process::Command::new(tools().ffmpeg)
            .args([
                "-nostdin",
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=d=1:s=640x360",
                "-frames:v",
                "1",
            ])
            .arg(&png)
            .output();
        assert!(ok(res, "making a png").status.success());
    }
    let preset = ok(preflight_core::preset::load("festival-master"), "preset");
    let res = preflight_core::pipeline::check(
        &tools(),
        &png,
        &preflight_core::pipeline::Options::new(&preset),
        &|_| {},
        &std::sync::atomic::AtomicBool::new(false),
    );
    assert!(
        matches!(res, Err(preflight_core::Error::NotAFilm(_))),
        "{:?}",
        res.map(|r| r.verdict)
    );
}
