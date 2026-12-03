//! the fix button end to end: build a broken film, fix it, check the copy

mod common;

use std::f64::consts::TAU;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use common::*;
use preflight_core::Error;
use preflight_core::estimate::Loss;
use preflight_core::fix::{self, FileType, FixId, Output, Quality, VideoFormat};
use preflight_core::preset;
use preflight_core::report::Report;
use preflight_core::types::{CheckId, Severity};

/// a private copy of a fixture under its plain name (without the recipe
/// hash), in a folder of this process's own, so fixed files from parallel
/// tests, earlier runs and other test runs never collide
fn workspace(fixture: &Path, test: &str) -> PathBuf {
    sweep_old_workspaces();
    let dir = fixture_dir().join(format!("work-{}-{test}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    ok(fs::create_dir_all(&dir), "making the work dir");
    let stem = fixture
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let plain = stem.rsplit_once('-').map_or(stem.as_str(), |(a, _)| a);
    let ext = fixture
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    let copy = dir.join(format!("{plain}.{ext}"));
    ok(fs::copy(fixture, &copy), "copying the fixture");
    copy
}

/// work dirs of test runs that have finished, which would otherwise pile
/// up a fixed copy per test per run in the fixture dir (a tmpfs here)
fn sweep_old_workspaces() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let Ok(entries) = fs::read_dir(fixture_dir()) else {
            return;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(pid) = name
                .strip_prefix("work-")
                .and_then(|rest| rest.split_once('-'))
                .and_then(|(pid, _)| pid.parse::<u32>().ok())
            else {
                continue;
            };
            if cfg!(target_os = "linux") && !Path::new("/proc").join(pid.to_string()).exists() {
                let _ = fs::remove_dir_all(e.path());
            }
        }
    });
}

/// a fingerprint of a whole file, to prove the original wasn't touched
fn content(path: &Path) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    ok(fs::read(path), "reading a file").hash(&mut h);
    h.finish()
}

