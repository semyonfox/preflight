//! what re-encoding the picture costs, found out before the fix runs: how
//! big the copy gets, how long the encode takes and how close the picture
//! stays to the original. a few seconds of the film go through the fix's
//! own filters and encoder and are measured against the same seconds of the
//! original. for H.264 and H.265 the graphics card gets the same test, and
//! does the encode when it's clearly faster and scores as well.
//!
//! contract:
//! - SAMPLES stretches of SAMPLE_SECONDS, spread evenly through the part of
//!   the film the copy keeps, are encoded the way the fix would. a film
//!   shorter than the stretches together is encoded whole. sound isn't
//!   encoded here: fix.rs works its size out from its data rate
//! - size: the samples' bytes per frame times the copy's frames, with each
//!   sample's first frame counting half (FIRST_FRAME). an encoder opens
//!   every stretch with a whole picture, which a long encode writes only
//!   at its keyframes and scene cuts, about every other two seconds. on a
//!   30 s render with many cuts, leaving it out put x265 19% under and
//!   counting it whole 21% over. on three minutes of Sintel in x264 it was
//!   0.3% and 8% over. against whole encodes ProRes came within 2%, and
//!   one-second or three-second samples did no better than two
//!   overall
//! - time: frames per second between ffmpeg's progress reports, so
//!   starting up, seeking and opening a device, which a short sample pays
//!   every time and a long encode once, don't count
//! - quality: VMAF where this ffmpeg has libvmaf, SSIM on brightness
//!   otherwise, of each sample against the same seconds of the original
//!   through the same filters, so a change a fix makes on purpose
//!   (deinterlacing, square pixels) doesn't count as loss. both sides are
//!   compared at 10 bits, so going down to 8 counts. frames are paired by
//!   nearest time, as mkv rounds frame times to the millisecond and exact
//!   pairing put every third frame against its neighbour, and the
//!   comparison stops at the shorter side
//! - the loss is judged on the worst sample, not the average: a dark or
//!   grainy scene is where a re-encode shows first
//! - hardware: only for H.264 and H.265, and only when allowed. each
//!   hardware encoder this ffmpeg has for the platform encodes the same
//!   samples in turn, and the first that is HW_WIN times faster than the
//!   processor, scores within HW_SLACK of it on its worst sample and is at
//!   most HW_GROWTH times its size wins. one that falls short on quality
//!   gets one more go a notch higher. a failure, a stall, missing frames or
//!   a missing device and it loses. stderr isn't held against it: a damaged
//!   original makes the decoder complain whichever encoder is used
//! - results are kept per film and plan for the session. a cancelled
//!   estimate stops its ffmpeg and keeps nothing

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::fix::{Quality, VideoFormat, VideoPlan};
use crate::tools::{self, Tools};
use crate::{Error, Result};

const SAMPLES: usize = 6;
const SAMPLE_SECONDS: f64 = 2.0;
/// how much each sample's first frame counts towards the size
const FIRST_FRAME: f64 = 0.5;
/// how much faster the graphics card has to be to be used
const HW_WIN: f64 = 2.0;
/// how much lower the card's worst sample may score than the processor's:
/// a sixth of the six VMAF points that make one just-noticeable difference
const HW_SLACK_VMAF: f64 = 1.0;
const HW_SLACK_SSIM: f64 = 0.002;
/// how much bigger the card's copy may be
const HW_GROWTH: f64 = 2.0;
/// a hardware sample that takes this long has hung (a driver at start-up)
const HW_STALL: Duration = Duration::from_secs(30);
/// enough picture for a fix to try the card itself, when the fix sheet
/// hasn't already: about three minutes of 1080p, where an encode on the
/// processor takes minutes and the trial under one
pub(crate) const WORTH_PIXELS: f64 = 1920.0 * 1080.0 * 24.0 * 180.0;

/// the quality measure this ffmpeg can give
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Metric {
    /// Netflix's VMAF, 0 to 100
    Vmaf,
    /// structural similarity of the brightness, 0 to 1
    Ssim,
}

/// how much a re-encode takes away, in words a viewer would use
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Loss {
    /// nobody would see it, even side by side
    None,
    /// only side by side, looking for it
    Slight,
    /// noticeable on a close look: softer detail, blockier dark scenes
    Visible,
    /// plain to see
    Clear,
}

