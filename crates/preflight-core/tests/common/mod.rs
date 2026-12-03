//! fixtures built at test time with hound and ffmpeg, and the full
//! probe → decode → analyse → rules → report pipeline over the public api

// each test crate uses its own subset of these
#![allow(dead_code)]

use std::collections::hash_map::DefaultHasher;
use std::f64::consts::TAU;
use std::fmt::Display;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use preflight_core::report::Report;
use preflight_core::tools::Tools;
use preflight_core::types::{CheckId, Finding, Severity};
use preflight_core::{pipeline, preset};

pub const SAMPLE_RATE: u32 = 48_000;
pub const DURATION_S: f64 = 6.0;

/// −23 dBFS peak: a 1 kHz sine at this level in both channels reads −23 LUFS
pub const AMP_23: f64 = 0.070_794_578_438_413_8;

pub fn sine(t: f64, amp: f64) -> f64 {
    amp * (TAU * 1000.0 * t).sin()
}

pub fn db_to_amp(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// how the stereo WAV is turned into the film under test
pub struct Video {
    pub rate: u32,
    pub filter: Option<&'static str>,
    pub codec_args: &'static [&'static str],
}

pub const MASTER: Video = Video {
    rate: 25,
    filter: None,
    // what a real master looks like: ProRes 422 HQ, 10-bit 4:2:2, tagged
    // Rec.709 video range
    codec_args: &[
        "-c:v",
        "prores_ks",
        "-profile:v",
        "3",
        "-vendor",
        "apl0",
        "-pix_fmt",
        "yuv422p10le",
        "-color_primaries",
        "bt709",
        "-color_trc",
        "bt709",
        "-colorspace",
        "bt709",
        "-color_range",
        "tv",
        "-c:a",
        "pcm_s24le",
    ],
};

/// for longer fixtures, where a ProRes picture would run to hundreds of MB:
/// the checks under test only listen
pub const LIGHT: Video = Video {
    rate: 25,
    filter: None,
    codec_args: &[
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "pcm_s24le",
    ],
};

pub fn tools() -> Tools {
    Tools::locate().unwrap_or_else(|e| {
        panic!("end-to-end tests need ffmpeg and ffprobe on PATH (or PREFLIGHT_FFMPEG/PREFLIGHT_FFPROBE): {e}")
    })
}

pub fn ok<T, E: Display>(r: Result<T, E>, what: &str) -> T {
    r.unwrap_or_else(|e| panic!("{what}: {e}"))
}

pub fn fixture_dir() -> PathBuf {
    let dir = match std::env::var_os("PREFLIGHT_TEST_DIR") {
        Some(d) => PathBuf::from(d),
        None if Path::new("/dev/shm").is_dir() => PathBuf::from("/dev/shm/preflight-fixtures-2"),
        None => std::env::temp_dir().join("preflight-fixtures-2"),
    };
    ok(fs::create_dir_all(&dir), "creating the fixture dir");
    dir
}

/// builds `name` once: a 6 s stereo 48 kHz 24-bit WAV from `samples(t)`
/// muxed under testsrc. reuses the file while its recipe is unchanged
pub fn fixture(name: &str, video: &Video, samples: impl Fn(f64) -> [f64; 2]) -> PathBuf {
    fixture_for(name, video, DURATION_S, samples)
}

/// fixture, `seconds` long
pub fn fixture_for(
    name: &str,
    video: &Video,
    seconds: f64,
    samples: impl Fn(f64) -> [f64; 2],
) -> PathBuf {
    let sound = wav(name, seconds, 2, |t| samples(t).to_vec());
    film(name, video, seconds, &[(sound, None)])
}

/// a 48 kHz 24-bit WAV with `channels` channels from `samples(t)`, built
/// once per recipe
pub fn wav(name: &str, seconds: f64, channels: u16, samples: impl Fn(f64) -> Vec<f64>) -> PathBuf {
    let mut h = DefaultHasher::new();
    seconds.to_bits().hash(&mut h);
    channels.hash(&mut h);
    // a few samples stand in for the closure: an edited recipe changes them
    for t in [0.1, 1.234, 2.75, seconds - 0.01] {
        for x in samples(t) {
            x.to_bits().hash(&mut h);
        }
    }
    let stem = stem_of(name);
    let path = fixture_dir().join(format!("{stem}-{:08x}.wav", h.finish() as u32));
    if !path.is_file() {
        write_wav(&path, seconds, channels, &samples);
    }
    path
}