/// the picture's packets, hashed: equal for a stream copy, different for a
/// re-encode however similar it looks
fn picture_hash(path: &Path) -> String {
    let out = std::process::Command::new(tools().ffmpeg)
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-c", "copy", "-f", "streamhash", "-"])
        .output();
    let out = ok(out, "hashing the picture");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn web_fixture() -> PathBuf {
    let video = Video {
        rate: 25,
        filter: None,
        codec_args: &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"],
    };
    fixture("fix_web.mp4", &video, |t| {
        let s = sine(t, AMP_23);
        [s, s]
    })
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = ok(fs::read_dir(dir), "listing the work dir")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// fixes with exactly `ids` and returns the before and after reports
fn fix_with(path: &Path, preset_id: &str, ids: &[FixId]) -> (Report, Report, PathBuf) {
    fix_as(path, preset_id, ids, &Output::default())
}

fn fix_as(
    path: &Path,
    preset_id: &str,
    ids: &[FixId],
    output: &Output,
) -> (Report, Report, PathBuf) {
    let tools = tools();
    let preset = ok(preset::load(preset_id), "loading the preset");
    let before = check_with(path, preset_id);
    let offered: Vec<FixId> = fix::options(&before, &preset)
        .iter()
        .map(|o| o.id)
        .collect();
    for id in ids {
        assert!(
            offered.contains(id),
            "{id:?} wasn't offered; offered {offered:?}\n{}",
            before.to_text()
        );
    }
    let out = fix::output_path_for(path, &before, &preset, output);
    let original = content(path);
    let after = ok(
        fix::apply_with(
            &tools,
            &before,
            &preset,
            ids,
            &out,
            output,
            &|_| {},
            &AtomicBool::new(false),
        ),
        "fixing",
    );
    assert_eq!(after.file.path, out, "the report is for the fixed copy");
    assert!(out.is_file(), "no fixed file at {}", out.display());
    assert_eq!(content(path), original, "the original changed");
    for dir in [path.parent(), out.parent()].into_iter().flatten() {
        assert!(
            files_in(dir).iter().all(|n| !n.contains(".partial.")),
            "a partial file was left behind: {:?}",
            files_in(dir)
        );
    }
    (before, after, out)
}

/// fix_as for fixes the planner wouldn't offer on its own, such as a
/// re-encode of a picture that's already H.264
fn fix_as_unchecked(
    path: &Path,
    preset_id: &str,
    ids: &[FixId],
    output: &Output,
) -> (Report, Report, PathBuf) {
    let tools = tools();
    let preset = ok(preset::load(preset_id), "loading the preset");
    let before = check_with(path, preset_id);
    let out = fix::output_path_for(path, &before, &preset, output);
    let after = ok(
        fix::apply_with(
            &tools,
            &before,
            &preset,
            ids,
            &out,
            output,
            &|_| {},
            &AtomicBool::new(false),
        ),
        "fixing",
    );
    for dir in [path.parent(), out.parent()].into_iter().flatten() {
        assert!(
            files_in(dir).iter().all(|n| !n.contains(".partial.")),
            "a partial file was left behind: {:?}",
            files_in(dir)
        );
    }
    (before, after, out)
}

fn has(report: &Report, check: CheckId) -> bool {
    report
        .findings
        .iter()
        .any(|f| f.check == check && f.severity >= Severity::Warn)
}

#[test]
fn too_loud_mix_comes_down_to_target_with_peaks_in_bounds() {
    // -9 dBFS sine in both channels: about -9 LUFS, peaks near -9 dBTP
    let src = fixture("fix_loud.mov", &MASTER, |t| {
        let s = sine(t, db_to_amp(-9.0));
        [s, s]
    });
    let path = workspace(&src, "loud");
    let tools = tools();
    let preset = ok(preset::load("festival-master"), "preset");
    let mut before = check_with(&path, "festival-master");
    // a mark only the original's picture measurements carry: if the re-check
    // decoded the picture again, it would be gone
    if let Some(p) = before.picture.as_mut() {
        p.damage.examples.push("sentinel".into());
    }
    let out = fix::output_path(&path, &before, &preset);
    let after = ok(
        fix::apply(
            &tools,
            &before,
            &preset,
            &[FixId::Loudness],
            &out,
            &|_| {},
            &AtomicBool::new(false),
        ),
        "fixing",
    );
    assert!(has(&before, CheckId::Loudness));
    let l = after.audio.as_ref().map(|a| a.loudness.clone());
    let l = l.unwrap_or_else(|| panic!("no audio after fixing:\n{}", after.to_text()));
    let i = l.integrated_lufs.unwrap_or(f64::NAN);
    assert!(
        (i + 23.0).abs() < 0.3,
        "integrated {i}\n{}",
        after.to_text()
    );
    assert!(l.true_peak_dbtp <= -1.0, "true peak {}", l.true_peak_dbtp);
    // the picture was copied, so the re-check kept its measurements rather
    // than decoding it again
    let sentinel = after
        .picture
        .as_ref()
        .is_some_and(|p| p.damage.examples.iter().any(|e| e == "sentinel"));
    assert!(sentinel, "the picture was measured again");
    assert_eq!(
        after.verdict,
        preflight_core::types::Verdict::Pass,
        "{}",
        after.to_text()
    );
    assert_eq!(
        out.file_name().map(|n| n.to_string_lossy().into_owned()),
        Some("fix_loud - fixed.mov".into())
    );
    // the picture was copied, not re-encoded
    assert_eq!(picture_hash(&path), picture_hash(&out));
}

#[test]
fn quiet_mix_with_hot_peaks_gets_a_limiter() {
    // quiet bed with loud clicks: raising it to -23 would push the clicks
    // far over -1 dBTP, so the fix has to limit them
    let src = fixture("fix_quiet_peaky.mov", &MASTER, |t| {
        let bed = sine(t, db_to_amp(-36.0));
        let click = if (t * 2.0).fract() < 0.002 { 0.5 } else { 0.0 };
        [bed + click, bed + click]
    });
    let path = workspace(&src, "peaky");
    let (_, after, _) = fix_with(&path, "festival-master", &[FixId::Loudness]);
    let l = after.audio.as_ref().map(|a| a.loudness.clone());
    let l = l.unwrap_or_else(|| panic!("no audio after fixing"));
    let i = l.integrated_lufs.unwrap_or(f64::NAN);
    assert!(
        (i + 23.0).abs() < 1.0,
        "integrated {i}\n{}",
        after.to_text()
    );
    assert!(
        l.true_peak_dbtp <= -1.0,
        "true peak {}\n{}",
        l.true_peak_dbtp,
        after.to_text()
    );
}

#[test]
fn silent_right_channel_is_filled_from_the_left() {
    let src = fixture("fix_right_silent.mov", &MASTER, |t| [sine(t, AMP_23), 0.0]);
    let path = workspace(&src, "fill");
    let (before, after, _) = fix_with(&path, "festival-master", &[FixId::FillRight]);
    assert!(has(&before, CheckId::SilentChannel));
    let preset = ok(preset::load("festival-master"), "preset");
    let offer = fix::options(&before, &preset);
    let fill = offer.iter().find(|o| o.id == FixId::FillRight);
    let covers = fill.map(|o| o.covers.clone()).unwrap_or_default();
    assert!(
        !covers.is_empty()
            && covers
                .iter()
                .all(|&i| before.findings[i].severity == Severity::Fail),
        "{covers:?}"
    );
    assert!(!has(&after, CheckId::SilentChannel), "{}", after.to_text());
    assert!(!has(&after, CheckId::ChannelBalance), "{}", after.to_text());
}

#[test]
fn inverted_right_channel_is_flipped_back() {
    let src = fixture("fix_phase.mov", &MASTER, |t| {
        let s = sine(t, AMP_23);
        [s, -s]
    });
    let path = workspace(&src, "phase");
    let (before, after, _) = fix_with(&path, "festival-master", &[FixId::FlipPolarity]);
    assert!(has(&before, CheckId::ChannelCorrelation));
    assert!(
        !has(&after, CheckId::ChannelCorrelation),
        "{}",
        after.to_text()
    );
}

fn sound_level(report: &Report) -> (f64, f64) {
    let a = report.audio.as_ref();
    let a = a.unwrap_or_else(|| panic!("no audio:\n{}", report.to_text()));
    let balance = a
        .channels
        .stereo
        .as_ref()
        .map_or(f64::NAN, |s| s.balance_db);
    (balance, a.loudness.integrated_lufs.unwrap_or(f64::NAN))
}

#[test]
fn leaning_mix_is_evened_out_at_the_same_loudness() {
    // a 1 kHz sine on the left and its quadrature on the right, the right
    // 8 dB down, together at -23 LUFS: on target, but leaning left
    let (gl, gr) = (1.314, 1.314 * db_to_amp(-8.0));
    let src = fixture("fix_lean.mov", &MASTER, |t| {
        let q = sine(t + 0.25 / 1000.0, AMP_23);
        [sine(t, AMP_23) * gl, q * gr]
    });
    let path = workspace(&src, "lean");
    let (before, after, _) = fix_with(&path, "festival-master", &[FixId::Balance]);
    let (b, i) = sound_level(&before);
    assert!((b - 8.0).abs() < 0.3 && (i + 23.0).abs() < 0.3, "{b} {i}");
    expect_finding(&before, CheckId::ChannelBalance, Severity::Fail);
    let preset = ok(preset::load("festival-master"), "preset");
    let offer = fix::options(&before, &preset);
    let offer = offer.iter().find(|o| o.id == FixId::Balance);
    // it clears a Fail, so it's ticked
    assert!(offer.is_some_and(|o| o.recommended), "{offer:?}");

    let (b, i) = sound_level(&after);
    assert!(b.abs() < 0.3, "balance {b}\n{}", after.to_text());
    // turning the right up alone would have made it 2.4 LU louder
    assert!(
        (i + 23.0).abs() < 0.3,
        "integrated {i}\n{}",
        after.to_text()
    );
    assert!(!has(&after, CheckId::ChannelBalance), "{}", after.to_text());
    assert!(!has(&after, CheckId::Loudness), "{}", after.to_text());
}

#[test]
fn evening_out_a_hot_mix_limits_instead_of_turning_the_loud_side_down() {
    // left peaks at -0.5 dBFS, right 10 dB under: turned up, the right
    // peaks over -1 dBTP too, so the limiter has to catch it
    let src = fixture("fix_lean_hot.mov", &MASTER, |t| {
        let q = sine(t + 0.25 / 1000.0, db_to_amp(-10.5));
        [sine(t, db_to_amp(-0.5)), q]
    });
    let path = workspace(&src, "lean-hot");
    let (before, after, _) = fix_with(&path, "festival-master", &[FixId::Balance]);
    let preset = ok(preset::load("festival-master"), "preset");
    let offer = fix::options(&before, &preset);
    let offer = offer.iter().find(|o| o.id == FixId::Balance);
    assert!(
        offer.is_some_and(|o| o.description.contains("limiter")),
        "{offer:?}"
    );
    let (b, _) = sound_level(&after);
    assert!(b.abs() < 1.0, "balance {b}\n{}", after.to_text());
    let tp = after
        .audio
        .as_ref()
        .map_or(f64::NAN, |a| a.loudness.true_peak_dbtp);
    assert!(tp <= -1.0, "true peak {tp}\n{}", after.to_text());
    assert!(!has(&after, CheckId::ChannelBalance), "{}", after.to_text());
}

/// 20 s: the same tone on both sides, except 5 s to 15 s where the left
/// talks in 1.5 s bursts over room tone and the right only has room tone at
/// `room_db` relative to the left's, plus `right`
fn one_sided_film(name: &str, room_db: f64, right: fn(f64) -> f64) -> PathBuf {
    fixture_for(name, &LIGHT, 20.0, move |t| {
        // three unrelated low tones read as a steady -55 dBFS hiss
        let room =
            0.0012 * ((TAU * 97.0 * t).sin() + (TAU * 331.0 * t).sin() + (TAU * 1201.0 * t).sin());
        if (5.0..15.0).contains(&t) {
            let talking = (t - 5.0) % 2.5 < 1.5;
            let voice = if talking { sine(t, AMP_23 * 1.4) } else { 0.0 };
            [voice + room, right(t) + room * db_to_amp(room_db)]
        } else {
            let s = sine(t, AMP_23);
            [s, s]
        }
    })
}

#[test]
fn room_tone_stretch_is_centred_and_the_rest_left_alone() {
    let src = one_sided_film("fix_one_sided.mov", -1.0, |_| 0.0);
    let path = workspace(&src, "one-sided");
    let (before, after, _) = fix_with(&path, "festival-master", &[FixId::CentreOneSided]);
    let f = expect_finding(&before, CheckId::OneSided, Severity::Warn);
    assert_eq!(
        f.title,
        "Sound on one side in places",
        "{}",
        before.to_text()
    );
    assert_eq!(f.ranges.len(), 1, "{:?}", f.ranges);
    assert!((f.ranges[0].start - 5.0).abs() < 0.5 && (f.ranges[0].end - 15.0).abs() < 1.5);
    let preset = ok(preset::load("festival-master"), "preset");
    let offer = fix::options(&before, &preset);
    let offer = offer.iter().find(|o| o.id == FixId::CentreOneSided);
    // a Warn, so offered but not ticked
    assert!(offer.is_some_and(|o| !o.recommended), "{offer:?}");
    let covers = offer.map(|o| o.covers.clone()).unwrap_or_default();
    assert_eq!(covers.len(), 1, "{covers:?}");
    assert_eq!(before.findings[covers[0]].title, f.title);

    assert!(!has(&after, CheckId::OneSided), "{}", after.to_text());
    let a = after.audio.as_ref().map(|a| a.channels.clone());
    let a = a.unwrap_or_else(|| panic!("no audio after"));
    assert!(a.one_sided.is_empty(), "{:?}", a.one_sided);
    // the centred tone outside the stretch is as loud as it was
    let (_, before_i) = sound_level(&before);
    let (_, after_i) = sound_level(&after);
    assert!((before_i - after_i).abs() < 0.5, "{before_i} → {after_i}");
}

#[test]
fn faint_room_tone_is_centred_not_called_a_dropout() {
    // the right's room tone at about -68 dBFS, under the line where a side
    // counts as carrying sound
    let src = one_sided_film("fix_one_sided_faint.mov", -11.5, |_| 0.0);
    let path = workspace(&src, "one-sided-faint");
    let (before, after, _) = fix_with(&path, "festival-master", &[FixId::CentreOneSided]);
    let f = expect_finding(&before, CheckId::OneSided, Severity::Warn);
    assert!(
        f.detail.contains("right only faint room tone"),
        "{}",
        before.to_text()
    );
    assert!(
        !has(&before, CheckId::SilentChannel),
        "{}",
        before.to_text()
    );
    assert!(!has(&after, CheckId::OneSided), "{}", after.to_text());
    assert!(!has(&after, CheckId::SilentChannel), "{}", after.to_text());
}

#[test]
fn a_busy_quiet_side_is_left_to_the_editor() {
    // the right carries its own quieter, moving sound: maybe music, maybe
    // an effect, not something to fold into the middle
    let src = one_sided_film("fix_one_sided_busy.mov", -1.0, |t| {
        let swell = 0.5 + 0.5 * (TAU * 0.4 * t).sin();
        0.02 * swell * (TAU * 440.0 * t).sin()
    });
    let before = check(&src);
    let f = expect_finding(&before, CheckId::OneSided, Severity::Warn);
    assert_eq!(
        f.title,
        "One side much quieter in places",
        "{}",
        before.to_text()
    );
    let preset = ok(preset::load("festival-master"), "preset");
    assert!(
        fix::options(&before, &preset)
            .iter()
            .all(|o| o.id != FixId::CentreOneSided && o.id != FixId::Balance),
        "{:?}",
        fix::options(&before, &preset)
    );
}

#[test]
fn web_export_becomes_prores_with_pcm_and_tags() {
    let src = web_fixture();
    let path = workspace(&src, "web");
    let (before, after, out) = fix_with(
        &path,
        "festival-master",
        &[FixId::AudioPcm, FixId::Prores, FixId::ColorTags],
    );
    assert!(has(&before, CheckId::VideoCodec) && has(&before, CheckId::AudioCodec));
    assert!(
        out.extension().is_some_and(|e| e == "mov"),
        "{}",
        out.display()
    );
    let v = after
        .file
        .video
        .as_ref()
        .map(|v| (v.codec.clone(), v.color_primaries.clone()));
    assert_eq!(v, Some(("prores".into(), Some("bt709".into()))));
    assert_eq!(after.file.audio[0].codec, "pcm_s24le");
    assert!(!has(&after, CheckId::VideoCodec), "{}", after.to_text());
    assert!(!has(&after, CheckId::AudioCodec), "{}", after.to_text());
    assert!(!has(&after, CheckId::ColorTags), "{}", after.to_text());
    // the starved H.264 is still starved inside the ProRes
    if has(&before, CheckId::Bitrate) {
        let carried = after.findings.iter().find(|f| f.check == CheckId::Bitrate);
        let carried =
            carried.unwrap_or_else(|| panic!("bitrate warning lost:\n{}", after.to_text()));
        assert!(
            carried.detail.starts_with("In the original export"),
            "{}",
            carried.detail
        );
    }
}

#[test]
fn colour_tags_are_added_without_re_encoding() {
    let video = Video {
        rate: 25,
        filter: None,
        codec_args: &["-c:v", "prores_ks", "-profile:v", "3", "-c:a", "pcm_s24le"],
    };
    let src = fixture("fix_untagged.mov", &video, |t| {
        let s = sine(t, AMP_23);
        [s, s]
    });
    let path = workspace(&src, "tags");
    let (before, after, _) = fix_with(&path, "festival-master", &[FixId::ColorTags]);
    assert!(has(&before, CheckId::ColorTags));
    assert!(!has(&after, CheckId::ColorTags), "{}", after.to_text());
    let bitrate = |r: &Report| r.file.video.as_ref().and_then(|v| v.bit_rate);
    // a stream copy keeps the exact same bitrate
    assert_eq!(bitrate(&before), bitrate(&after));
}

#[test]
fn cancelling_leaves_nothing_behind() {
    let src = fixture("fix_cancel.mov", &MASTER, |t| {
        let s = sine(t, db_to_amp(-9.0));
        [s, s]
    });
    let path = workspace(&src, "cancel");
    let tools = tools();
    let preset = ok(preset::load("festival-master"), "preset");
    let before = check_with(&path, "festival-master");
    let out = fix::output_path(&path, &before, &preset);
    let cancel = AtomicBool::new(true);
    let res = fix::apply(
        &tools,
        &before,
        &preset,
        &[FixId::Loudness],
        &out,
        &|_| {},
        &cancel,
    );
    assert!(matches!(res, Err(Error::Cancelled)), "{res:?}");
    let dir = path.parent().unwrap_or(Path::new("."));
    assert_eq!(files_in(dir), vec!["fix_cancel.mov".to_string()]);
}

#[test]
fn second_fix_does_not_overwrite_the_first() {
    let src = fixture("fix_twice.mov", &MASTER, |t| {
        let s = sine(t, db_to_amp(-9.0));
        [s, s]
    });
    let path = workspace(&src, "twice");
    let (_, _, first) = fix_with(&path, "festival-master", &[FixId::Loudness]);
    let (_, _, second) = fix_with(&path, "festival-master", &[FixId::Loudness]);
    assert_ne!(first, second);
    assert!(first.is_file() && second.is_file());
    assert!(
        second
            .to_string_lossy()
            .ends_with("fix_twice - fixed 2.mov")
    );
}

#[test]
fn ntsc_rate_conforms_to_24_and_stays_in_sync() {
    let video = Video {
        rate: 24,
        filter: None,
        codec_args: &[
            "-r",
            "24000/1001",
            "-c:v",
            "prores_ks",
            "-profile:v",
            "3",
            "-pix_fmt",
            "yuv422p10le",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-colorspace",
            "bt709",
            "-c:a",
            "pcm_s24le",
        ],
    };
    let src = fixture("fix_ntsc.mov", &video, |t| {
        let s = sine(t, AMP_23);
        [s, s]
    });
    let path = workspace(&src, "conform");
    let (before, after, _) = fix_with(&path, "festival-master", &[FixId::Conform]);
    assert!(has(&before, CheckId::FrameRate), "{}", before.to_text());
    assert!(!has(&after, CheckId::FrameRate), "{}", after.to_text());
    let v = after.file.video.as_ref().map(|v| v.frame_rate);
    assert_eq!(v.map(|r| (r.num, r.den)), Some((24, 1)));
    // picture and sound both 0.1% shorter, still together
    let a = after.audio.as_ref().map(|a| a.duration).unwrap_or_default();
    let v = after
        .file
        .video
        .as_ref()
        .and_then(|v| v.duration)
        .unwrap_or_default();
    assert!((a - v).abs() < 0.05, "audio {a} video {v}");
    assert!(
        after.file.duration < before.file.duration,
        "{} vs {}",
        after.file.duration,
        before.file.duration
    );
}

#[test]
fn mains_hum_is_notched_out() {
    // room tone with a 50 Hz buzz and its harmonics, like a lav near a cable
    let src = fixture("fix_hum.mov", &MASTER, |t| {
        // rem_euclid keeps the noise in [-1, 1) around zero: fract() kept
        // the sign and left a DC offset in the room tone
        let n = ((t * 7919.0).sin() * 43758.5453).rem_euclid(1.0) * 2.0 - 1.0;
        let a = db_to_amp(-40.0);
        let buzz = a * (std::f64::consts::TAU * 50.0 * t).sin()
            + a * 0.5 * (std::f64::consts::TAU * 100.0 * t).sin()
            + a * 0.3 * (std::f64::consts::TAU * 150.0 * t).sin();
        let s = n * db_to_amp(-30.0) + buzz + sine(t, AMP_23);
        [s, s]
    });
    let path = workspace(&src, "hum");
    let (before, after, _) = fix_with(&path, "festival-master", &[FixId::Dehum]);
    assert!(has(&before, CheckId::Hum), "{}", before.to_text());
    // the fixture carries hum and nothing else it could be blamed on
    assert!(!has(&before, CheckId::DcOffset), "{}", before.to_text());
    assert!(!has(&after, CheckId::Hum), "{}", after.to_text());
}

#[test]
fn chosen_prores_flavour_and_folder_are_used() {
    let src = web_fixture();
    let path = workspace(&src, "flavour");
    let folder = path.parent().unwrap_or(Path::new(".")).join("fixed copies");
    ok(fs::create_dir_all(&folder), "making the output folder");
    let output = Output {
        video: VideoFormat::ProresLt,
        folder: Some(folder.clone()),
        ..Output::default()
    };
    let (_, after, out) = fix_as(
        &path,
        "festival-master",
        &[FixId::AudioPcm, FixId::Prores],
        &output,
    );
    assert_eq!(out.parent(), Some(folder.as_path()));
    let v = after
        .file
        .video
        .as_ref()
        .map(|v| (v.codec.clone(), v.profile.clone()));
    assert_eq!(v, Some(("prores".into(), Some("LT".into()))));
}

#[test]
fn screener_can_be_written_as_hevc_in_mp4() {
    let src = fixture("fix_to_hevc.mov", &MASTER, |t| {
        let s = sine(t, AMP_23);
        [s, s]
    });
    let path = workspace(&src, "hevc");
    let output = Output {
        video: VideoFormat::Hevc,
        file_type: FileType::Mp4,
        ..Output::default()
    };
    let (before, after, out) = fix_as(&path, "online-screener", &[FixId::H264], &output);
    assert!(has(&before, CheckId::VideoCodec));
    assert!(
        out.extension().is_some_and(|e| e == "mp4"),
        "{}",
        out.display()
    );
    let v = after.file.video.as_ref().expect("a picture");
    assert_eq!(v.codec, "hevc");
    // a 10-bit master stays 10-bit, so its gradients don't band
    assert_eq!(v.pix_fmt.as_deref(), Some("yuv420p10le"));
    assert_eq!(v.profile.as_deref(), Some("Main 10"));
    // the master's pcm can't ride along in an mp4
    assert_eq!(after.file.audio[0].codec, "aac");
    assert!(!has(&after, CheckId::VideoCodec), "{}", after.to_text());
}

#[test]
fn dc_offset_and_a_late_index_are_fixed_and_the_picture_is_copied() {
    let video = Video {
        rate: 25,
        filter: None,
        codec_args: &[
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "pcm_s16le",
        ],
    };
    // ffmpeg writes a mov's index at the end unless asked not to
    let src = fixture("fix_dc_slow.mov", &video, |t| {
        let s = sine(t, AMP_23) + 0.03;
        [s, s]
    });
    let path = workspace(&src, "dc");
    let (before, after, _) = fix_with(
        &path,
        "online-screener",
        &[FixId::RemoveDc, FixId::FastStart],
    );
    assert!(has(&before, CheckId::DcOffset), "{}", before.to_text());
    let noted = |r: &Report| r.findings.iter().any(|f| f.check == CheckId::FastStart);
    assert!(noted(&before), "{}", before.to_text());
    assert!(!has(&after, CheckId::DcOffset), "{}", after.to_text());
    assert!(!noted(&after), "{}", after.to_text());
    let bitrate = |r: &Report| r.file.video.as_ref().and_then(|v| v.bit_rate);
    assert_eq!(bitrate(&before), bitrate(&after));
}

/// apply with a progress hook that cancels the moment `stage` begins, and
/// prove nothing was left beside the film: no hidden partial copy, no raw
/// sound file
fn cancel_during(stage: preflight_core::pipeline::Stage, test: &str) {
    let src = fixture("fix_quiet_peaky.mov", &MASTER, |t| {
        let bed = sine(t, db_to_amp(-36.0));
        let click = if (t * 2.0).fract() < 0.002 { 0.5 } else { 0.0 };
        [bed + click, bed + click]
    });
    let path = workspace(&src, test);
    let tools = tools();
    let preset = ok(preset::load("festival-master"), "preset");
    let before = check_with(&path, "festival-master");
    let out = fix::output_path(&path, &before, &preset);
    let cancel = AtomicBool::new(false);
    let seen = AtomicBool::new(false);
    let res = fix::apply(
        &tools,
        &before,
        &preset,
        // the limiter needs the shaped sound kept, which is the file most
        // likely to be left behind
        &[FixId::Loudness, FixId::SampleRate],
        &out,
        &|p| {
            if p.stage == stage {
                seen.store(true, std::sync::atomic::Ordering::SeqCst);
                cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        },
        &cancel,
    );
    assert!(seen.into_inner(), "never reached {stage:?}");
    assert!(matches!(res, Err(Error::Cancelled)), "{res:?}");
    let dir = path.parent().unwrap_or(Path::new("."));
    assert_eq!(files_in(dir), vec!["fix_quiet_peaky.mov".to_string()]);
}

#[test]
fn cancelling_while_measuring_leaves_nothing_behind() {
    cancel_during(preflight_core::pipeline::Stage::Measure, "cancel-measure");
}

#[test]
fn cancelling_while_rechecking_leaves_nothing_behind() {
    cancel_during(preflight_core::pipeline::Stage::Recheck, "cancel-recheck");
}

/// six seconds of 5.1: tones on left, centre and the surrounds, the right
/// set by `right`, the LFE empty
fn five_one(name: &str, gain_db: f64, right: fn(f64, f64) -> f64) -> PathBuf {
    let g = db_to_amp(gain_db);
    let sound = wav(name, DURATION_S, 6, move |t| {
        let tone = |f: f64| g * (TAU * f * t).sin();
        vec![
            tone(440.0),
            right(t, g),
            tone(1000.0),
            0.0,
            tone(330.0),
            tone(550.0),
        ]
    });
    film(name, &MASTER, DURATION_S, &[(sound, Some("5.1"))])
}

fn channels_of(report: &Report) -> (u16, Option<String>) {
    let a = &report.file.audio[0];
    (a.channels, a.layout.clone())
}

#[test]
fn loudness_on_five_one_keeps_all_six_channels() {
    let src = five_one("fix_51_loud.mov", -12.0, |t, g| g * (TAU * 660.0 * t).sin());
    let path = workspace(&src, "51-loud");
    let (before, after, _) = fix_with(&path, "festival-master", &[FixId::Loudness]);
    assert!(has(&before, CheckId::Loudness), "{}", before.to_text());
    assert_eq!(channels_of(&after), (6, Some("5.1".into())));
    let (_, i) = sound_level(&after);
    assert!(
        (i + 23.0).abs() < 0.3,
        "integrated {i}\n{}",
        after.to_text()
    );
}

#[test]
fn filling_a_silent_front_right_keeps_the_centre_and_surrounds() {
    let src = five_one("fix_51_fill.mov", -20.0, |_, _| 0.0);
    let path = workspace(&src, "51-fill");
    let (before, after, _) = fix_with(&path, "festival-master", &[FixId::FillRight]);
    assert!(has(&before, CheckId::SilentChannel), "{}", before.to_text());
    assert!(!has(&after, CheckId::SilentChannel), "{}", after.to_text());
    assert_eq!(channels_of(&after), (6, Some("5.1".into())));
    let level = |r: &Report, c: usize| {
        r.audio
            .as_ref()
            .map_or(f64::NAN, |a| a.channels.per_channel[c].rms_dbfs)
    };
    // the dialogue channel and the surrounds come through untouched
    for c in [2, 4, 5] {
        assert!(
            (level(&before, c) - level(&after, c)).abs() < 0.1,
            "channel {c}"
        );
    }
    // and moving the left onto two speakers doesn't make the film louder
    let (_, a) = sound_level(&before);
    let (_, b) = sound_level(&after);
    assert!((a - b).abs() < 0.3, "{a} → {b}");
}

#[test]
fn a_hot_five_one_folded_to_stereo_is_limited() {
    // every channel near full scale: the fold-down adds them up
    let src = five_one("fix_51_hot.mov", -2.0, |t, g| g * (TAU * 660.0 * t).sin());
    let path = workspace(&src, "51-down");
    let (before, after, _) = fix_with(&path, "online-screener", &[FixId::Downmix]);
    assert!(has(&before, CheckId::ChannelLayout), "{}", before.to_text());
    assert_eq!(channels_of(&after), (2, Some("stereo".into())));
    let tp = after
        .audio
        .as_ref()
        .map_or(f64::NAN, |a| a.loudness.true_peak_dbtp);
    assert!(tp <= -1.0, "true peak {tp}\n{}", after.to_text());
}

#[test]
fn conforming_keeps_a_second_sound_track_in_step() {
    let video = Video {
        rate: 24,
        filter: None,
        codec_args: &[
            "-r",
            "24000/1001",
            "-c:v",
            "prores_ks",
            "-profile:v",
            "3",
            "-pix_fmt",
            "yuv422p10le",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-colorspace",
            "bt709",
            "-c:a",
            "pcm_s24le",
        ],
    };
    let mix = wav("fix_ntsc_two_mix", DURATION_S, 2, |t| {
        vec![sine(t, AMP_23); 2]
    });
    let me = wav("fix_ntsc_two_me", DURATION_S, 2, |t| {
        vec![sine(t, AMP_23 * 0.5); 2]
    });
    let src = film(
        "fix_ntsc_two.mov",
        &video,
        DURATION_S,
        &[(mix, Some("stereo")), (me, Some("stereo"))],
    );
    let path = workspace(&src, "conform-two");
    let (_, after, _) = fix_with(&path, "festival-master", &[FixId::Conform]);
    let v = after
        .file
        .video
        .as_ref()
        .and_then(|v| v.duration)
        .unwrap_or_default();
    assert_eq!(after.file.audio.len(), 2);
    for a in &after.file.audio {
        let d = a.duration.unwrap_or_default();
        assert!(
            (d - v).abs() < 0.05,
            "track {} runs {d}, picture {v}",
            a.audio_index
        );
    }
}

#[test]
fn asking_for_mp4_still_writes_prores_and_pcm_as_mov() {
    let src = web_fixture();
    let path = workspace(&src, "mp4-prores");
    let mp4 = Output {
        file_type: FileType::Mp4,
        ..Output::default()
    };
    let tools = tools();
    let preset = ok(preset::load("festival-master"), "preset");
    let before = check_with(&path, "festival-master");
    let out = fix::output_path_for(&path, &before, &preset, &mp4);
    let after = ok(
        fix::apply_with(
            &tools,
            &before,
            &preset,
            &[FixId::Prores, FixId::AudioPcm],
            &out,
            &mp4,
            &|_| {},
            &AtomicBool::new(false),
        ),
        "fixing",
    );
    assert!(
        after.file.path.extension().is_some_and(|e| e == "mov"),
        "{}",
        after.file.path.display()
    );
    assert_eq!(
        after.file.video.as_ref().map(|v| v.codec.as_str()),
        Some("prores")
    );
    assert_eq!(after.file.audio[0].codec, "pcm_s24le");
    assert!(!has(&after, CheckId::VideoCodec), "{}", after.to_text());
}

#[test]
fn a_copied_prores_picture_asked_into_mp4_lands_in_mov() {
    let src = fixture("fix_loud.mov", &MASTER, |t| {
        let s = sine(t, db_to_amp(-9.0));
        [s, s]
    });
    let path = workspace(&src, "mp4-fallback");
    let mp4 = Output {
        video: VideoFormat::H264,
        file_type: FileType::Mp4,
        ..Output::default()
    };
    let tools = tools();
    let preset = ok(preset::load("festival-master"), "preset");
    let before = check_with(&path, "festival-master");
    let out = fix::output_path_for(&path, &before, &preset, &mp4);
    assert!(
        out.extension().is_some_and(|e| e == "mp4"),
        "{}",
        out.display()
    );
    let after = ok(
        fix::apply_with(
            &tools,
            &before,
            &preset,
            &[FixId::Loudness],
            &out,
            &mp4,
            &|_| {},
            &AtomicBool::new(false),
        ),
        "fixing",
    );
    assert!(
        after.file.path.extension().is_some_and(|e| e == "mov"),
        "{}",
        after.file.path.display()
    );
    assert!(after.file.path.is_file());
    assert_eq!(picture_hash(&path), picture_hash(&after.file.path));
}

#[test]
fn a_phone_clip_stored_sideways_is_written_upright() {
    let src = fixture("fix_upright_src.mp4", &LIGHT, |t| {
        let s = sine(t, AMP_23);
        [s, s]
    });
    // the label a phone writes, without touching the picture
    let dir = fixture_dir().join(format!("work-{}-upright-src", std::process::id()));
    ok(fs::create_dir_all(&dir), "making a dir");
    let turned = dir.join("fix_upright.mp4");
    let res = std::process::Command::new(tools().ffmpeg)
        .args([
            "-nostdin",
            "-v",
            "error",
            "-y",
            "-display_rotation",
            "90",
            "-i",
        ])
        .arg(&src)
        .args(["-c", "copy"])
        .arg(&turned)
        .output();
    assert!(ok(res, "rotating").status.success());
    let path = workspace(&turned, "upright");
    let (before, after, _) = fix_with(&path, "online-screener", &[FixId::Upright]);
    assert!(
        before
            .findings
            .iter()
            .any(|f| f.check == CheckId::Orientation),
        "{}",
        before.to_text()
    );
    let v = after
        .file
        .video
        .as_ref()
        .map(|v| (v.width, v.height, v.rotation));
    assert_eq!(v, Some((1080, 1920, None)), "{}", after.to_text());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_progressive_picture_labelled_interlaced_is_relabelled() {
    // progressive frames coded as interlaced fields, the way some
    // converters write them: the label says interlaced, the frames aren't.
    // the scroll gives idet movement to judge in the middle of the frame
    const FLAGGED: Video = Video {
        rate: 25,
        filter: Some("scroll=h=0.002,setfield=tff"),
        codec_args: &[
            "-c:v",
            "prores_ks",
            "-profile:v",
            "3",
            "-flags",
            "+ildct",
            "-pix_fmt",
            "yuv422p10le",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-colorspace",
            "bt709",
            "-c:a",
            "pcm_s24le",
        ],
    };
    let src = fixture_for("fix_flagged.mov", &FLAGGED, 6.0, |t| {
        let s = sine(t, AMP_23);
        [s, s]
    });
    let path = workspace(&src, "flagged");
    let (before, after, _) = fix_with(&path, "festival-master", &[FixId::MarkProgressive]);
    let flagged = before
        .findings
        .iter()
        .find(|f| f.check == CheckId::Interlaced)
        .unwrap_or_else(|| panic!("no interlace card:\n{}", before.to_text()));
    assert_eq!(flagged.severity, Severity::Warn, "{}", before.to_text());
    let order = after
        .file
        .video
        .as_ref()
        .and_then(|v| v.field_order.clone());
    assert_eq!(order.as_deref(), Some("progressive"), "{}", after.to_text());
    assert!(
        !after
            .findings
            .iter()
            .any(|f| f.check == CheckId::Interlaced),
        "{}",
        after.to_text()
    );
}

#[test]
fn a_square_wave_through_aac_stays_under_the_limit() {
    // a full-scale square wave: AAC rebuilds its edges with overshoot the
    // limiter, metered before the encode, can't see. the lossy margin
    // should cover it, and a second pass catches what it doesn't
    let src = fixture_for("fix_square.mov", &LIGHT, 8.0, |t| {
        let s = if (t * 1000.0).fract() < 0.5 {
            0.99
        } else {
            -0.99
        };
        [s, s]
    });
    let path = workspace(&src, "square");
    let output = Output {
        sound: fix::SoundFormat::Aac,
        ..Output::default()
    };
    // once copying the picture, once re-encoding it
    for ids in [&[FixId::TruePeak][..], &[FixId::TruePeak, FixId::H264][..]] {
        let (before, after, out) = fix_as_unchecked(&path, "online-screener", ids, &output);
        let tp = after.audio.as_ref().map(|a| a.loudness.true_peak_dbtp);
        assert!(
            tp.is_some_and(|tp| tp <= -1.0),
            "{ids:?}: {tp:?}\n{}",
            after.to_text()
        );
        let v = after.file.video.as_ref().map(|v| v.codec.clone());
        assert_eq!(v.as_deref(), Some("h264"), "{}", after.to_text());
        assert!(
            (after.file.duration - before.file.duration).abs() < 0.1,
            "{} against {}",
            after.file.duration,
            before.file.duration
        );
        let _ = fs::remove_file(&out);
    }
}

#[test]
fn a_countdown_beep_is_cut_off_the_front() {
    // two seconds of silence, one frame of 1 kHz, silence, then the film
    let src = fixture_for("fix_leader.mov", &LIGHT, 12.0, |t| {
        let s = if (2.0..2.04).contains(&t) {
            0.1 * (TAU * 1000.0 * t).sin()
        } else if t < 4.0 {
            0.0
        } else {
            AMP_23 * (TAU * 440.0 * t).sin()
        };
        [s, s]
    });
    let path = workspace(&src, "leader");
    let (before, after, _) = fix_with(&path, "online-screener", &[FixId::TrimLeader]);
    assert!(
        before.findings.iter().any(|f| f.check == CheckId::Leader),
        "{}",
        before.to_text()
    );
    assert!(
        !after.findings.iter().any(|f| f.check == CheckId::Leader),
        "{}",
        after.to_text()
    );
    // the beep ends at 2.04 s and nothing black follows it
    let cut = before.file.duration - after.file.duration;
    assert!(
        (cut - 2.04).abs() < 0.1,
        "cut {cut:.3} s\n{}",
        after.to_text()
    );
}

/// a grainy 720p picture, so what an encode costs depends on what it's
/// given, and a sampled guess has something to get wrong
const GRAINY: Video = Video {
    rate: 25,
    filter: Some("scale=1280:720,noise=alls=6:allf=t+u"),
    codec_args: &[
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-crf",
        "8",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "pcm_s24le",
    ],
};

fn grainy_film(test: &str) -> PathBuf {
    let tone = wav("estimate_tone.wav", 16.0, 2, |t| vec![sine(t, AMP_23); 2]);
    let src = film("estimate_grainy.mov", &GRAINY, 16.0, &[(tone, None)]);
    workspace(&src, test)
}

fn estimate_of(report: &Report, output: &Output) -> fix::FixEstimate {
    let preset = ok(preset::load("online-screener"), "loading the preset");
    ok(
        fix::estimate(
            &tools(),
            report,
            &preset,
            &[FixId::H264],
            output,
            &AtomicBool::new(false),
        ),
        "estimating",
    )
    .expect("a re-encode to estimate")
}

#[test]
fn the_estimate_comes_close_to_the_copy_it_predicts() {
    let path = grainy_film("estimate");
    let output = Output {
        video: VideoFormat::H264,
        cpu_only: true,
        ..Output::default()
    };
    let report = check_with(&path, "online-screener");
    let est = estimate_of(&report, &output);
    assert!(est.picture.hardware.is_none());
    assert_ne!(est.picture.loss, Loss::Clear, "{:?}", est.picture.score);
    // asked again, it's remembered rather than encoded again
    let started = std::time::Instant::now();
    assert_eq!(estimate_of(&report, &output).picture, est.picture);
    assert!(
        started.elapsed().as_secs_f64() < 1.0,
        "{:?}",
        started.elapsed()
    );
    let (_, after, _) = fix_as_unchecked(&path, "online-screener", &[FixId::H264], &output);
    let actual = after.file.size_bytes as f64;
    let off = est.bytes as f64 / actual - 1.0;
    assert!(
        off.abs() < 0.15,
        "estimated {} bytes, the copy has {actual}",
        est.bytes
    );
}

#[test]
fn a_smaller_setting_estimates_smaller_and_lossier() {
    let path = grainy_film("estimate-quality");
    let report = check_with(&path, "online-screener");
    let at = |quality| {
        estimate_of(
            &report,
            &Output {
                video: VideoFormat::H264,
                quality,
                cpu_only: true,
                ..Output::default()
            },
        )
    };
    let (best, smaller) = (at(Quality::Best), at(Quality::Smaller));
    assert!(
        best.bytes > smaller.bytes,
        "{} vs {}",
        best.bytes,
        smaller.bytes
    );
    assert!(
        best.picture.score.worst > smaller.picture.score.worst,
        "{:?} vs {:?}",
        best.picture.score,
        smaller.picture.score
    );
}

#[test]
fn a_copy_the_graphics_card_wins_is_whole_tagged_and_made_by_it() {
    let path = grainy_film("estimate-card");
    let output = Output {
        video: VideoFormat::H264,
        ..Output::default()
    };
    let est = estimate_of(&check_with(&path, "online-screener"), &output);
    let Some(hw) = est.picture.hardware.clone() else {
        eprintln!("no graphics card won on this machine, so there's nothing to check");
        return;
    };
    let (before, after, out) = fix_as_unchecked(&path, "online-screener", &[FixId::H264], &output);
    let v = after.file.video.as_ref().expect("a picture");
    assert_eq!(v.codec, "h264");
    assert_eq!(v.color_primaries.as_deref(), Some("bt709"), "{v:?}");
    assert!(
        (after.file.duration - before.file.duration).abs() < 0.1,
        "{} against {}",
        after.file.duration,
        before.file.duration
    );
    // ffmpeg names the encoder in the stream's tags
    let tags = ok(
        std::process::Command::new(tools().ffprobe)
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream_tags=encoder",
                "-of",
                "csv=p=0",
            ])
            .arg(&out)
            .output(),
        "probing the encoder",
    );
    let encoder = String::from_utf8_lossy(&tags.stdout).trim().to_string();
    assert!(
        !encoder.is_empty() && !encoder.contains("libx264"),
        "{hw:?} won, but the copy says it was made by {encoder:?}"
    );
}

#[test]
fn a_master_converts_to_ten_bit_hevc_in_mp4_and_says_so_first() {
    let src = fixture("fix_to_hevc.mov", &MASTER, |t| {
        let s = sine(t, AMP_23);
        [s, s]
    });
    let path = workspace(&src, "convert-hevc");
    let tools = tools();
    let preset = ok(preset::load("festival-master"), "loading the preset");
    let report = check_with(&path, "festival-master");
    let output = Output {
        video: VideoFormat::Hevc,
        cpu_only: true,
        ..Output::default()
    };
    let ids = [FixId::Convert];
    // the sheet's lines: pcm can't go in an mp4, so it becomes AAC
    let sound = fix::sound_written(&report, &preset, &ids, &output).expect("rewritten sound");
    assert_eq!(sound.codec, "aac");
    let est = ok(
        fix::estimate(
            &tools,
            &report,
            &preset,
            &ids,
            &output,
            &AtomicBool::new(false),
        ),
        "estimating",
    )
    .expect("a re-encode");
    assert_eq!(est.format, VideoFormat::Hevc);
    let out = fix::convert_path(&path, &output);
    assert!(
        out.ends_with("fix_to_hevc - H.265.mp4"),
        "{}",
        out.display()
    );
    let copy = ok(
        fix::apply_with(
            &tools,
            &report,
            &preset,
            &ids,
            &out,
            &output,
            &|_| {},
            &AtomicBool::new(false),
        ),
        "converting",
    );
    let v = copy.file.video.as_ref().expect("a picture");
    assert_eq!(v.codec, "hevc");
    assert_eq!(v.pix_fmt.as_deref(), Some("yuv420p10le"));
    assert_eq!(copy.file.audio[0].codec, "aac");
    assert!((copy.file.duration - report.file.duration).abs() < 0.1);
    // the picture, as the test tone's AAC takes far less than its 320 kb/s
    let picture = v.bit_rate.expect("an mp4 states it") as f64 * v.duration.unwrap_or(0.0) / 8.0;
    let off = est.picture.picture_bytes as f64 / picture - 1.0;
    assert!(
        off.abs() < 0.25,
        "estimated {} against {picture}",
        est.picture.picture_bytes
    );
}