impl Loss {
    pub fn words(self) -> &'static str {
        match self {
            Loss::None => "no visible difference",
            Loss::Slight => "a slight difference you'd only see side by side",
            Loss::Visible => "a difference you can see on a close look",
            Loss::Clear => "a clear drop in quality",
        }
    }
}

/// VMAF at or above each of these is that loss or better: None, Slight,
/// Visible. six points is one just-noticeable difference
const VMAF_LOSS: [f64; 3] = [93.0, 87.0, 75.0];
/// the same lines for SSIM on brightness, where VMAF_LOSS's fell on
/// Tears of Steel, Sintel and a Blender render encoded at falling quality.
/// SSIM reads grainy live action lower than animation at the same VMAF,
/// and these sit between the two
const SSIM_LOSS: [f64; 3] = [0.98, 0.975, 0.958];

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Score {
    pub metric: Metric,
    /// the worst sample's
    pub worst: f64,
    pub mean: f64,
}

impl Score {
    pub fn loss(&self) -> Loss {
        let lines = match self.metric {
            Metric::Vmaf => VMAF_LOSS,
            Metric::Ssim => SSIM_LOSS,
        };
        match lines.iter().position(|l| self.worst >= *l) {
            Some(0) => Loss::None,
            Some(1) => Loss::Slight,
            Some(_) => Loss::Visible,
            None => Loss::Clear,
        }
    }

    /// "VMAF 96 of 100" or "SSIM 0.985"
    pub fn shown(&self) -> String {
        match self.metric {
            Metric::Vmaf => format!("VMAF {:.0} of 100", self.worst.floor()),
            Metric::Ssim => format!("SSIM {:.3}", self.worst),
        }
    }

    fn slack(&self) -> f64 {
        match self.metric {
            Metric::Vmaf => HW_SLACK_VMAF,
            Metric::Ssim => HW_SLACK_SSIM,
        }
    }
}

/// the ways ffmpeg reaches a graphics card's encoder
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HwKind {
    Nvenc,
    Qsv,
    /// VA-API with Intel's constant-quality mode
    VaapiIcq,
    /// VA-API with a fixed quantiser, which every driver has
    Vaapi,
    VideoToolbox,
    Amf,
}

impl HwKind {
    /// tried in this order, the vendor's own way before the general one
    fn candidates() -> &'static [HwKind] {
        if cfg!(target_os = "macos") {
            &[HwKind::VideoToolbox]
        } else if cfg!(windows) {
            &[HwKind::Nvenc, HwKind::Qsv, HwKind::Amf]
        } else {
            // QSV on linux is the same Intel engine VA-API reaches, minus
            // AMD, and it measured no better
            &[HwKind::Nvenc, HwKind::VaapiIcq, HwKind::Vaapi]
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            HwKind::Nvenc => "NVIDIA graphics",
            HwKind::Qsv => "Intel graphics",
            HwKind::VaapiIcq | HwKind::Vaapi => "the graphics chip",
            HwKind::VideoToolbox => "Apple's video engine",
            HwKind::Amf => "AMD graphics",
        }
    }

    fn encoder(self, hevc: bool) -> String {
        let suffix = match self {
            HwKind::Nvenc => "nvenc",
            HwKind::Qsv => "qsv",
            HwKind::VaapiIcq | HwKind::Vaapi => "vaapi",
            HwKind::VideoToolbox => "videotoolbox",
            HwKind::Amf => "amf",
        };
        format!("{}_{suffix}", if hevc { "hevc" } else { "h264" })
    }

    fn vaapi(self) -> bool {
        matches!(self, HwKind::VaapiIcq | HwKind::Vaapi)
    }
}

/// a graphics card's encoder, set up for one film
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Hardware {
    pub kind: HwKind,
    /// the render node VA-API opens
    pub device: Option<String>,
    /// steps above the starting quality, after falling short
    pub notch: u8,
}

/// constant-quality settings, Best / High / Smaller, H.264 then H.265,
/// lower is better except for VideoToolbox. matched to libx264 at CRF
/// 13/16/20 and libx265 at 16/19/24: on 20 s of three films Intel's
/// VA-API at these scored within 0.8 VMAF of them at about the same size,
/// and a GTX 1050's NVENC within 0.001 SSIM at 1.8 times the size. QSV,
/// AMF and VideoToolbox are from their documented scales, untried
fn start_quality(kind: HwKind, hevc: bool, q: Quality) -> i32 {
    let i = match q {
        Quality::Best => 0,
        Quality::High => 1,
        Quality::Smaller => 2,
    };
    let table: [[i32; 3]; 2] = match kind {
        HwKind::Nvenc => [[14, 17, 21], [16, 19, 24]],
        HwKind::Qsv | HwKind::VaapiIcq => [[14, 17, 21], [16, 19, 24]],
        HwKind::Vaapi | HwKind::Amf => [[14, 17, 21], [17, 20, 25]],
        HwKind::VideoToolbox => [[80, 70, 58], [80, 70, 58]],
    };
    table[usize::from(hevc)][i]
}

