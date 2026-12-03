//! the result as data, as terminal text, and as a standalone HTML page

use std::fmt::Write as _;

use serde::Serialize;

use crate::audio::AudioAnalysis;
use crate::audio::channels::StereoKind;
use crate::guides;
use crate::layout::{ChannelRole, role_name};
use crate::picture::PictureAnalysis;
use crate::preset::Preset;
use crate::types::{FileFacts, Finding, FrameRate, Severity, TimeRange, Verdict, timecode};

#[derive(Debug, Clone, Serialize)]
pub struct PresetSummary {
    pub id: String,
    pub name: String,
    /// loudness target carried over for the timeline's reference line
    pub target_lufs: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub preflight_version: String,
    pub ffmpeg_version: String,
    pub preset: PresetSummary,
    pub file: FileFacts,
    pub audio: Option<AudioAnalysis>,
    pub picture: Option<PictureAnalysis>,
    /// as rules::evaluate returned them, already sorted
    pub findings: Vec<Finding>,
    pub verdict: Verdict,
    /// how long the check took, which is the best guess for how long
    /// checking a fixed copy will take
    pub check_seconds: Option<f64>,
    /// the hardware decoder the picture went through, when one was faster
    pub decoded_on: Option<String>,
}

/// contract:
/// - new() fills preflight_version from crate::VERSION, verdict from
///   Verdict::from_findings, and PresetSummary from the preset
/// - to_json: serde_json pretty; non-finite floats come out as null, which
///   is acceptable
/// - to_text: terminal summary. line 1: file name, codec, WxH, fps,
///   duration, audio layout/rate; one line per finding "✗ title — detail"
///   with ✗ for Fail, ! for Warn, · for Info; blank line; "PASS"/"WARN"/
///   "FAIL" with the preset name. no colour codes, and control characters
///   from the file (a name can hold an escape sequence) are shown escaped
/// - to_html: one self-contained page, inline CSS, no JS, no external
///   assets, dark by default and light when the system asks or it's
///   printed, system font stack. the page gets sent to other people, so it
///   names the file but not the folder it's in, and "Fix here" in fixes
///   and guides points at the Preflight app. sections: header with a
///   verdict badge, file name and preset; findings grouped Fail/Warn/Info
///   with title, detail, why, fix and timecode chips (types::timecode with
///   the video frame rate; show at most 12 chips then "+N more");
///   spec sheet table from FileFacts (container, duration as timecode,
///   size in MiB/GiB, codec and profile, resolution, frame rate, aspect,
///   pix_fmt, scan, colour tags, where timecodes count from, each audio
///   stream's codec/layout/rate/bits numbered like the findings, the
///   checked one marked); measurements: integrated loudness, range, true
///   peak, sample peak, per-channel table (role, rms, peak, active %),
///   stereo kind and correlation, balance, mono sum loss, surround stats
///   when present; a loudness timeline as an inline SVG polyline of
///   short_term points (x = time with timecode ticks, y = −40..0 LUFS, a
///   dashed line at preset.target_lufs when present); footer with
///   preflight and ffmpeg versions. every string
///   that came from the file or the user is HTML-escaped (path, codec
///   names, layout, finding text)
/// - unit tests: to_html escapes a path containing `<script>`; to_text
///   contains each finding title and the verdict word; to_json parses back
///   and has verdict "fail" when a Fail finding is present
impl Report {
    pub fn new(
        preset: &Preset,
        ffmpeg_version: String,
        file: FileFacts,
        audio: Option<AudioAnalysis>,
        picture: Option<PictureAnalysis>,
        findings: Vec<Finding>,
    ) -> Self {
        let verdict = Verdict::from_findings(&findings);
        Self {
            preflight_version: crate::VERSION.to_string(),
            ffmpeg_version,
            preset: PresetSummary {
                id: preset.id.clone(),
                name: preset.name.clone(),
                target_lufs: preset.audio.target_lufs,
            },
            file,
            audio,
            picture,
            findings,
            verdict,
            check_seconds: None,
            decoded_on: None,
        }
    }

    pub fn to_json(&self) -> String {
        // only fails on non-string map keys, which none of these types have
        serde_json::to_string_pretty(self).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        let f = &self.file;
        let mut parts = vec![file_name(f)];
        if let Some(v) = &f.video {
            parts.push(format!(
                "{} {}x{} {} fps",
                v.codec, v.width, v.height, v.frame_rate
            ));
        }
        parts.push(timecode(f.duration, self.fps()));
        // the stream that was analysed, which --audio-stream may have moved
        let stream = self
            .audio
            .as_ref()
            .and_then(|a| f.audio.iter().find(|s| s.audio_index == a.audio_index))
            .or(f.audio.first());
        if let Some(a) = stream {
            parts.push(format!("{} {} Hz", audio_layout(a), a.sample_rate));
        } else {
            parts.push("no audio".to_string());
        }
        if let Some(gpu) = &self.decoded_on {
            parts.push(format!("decoded on the graphics card ({gpu})"));
        }
        out.push_str(&printable(&parts.join(" · ")));
        out.push('\n');
        for finding in &self.findings {
            let mark = match finding.severity {
                Severity::Fail => "✗",
                Severity::Warn => "!",
                Severity::Info => "·",
            };
            let _ = writeln!(
                out,
                "{mark} {} — {}",
                printable(&finding.title),
                printable(&finding.detail)
            );
        }
        out.push('\n');
        let _ = writeln!(out, "{} ({})", verdict_word(self.verdict), self.preset.name);
        out
    }

