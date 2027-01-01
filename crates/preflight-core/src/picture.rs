use std::process::Command;

use serde::Serialize;

use crate::framing::{FramingAnalyser, FramingStats};
use crate::levels::{LevelsAnalyser, LevelsStats};
use crate::motion::{MotionAnalyser, MotionStats};
use crate::types::{Seconds, TimeRange};

#[derive(Debug, Clone, Default, Serialize)]
pub struct PictureAnalysis {
    /// runs of ≥ 0.5 s where ≥ 98% of pixels are under 10% luminance
    pub black: Vec<TimeRange>,
    /// runs of ≥ 2 s where consecutive frames differ by less than −60 dB
    pub frozen: Vec<TimeRange>,
    pub interlace: Option<FieldStats>,
    pub vfr_ratio: Option<f64>,
    /// duration spread relative to the mean, for telling timestamp rounding apart from variable rates
    pub vfr_spread: Option<f64>,
    /// brightness levels from small samples, two a second
    pub levels: Option<LevelsStats>,
    /// black bars, from the same samples
    pub framing: Option<FramingStats>,
    /// every frame against the one before: stray frames, repeats, flashing
    pub motion: Option<MotionStats>,
    pub damage: Damage,
    pub last_frame: Option<Seconds>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Damage {
    /// several log lines at the same picture time usually describe a single damaged packet or frame
    pub errors: u64,
    /// roughly when (the picture's time when the error was logged), the
    /// first few
    pub at: Vec<Seconds>,
    /// the container says data is missing: a copy or export that stopped
    pub partial_file: bool,
    /// the sound decoder's incidents, counted the same way
    pub sound_errors: u64,
    pub sound_at: Vec<Seconds>,
    pub examples: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FieldStats {
    pub tff: u64,
    pub bff: u64,
    pub progressive: u64,
    pub undetermined: u64,
}

pub const LEVELS_FPS: f64 = 2.0;
const LEVELS_W: usize = 320;
const LEVELS_H: usize = 180;
/// the per-frame copy for frame-to-frame changes; tiny so a long film
/// costs little
const MOTION_W: usize = 64;
const MOTION_H: usize = 36;
/// ADR-0001
const MOTION_PRE_W: usize = 256;
const MOTION_PRE_H: usize = 144;
const DAMAGE_KEEP: usize = 20;

/// ADR-0001
fn graphs() -> [String; 3] {
    [
        format!(
            "[0:V:0]crop=w='min(iw,{IDET_W})':h='min(ih,{IDET_H})':\
             x='trunc((iw-ow)/4)*2':y='trunc((ih-oh)/4)*2',idet[dout]"
        ),
        format!("[0:V:0]fps={LEVELS_FPS},scale={LEVELS_W}:{LEVELS_H}:flags=area,{LUMA}[lout]"),
        // signalstats only reads Y, and taking 4:2:0 directly saves the
        // grey-to-yuvj444p conversion ffmpeg would slip in after extractplanes
        format!(
            "[0:V:0]scale={MOTION_PRE_W}:{MOTION_PRE_H}:flags=fast_bilinear,\
             vfrdet,blackdetect=d=0.5:pix_th=0.10,freezedetect=n=-60dB:d=2,\
             scale={MOTION_W}:{MOTION_H}:flags=area,format=yuv420p,signalstats=threads=1,\
             metadata=print:key=lavfi.signalstats.YAVG,\
             metadata=print:key=lavfi.signalstats.YDIF[mout]"
        ),
    ]
}

/// runs the graphs over the first input. what comes next on the command line
/// says where the levels samples, the one picture output, go
pub(crate) fn add_graphs(cmd: &mut Command) {
    for graph in graphs() {
        cmd.arg("-filter_complex").arg(graph);
    }
    cmd.args(["-map", "[dout]", "-f", "null", "-"])
        .args(["-map", "[mout]", "-f", "null", "-"])
        .args(["-map", "[lout]"]);
}

/// interlacing lives in alternate lines. crop around the centre without rescaling those lines
const IDET_W: usize = 640;
const IDET_H: usize = 360;

/// the Y plane as it is, 8-bit. ffmpeg's own grey format stretches video
/// range to full range, which would put every black below black
const LUMA: &str = "format=yuv420p,extractplanes=y";

pub(crate) const SAMPLE_BYTES: usize = LEVELS_W * LEVELS_H;

pub(crate) struct Samples {
    levels: LevelsAnalyser,
    framing: FramingAnalyser,
    n: u64,
}

impl Samples {
    pub fn new() -> Self {
        Self {
            levels: LevelsAnalyser::new(1.0 / LEVELS_FPS),
            framing: FramingAnalyser::default(),
            n: 0,
        }
    }

    pub fn feed(&mut self, luma: &[u8]) {
        if luma.len() < SAMPLE_BYTES {
            return;
        }
        let luma = &luma[..SAMPLE_BYTES];
        self.levels.feed(luma, self.seconds());
        self.framing.feed(luma, LEVELS_W, LEVELS_H);
        self.n += 1;
    }

    /// how far into the film the samples have got
    pub fn seconds(&self) -> Seconds {
        self.n as f64 / LEVELS_FPS
    }
}

pub(crate) fn assemble(log: &str, samples: Samples, frames: FrameLog) -> PictureAnalysis {
    let mut analysis = parse_log(log);
    analysis.levels = Some(samples.levels.finish());
    analysis.framing = Some(samples.framing.finish());
    analysis.last_frame = frames.motion.last_time();
    analysis.motion = (frames.motion.frames() > 0).then(|| frames.motion.finish());
    analysis.damage = frames.damage;
    analysis
}

#[derive(Default)]
pub(crate) struct FrameLog {
    motion: MotionAnalyser,
    /// the frame being read: its time and mean luma, until its YDIF arrives
    time: Option<f64>,
    luma: Option<f64>,
    damage: Damage,
    /// the codec of the sound decoded alongside, whose errors aren't the
    /// picture's
    sound_codec: Option<String>,
    last_picture: Option<f64>,
    last_sound: Option<f64>,
}

impl FrameLog {
    pub fn new(sound_codec: Option<String>) -> Self {
        Self {
            sound_codec,
            ..Self::default()
        }
    }

    pub fn take(&mut self, line: &str) -> bool {
        if from_filter(line, "metadata") {
            if let Some(t) = field_after(line, "pts_time:") {
                self.time = Some(t);
            } else if let Some(y) = field_after(line, "lavfi.signalstats.YAVG=") {
                self.luma = Some(y);
            } else if let Some(d) = field_after(line, "lavfi.signalstats.YDIF=")
                && let (Some(t), Some(y)) = (self.time, self.luma.take())
            {
                self.motion.feed(t, y, d);
            }
            return true;
        }
        let Some(source) = damage_source(line, self.sound_codec.as_deref()) else {
            return false;
        };
        let partial = line.contains("partial file");
        let d = &mut self.damage;
        if partial {
            d.partial_file = true;
        }
        let sound = source == Source::Sound;
        // a recording that starts mid-stream makes the decoder grumble until
        // its first whole frame; that isn't damage. the sound can run ahead
        // of the picture, so its errors count from the start
        if !sound && self.time.is_none() && !partial {
            return true;
        }
        let t = self.time.unwrap_or(0.0);
        let (last, errors, at) = if sound {
            (&mut self.last_sound, &mut d.sound_errors, &mut d.sound_at)
        } else {
            (&mut self.last_picture, &mut d.errors, &mut d.at)
        };
        if *last == Some(t) {
            return true;
        }
        *last = Some(t);
        *errors += 1;
        if at.len() < DAMAGE_KEEP {
            at.push(t);
        }
        if d.examples.len() < DAMAGE_KEEP {
            d.examples.push(line.to_string());
        }
        true
    }
}

#[derive(Debug, PartialEq)]
enum Source {
    Picture,
    Sound,
}

/// count decoder and demuxer damage, skipping duplicate parser messages
fn damage_source(line: &str, sound_codec: Option<&str>) -> Option<Source> {
    let rest = line.strip_prefix('[')?;
    let (context, after) = rest.split_once(" @ ")?;
    let (_, level) = after.split_once("] [")?;
    let error = level.starts_with("error]") || level.starts_with("fatal]");
    let concealed = level.starts_with("warning]") && level.contains("corrupt decoded frame");
    let ours = context.starts_with("Parsed_")
        || context.starts_with("swscaler")
        || context.starts_with("graph")
        || context.starts_with("AVFilterGraph")
        || context.starts_with("out#")
        || context == "null"
        || context == "NULL";
    if !(error || concealed) || ours {
        return None;
    }
    // the decoder's name starts with the codec's (mp3 decodes as mp3float)
    let sound = context.starts_with("aist#")
        || sound_codec.is_some_and(|c| !c.is_empty() && context.starts_with(c));
    Some(if sound {
        Source::Sound
    } else {
        Source::Picture
    })
}

fn field_after(line: &str, key: &str) -> Option<f64> {
    let (_, rest) = line.split_once(key)?;
    parse_secs(rest.split_whitespace().next()?)
}

/// ffmpeg prints its stream list in pieces. a filter's message that lands
/// between two of them ends up on the same line without its tag, so this
/// gives it a line of its own again
pub(crate) fn split_joined(line: &str) -> Option<String> {
    let rest = line.strip_prefix("[info] ")?;
    [
        ("frame:", "metadata"),
        ("lavfi.signalstats.", "metadata"),
        ("black_start:", "blackdetect"),
        ("lavfi.freezedetect.", "freezedetect"),
    ]
    .iter()
    .find_map(|(message, filter)| {
        let at = rest.find(message)?;
        Some(format!("[{filter} @ 0x0] [info] {}", &rest[at..]))
    })
}

pub fn parse_log(stderr: &str) -> PictureAnalysis {
    let mut black = Vec::new();
    let mut frozen = Vec::new();
    let mut freeze_start: Option<f64> = None;
    let mut freeze_duration: Option<f64> = None;

    let mut interlace = None;
    let mut vfr_ratio = None;
    let mut vfr_spread = None;

    for line in stderr.lines() {
        if let Some(stats) = idet_line(line) {
            interlace = Some(stats);
        } else if let Some(stats) = vfrdet_line(line) {
            vfr_ratio = stats.map(|s| s.0);
            vfr_spread = stats.and_then(|s| s.1);
        } else if from_filter(line, "blackdetect") {
            let start = black_field(line, "black_start:");
            let end = black_field(line, "black_end:");
            if let (Some(start), Some(end)) = (start, end) {
                black.push(TimeRange::new(start, end));
            }
        } else if from_filter(line, "freezedetect") {
            if let Some(v) = freeze_field(line, "lavfi.freezedetect.freeze_start:") {
                // a second start before an end means the first was never
                // closed; treat it like an unclosed freeze at EOF
                if let Some(range) = close_unended(freeze_start, freeze_duration) {
                    frozen.push(range);
                }
                freeze_start = Some(v);
                freeze_duration = None;
            } else if let Some(v) = freeze_field(line, "lavfi.freezedetect.freeze_duration:") {
                freeze_duration = Some(v);
            } else if let Some(v) = freeze_field(line, "lavfi.freezedetect.freeze_end:") {
                if let Some(start) = freeze_start.take() {
                    frozen.push(TimeRange::new(start, v));
                }
                freeze_duration = None;
            }
        }
    }
    if let Some(range) = close_unended(freeze_start, freeze_duration) {
        frozen.push(range);
    }

    PictureAnalysis {
        black,
        frozen,
        interlace,
        vfr_ratio,
        vfr_spread,
        ..PictureAnalysis::default()
    }
}

/// true for a log line written by `filter`. ffmpeg 6 tags them
/// `[blackdetect @ 0x...]`, ffmpeg 7 and later `[Parsed_blackdetect_3 @ 0x...]`
fn from_filter(line: &str, filter: &str) -> bool {
    let Some(tag) = line
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(" @ "))
        .map(|(tag, _)| tag)
    else {
        return false;
    };
    tag == filter
        || tag
            .strip_prefix("Parsed_")
            .and_then(|t| t.strip_prefix(filter))
            .is_some_and(|n| n.starts_with('_') && n[1..].bytes().all(|b| b.is_ascii_digit()))
}

fn idet_line(line: &str) -> Option<FieldStats> {
    let (_, rest) = line.split_once("Multi frame detection:")?;
    let mut nums = rest
        .split_whitespace()
        .filter_map(|tok| tok.parse::<u64>().ok());
    Some(FieldStats {
        tff: nums.next()?,
        bff: nums.next()?,
        progressive: nums.next()?,
        undetermined: nums.next()?,
    })
}

/// outer None means this is not a VFR report. inner None means ffmpeg omitted the spread
fn vfrdet_line(line: &str) -> Option<Option<(f64, Option<f64>)>> {
    if !from_filter(line, "vfrdet") {
        return None;
    }
    let (_, rest) = line.split_once("VFR:")?;
    let counts = rest.split_once('(')?.1.split_once(')')?.0;
    let (vfr, cfr) = counts.split_once('/')?;
    let (vfr, cfr) = (
        vfr.trim().parse::<f64>().ok()?,
        cfr.trim().parse::<f64>().ok()?,
    );
    if vfr + cfr <= 0.0 {
        return Some(None);
    }
    let field = |key: &str| -> Option<f64> {
        let (_, after) = rest.split_once(key)?;
        after.split_whitespace().next()?.parse::<f64>().ok()
    };
    let spread = match (field("min:"), field("max:"), field("avg:")) {
        // durations a single tick apart are timestamp rounding (a steady
        // 120 fps in milliseconds alternates 8 and 9), not a changing rate
        (Some(min), Some(max), Some(_)) if max - min <= 1.0 => Some(0.0),
        (Some(min), Some(max), Some(avg)) if avg > 0.0 => Some((max - min) / avg),
        _ => None,
    };
    Some(Some((vfr / (vfr + cfr), spread)))
}

fn close_unended(start: Option<f64>, duration: Option<f64>) -> Option<TimeRange> {
    let (start, duration) = (start?, duration?);
    Some(TimeRange::new(start, start + duration))
}

/// blackdetect packs `key:value` pairs separated by spaces on one line
fn black_field(line: &str, key: &str) -> Option<f64> {
    line.split_whitespace()
        .find_map(|tok| tok.strip_prefix(key))
        .and_then(parse_secs)
}

/// freezedetect logs one `key: value` per line
fn freeze_field(line: &str, key: &str) -> Option<f64> {
    let (_, rest) = line.split_once(key)?;
    parse_secs(rest.trim())
}

fn parse_secs(s: &str) -> Option<f64> {
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_one_tick_spread_is_rounding_not_a_changing_rate() {
        let line = "[Parsed_vfrdet_2 @ 0x1] [info] VFR:0.682451 (245/114) min: 8 max: 9 avg: 8";
        assert_eq!(vfrdet_line(line), Some(Some((245.0 / 359.0, Some(0.0)))));
        let real = "[Parsed_vfrdet_2 @ 0x1] [info] VFR:0.105762 (279/2359) min: 19 max: 38 avg: 28";
        let Some(Some((_, Some(spread)))) = vfrdet_line(real) else {
            panic!("no spread")
        };
        assert!(spread > 0.5, "{spread}");
    }

    use super::*;

    // captured from ffmpeg 6.1 on a testsrc clip with a black box at 4-5 s
    // and a concat of testsrc, flat grey, testsrc
    const REAL_LOG: &str = "\
  Stream #0:0: Video: wrapped_avframe, yuv420p(progressive), 320x240 [SAR 1:1 DAR 4:3], q=2-31, 200 kb/s, 25 fps, 25 tbn (default)
    Metadata:
      handler_name    : VideoHandler
      vendor_id       : FFMP
      encoder         : Lavc60.31.102 wrapped_avframe
[blackdetect @ 0x7dad2c002340] black_start:4 black_end:5.04 black_duration:1.04
[freezedetect @ 0x56603420f880] lavfi.freezedetect.freeze_start: 4
[freezedetect @ 0x56603420f880] lavfi.freezedetect.freeze_duration: 3
[freezedetect @ 0x56603420f880] lavfi.freezedetect.freeze_end: 7
[out#0/null @ 0x6081c4e64ac0] video:117kB audio:0kB subtitle:0kB other streams:0kB global headers:0kB muxing overhead: unknown
";

    fn approx(r: &TimeRange, start: f64, end: f64) -> bool {
        (r.start - start).abs() < 1e-9 && (r.end - end).abs() < 1e-9
    }

    #[test]
    fn parses_both_event_types_from_real_log() {
        let a = parse_log(REAL_LOG);
        assert_eq!(a.black.len(), 1);
        assert!(approx(&a.black[0], 4.0, 5.04));
        assert_eq!(a.frozen.len(), 1);
        assert!(approx(&a.frozen[0], 4.0, 7.0));
    }

    #[test]
    fn noise_between_freeze_lines_is_ignored() {
        let log = "\
[freezedetect @ 0x56603420f880] lavfi.freezedetect.freeze_start: 7.2
[mov,mp4,m4a,3gp,3g2,mj2 @ 0x5d1] stream 1, timescale not set
frame=  250 fps=0.0 q=-0.0 Lsize=N/A time=00:00:09.96 bitrate=N/A speed= 368x
[freezedetect @ 0x56603420f880] lavfi.freezedetect.freeze_duration: 2.56
    encoder         : black_start:99 black_end:100
[blackdetect @ 0x7dad2c002340] black_start:1 black_end:1.6 black_duration:0.6
[freezedetect @ 0x56603420f880] lavfi.freezedetect.freeze_end: 9.76
[blackdetect @ 0x7dad2c002340] black_start:8.5 black_end:9 black_duration:0.5
";
        let a = parse_log(log);
        assert_eq!(a.black.len(), 2);
        assert!(approx(&a.black[0], 1.0, 1.6));
        assert!(approx(&a.black[1], 8.5, 9.0));
        assert_eq!(a.frozen.len(), 1);
        assert!(approx(&a.frozen[0], 7.2, 9.76));
    }

    // captured from ffmpeg 9.0, which names filters in a complex graph
    const FFMPEG_9_LOG: &str = "\
[Parsed_vfrdet_2 @ 0x560520f61500] VFR:-nan (0/0)
[Parsed_idet_1 @ 0x560520f61200] Multi frame detection: TFF:     0 BFF:     0 Progressive:     0 Undetermined:     0
[Parsed_blackdetect_3 @ 0x7f9230003c00] black_start:2.52 black_end:3.52 black_duration:1
[Parsed_freezedetect_4 @ 0x7f9230003d00] lavfi.freezedetect.freeze_start: 4
[Parsed_freezedetect_4 @ 0x7f9230003d00] lavfi.freezedetect.freeze_duration: 2
[Parsed_freezedetect_4 @ 0x7f9230003d00] lavfi.freezedetect.freeze_end: 6
[Parsed_vfrdet_2 @ 0x7f9230003980] VFR:0.105762 (279/2359) min: 19 max: 38 avg: 28
[Parsed_idet_1 @ 0x7f9230003600] Multi frame detection: TFF:   100 BFF:     0 Progressive:    50 Undetermined:     0
";

    #[test]
    fn reads_ffmpeg_9_filter_names() {
        let a = parse_log(FFMPEG_9_LOG);
        assert_eq!(a.black.len(), 1);
        assert!(approx(&a.black[0], 2.52, 3.52));
        assert_eq!(a.frozen.len(), 1);
        assert!(approx(&a.frozen[0], 4.0, 6.0));
        let i = a.interlace.expect("idet");
        assert_eq!((i.tff, i.bff, i.progressive), (100, 0, 50));
        let v = a.vfr_ratio.expect("vfrdet");
        assert!((v - 279.0 / 2638.0).abs() < 1e-9, "{v}");
        let spread = a.vfr_spread.expect("spread");
        assert!((spread - 19.0 / 28.0).abs() < 1e-9);
    }

    #[test]
    fn vfrdet_without_variation_has_no_spread() {
        // ffmpeg 6.1 leaves min/max out when every frame matched
        let a = parse_log("[Parsed_vfrdet_0 @ 0x1] VFR:0.000000 (0/49)\n");
        assert_eq!(a.vfr_ratio, Some(0.0));
        assert_eq!(a.vfr_spread, None);
        let a = parse_log("[Parsed_vfrdet_0 @ 0x1] VFR:-nan (0/0)\n");
        assert_eq!(a.vfr_ratio, None);
    }

    #[test]
    fn filter_tags_match_exactly() {
        assert!(from_filter(
            "[blackdetect @ 0x1] black_start:1",
            "blackdetect"
        ));
        assert!(from_filter(
            "[Parsed_blackdetect_12 @ 0x1] x",
            "blackdetect"
        ));
        assert!(!from_filter(
            "[Parsed_blackdetectx_1 @ 0x1] x",
            "blackdetect"
        ));
        assert!(!from_filter(
            "    encoder: [blackdetect @ 0x1]",
            "blackdetect"
        ));
        assert!(!from_filter(
            "[Parsed_freezedetect_4 @ 0x1] x",
            "blackdetect"
        ));
    }

    #[test]
    fn trailing_freeze_with_duration_closes_at_start_plus_duration() {
        let log = "\
[freezedetect @ 0x56603420f880] lavfi.freezedetect.freeze_start: 4
[freezedetect @ 0x56603420f880] lavfi.freezedetect.freeze_duration: 3
[freezedetect @ 0x56603420f880] lavfi.freezedetect.freeze_end: 7
[freezedetect @ 0x56603420f880] lavfi.freezedetect.freeze_start: 12.5
[freezedetect @ 0x56603420f880] lavfi.freezedetect.freeze_duration: 2.25
[out#0/null @ 0x6081c4e64ac0] video:117kB audio:0kB subtitle:0kB other streams:0kB global headers:0kB muxing overhead: unknown
";
        let a = parse_log(log);
        assert_eq!(a.frozen.len(), 2);
        assert!(approx(&a.frozen[1], 12.5, 14.75));
    }

    #[test]
    fn trailing_freeze_without_duration_is_dropped() {
        // what ffmpeg 6.1 actually logs for a clip that is frozen to the end
        let log = "\
[freezedetect @ 0x55e6d4224780] lavfi.freezedetect.freeze_start: 0
[out#0/null @ 0x6081c4e64ac0] video:117kB audio:0kB subtitle:0kB other streams:0kB global headers:0kB muxing overhead: unknown
";
        assert!(parse_log(log).frozen.is_empty());
    }

    #[test]
    fn empty_and_garbage_logs_find_nothing() {
        let a = parse_log("");
        assert!(a.black.is_empty() && a.frozen.is_empty());
        let a = parse_log(
            "[blackdetect @ 0x1] black_start:nan black_end:2\n\
             [blackdetect @ 0x1] black_start:1\n\
             [freezedetect @ 0x2] lavfi.freezedetect.freeze_end: 3\n",
        );
        assert!(a.black.is_empty() && a.frozen.is_empty());
    }

    fn read_log(lines: &[&str], sound: Option<&str>) -> Damage {
        let mut log = FrameLog::new(sound.map(Into::into));
        for line in lines {
            log.take(line);
        }
        log.damage
    }

    const AT_9: &str = "[Parsed_metadata_16 @ 0x1] [info] frame:217  pts:111104  pts_time:9.04167";
    const AT_9_5: &str =
        "[Parsed_metadata_16 @ 0x1] [info] frame:229  pts:117248  pts_time:9.54167";

    #[test]
    fn one_bad_packet_is_one_incident() {
        // captured from ffmpeg 6.1 on a file with a run of bytes overwritten
        let d = read_log(
            &[
                AT_9,
                "[NULL @ 0x2] [error] Invalid NAL unit size (232452363 > 12590).",
                "[NULL @ 0x2] [error] missing picture in access unit with size 12594",
                "[h264 @ 0x3] [error] Invalid NAL unit size (232452363 > 12590).",
                "[h264 @ 0x3] [error] Error splitting the input into NAL units.",
                AT_9_5,
                "[vist#0:0/h264 @ 0x4] [error] Error submitting packet to decoder: Invalid data found when processing input",
            ],
            Some("aac"),
        );
        assert_eq!(d.errors, 2, "{d:?}");
        assert_eq!(d.at.len(), 2);
        assert!((d.at[0] - 9.04167).abs() < 1e-9);
        assert!(d.examples.iter().all(|e| !e.starts_with("[NULL")));
    }

    #[test]
    fn a_frame_printed_inside_the_stream_list_still_counts() {
        // captured from ffmpeg 8.0
        let mut log = FrameLog::new(None);
        for line in [
            "[info]     minor_version   : frame:0    pts:0       pts_time:0",
            "[Parsed_metadata_7 @ 0x1] [info] lavfi.signalstats.YAVG=125.724",
            "[Parsed_metadata_8 @ 0x2] [info] frame:0    pts:0       pts_time:0",
            "[info] 512lavfi.signalstats.YDIF=0",
        ] {
            let split = split_joined(line);
            assert!(log.take(split.as_deref().unwrap_or(line)));
        }
        assert_eq!(log.motion.frames(), 1);
        assert_eq!(split_joined("[info]     minor_version   : 512"), None);
    }

    #[test]
    fn a_patched_over_frame_counts_but_other_warnings_dont() {
        let d = read_log(
            &[
                AT_9,
                "[vist#0:0/h264 @ 0x4] [warning] corrupt decoded frame",
                "[swscaler @ 0x5] [warning] deprecated pixel format used",
                "[h264 @ 0x3] [warning] Increasing reorder buffer to 1",
            ],
            None,
        );
        assert_eq!(d.errors, 1, "{d:?}");
    }

    #[test]
    fn sound_decoder_errors_are_sound_damage() {
        let d = read_log(
            &[
                AT_9,
                "[aac @ 0x6] [error] channel element 3.9 is not allocated",
                "[aist#0:1/aac @ 0x7] [error] Error submitting packet to decoder: Invalid data found when processing input",
                "[aac @ 0x6] [warning] Sample rate index in program config element does not match",
            ],
            Some("aac"),
        );
        assert_eq!(d.errors, 0, "{d:?}");
        assert_eq!(d.sound_errors, 1);
        let d = read_log(
            &[AT_9, "[mp3float @ 0x8] [error] invalid new backstep -1"],
            Some("mp3"),
        );
        assert_eq!((d.errors, d.sound_errors), (0, 1));
    }
}