impl Hardware {
    /// options before the input: the device frames are uploaded to
    pub(crate) fn device_args(&self) -> Vec<String> {
        match (&self.device, self.kind.vaapi()) {
            (Some(d), true) => vec![
                "-init_hw_device".into(),
                format!("vaapi=pf:{d}"),
                "-filter_hw_device".into(),
                "pf".into(),
            ],
            _ => Vec::new(),
        }
    }

    /// the last filter, for an encoder that only takes frames on the card.
    /// `ten` for a 10-bit H.265
    pub(crate) fn filter_tail(&self, ten: bool) -> Option<&'static str> {
        self.kind.vaapi().then_some(if ten {
            "format=p010,hwupload"
        } else {
            "format=nv12,hwupload"
        })
    }

    /// the card's settings. `ten` writes H.265 in Main 10, as the processor
    /// does for a deeper master
    pub(crate) fn encoder_args(
        &self,
        format: VideoFormat,
        quality: Quality,
        ten: bool,
    ) -> Vec<String> {
        let hevc = format == VideoFormat::Hevc;
        let ten = ten && hevc;
        let frames = if ten { "p010le" } else { "nv12" };
        let step = i32::from(self.notch);
        let q = match self.kind {
            HwKind::VideoToolbox => (start_quality(self.kind, hevc, quality) + 8 * step).min(100),
            k => (start_quality(k, hevc, quality) - 3 * step).max(1),
        }
        .to_string();
        let mut a: Vec<String> = vec!["-c:v".into(), self.kind.encoder(hevc)];
        let more: Vec<&str> = match self.kind {
            HwKind::Nvenc => vec![
                "-preset", "p6", "-tune", "hq", "-rc", "vbr", "-cq", &q, "-b:v", "0", "-pix_fmt",
                frames,
            ],
            HwKind::Qsv => vec!["-global_quality", &q, "-preset", "slow", "-pix_fmt", frames],
            HwKind::VaapiIcq => vec!["-rc_mode", "ICQ", "-global_quality", &q],
            HwKind::Vaapi => vec!["-rc_mode", "CQP", "-qp", &q],
            HwKind::VideoToolbox => vec!["-q:v", &q, "-pix_fmt", frames],
            HwKind::Amf => vec![
                "-rc", "cqp", "-qp_i", &q, "-qp_p", &q, "-qp_b", &q, "-quality", "quality",
                "-pix_fmt", frames,
            ],
        };
        a.extend(more.into_iter().map(String::from));
        if hevc {
            a.extend(["-tag:v".into(), "hvc1".into()]);
            if ten {
                a.extend(["-profile:v".into(), "main10".into()]);
            }
        } else {
            a.extend(["-profile:v".into(), "high".into()]);
        }
        a
    }
}

/// what one encoder's go at the samples came to
#[derive(Debug, Clone, Copy)]
struct Run {
    bytes_per_frame: f64,
    seconds_per_frame: f64,
    score: Score,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Estimate {
    /// the picture's share of the copy
    pub picture_bytes: u64,
    /// wall clock for the encode
    pub encode_seconds: f64,
    pub score: Score,
    /// what the score means to someone watching
    pub loss: Loss,
    /// the card that does the encode, None for the processor
    pub hardware: Option<Hardware>,
    /// the processor's size and time, when the card won
    pub processor: Option<(u64, f64)>,
}

/// what to estimate: one film's picture through one plan
pub(crate) struct Job<'a> {
    pub src: &'a Path,
    pub plan: &'a VideoPlan,
    /// seconds of the original the copy keeps
    pub from: f64,
    pub to: f64,
    /// how many frames the copy will have, at `fps`
    pub frames: f64,
    pub fps: f64,
    /// the original's frame rate, which samples are cut on
    pub source_fps: f64,
    /// whether the graphics card may be tried
    pub hardware: bool,
}

type Key = (PathBuf, u64, String, bool);