    pub fn to_html(&self) -> String {
        let mut h = String::new();
        let verdict = verdict_word(self.verdict);
        let name = esc(&file_name(&self.file));
        let _ = writeln!(
            h,
            "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
             <title>{verdict} · {name}</title>\n<style>{CSS}</style>\n</head>\n<body>\n<main>"
        );
        let _ = writeln!(
            h,
            "<header><span class=\"badge {cls}\">{verdict}</span><div><h1>{name}</h1>\
             <p class=\"muted\">Checked against {preset}</p></div></header>",
            cls = verdict.to_lowercase(),
            preset = esc(&self.preset.name),
        );
        self.html_findings(&mut h);
        self.html_spec(&mut h);
        self.html_measurements(&mut h);
        let _ = write!(
            h,
            "<footer>preflight {} · {}</footer>\n</main>\n</body>\n</html>\n",
            esc(&self.preflight_version),
            esc(&self.ffmpeg_version)
        );
        h
    }

    fn fps(&self) -> Option<FrameRate> {
        self.file.video.as_ref().map(|v| v.frame_rate)
    }

    fn html_findings(&self, h: &mut String) {
        h.push_str("<section><h2>Findings</h2>\n");
        if self.findings.is_empty() {
            h.push_str("<p class=\"muted\">Nothing to report.</p>\n");
        }
        for (severity, label) in [
            (Severity::Fail, "Fail"),
            (Severity::Warn, "Warn"),
            (Severity::Info, "Info"),
        ] {
            let group: Vec<&Finding> = self
                .findings
                .iter()
                .filter(|f| f.severity == severity)
                .collect();
            if group.is_empty() {
                continue;
            }
            let cls = label.to_lowercase();
            let _ = writeln!(h, "<h3 class=\"{cls}\">{label} ({})</h3>", group.len());
            for f in group {
                let _ = write!(
                    h,
                    "<article class=\"finding {cls}\"><h4>{}</h4><p>{}</p><p class=\"muted\">{}</p>",
                    esc(&f.title),
                    esc(&f.detail),
                    esc(&f.why)
                );
                if let Some(fix) = &f.fix {
                    let _ = write!(h, "<p><b>Fix:</b> {}</p>", esc(&in_app(fix)));
                }
                if let Some(g) = guides::guide(f.check).filter(|_| f.severity != Severity::Info) {
                    h.push_str(
                        "<details class=\"guide\"><summary>Step by step in your editor</summary>",
                    );
                    for (id, name) in guides::EDITOR_NAMES {
                        let Some(steps) = g.get(id) else { continue };
                        let _ = write!(h, "<h5>{name}</h5><ol>");
                        for step in steps {
                            let _ = write!(h, "<li>{}</li>", esc(&in_app(step)));
                        }
                        h.push_str("</ol>");
                    }
                    h.push_str("</details>");
                }
                // the same stretch clipped on both channels is one place to
                // look, not two chips
                let mut labels: Vec<String> = Vec::new();
                for r in &f.ranges {
                    let label = self.range_label(r);
                    if !labels.contains(&label) {
                        labels.push(label);
                    }
                }
                if !labels.is_empty() {
                    h.push_str("<p class=\"chips\">");
                    for label in labels.iter().take(MAX_CHIPS) {
                        let _ = write!(h, "<span class=\"chip\">{label}</span>");
                    }
                    if labels.len() > MAX_CHIPS {
                        let _ = write!(
                            h,
                            "<span class=\"chip more\">+{} more</span>",
                            labels.len() - MAX_CHIPS
                        );
                    }
                    h.push_str("</p>");
                }
                h.push_str("</article>\n");
            }
        }
        h.push_str("</section>\n");
    }

    fn range_label(&self, r: &TimeRange) -> String {
        let start = timecode(r.start, self.fps());
        if r.duration() > 0.0 {
            format!("{start}–{}", timecode(r.end, self.fps()))
        } else {
            start
        }
    }

