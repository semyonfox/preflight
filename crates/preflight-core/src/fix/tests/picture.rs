use super::*;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::fix::FixId;
use crate::fix::encode::encode;
use crate::fix::output::{Quality, picture_format};
use crate::fix::picture::{cinema_filters, deep, encoder_args, standard_rate, video_plan};
use crate::fix::size::estimated_size;
use crate::pipeline::{self, Options};
use crate::report::Report;
use crate::rules;
use crate::tools::{self, Tools};
use crate::types::AudioFacts;

#[test]
fn cinema_filters_crop_the_bars_then_cover_or_pad() {
    use crate::framing::Bars;
    let fit = |top: f64, size: (u32, u32), fill: bool| rules::CinemaFit {
        bars: Bars {
            top,
            bottom: top,
            left: 0.0,
            right: 0.0,
        },
        picture: (0, 0),
        shape: rules::Cinema::Scope,
        size,
        fill,
    };
    let scope = cinema_filters(&fit(0.125, (4096, 1716), true));
    assert!(scope[0].starts_with("crop=trunc(iw*1.000000/2)*2:trunc(ih*0.750000/2)*2"));
    assert_eq!(
        scope[1],
        "scale=4096:1716:force_original_aspect_ratio=increase,crop=4096:1716"
    );
    let flat = cinema_filters(&fit(0.0, (1998, 1080), false));
    assert_eq!(flat.len(), 2, "no crop without bars: {flat:?}");
    assert!(flat[0].ends_with("pad=1998:1080:-1:-1"), "{flat:?}");
}

#[test]
fn standard_rate_snaps_to_broadcast_rates() {
    assert_eq!(standard_rate(29.97), (30000, 1001));
    assert_eq!(standard_rate(24.3), (24, 1));
    assert_eq!(standard_rate(23.9), (24000, 1001));
    assert_eq!(standard_rate(58.2), (60000, 1001));
}

#[test]
fn prores_size_guess_is_in_the_right_ballpark() {
    // Sintel at 1024x436, 24 fps, came out at 5.5 GB for 888 s, sound
    // included
    let picture =
        |f: VideoFormat| 1024.0 * 436.0 * 24.0 * f.bits_per_pixel().unwrap_or(0.0) * 888.0 / 8.0;
    let (hq, lt) = (
        picture(VideoFormat::ProresHq),
        picture(VideoFormat::ProresLt),
    );
    assert!(lt < hq * 0.6, "LT should be well under HQ: {lt} vs {hq}");
    assert!((3.5e9..7.0e9).contains(&hq), "{hq}");
}

#[test]
fn re_encodes_follow_the_chosen_format_within_what_the_file_can_hold() {
    let master = preset("festival-master");
    let screener = preset("online-screener");
    let auto = Output::default();
    let lt = Output {
        video: VideoFormat::ProresLt,
        ..Output::default()
    };
    let hevc = Output {
        video: VideoFormat::Hevc,
        ..Output::default()
    };
    let deint = [FixId::Deinterlace];
    assert_eq!(
        picture_format(&deint, &master, false, &auto),
        VideoFormat::ProresHq
    );
    assert_eq!(
        picture_format(&deint, &screener, false, &auto),
        VideoFormat::H264
    );
    assert_eq!(
        picture_format(&deint, &master, false, &hevc),
        VideoFormat::Hevc
    );
    assert_eq!(
        picture_format(&[FixId::Prores], &master, false, &lt),
        VideoFormat::ProresLt
    );
    assert_eq!(
        picture_format(&[FixId::Prores], &master, false, &hevc),
        VideoFormat::ProresHq
    );
    assert_eq!(
        picture_format(&[FixId::H264], &screener, false, &hevc),
        VideoFormat::Hevc
    );
    assert_eq!(
        picture_format(&[FixId::H264], &master, false, &hevc),
        VideoFormat::H264
    );
    assert_eq!(
        picture_format(&deint, &master, true, &lt),
        VideoFormat::H264
    );
}

#[test]
fn quality_sets_the_crf() {
    let at = |quality| {
        let args = encoder_args(
            VideoFormat::H264,
            &Output {
                quality,
                ..Output::default()
            },
            false,
        );
        let i = args.iter().position(|a| a == "-crf").unwrap();
        args[i + 1].parse::<u32>().unwrap()
    };
    assert!(at(Quality::Best) < at(Quality::High));
    assert!(at(Quality::High) < at(Quality::Smaller));
    let hevc = encoder_args(VideoFormat::Hevc, &Output::default(), false);
    assert!(hevc.windows(2).any(|w| w[0] == "-tag:v" && w[1] == "hvc1"));
}

#[test]
fn a_deeper_master_keeps_ten_bits_in_hevc_only() {
    let v = |codec: &str, pix: &str| VideoFacts {
        codec: codec.into(),
        pix_fmt: Some(pix.into()),
        ..picture(1920, 1080, true)
    };
    assert!(deep(&v("prores", "yuv422p10le")));
    assert!(deep(&v("hevc", "yuv420p10le")));
    assert!(deep(&v("h264", "p010le")));
    assert!(deep(&v("dnxhd", "yuv422p10le")));
    assert!(!deep(&v("h264", "yuv410p")));
    assert!(!deep(&v("rawvideo", "nv12")));
    assert!(!deep(&v("h264", "yuv420p")));
    let pix = |format, deep| {
        let a = encoder_args(format, &Output::default(), deep);
        let i = a.iter().position(|x| x == "-pix_fmt").unwrap();
        a[i + 1].clone()
    };
    assert_eq!(pix(VideoFormat::Hevc, true), "yuv420p10le");
    assert_eq!(pix(VideoFormat::Hevc, false), "yuv420p");
    assert_eq!(pix(VideoFormat::H264, true), "yuv420p");
}