/// `name` built once per recipe: testsrc under each sound stream in turn,
/// each with its channel layout when given
pub fn film(
    name: &str,
    video: &Video,
    seconds: f64,
    sounds: &[(PathBuf, Option<&str>)],
) -> PathBuf {
    let mut h = DefaultHasher::new();
    seconds.to_bits().hash(&mut h);
    video.rate.hash(&mut h);
    video.filter.hash(&mut h);
    video.codec_args.hash(&mut h);
    for (path, layout) in sounds {
        path.hash(&mut h);
        layout.hash(&mut h);
    }
    let ext = Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_else(|| "mov".into());
    let out = fixture_dir().join(format!("{}-{:08x}.{ext}", stem_of(name), h.finish() as u32));
    if !out.is_file() {
        mux(sounds, &out, seconds, video);
    }
    out
}

fn stem_of(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_string())
}

// tests run in parallel and several share a fixture, so everything is written
// to a unique temp name and renamed into place
pub fn temp_path(final_path: &Path) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let ext = final_path
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    final_path.with_extension(format!("tmp-{}-{n}.{ext}", std::process::id()))
}

fn write_wav(path: &Path, seconds: f64, channels: u16, samples: &impl Fn(f64) -> Vec<f64>) {
    let spec = hound::WavSpec {
        channels,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 24,
        sample_format: hound::SampleFormat::Int,
    };
    let tmp = temp_path(path);
    let mut w = ok(hound::WavWriter::create(&tmp, spec), "creating fixture wav");
    let frames = (seconds * f64::from(SAMPLE_RATE)) as u64;
    for n in 0..frames {
        let t = n as f64 / f64::from(SAMPLE_RATE);
        let frame = samples(t);
        assert_eq!(
            frame.len(),
            usize::from(channels),
            "samples() must give one value per channel"
        );
        for x in frame {
            // the clamp is the hard clip for the clipped fixture
            let s = (x.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32;
            ok(w.write_sample(s), "writing fixture wav");
        }
    }
    ok(w.finalize(), "finishing fixture wav");
    ok(fs::rename(&tmp, path), "moving fixture wav into place");
}

fn mux(sounds: &[(PathBuf, Option<&str>)], out: &Path, seconds: f64, video: &Video) {
    let tmp = temp_path(out);
    let src = format!(
        "testsrc=duration={seconds}:size=1920x1080:rate={}",
        video.rate
    );
    let mut cmd = Command::new(tools().ffmpeg);
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", &src]);
    for (wav, _) in sounds {
        cmd.arg("-i").arg(wav);
    }
    cmd.args(["-map", "0:v"]);
    for (i, _) in sounds.iter().enumerate() {
        cmd.arg("-map").arg(format!("{}:a", i + 1));
    }
    for (i, (_, layout)) in sounds.iter().enumerate() {
        if let Some(l) = layout {
            cmd.arg(format!("-ch_layout:a:{i}")).arg(l);
        }
    }
    if let Some(vf) = video.filter {
        cmd.args(["-vf", vf]);
    }
    cmd.args(video.codec_args).arg("-shortest").arg(&tmp);
    let res = ok(cmd.output(), "running ffmpeg to build a fixture");
    if !res.status.success() {
        let _ = fs::remove_file(&tmp);
        panic!(
            "ffmpeg failed building {} ({}): {}",
            out.display(),
            res.status,
            String::from_utf8_lossy(&res.stderr).trim()
        );
    }
    ok(fs::rename(&tmp, out), "moving fixture into place");
}

/// the whole pipeline against festival-master, as the cli runs it. also
/// checks both renderers so every end-to-end test covers them
pub fn check(path: &Path) -> Report {
    check_with(path, "festival-master")
}

pub fn check_with(path: &Path, preset_id: &str) -> Report {
    let tools = tools();
    let preset = ok(preset::load(preset_id), "loading the preset");
    let report = ok(
        pipeline::check(
            &tools,
            path,
            &pipeline::Options::new(&preset),
            &|_| {},
            &AtomicBool::new(false),
        ),
        "checking the fixture",
    );

    let json: serde_json::Value = ok(serde_json::from_str(&report.to_json()), "report json");
    assert!(json.get("verdict").is_some(), "json has no verdict: {json}");
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    assert!(
        report.to_html().contains(&name),
        "html report doesn't mention {name}"
    );
    report
}

/// a finding for `check` at `severity`, failing with the whole text report
/// so a mismatch is readable
pub fn expect_finding(report: &Report, check: CheckId, severity: Severity) -> &Finding {
    report
        .findings
        .iter()
        .find(|f| f.check == check && f.severity == severity)
        .unwrap_or_else(|| {
            panic!(
                "no {severity:?} {check:?} finding in:\n{}",
                report.to_text()
            )
        })
}