    fn html_spec(&self, h: &mut String) {
        let f = &self.file;
        let mut rows: Vec<(String, String)> = vec![
            ("Container".into(), f.container.clone()),
            ("Duration".into(), timecode(f.duration, self.fps())),
            ("Size".into(), size(f.size_bytes)),
        ];
        match &f.video {
            Some(v) => {
                let codec = match &v.profile {
                    Some(p) => format!("{} ({p})", v.codec),
                    None => v.codec.clone(),
                };
                let scan = match v.field_order.as_deref() {
                    Some("progressive") => "progressive".to_string(),
                    Some(order) => format!("interlaced ({order})"),
                    None => "unknown".to_string(),
                };
                let colour = [&v.color_primaries, &v.color_transfer, &v.color_space]
                    .iter()
                    .map(|c| c.as_deref().unwrap_or("–"))
                    .collect::<Vec<_>>()
                    .join(" / ");
                rows.extend([
                    ("Video codec".into(), codec),
                    ("Resolution".into(), format!("{}×{}", v.width, v.height)),
                    ("Frame rate".into(), format!("{} fps", v.frame_rate)),
                    ("Aspect".into(), opt(&v.display_aspect_ratio)),
                    ("Pixel format".into(), opt(&v.pix_fmt)),
                    ("Scan".into(), scan),
                    ("Colour".into(), colour),
                ]);
            }
            None => rows.push(("Video".into(), "none".into())),
        }
        if let Some(fps) = self.fps() {
            // an editor set to the other kind of count lands elsewhere
            rows.push((
                "Timecodes".into(),
                if crate::types::drop_frames(fps) > 0 {
                    "from 00:00:00;00, drop-frame".into()
                } else {
                    "from 00:00:00:00".into()
                },
            ));
        }
        if f.audio.is_empty() {
            rows.push(("Audio".into(), "none".into()));
        }
        let checked = self.audio.as_ref().map(|a| a.audio_index);
        for a in &f.audio {
            let bits = a
                .bits_per_sample
                .filter(|b| *b > 0)
                .map(|b| format!(", {b}-bit"))
                .unwrap_or_default();
            // numbered like the multiple-streams finding, from 1
            let mark = if f.audio.len() > 1 && checked == Some(a.audio_index) {
                " (checked)"
            } else {
                ""
            };
            rows.push((
                format!("Audio {}{mark}", a.audio_index + 1),
                format!(
                    "{}, {}, {} Hz{bits}",
                    a.codec,
                    audio_layout(a),
                    a.sample_rate
                ),
            ));
        }
        for t in &f.subtitles {
            let language = t
                .language
                .as_deref()
                .map(|l| format!(", {l}"))
                .unwrap_or_default();
            rows.push((
                "Subtitles".into(),
                format!("{}{language}, a separate track", t.codec),
            ));
        }
        if f.video.as_ref().is_some_and(|v| v.closed_captions) {
            rows.push(("Captions".into(), "inside the picture stream".into()));
        }
        h.push_str("<section><h2>Spec sheet</h2>\n<table>\n");
        for (k, v) in rows {
            let _ = writeln!(h, "<tr><th>{}</th><td>{}</td></tr>", esc(&k), esc(&v));
        }
        h.push_str("</table>\n</section>\n");
    }

    fn html_measurements(&self, h: &mut String) {
        if self.audio.is_none() && self.picture.is_none() {
            return;
        }
        h.push_str("<section><h2>Measurements</h2>\n");
        if let Some(a) = &self.audio {
            let l = &a.loudness;
            let mut rows = vec![
                ("Integrated".to_string(), opt_f1(l.integrated_lufs, "LUFS")),
                ("Loudness range".to_string(), opt_f1(l.range_lu, "LU")),
                (
                    "True peak".to_string(),
                    format!("{} dBTP", f1(l.true_peak_dbtp)),
                ),
                (
                    "Sample peak".to_string(),
                    format!("{} dBFS", f1(l.sample_peak_dbfs)),
                ),
            ];
            if let Some(s) = &a.channels.stereo {
                let kind = match s.kind {
                    StereoKind::Stereo => "stereo",
                    StereoKind::DualMono => "dual mono",
                    StereoKind::PhaseInverted => "phase inverted",
                };
                rows.extend([
                    (
                        "Stereo".to_string(),
                        format!(
                            "{kind}, correlation {}",
                            minus(&format!("{:.2}", s.correlation))
                        ),
                    ),
                    (
                        "Balance (L − R)".to_string(),
                        format!("{} dB", f1(s.balance_db)),
                    ),
                    (
                        "Mono sum loss".to_string(),
                        format!("{} dB", f1(s.mono_sum_loss_db)),
                    ),
                ]);
            }
            if let Some(s) = &a.channels.surround {
                let has = |role: ChannelRole| a.roles.contains(&role);
                let lfe = match s.lfe_highband_ratio {
                    Some(r) => pct(r),
                    None if has(ChannelRole::Lfe) => "silent".to_string(),
                    None => "no LFE".to_string(),
                };
                let surround = match s.surround_minus_front_db {
                    Some(d) => format!("{} dB", f1(d)),
                    None => "no surrounds".to_string(),
                };
                rows.extend([
                    ("Centre active".to_string(), pct(s.center_active_ratio)),
                    ("LFE above 120 Hz".to_string(), lfe),
                    ("Surround vs front".to_string(), surround),
                ]);
            }
            h.push_str("<table>\n");
            for (k, v) in rows {
                let _ = writeln!(h, "<tr><th>{k}</th><td>{v}</td></tr>");
            }
            h.push_str("</table>\n");

            if !a.channels.per_channel.is_empty() {
                h.push_str(
                    "<h3>Channels</h3>\n<table class=\"grid\">\n\
                     <tr><th>#</th><th>Role</th><th>RMS dBFS</th><th>Peak dBFS</th><th>Active</th></tr>\n",
                );
                for c in &a.channels.per_channel {
                    let _ = writeln!(
                        h,
                        "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                        // counted from 1 like the "channel 3" in findings
                        c.channel + 1,
                        role_name(c.role),
                        f1(c.rms_dbfs),
                        f1(c.peak_dbfs),
                        pct(c.active_ratio)
                    );
                }
                h.push_str("</table>\n");
            }

            if !l.short_term.is_empty() {
                h.push_str("<h3>Short-term loudness</h3>\n");
                h.push_str(&self.timeline_svg(a));
            }
        }
        if let Some(p) = &self.picture {
            let _ = writeln!(
                h,
                "<p class=\"muted\">Picture: {} black run(s), {} frozen run(s).</p>",
                p.black.len(),
                p.frozen.len()
            );
        }
        h.push_str("</section>\n");
    }