fn kept() -> &'static Mutex<HashMap<Key, Estimate>> {
    static K: OnceLock<Mutex<HashMap<Key, Estimate>>> = OnceLock::new();
    K.get_or_init(|| Mutex::new(HashMap::new()))
}

fn key(job: &Job) -> Key {
    let size = std::fs::metadata(job.src).map_or(0, |m| m.len());
    let plan = format!("{:?} {:.3} {:.3}", job.plan, job.from, job.to);
    (job.src.to_path_buf(), size, plan, job.hardware)
}

/// an estimate this session already made for the same film and plan
pub(crate) fn known(job: &Job) -> Option<Estimate> {
    kept().lock().ok()?.get(&key(job)).cloned()
}

/// where each sample starts, and how long it is. a start a quarter of a
/// frame before a frame: encoding a sample and comparing it seek the same
/// way only there. between two frames one rounded to the nearer and the
/// other to the next, and the whole sample was compared a frame off
fn spots(from: f64, to: f64, fps: f64) -> Vec<(f64, f64)> {
    let span = (to - from).max(0.0);
    let on_frame = |t: f64| {
        if fps > 0.0 {
            (((t * fps).round() - 0.25) / fps).max(0.0)
        } else {
            t
        }
    };
    if span <= SAMPLES as f64 * SAMPLE_SECONDS {
        return vec![(on_frame(from), span.max(0.1))];
    }
    (0..SAMPLES)
        .map(|i| {
            let centre = from + span * (i as f64 + 0.5) / SAMPLES as f64;
            let start = (centre - SAMPLE_SECONDS / 2.0).clamp(from, to - SAMPLE_SECONDS);
            (on_frame(start), SAMPLE_SECONDS)
        })
        .collect()
}

pub(crate) fn run(tools: &Tools, job: &Job, cancel: &AtomicBool) -> Result<Estimate> {
    if let Some(e) = known(job) {
        return Ok(e);
    }
    let metric = if tools.has_filter("libvmaf") {
        Metric::Vmaf
    } else {
        Metric::Ssim
    };
    let spots = spots(job.from, job.to, job.source_fps);
    let cpu = attempt(tools, job, None, &spots, metric, cancel)?.ok_or_else(|| {
        Error::Fix(
            "a few seconds of the picture couldn't be encoded to see how it comes out".into(),
        )
    })?;
    let hw_format = matches!(job.plan.format, VideoFormat::H264 | VideoFormat::Hevc);
    let card = if job.hardware && hw_format && job.plan.encode.is_some() {
        hardware(tools, job, &cpu, &spots, metric, cancel)?
    } else {
        None
    };
    let (run, hw) = match card {
        Some((run, hw)) => (run, Some(hw)),
        None => (cpu, None),
    };
    let size = |r: &Run| (r.bytes_per_frame * job.frames).max(0.0) as u64;
    let time = |r: &Run| r.seconds_per_frame * job.frames;
    let estimate = Estimate {
        picture_bytes: size(&run),
        encode_seconds: time(&run),
        score: run.score,
        loss: run.score.loss(),
        processor: hw.is_some().then(|| (size(&cpu), time(&cpu))),
        hardware: hw,
    };
    if !cancel.load(Ordering::SeqCst)
        && let Ok(mut k) = kept().lock()
    {
        k.insert(key(job), estimate.clone());
    }
    Ok(estimate)
}

/// the first card that's clearly faster and looks as good, with its run
fn hardware(
    tools: &Tools,
    job: &Job,
    cpu: &Run,
    spots: &[(f64, f64)],
    metric: Metric,
    cancel: &AtomicBool,
) -> Result<Option<(Run, Hardware)>> {
    let hevc = job.plan.format == VideoFormat::Hevc;
    for kind in HwKind::candidates() {
        if !tools.has_encoder(&kind.encoder(hevc)) {
            continue;
        }
        let devices = if kind.vaapi() {
            render_nodes().into_iter().map(Some).collect()
        } else {
            vec![None]
        };
        for device in devices {
            for notch in 0..2 {
                let hw = Hardware {
                    kind: *kind,
                    device: device.clone(),
                    notch,
                };
                let Some(run) = attempt(tools, job, Some(&hw), spots, metric, cancel)? else {
                    break;
                };
                if run.seconds_per_frame * HW_WIN > cpu.seconds_per_frame
                    || run.bytes_per_frame > cpu.bytes_per_frame * HW_GROWTH
                {
                    // a notch higher is only slower and bigger
                    break;
                }
                if run.score.worst >= cpu.score.worst - cpu.score.slack() {
                    return Ok(Some((run, hw)));
                }
            }
        }
    }
    Ok(None)
}