#[test]
fn an_odd_frame_is_padded_whenever_the_picture_is_re_encoded() {
    let master = preset("festival-master");
    let pads = |ids: &[FixId], v: &VideoFacts| {
        video_plan(ids, v, &master, false, &Output::default(), None)
            .filters
            .iter()
            .any(|f| f.starts_with("pad="))
    };
    let odd = picture(1919, 1080, true);
    assert!(pads(&[FixId::Deinterlace], &odd));
    assert!(!pads(&[FixId::Deinterlace], &picture(1920, 1080, true)));
    // square pixels can leave an odd side of their own
    assert!(pads(&[FixId::PixelAspect], &picture(720, 576, true)));
    assert!(!pads(&[FixId::FastStart], &odd));
}

#[test]
fn standard_definition_is_never_labelled_rec709() {
    let master = preset("festival-master");
    let tags = |v: &VideoFacts, ids: &[FixId]| {
        video_plan(ids, v, &master, false, &Output::default(), None).tag_bt709
    };
    assert!(tags(&picture(1920, 1080, false), &[FixId::Deinterlace]));
    assert!(!tags(&picture(720, 576, false), &[FixId::Deinterlace]));
    assert!(!tags(&picture(720, 480, false), &[FixId::ColorTags]));
}

#[test]
fn the_size_estimate_follows_what_gets_rewritten() {
    let master = preset("festival-master");
    let mut v = picture(1920, 1080, true);
    v.codec = "prores".into();
    v.bit_rate = Some(180_000_000);
    let facts = crate::types::FileFacts {
        path: PathBuf::from("/films/Night.mov"),
        container: "mov,mp4,m4a,3gp,3g2,mj2".into(),
        size_bytes: 13_700_000_000,
        bit_rate: None,
        duration: 600.0,
        video: Some(v),
        audio: vec![AudioFacts {
            stream_index: 1,
            audio_index: 0,
            codec: "pcm_s24le".into(),
            sample_rate: 48000,
            channels: 2,
            layout: Some("stereo".into()),
            bits_per_sample: Some(24),
            bit_rate: None,
            duration: Some(600.0),
            start_time: None,
        }],
        fast_start: None,
        subtitles: vec![],
    };
    let report = Report::new(&master, "test".into(), facts, None, None, vec![]);
    let out = Output::default();
    let gb =
        |ids: &[FixId]| estimated_size(&report, &master, ids, &out).map_or(0.0, |b| b as f64 / 1e9);
    let copied = gb(&[FixId::Loudness]);
    assert!((copied - 13.67).abs() < 0.05, "{copied}");
    // re-encoded as ProRes 422 HQ, about 3.5 bits a pixel: 181 Mb/s at
    // 1080p25, close to this original
    let redone = gb(&[FixId::Deinterlace]);
    assert!((redone - 13.78).abs() < 0.05, "{redone}");
    let small = Output {
        video: VideoFormat::H264,
        ..Output::default()
    };
    let h264 = estimated_size(&report, &master, &[FixId::Deinterlace], &small)
        .map_or(0.0, |b| b as f64 / 1e9);
    assert!(h264 < 1.5 && h264 > 0.3, "{h264}");
}

fn picture_hash(tools: &Tools, path: &Path) -> String {
    let out = tools::command(&tools.ffmpeg)
        .args(["-nostdin", "-loglevel", "error", "-i"])
        .arg(path)
        .args(["-map", "0:v", "-c", "copy", "-f", "streamhash", "-"])
        .output()
        .expect("ffmpeg hashes the picture");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn a_second_pass_copies_the_picture_the_first_encoded() {
    let Ok(tools) = Tools::locate() else {
        return;
    };
    let dir = crate::tools::test_scratch("second-pass");
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("film.mov");
    let made = tools::command(&tools.ffmpeg)
        .args(["-nostdin", "-loglevel", "error", "-y"])
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=3:size=640x360:rate=25",
        ])
        .args([
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=3:sample_rate=48000",
        ])
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
        ])
        .args(["-c:a", "pcm_s24le", "-shortest"])
        .arg(&src)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    assert!(made, "ffmpeg couldn't make the test film");
    let preset = crate::preset::load("online-screener").unwrap();
    let never = AtomicBool::new(false);
    let report = pipeline::check(&tools, &src, &Options::new(&preset), &|_| {}, &never).unwrap();
    let v = report.file.video.as_ref().unwrap();
    let plan = video_plan(&[FixId::H264], v, &preset, false, &Output::default(), None);
    assert!(plan.encode.is_some());
    let run = |picture_from: Option<&Path>, out: &Path| {
        encode(
            &tools,
            &report,
            None,
            None,
            Some(&plan),
            picture_from,
            None,
            out,
            false,
            false,
            None,
            &|_| {},
            &never,
        )
        .unwrap();
    };
    // a fresh encode of the film would match this, so the picture to
    // copy comes from a different film: only a copy can match it
    let fresh = dir.join("fresh.mov");
    run(None, &fresh);
    let other = dir.join("other.mov");
    let made = tools::command(&tools.ffmpeg)
        .args(["-nostdin", "-loglevel", "error", "-y"])
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc2=duration=3:size=640x360:rate=25",
        ])
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&other)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    assert!(made, "ffmpeg couldn't make the other film");
    let second = dir.join("second.mov");
    run(Some(&other), &second);
    let copied = picture_hash(&tools, &second);
    assert!(copied.contains("SHA256"), "{copied}");
    assert_eq!(
        copied,
        picture_hash(&tools, &other),
        "the picture wasn't copied"
    );
    assert_ne!(copied, picture_hash(&tools, &fresh));
    let _ = std::fs::remove_dir_all(&dir);
}