    fn timeline_svg(&self, a: &AudioAnalysis) -> String {
        const W: f64 = 860.0;
        const H: f64 = 200.0;
        const LEFT: f64 = 44.0;
        // room above for the 0 label and below for the time ticks
        const TOP: f64 = 8.0;
        const BOTTOM: f64 = 22.0;
        // half a timecode label, so the last one isn't cut off
        const LABEL_HALF: f64 = 36.0;
        let points = &a.loudness.short_term;
        let last_t = points.iter().map(|p| p.t).fold(0.0, f64::max);
        let span = a.end().max(last_t).max(1.0);
        let x = |t: f64| LEFT + (t / span).clamp(0.0, 1.0) * (W - LEFT);
        // + 0.0 turns the -0 that 0 LUFS gives into 0
        let y = |lufs: f64| TOP + (-lufs / 40.0).clamp(0.0, 1.0) * H + 0.0;

        let mut s = format!(
            "<svg viewBox=\"0 0 {W} {}\" role=\"img\" aria-label=\"short-term loudness over time\">\n",
            TOP + H + BOTTOM
        );
        // at most eight ticks, on round times
        const STEPS: [f64; 14] = [
            1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1200.0, 1800.0,
            3600.0,
        ];
        let step = STEPS
            .into_iter()
            .find(|step| span / step <= 8.0)
            .unwrap_or_else(|| 3600.0 * (span / 3600.0 / 8.0).ceil());
        let mut t = step;
        while x(t) + LABEL_HALF <= W {
            let tx = x(t);
            let _ = writeln!(
                s,
                "<line x1=\"{tx:.1}\" y1=\"{TOP}\" x2=\"{tx:.1}\" y2=\"{}\" class=\"grid\"/>\
                 <text x=\"{tx:.1}\" y=\"{}\" class=\"t\">{}</text>",
                TOP + H,
                TOP + H + 16.0,
                timecode(t, self.fps())
            );
            t += step;
        }
        for level in [-40.0, -23.0, -10.0, 0.0] {
            let ly = y(level);
            let _ = writeln!(
                s,
                "<line x1=\"{LEFT}\" y1=\"{ly:.1}\" x2=\"{W}\" y2=\"{ly:.1}\" class=\"grid\"/>\
                 <text x=\"{}\" y=\"{:.1}\">{}</text>",
                LEFT - 6.0,
                ly + 4.0,
                minus(&format!("{level:.0}"))
            );
        }
        if let Some(target) = self.preset.target_lufs.filter(|t| t.is_finite()) {
            let ty = y(target);
            let _ = writeln!(
                s,
                "<line x1=\"{LEFT}\" y1=\"{ty:.1}\" x2=\"{W}\" y2=\"{ty:.1}\" class=\"target\"/>"
            );
        }
        // gated (silent) seconds sit on the floor so the line stays continuous
        let coords: Vec<String> = points
            .iter()
            .map(|p| {
                let lufs = p.lufs.filter(|v| v.is_finite()).unwrap_or(-40.0);
                format!("{:.1},{:.1}", x(p.t), y(lufs))
            })
            .collect();
        let _ = writeln!(s, "<polyline points=\"{}\"/>", coords.join(" "));
        s.push_str("</svg>\n");
        s
    }
}

const MAX_CHIPS: usize = 12;