/// /dev/dri/renderD128 and its siblings, in order
fn render_nodes() -> Vec<String> {
    let mut nodes: Vec<String> = std::fs::read_dir("/dev/dri")
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with("renderD"))
                .map(|n| format!("/dev/dri/{n}"))
                .collect()
        })
        .unwrap_or_default();
    nodes.sort();
    nodes
}

/// a scratch folder removed however the estimate ends
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> std::io::Result<Self> {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "preflight-estimate-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// every sample through one encoder and scored. None when the encoder
/// failed, stalled or dropped frames; an error only for a cancel, or when
/// the processor itself can't do it
fn attempt(
    tools: &Tools,
    job: &Job,
    hw: Option<&Hardware>,
    spots: &[(f64, f64)],
    metric: Metric,
    cancel: &AtomicBool,
) -> Result<Option<Run>> {
    let scratch = Scratch::new()?;
    let (mut bytes, mut frames, mut all_frames) = (0.0, 0.0, 0usize);
    let mut pace = Pace::default();
    let mut scores = Vec::new();
    for (i, (start, length)) in spots.iter().enumerate() {
        let out = scratch.0.join(format!("{i}.mov"));
        let took = match encode(tools, job, hw, *start, *length, &out, cancel)? {
            Ok(p) => p,
            Err(said) if hw.is_none() => {
                return Err(Error::ToolFailed {
                    tool: "ffmpeg",
                    status: "a sample encode failed".into(),
                    stderr: said,
                });
            }
            Err(_) => return Ok(None),
        };
        let sizes = packet_sizes(tools, &out)?;
        // the card has to give back every frame
        if hw.is_some() && (sizes.len() as f64) < length * job.fps * 0.98 {
            return Ok(None);
        }
        if sizes.len() < 2 {
            return Ok(None);
        }
        // the sample's first frame, a whole picture, counts for half
        bytes += sizes[1..].iter().sum::<u64>() as f64 + sizes[0] as f64 * FIRST_FRAME;
        frames += (sizes.len() - 1) as f64 + FIRST_FRAME;
        all_frames += sizes.len();
        pace.frames += took.frames;
        pace.seconds += took.seconds;
        pace.wall += took.wall;
        let scored = score(tools, job, &out, *start, *length, metric, cancel)?;
        // one sample of 4K ProRes runs to hundreds of MB, and the temp
        // folder can be memory
        let _ = std::fs::remove_file(&out);
        match scored {
            Some(s) => scores.push(s),
            None if hw.is_none() => {
                return Err(Error::Fix(
                    "the encoded sample couldn't be compared with the original".into(),
                ));
            }
            None => return Ok(None),
        }
    }
    if frames <= 0.0 || scores.is_empty() {
        return Ok(None);
    }
    let worst = scores.iter().copied().fold(f64::INFINITY, f64::min);
    let mean = scores.iter().sum::<f64>() / scores.len() as f64;
    // a dozen frames between reports is enough to go on; an encoder so
    // quick it never got there is timed on its whole runs, start-up and all
    let seconds_per_frame = if pace.frames >= 12.0 && pace.seconds > 0.0 {
        pace.seconds / pace.frames
    } else {
        pace.wall / all_frames.max(1) as f64
    };
    Ok(Some(Run {
        bytes_per_frame: bytes / frames,
        seconds_per_frame,
        score: Score {
            metric,
            worst,
            mean,
        },
    }))
}

/// one sample encoded into `out`. the outer error is a cancel or a spawn
/// failure, the inner one ffmpeg giving up, with what it said
fn encode(
    tools: &Tools,
    job: &Job,
    hw: Option<&Hardware>,
    start: f64,
    length: f64,
    out: &Path,
    cancel: &AtomicBool,
) -> Result<std::result::Result<Pace, String>> {
    let plan = match hw {
        Some(h) => job.plan.on(h.clone()),
        None => job.plan.clone(),
    };
    let mut cmd = tools::command(&tools.ffmpeg);
    cmd.args(["-nostdin", "-hide_banner", "-v", "error", "-y"])
        .args(["-nostats", "-progress", "pipe:1", "-stats_period", "0.1"])
        .args(plan.device_args())
        .args(["-ss", &format!("{start:.3}"), "-t", &format!("{length:.3}")])
        .arg("-i")
        .arg(tools::media_path(job.src))
        .args(["-map", "0:V:0", "-an", "-sn", "-dn"])
        .args(plan.encode_args().unwrap_or_default())
        .args(plan.colour_args())
        .args(["-f", "mov"])
        .arg(out);
    let began = Instant::now();
    let limit = hw.map(|_| HW_STALL);
    let Some(done) = finish(cmd, cancel, limit)? else {
        return Ok(Err("it stopped making progress".into()));
    };
    if !done.ok {
        return Ok(Err(done.said));
    }
    Ok(Ok(Pace::from_progress(
        &done.lines,
        began.elapsed().as_secs_f64(),
    )))
}

/// how fast one sample encoded: frames between ffmpeg's first and last
/// progress report and the time between them, so starting ffmpeg, seeking
/// and opening a device don't count. a long encode pays those once, a
/// short sample every time: counted, they made the graphics card look three
/// to ten times slower than it was
#[derive(Debug, Clone, Copy, Default)]
struct Pace {
    frames: f64,
    seconds: f64,
    /// the whole run, for a sample too quick to report twice
    wall: f64,
}

impl Pace {
    fn from_progress(lines: &[(Instant, String)], wall: f64) -> Self {
        let reports: Vec<(Instant, f64)> = lines
            .iter()
            .filter_map(|(at, l)| Some((*at, l.strip_prefix("frame=")?.trim().parse().ok()?)))
            .collect();
        let (frames, seconds) = match (reports.first(), reports.last()) {
            (Some((t0, f0)), Some((t1, f1))) if f1 > f0 => {
                (f1 - f0, t1.duration_since(*t0).as_secs_f64())
            }
            _ => (0.0, 0.0),
        };
        Self {
            frames,
            seconds,
            wall,
        }
    }
}

/// a finished ffmpeg: whether it succeeded, its stderr, and its stdout
/// lines with when each arrived
struct Finished {
    ok: bool,
    said: String,
    lines: Vec<(Instant, String)>,
}

/// runs to the end; None if it ran past `limit`
fn finish(
    mut cmd: Command,
    cancel: &AtomicBool,
    limit: Option<Duration>,
) -> Result<Option<Finished>> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stderr = child.stderr.take();
    let said = std::thread::spawn(move || stderr.map(tools::read_lossy).unwrap_or_default());
    let stdout = child.stdout.take();
    let lines = std::thread::spawn(move || {
        stdout
            .into_iter()
            .flat_map(tools::lossy_lines)
            .map(|l| (Instant::now(), l))
            .collect::<Vec<_>>()
    });
    let began = Instant::now();
    let status = loop {
        let cancelled = cancel.load(Ordering::SeqCst);
        if cancelled || limit.is_some_and(|l| began.elapsed() > l) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = said.join();
            let _ = lines.join();
            return if cancelled {
                Err(Error::Cancelled)
            } else {
                Ok(None)
            };
        }
        match child.try_wait()? {
            Some(status) => break status,
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    Ok(Some(Finished {
        ok: status.success(),
        said: said.join().unwrap_or_default(),
        lines: lines.join().unwrap_or_default(),
    }))
}

fn packet_sizes(tools: &Tools, file: &Path) -> Result<Vec<u64>> {
    let mut cmd = tools::command(&tools.ffprobe);
    cmd.args([
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "packet=size",
        "-of",
        "csv=p=0",
    ])
    .arg(file);
    let out = tools::run_checked("ffprobe", &mut cmd)?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.trim().trim_end_matches(',').parse().ok())
        .collect())
}