const CSS: &str = "
:root {
  color-scheme: dark;
  --bg: #121417;
  --fg: #e4e6ea;
  --muted: #9aa0aa;
  --faint: #6c727c;
  --card: #1b1e23;
  --edge: #2a2f37;
  --rule: #23272d;
  --chip: #2a2e35;
  --fail: #ef6461;
  --warn: #e8b44c;
  --info: #8fb3e8;
}
@media (prefers-color-scheme: light) {
  :root {
    color-scheme: light;
    --bg: #ffffff;
    --fg: #1d2026;
    --muted: #5b616b;
    --faint: #6c727c;
    --card: #f4f5f7;
    --edge: #d9dce1;
    --rule: #e3e5e9;
    --chip: #e4e6ea;
    --fail: #c4302b;
    --warn: #8a5d00;
    --info: #2f5fae;
  }
}
* { box-sizing: border-box; }
body {
  margin: 0;
  background: var(--bg);
  color: var(--fg);
  font: 15px/1.5 system-ui, -apple-system, \"Segoe UI\", Roboto, Ubuntu, sans-serif;
}
main { max-width: 900px; margin: 0 auto; padding: 24px 20px 40px; }
header { display: flex; gap: 16px; align-items: center; margin-bottom: 8px; }
h1 { font-size: 1.4rem; margin: 0; word-break: break-all; }
h2 { font-size: 1.1rem; margin: 32px 0 8px; border-bottom: 1px solid var(--edge); padding-bottom: 4px; }
h3 { font-size: 0.95rem; margin: 20px 0 8px; }
h4 { margin: 0 0 4px; font-size: 1rem; }
p { margin: 4px 0; }
.muted { color: var(--muted); }
.badge {
  padding: 6px 14px;
  border-radius: 6px;
  font-weight: 700;
  letter-spacing: 0.05em;
  color: #121417;
  print-color-adjust: exact;
  -webkit-print-color-adjust: exact;
}
.badge.pass { background: #5cc98b; }
.badge.warn { background: #e8b44c; }
.badge.fail { background: #ef6461; }
h3.fail { color: var(--fail); }
h3.warn { color: var(--warn); }
h3.info { color: var(--info); }
.finding {
  background: var(--card);
  border: 1px solid var(--edge);
  border-radius: 6px;
  padding: 10px 14px;
  margin: 8px 0;
  break-inside: avoid;
}
.chips { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 8px; }
.chip {
  font: 12px ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  background: var(--chip);
  border-radius: 10px;
  padding: 2px 8px;
}
.chip.more { background: none; color: var(--muted); }
table { border-collapse: collapse; width: 100%; font-variant-numeric: tabular-nums; }
th, td { text-align: left; padding: 4px 8px; border-bottom: 1px solid var(--rule); }
th { color: var(--muted); font-weight: 500; width: 34%; }
table.grid th { width: auto; }
svg { width: 100%; height: auto; background: var(--card); border-radius: 4px; margin-top: 4px; }
svg text { fill: var(--muted); font-size: 11px; text-anchor: end; }
svg text.t { text-anchor: middle; }
svg line.grid { stroke: var(--chip); stroke-width: 1; }
svg line.target { stroke: var(--warn); stroke-width: 1.5; stroke-dasharray: 6 4; }
svg polyline { fill: none; stroke: var(--info); stroke-width: 1.5; }
footer { margin-top: 40px; color: var(--faint); font-size: 0.85rem; }
details.guide { margin-top: 8px; }
details.guide summary { cursor: pointer; color: var(--muted); }
details.guide h5 { margin: 12px 0 4px; font-size: 0.9rem; }
details.guide ol { margin: 0; padding-left: 20px; }
@media print {
  :root {
    color-scheme: light;
    --bg: #ffffff;
    --fg: #000000;
    --muted: #444a52;
    --faint: #5b616b;
    --card: #ffffff;
    --edge: #c9ccd2;
    --rule: #dcdfe3;
    --chip: #e4e6ea;
    --fail: #b02a25;
    --warn: #7a5200;
    --info: #24508f;
  }
  main { max-width: none; padding: 0; }
  /* closed guides would print as one line, so print them open */
  details.guide summary { display: none; }
  details.guide::details-content { content-visibility: visible; display: block; }
}
";

/// control characters shown as \u{1b}, so a file name can't drive the
/// terminal it's printed in
pub fn printable(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_control() {
            let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
        } else {
            out.push(c);
        }
    }
    out
}

/// fixes and guides are written for the app; the saved page has no button
fn in_app(s: &str) -> String {
    s.replace("Fix button here", "Fix button in the Preflight app")
        .replace("Fix here", "Fix in the Preflight app")
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn file_name(f: &FileFacts) -> String {
    f.path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| f.path.display().to_string())
}

fn audio_layout(a: &crate::types::AudioFacts) -> String {
    a.layout
        .clone()
        .unwrap_or_else(|| format!("{} ch", a.channels))
}

fn verdict_word(v: Verdict) -> &'static str {
    match v {
        Verdict::Pass => "PASS",
        Verdict::Warn => "WARN",
        Verdict::Fail => "FAIL",
    }
}

fn opt(s: &Option<String>) -> String {
    s.clone().unwrap_or_else(|| "–".to_string())
}

/// typographic minus so negative levels line up with "−∞"
fn minus(s: &str) -> String {
    s.replace('-', "−")
}

fn f1(x: f64) -> String {
    if x.is_nan() {
        "–".to_string()
    } else if x == f64::NEG_INFINITY {
        "−∞".to_string()
    } else if x == f64::INFINITY {
        "+∞".to_string()
    } else {
        // avoid printing "-0.0" for tiny negatives
        let r = (x * 10.0).round() / 10.0;
        minus(&format!("{:.1}", if r == 0.0 { 0.0 } else { r }))
    }
}

fn opt_f1(x: Option<f64>, unit: &str) -> String {
    match x {
        Some(v) => format!("{} {unit}", f1(v)),
        None => "–".to_string(),
    }
}

fn pct(ratio: f64) -> String {
    format!("{}%", f1(ratio * 100.0))
}

fn size(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else {
        format!("{:.1} MiB", b / MIB)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::audio::channels::{ChannelStats, ChannelsResult, StereoStats};
    use crate::audio::clipping::ClippingResult;
    use crate::audio::dropouts::DropoutsResult;
    use crate::audio::loudness::{LoudnessPoint, LoudnessResult};
    use crate::layout::ChannelRole;
    use crate::preset::{AudioSpec, VideoSpec};
    use crate::types::{AudioFacts, CheckId, VideoFacts};

    fn preset(target: Option<f64>) -> Preset {
        Preset {
            id: "galway-fleadh".into(),
            name: "Galway Film Fleadh".into(),
            summary: None,
            source: None,
            notes: None,
            video: VideoSpec::default(),
            audio: AudioSpec {
                target_lufs: target,
                ..AudioSpec::default()
            },
        }
    }

    fn facts(path: &str) -> FileFacts {
        FileFacts {
            path: PathBuf::from(path),
            container: "mov,mp4,m4a,3gp,3g2,mj2".into(),
            size_bytes: 3 * 1024 * 1024 * 1024 / 2,
            bit_rate: None,
            duration: 221.0,
            video: Some(VideoFacts {
                stream_index: 0,
                codec: "prores".into(),
                profile: Some("HQ".into()),
                width: 1920,
                height: 1080,
                frame_rate: FrameRate { num: 25, den: 1 },
                display_aspect_ratio: Some("16:9".into()),
                pix_fmt: Some("yuv422p10le".into()),
                field_order: Some("progressive".into()),
                color_primaries: Some("bt709".into()),
                color_transfer: None,
                color_space: Some("bt709".into()),
                color_range: None,
                sample_aspect_ratio: None,
                r_frame_rate: None,
                duration: None,
                bit_rate: None,
                rotation: None,
                start_time: None,
                closed_captions: false,
            }),
            audio: vec![AudioFacts {
                stream_index: 1,
                audio_index: 0,
                codec: "pcm_s24le".into(),
                sample_rate: 48000,
                channels: 2,
                layout: Some("stereo".into()),
                bits_per_sample: Some(24),
                bit_rate: None,
                duration: Some(221.0),
                start_time: None,
            }],
            fast_start: None,
            subtitles: vec![],
        }
    }

    fn finding(severity: Severity, title: &str, ranges: Vec<TimeRange>) -> Finding {
        Finding {
            check: CheckId::Clipping,
            severity,
            title: title.into(),
            detail: format!("{title} detail"),
            why: "festivals reject it".into(),
            fix: Some("lower the master".into()),
            ranges,
        }
    }

    fn analysis() -> AudioAnalysis {
        AudioAnalysis {
            audio_index: 0,
            sample_rate: 48000,
            channel_count: 2,
            roles: vec![ChannelRole::Left, ChannelRole::Right],
            start: 0.0,
            duration: 4.0,
            clipping: ClippingResult {
                regions: vec![],
                clipped_samples: 0,
            },
            loudness: LoudnessResult {
                integrated_lufs: Some(-23.04),
                range_lu: None,
                true_peak_dbtp: f64::NEG_INFINITY,
                true_peak_per_channel_dbtp: vec![],
                sample_peak_dbfs: -1.26,
                short_term: vec![
                    LoudnessPoint { t: 1.0, lufs: None },
                    LoudnessPoint {
                        t: 2.0,
                        lufs: Some(-20.0),
                    },
                    LoudnessPoint {
                        t: 3.0,
                        lufs: Some(-10.0),
                    },
                ],
            },
            channels: ChannelsResult {
                per_channel: vec![ChannelStats {
                    channel: 0,
                    role: ChannelRole::Left,
                    rms_dbfs: -18.0,
                    peak_dbfs: -1.0,
                    active_ratio: 0.5,
                }],
                silent_channels: vec![],
                silent_ranges: vec![],
                one_sided: vec![],
                out_of_phase: vec![],
                stereo: Some(StereoStats {
                    left: 0,
                    right: 1,
                    correlation: -0.25,
                    balance_db: 0.0,
                    mono_sum_loss_db: -3.0,
                    kind: StereoKind::Stereo,
                }),
                surround: None,
            },
            dropouts: DropoutsResult { events: vec![] },
            hum: crate::audio::hum::HumResult {
                mains_hz: None,
                presence: 0.0,
                strength_db: 0.0,
                level_dbfs: f64::NEG_INFINITY,
            },
            signals: crate::audio::signals::SignalsResult {
                dc_offset: vec![],
                tone: vec![],
                pops: vec![],
            },
        }
    }

    fn report(path: &str, findings: Vec<Finding>, target: Option<f64>) -> Report {
        Report::new(
            &preset(target),
            "ffmpeg version 6.1".into(),
            facts(path),
            Some(analysis()),
            None,
            findings,
        )
    }

    #[test]
    fn new_fills_summary_version_and_verdict() {
        let r = report(
            "a.mov",
            vec![finding(Severity::Warn, "Hot", vec![])],
            Some(-23.0),
        );
        assert_eq!(r.preflight_version, crate::VERSION);
        assert_eq!(r.preset.id, "galway-fleadh");
        assert_eq!(r.preset.target_lufs, Some(-23.0));
        assert_eq!(r.verdict, Verdict::Warn);
    }

    #[test]
    fn html_escapes_file_and_finding_text() {
        let mut f = finding(Severity::Fail, "Clip <b>", vec![]);
        f.detail = "L & R \"both\" 'hot'".into();
        let html = report("/home/someone/films/a<script>b.mov", vec![f], None).to_html();
        assert!(!html.contains("<script>"));
        assert!(html.contains("a&lt;script&gt;b.mov"));
        // the page gets sent around, so the folder stays private
        assert!(!html.contains("/home/someone"));
        assert!(html.contains("Clip &lt;b&gt;"));
        assert!(html.contains("L &amp; R &quot;both&quot; &#39;hot&#39;"));
    }

    #[test]
    fn html_is_self_contained() {
        let html = report("a.mov", vec![], Some(-23.0)).to_html();
        assert!(html.starts_with("<!doctype html>"));
        assert!(!html.contains("<script"));
        assert!(!html.contains("http://") && !html.contains("https://"));
        assert!(html.contains("class=\"badge pass\">PASS"));
        assert!(html.contains("ffmpeg version 6.1"));
    }

    #[test]
    fn html_groups_findings_by_severity() {
        let findings = vec![
            finding(Severity::Fail, "Alpha", vec![]),
            finding(Severity::Info, "Gamma", vec![]),
            finding(Severity::Warn, "Beta", vec![]),
        ];
        let html = report("a.mov", findings, None).to_html();
        let pos = |s: &str| html.find(s).unwrap_or(usize::MAX);
        assert!(pos("Alpha") < pos("Beta"));
        assert!(pos("Beta") < pos("Gamma"));
        assert!(html.contains("<h3 class=\"warn\">Warn (1)</h3>"));
    }

    #[test]
    fn chips_use_timecode_and_cap_at_twelve() {
        let ranges: Vec<TimeRange> = (0..15)
            .map(|i| TimeRange::new(i as f64 + 1.52, i as f64 + 1.52))
            .collect();
        let mut with_span = ranges.clone();
        with_span[0] = TimeRange::new(221.0, 222.0);
        let html = report("a.mov", vec![finding(Severity::Warn, "W", with_span)], None).to_html();
        assert!(html.contains("<span class=\"chip\">00:03:41:00–00:03:42:00</span>"));
        assert!(html.contains("<span class=\"chip\">00:00:02:13</span>"));
        assert_eq!(html.matches("<span class=\"chip\">").count(), 12);
        assert!(html.contains("+3 more"));

        // left and right clipped over the same stretch make one chip
        let both = vec![TimeRange::new(10.0, 12.0), TimeRange::new(10.0, 12.0)];
        let html = report("a.mov", vec![finding(Severity::Fail, "C", both)], None).to_html();
        assert_eq!(html.matches("<span class=\"chip\">").count(), 1);
    }

    #[test]
    fn spec_sheet_and_measurements() {
        let html = report("a.mov", vec![], None).to_html();
        assert!(html.contains("1.50 GiB"));
        assert!(html.contains("prores (HQ)"));
        assert!(html.contains("bt709 / – / bt709"));
        assert!(html.contains("<th>Audio 1</th><td>pcm_s24le, stereo, 48000 Hz, 24-bit"));
        assert!(html.contains("<th>Timecodes</th><td>from 00:00:00:00</td>"));
        assert!(html.contains("−23.0 LUFS"));
        assert!(html.contains("−∞ dBTP"));
        assert!(html.contains("−1.3 dBFS"));
        assert!(html.contains("correlation −0.25"));
        assert!(html.contains("<td>left</td><td>−18.0</td><td>−1.0</td><td>50.0%</td>"));
    }

    #[test]
    fn timeline_has_polyline_and_target_line() {
        let html = report("a.mov", vec![], Some(-23.0)).to_html();
        assert_eq!(html.matches("<polyline").count(), 1);
        assert!(html.contains("viewBox="));
        // −23 LUFS on a 200 px −40..0 axis is 115 below the 8 px top margin
        assert!(html.contains("class=\"target\"") && html.contains("y1=\"123.0\""));
        // the gated first second sits on the floor
        assert!(html.contains("248.0,208.0"));
        // and the 0 label clears the top edge
        assert!(html.contains("y=\"12.0\">0<"));
        for label in [">−40<", ">−23<", ">−10<", ">0<"] {
            assert!(html.contains(label), "{label}");
        }
        let no_target = report("a.mov", vec![], None).to_html();
        assert!(!no_target.contains("class=\"target\""));
    }

    #[test]
    fn text_has_titles_and_verdict() {
        let findings = vec![
            finding(Severity::Fail, "Audio clipping", vec![]),
            finding(Severity::Warn, "Loudness", vec![]),
            finding(Severity::Info, "Dual mono", vec![]),
        ];
        let text = report("/films/short.mov", findings, None).to_text();
        let mut lines = text.lines();
        assert_eq!(
            lines.next(),
            Some("short.mov · prores 1920x1080 25 fps · 00:03:41:00 · stereo 48000 Hz")
        );
        assert!(text.contains("✗ Audio clipping — Audio clipping detail"));
        assert!(text.contains("! Loudness — Loudness detail"));
        assert!(text.contains("· Dual mono — Dual mono detail"));
        assert!(text.trim_end().ends_with("FAIL (Galway Film Fleadh)"));
        assert!(text.contains("\n\nFAIL"));
        assert!(!text.contains('\x1b'));
    }

    #[test]
    fn json_round_trips_with_verdict() {
        let r = report(
            "a.mov",
            vec![
                finding(Severity::Warn, "W", vec![]),
                finding(Severity::Fail, "F", vec![]),
            ],
            None,
        );
        let v: serde_json::Value = match serde_json::from_str(&r.to_json()) {
            Ok(v) => v,
            Err(e) => panic!("bad json: {e}"),
        };
        assert_eq!(v["verdict"], "fail");
        assert_eq!(v["findings"][1]["severity"], "fail");
        // −inf true peak serialises as null
        assert!(v["audio"]["loudness"]["true_peak_dbtp"].is_null());
    }

    #[test]
    fn number_formatting() {
        assert_eq!(f1(f64::NEG_INFINITY), "−∞");
        assert_eq!(f1(-0.04), "0.0");
        assert_eq!(f1(-23.06), "−23.1");
        assert_eq!(size(10 * 1024 * 1024 + 512 * 1024), "10.5 MiB");
        assert_eq!(size(1024 * 1024 * 1024), "1.00 GiB");
        assert_eq!(esc("a&<>\"'"), "a&amp;&lt;&gt;&quot;&#39;");
    }

    #[test]
    fn text_shows_control_characters_escaped() {
        let mut f = finding(Severity::Warn, "Hot", vec![]);
        f.detail = "tag \x1b[2J".into();
        let text = report("/films/evil\x1b]0;owned\x07.mov", vec![f], None).to_text();
        assert!(!text.contains('\x1b') && !text.contains('\x07'), "{text:?}");
        assert!(text.starts_with("evil\\u{1b}]0;owned\\u{7}.mov"), "{text}");
        assert!(text.contains("tag \\u{1b}[2J"), "{text}");
    }

    #[test]
    fn saved_page_points_fix_at_the_app() {
        let mut f = finding(Severity::Warn, "Odd size", vec![]);
        f.check = CheckId::FrameSize;
        f.fix = Some("Export again, or click Fix here.".into());
        let html = report("a.mov", vec![f], None).to_html();
        assert!(!html.contains("Fix here"), "a step still says Fix here");
        assert!(!html.contains("Fix button here"));
        assert!(html.contains("click Fix in the Preflight app."));
    }

    #[test]
    fn spec_sheet_numbers_audio_like_the_findings() {
        let mut r = report("a.mov", vec![], None);
        let mut second = r.file.audio[0].clone();
        second.stream_index = 2;
        second.audio_index = 1;
        r.file.audio.push(second);
        if let Some(a) = r.audio.as_mut() {
            a.audio_index = 1;
        }
        let html = r.to_html();
        assert!(html.contains("<th>Audio 1</th>"), "{html}");
        assert!(html.contains("<th>Audio 2 (checked)</th>"), "{html}");
        assert!(!html.contains("Audio #"));
    }

    #[test]
    fn missing_surround_stats_say_so() {
        let mut r = report("a.mov", vec![], None);
        if let Some(a) = r.audio.as_mut() {
            a.roles = vec![
                ChannelRole::Left,
                ChannelRole::Right,
                ChannelRole::Center,
                ChannelRole::LeftSurround,
                ChannelRole::RightSurround,
            ];
            a.channels.surround = Some(crate::audio::channels::SurroundStats {
                center_active_ratio: 0.8,
                lfe_highband_ratio: None,
                surround_minus_front_db: Some(-6.0),
            });
        }
        let html = r.to_html();
        assert!(
            html.contains("<th>LFE above 120 Hz</th><td>no LFE</td>"),
            "{html}"
        );
        assert!(html.contains("<th>Surround vs front</th><td>−6.0 dB</td>"));
    }

    #[test]
    fn timeline_has_time_ticks() {
        let mut r = report("a.mov", vec![], None);
        if let Some(a) = r.audio.as_mut() {
            a.duration = 600.0;
        }
        let html = r.to_html();
        // ten minutes at most eight ticks: every two minutes
        for t in ["00:02:00:00", "00:04:00:00", "00:08:00:00"] {
            assert!(html.contains(&format!("class=\"t\">{t}<")), "{t}");
        }
        assert!(!html.contains("class=\"t\">00:01:00:00<"));
    }

    #[test]
    fn drop_frame_rates_say_so() {
        let mut r = report("a.mov", vec![], None);
        if let Some(v) = r.file.video.as_mut() {
            v.frame_rate = FrameRate {
                num: 30000,
                den: 1001,
            };
        }
        assert!(r.to_html().contains("from 00:00:00;00, drop-frame"));
    }
}