/// the sample against the same seconds of the original through the same
/// filters. None if ffmpeg couldn't compare them
fn score(
    tools: &Tools,
    job: &Job,
    sample: &Path,
    start: f64,
    length: f64,
    metric: Metric,
    cancel: &AtomicBool,
) -> Result<Option<f64>> {
    let mut reference = job.plan.filters.join(",");
    if !reference.is_empty() {
        reference.push(',');
    }
    let measure = match metric {
        // every other frame: scoring is a good share of an estimate's time,
        // and a sample's average hardly moves
        Metric::Vmaf => {
            let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
            format!("libvmaf=n_threads={threads}:n_subsample=2:ts_sync_mode=nearest:shortest=1")
        }
        Metric::Ssim => "ssim=ts_sync_mode=nearest:shortest=1".to_string(),
    };
    let graph = format!(
        "[0:v]setpts=PTS-STARTPTS,format=yuv420p10le[d];\
         [1:V:0]{reference}setpts=PTS-STARTPTS,format=yuv420p10le[r];\
         [d][r]{measure}"
    );
    let mut cmd = tools::command(&tools.ffmpeg);
    cmd.args(["-nostdin", "-hide_banner", "-nostats", "-v", "info"])
        .arg("-i")
        .arg(sample)
        .args(["-ss", &format!("{start:.3}"), "-t", &format!("{length:.3}")])
        .arg("-i")
        .arg(tools::media_path(job.src))
        .arg("-filter_complex")
        .arg(graph)
        .args(["-f", "null", "-"]);
    match finish(cmd, cancel, None)? {
        Some(done) if done.ok => Ok(parse_score(&done.said, metric)),
        _ => Ok(None),
    }
}

/// "VMAF score: 95.37" or the Y of "SSIM Y:0.98 (17.8) U:..."
fn parse_score(log: &str, metric: Metric) -> Option<f64> {
    log.lines().rev().find_map(|l| {
        let v = match metric {
            Metric::Vmaf => l.split("VMAF score:").nth(1)?.split_whitespace().next()?,
            Metric::Ssim => l.split("SSIM Y:").nth(1)?.split_whitespace().next()?,
        };
        v.parse::<f64>().ok().filter(|v| v.is_finite())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_spread_through_the_kept_part_and_stay_inside_it() {
        let s = spots(10.0, 70.0, 25.0);
        assert_eq!(s.len(), SAMPLES);
        for (start, length) in &s {
            assert_eq!(*length, SAMPLE_SECONDS);
            assert!(*start >= 9.99 && start + length <= 70.0, "{s:?}");
            // a quarter of a frame before one
            let frames = start * 25.0 + 0.25;
            assert!((frames - frames.round()).abs() < 1e-6, "{start}");
        }
        // evenly: the gaps between starts are the same
        let gaps: Vec<f64> = s.windows(2).map(|w| w[1].0 - w[0].0).collect();
        assert!(gaps.iter().all(|g| (g - 10.0).abs() < 1e-6), "{gaps:?}");
        // a film shorter than the samples together is one sample, whole
        assert_eq!(spots(0.0, 9.0, 24.0), vec![(0.0, 9.0)]);
    }

    #[test]
    fn the_worst_sample_decides_the_words() {
        let vmaf = |worst| Score {
            metric: Metric::Vmaf,
            worst,
            mean: 99.0,
        };
        assert_eq!(vmaf(96.0).loss(), Loss::None);
        assert_eq!(vmaf(90.0).loss(), Loss::Slight);
        assert_eq!(vmaf(80.0).loss(), Loss::Visible);
        assert_eq!(vmaf(60.0).loss(), Loss::Clear);
        let ssim = |worst| Score {
            metric: Metric::Ssim,
            worst,
            mean: 1.0,
        };
        assert_eq!(ssim(0.99).loss(), Loss::None);
        assert_eq!(ssim(0.977).loss(), Loss::Slight);
        assert_eq!(ssim(0.96).loss(), Loss::Visible);
        assert_eq!(ssim(0.9).loss(), Loss::Clear);
        assert_eq!(vmaf(95.7).shown(), "VMAF 95 of 100");
    }

    #[test]
    fn scores_come_from_ffmpegs_last_word() {
        let vmaf = "[Parsed_libvmaf_6 @ 0x55] VMAF score: 95.377674\n";
        assert_eq!(parse_score(vmaf, Metric::Vmaf), Some(95.377674));
        let ssim = "[Parsed_ssim_6 @ 0x5] SSIM Y:0.983648 (17.86) U:0.99 (20.1) V:0.99 (20.2) All:0.986010 (18.55)\n";
        assert_eq!(parse_score(ssim, Metric::Ssim), Some(0.983648));
        assert_eq!(parse_score("nothing here", Metric::Vmaf), None);
        assert_eq!(parse_score("SSIM Y:inf (inf)", Metric::Ssim), None);
    }

    #[test]
    fn pace_counts_frames_between_reports_not_the_start_up() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let lines = vec![
            (at(900), "frame=0".to_string()),
            (at(1000), "frame=10".to_string()),
            (at(1100), "out_time_us=400000".to_string()),
            (at(1500), "frame=60".to_string()),
        ];
        // 50 frames in half a second, though the run took two
        let p = Pace::from_progress(&lines, 2.0);
        assert_eq!(p.frames, 60.0);
        assert!((p.seconds - 0.6).abs() < 1e-9, "{p:?}");
        assert_eq!(p.wall, 2.0);
        let quick = Pace::from_progress(&lines[..1], 0.3);
        assert_eq!(quick.frames, 0.0);
    }

    #[test]
    fn va_api_opens_its_device_and_uploads_last() {
        let hw = Hardware {
            kind: HwKind::Vaapi,
            device: Some("/dev/dri/renderD129".into()),
            notch: 0,
        };
        assert_eq!(
            hw.device_args(),
            [
                "-init_hw_device",
                "vaapi=pf:/dev/dri/renderD129",
                "-filter_hw_device",
                "pf"
            ]
        );
        let plan = VideoPlan::plain(VideoFormat::Hevc, Quality::High).on(hw.clone());
        let args = plan.encode_args().expect("a re-encode");
        let vf = args
            .iter()
            .position(|a| a == "-vf")
            .map(|i| args[i + 1].as_str());
        assert_eq!(vf, Some("format=nv12,hwupload"));
        assert!(args.windows(2).any(|w| w == ["-c:v", "hevc_vaapi"]));
        assert!(args.windows(2).any(|w| w == ["-tag:v", "hvc1"]));
        assert!(args.windows(2).any(|w| w == ["-qp", "20"]));
        // a notch higher is three steps of quantiser finer
        let finer = Hardware {
            notch: 1,
            ..hw.clone()
        }
        .encoder_args(VideoFormat::Hevc, Quality::High, false);
        assert!(finer.windows(2).any(|w| w == ["-qp", "17"]));
        // the others take frames from memory as they are
        let nvenc = Hardware {
            kind: HwKind::Nvenc,
            device: None,
            notch: 0,
        };
        assert!(nvenc.device_args().is_empty());
        assert_eq!(nvenc.filter_tail(false), None);
        // a 10-bit master stays 10-bit in H.265 on every card, never in H.264
        let main10 = nvenc.encoder_args(VideoFormat::Hevc, Quality::High, true);
        assert!(main10.windows(2).any(|w| w == ["-pix_fmt", "p010le"]));
        assert!(main10.windows(2).any(|w| w == ["-profile:v", "main10"]));
        assert!(
            !nvenc
                .encoder_args(VideoFormat::H264, Quality::High, true)
                .iter()
                .any(|a| a == "p010le")
        );
        assert_eq!(hw.filter_tail(true), Some("format=p010,hwupload"));
        let h264 = nvenc.encoder_args(VideoFormat::H264, Quality::Best, false);
        assert!(h264.windows(2).any(|w| w == ["-c:v", "h264_nvenc"]));
        assert!(h264.windows(2).any(|w| w == ["-profile:v", "high"]));
        assert!(h264.windows(2).any(|w| w == ["-cq", "14"]));
        // VideoToolbox counts up for better
        let vt = Hardware {
            kind: HwKind::VideoToolbox,
            device: None,
            notch: 1,
        };
        assert!(
            vt.encoder_args(VideoFormat::H264, Quality::High, false)
                .windows(2)
                .any(|w| w == ["-q:v", "78"])
        );
    }

    #[test]
    fn frames_are_paired_by_time_even_when_mkv_rounds_it() {
        let Ok(tools) = Tools::locate() else { return };
        let dir = tools::test_scratch("pairing");
        let src = dir.join("src.mov");
        let copy = dir.join("copy.mkv");
        let made = tools::command(&tools.ffmpeg)
            .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc2=duration=3:size=320x240:rate=24")
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&src)
            .status()
            .is_ok_and(|s| s.success())
            && tools::command(&tools.ffmpeg)
                .args(["-nostdin", "-v", "error", "-y", "-i"])
                .arg(&src)
                .args(["-c", "copy"])
                .arg(&copy)
                .status()
                .is_ok_and(|s| s.success());
        assert!(made, "building the films");
        let plan = VideoPlan::plain(VideoFormat::H264, Quality::High);
        let job = Job {
            src: &src,
            plan: &plan,
            from: 0.0,
            to: 3.0,
            frames: 72.0,
            fps: 24.0,
            source_fps: 24.0,
            hardware: false,
        };
        // the same frames: anything short of identical is frames paired
        // with their neighbours
        let s = score(
            &tools,
            &job,
            &copy,
            0.0,
            3.0,
            Metric::Ssim,
            &AtomicBool::new(false),
        )
        .expect("scoring ran")
        .expect("a score");
        assert!(s > 0.999, "SSIM {s}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
