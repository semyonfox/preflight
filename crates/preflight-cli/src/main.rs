//! preflight: check a film export against a festival spec
//!
//! contract:
//! - `preflight check <file> [--preset ID_OR_PATH] [--json PATH] [--html PATH]
//!   [--no-picture] [--audio-stream N] [--no-gpu]`: runs pipeline::check (default
//!   preset "festival-master"), prints to_text to stdout, writes
//!   --json/--html if given. a file with no audio is reported, not an error
//! - `preflight fix <file> [--preset ID] [--only ID,...] [--list]
//!   [--video FORMAT] [--quality Q] [--sound FORMAT] [--file-type T]
//!   [--out-dir DIR] [--no-gpu]`: plans the repairs fix::options offers (or just the
//!   --only ones), writes the fixed copy next to the file (or in --out-dir),
//!   checks it again and prints that report. the format flags only matter
//!   for picture or sound a fix has to rewrite. --list prints the plan
//!   without writing anything. a plan that re-encodes the picture first
//!   prints the copy's size, time and picture quality from a few seconds
//!   encoded (fix::estimate)
//! - `preflight convert <file> --video FORMAT [--quality Q] [--file-type T]
//!   [--out-dir DIR] [--preset ID] [--estimate] [--no-gpu]`: a copy in that
//!   format whatever the check finds (fix::convert_path names it), with the
//!   same estimate first, then the copy's report. --estimate stops after
//!   the estimate
//! - `preflight probe <file>`: FileFacts as pretty JSON
//! - `preflight presets`: one line per bundled preset: id, name, notes
//! - exit code: 0 pass, 1 warn, 2 fail (of the checked or fixed file), 3 for
//!   an error, printed to stderr with its chain
//! - Ctrl-C (or SIGTERM) sets the core's cancel flag, so a fix stops and
//!   removes its partial files; it ends with code 3 and "cancelled". a
//!   second Ctrl-C quits at once
//! - progress goes to stderr, and only when stderr is a terminal; it's
//!   cleared before anything else is printed there
//! - file names are printed with control characters escaped, so a name
//!   can't drive the terminal
//! - no colour dependency: to_text already carries ✓ ! ✗ glyphs

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use preflight_core::Error as CoreError;
use preflight_core::fix::{self, FixId, Output};
use preflight_core::pipeline::{self, Options, Progress, Stage};
use preflight_core::preset;
use preflight_core::probe;
use preflight_core::report::printable;
use preflight_core::tools::Tools;
use preflight_core::types::{CheckId, Verdict};

const EXIT_ERROR: u8 = 3;
/// what a shell reports for a process ended by Ctrl-C
const EXIT_INTERRUPTED: i32 = 130;

/// set by Ctrl-C; the core checks it between chunks and cleans up
static CANCEL: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Parser)]
#[command(
    name = "preflight",
    version,
    about = "check a film export against a festival spec"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// measure a file and check it against a preset
    Check {
        file: PathBuf,
        /// bundled preset id or path to a preset TOML
        #[arg(long, default_value = "festival-master")]
        preset: String,
        /// also write the report as JSON
        #[arg(long, value_name = "PATH")]
        json: Option<PathBuf>,
        /// also write the report as a standalone HTML page
        #[arg(long, value_name = "PATH")]
        html: Option<PathBuf>,
        /// skip the picture checks (black, frozen, levels, interlace)
        #[arg(long)]
        no_picture: bool,
        /// which audio stream to analyse, counting audio streams only
        #[arg(long, value_name = "N", default_value_t = 0)]
        audio_stream: usize,
        /// decode on the processor even when the graphics card is faster
        #[arg(long)]
        no_gpu: bool,
    },
    /// write a fixed copy next to the file and check it again
    Fix {
        file: PathBuf,
        /// bundled preset id or path to a preset TOML
        #[arg(long, default_value = "festival-master")]
        preset: String,
        /// only these fixes, e.g. loudness,sample-rate (default: the
        /// recommended ones)
        #[arg(long, value_delimiter = ',', value_name = "ID")]
        only: Vec<String>,
        /// show what would be fixed and stop
        #[arg(long)]
        list: bool,
        /// what a re-encoded picture becomes: auto, prores-hq, prores,
        /// prores-lt, dnxhr-hq, h264, hevc
        #[arg(long, value_name = "FORMAT", default_value = "auto")]
        video: String,
        /// for h264 and hevc: best, high, smaller
        #[arg(long, value_name = "Q", default_value = "high")]
        quality: String,
        /// what rewritten sound becomes: auto, pcm, aac
        #[arg(long, value_name = "FORMAT", default_value = "auto")]
        sound: String,
        /// auto, mov or mp4 (mp4 falls back to mov for ProRes or PCM)
        #[arg(long, value_name = "T", default_value = "auto")]
        file_type: String,
        /// put the fixed copy here instead of next to the original
        #[arg(long, value_name = "DIR")]
        out_dir: Option<PathBuf>,
        /// decode and encode on the processor even where the graphics card
        /// is faster
        #[arg(long)]
        no_gpu: bool,
    },
    /// write a copy in another format, whatever the check finds, and check
    /// that copy
    Convert {
        file: PathBuf,
        /// what the picture becomes: prores-hq, prores, prores-lt,
        /// dnxhr-hq, h264, hevc
        #[arg(long, value_name = "FORMAT")]
        video: String,
        /// for h264 and hevc: best, high, smaller
        #[arg(long, value_name = "Q", default_value = "high")]
        quality: String,
        /// auto (mp4 for h264 and hevc, mov otherwise), mov or mp4
        #[arg(long, value_name = "T", default_value = "auto")]
        file_type: String,
        /// put the copy here instead of next to the original
        #[arg(long, value_name = "DIR")]
        out_dir: Option<PathBuf>,
        /// bundled preset id or path to a preset TOML, to check the copy
        /// against
        #[arg(long, default_value = "festival-master")]
        preset: String,
        /// print the size, time and picture quality it would come to, and
        /// stop
        #[arg(long)]
        estimate: bool,
        /// decode and encode on the processor even where the graphics card
        /// is faster
        #[arg(long)]
        no_gpu: bool,
    },
    /// print what ffprobe knows about a file as JSON
    Probe { file: PathBuf },
    /// list the bundled presets
    Presets,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    // without a handler the work is just killed and a fix's partial files
    // stay behind, hidden next to the film
    let _ = ctrlc::set_handler(|| {
        if CANCEL.swap(true, Ordering::SeqCst) {
            std::process::exit(EXIT_INTERRUPTED);
        }
    });
    let code = match run(cli.command) {
        Ok(code) => code,
        Err(e) => {
            clear_progress();
            // `preflight presets | head` closing the pipe early isn't worth a message
            let broken_pipe = e
                .downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() == std::io::ErrorKind::BrokenPipe);
            let cancelled = e
                .chain()
                .any(|c| matches!(c.downcast_ref::<CoreError>(), Some(CoreError::Cancelled)));
            if cancelled {
                eprintln!("cancelled");
            } else if !broken_pipe {
                eprintln!("error: {e:#}");
            }
            EXIT_ERROR
        }
    };
    // ExitCode returns through main, so buffered stdout is flushed on the way
    // out; flushing here as well surfaces a broken pipe before we exit
    if std::io::stdout().flush().is_err() && code != EXIT_ERROR {
        return ExitCode::from(EXIT_ERROR);
    }
    ExitCode::from(code)
}

fn run(command: Command) -> Result<u8> {
    // writeln! rather than println! so a closed pipe is an error, not a panic
    let mut out = std::io::stdout().lock();
    let cancel = &CANCEL;
    match command {
        Command::Check {
            file,
            preset,
            json,
            html,
            no_picture,
            audio_stream,
            no_gpu,
        } => {
            let tools = Tools::locate().context("locating ffmpeg")?;
            let preset = preset::load(&preset).context("loading preset")?;
            let opts = Options {
                preset: &preset,
                audio_stream,
                picture: !no_picture,
                gpu: !no_gpu,
            };
            let report = pipeline::check(&tools, &file, &opts, &progress_bar(), cancel)
                .with_context(|| format!("checking {}", shown(&file)))?;
            clear_progress();
            writeln!(out, "{}", report.to_text())?;
            // the shared finding can't name a flag the app doesn't have
            if report
                .findings
                .iter()
                .any(|f| f.check == CheckId::MultipleAudioStreams)
            {
                writeln!(
                    out,
                    "check another sound track with --audio-stream N, counting from 0"
                )?;
            }
            if let Some(path) = json {
                std::fs::write(&path, report.to_json())
                    .with_context(|| format!("writing JSON report to {}", shown(&path)))?;
            }
            if let Some(path) = html {
                std::fs::write(&path, report.to_html())
                    .with_context(|| format!("writing HTML report to {}", shown(&path)))?;
            }
            Ok(exit_code(report.verdict))
        }
        Command::Fix {
            file,
            preset,
            only,
            list,
            video,
            quality,
            sound,
            file_type,
            out_dir,
            no_gpu,
        } => {
            // a folder that isn't there would only fail after the whole check
            if let Some(dir) = &out_dir
                && !dir.is_dir()
            {
                bail!("--out-dir {} isn't a folder", shown(dir));
            }
            let output = Output {
                video: named(&video, "--video")?,
                quality: named(&quality, "--quality")?,
                sound: named(&sound, "--sound")?,
                file_type: named(&file_type, "--file-type")?,
                folder: out_dir,
                cpu_only: no_gpu,
            };
            let tools = Tools::locate().context("locating ffmpeg")?;
            let preset = preset::load(&preset).context("loading preset")?;
            let opts = Options {
                gpu: !no_gpu,
                ..Options::new(&preset)
            };
            let report = pipeline::check(&tools, &file, &opts, &progress_bar(), cancel)
                .with_context(|| format!("checking {}", shown(&file)))?;
            clear_progress();
            let offered = fix::options_for(&report, &preset, &output);
            let chosen = choose(&offered, &only)?;
            for o in &offered {
                let mark = if chosen.contains(&o.id) { "x" } else { " " };
                let slow = if o.slow {
                    " (re-encodes the picture)"
                } else {
                    ""
                };
                writeln!(out, "[{mark}] {}{slow} — {}", o.title, o.description)?;
                writeln!(out, "    id: {}", fix_id_name(o.id))?;
            }
            if offered.is_empty() {
                writeln!(out, "nothing here can be fixed automatically")?;
            }
            if !list && chosen.is_empty() && !offered.is_empty() {
                writeln!(
                    out,
                    "nothing is recommended, so no copy was written. pick fixes with --only ID,..."
                )?;
            }
            if chosen.iter().any(|i| i.reencodes_video()) {
                print_estimate(&mut out, &tools, &report, &preset, &chosen, &output)?;
            }
            if list || chosen.is_empty() {
                return Ok(exit_code(report.verdict));
            }
            let dest = fix::output_path_for(&file, &report, &preset, &output);
            let fixed = fix::apply_with(
                &tools,
                &report,
                &preset,
                &chosen,
                &dest,
                &output,
                &progress_bar(),
                cancel,
            )
            .context("making the fixed copy")?;
            clear_progress();
            writeln!(out, "\nwrote {}\n", shown(&fixed.file.path))?;
            writeln!(out, "{}", fixed.to_text())?;
            Ok(exit_code(fixed.verdict))
        }
        Command::Convert {
            file,
            video,
            quality,
            file_type,
            out_dir,
            preset,
            estimate,
            no_gpu,
        } => {
            if let Some(dir) = &out_dir
                && !dir.is_dir()
            {
                bail!("--out-dir {} isn't a folder", shown(dir));
            }
            let output = Output {
                video: named(&video, "--video")?,
                quality: named(&quality, "--quality")?,
                file_type: named(&file_type, "--file-type")?,
                folder: out_dir,
                cpu_only: no_gpu,
                ..Output::default()
            };
            let tools = Tools::locate().context("locating ffmpeg")?;
            let preset = preset::load(&preset).context("loading preset")?;
            let opts = Options {
                gpu: !no_gpu,
                ..Options::new(&preset)
            };
            let report = pipeline::check(&tools, &file, &opts, &progress_bar(), cancel)
                .with_context(|| format!("checking {}", shown(&file)))?;
            clear_progress();
            let ids = [FixId::Convert];
            print_estimate(&mut out, &tools, &report, &preset, &ids, &output)?;
            if estimate {
                return Ok(exit_code(report.verdict));
            }
            let dest = fix::convert_path(&file, &output);
            let copy = fix::apply_with(
                &tools,
                &report,
                &preset,
                &ids,
                &dest,
                &output,
                &progress_bar(),
                cancel,
            )
            .context("making the copy")?;
            clear_progress();
            writeln!(out, "\nwrote {}\n", shown(&copy.file.path))?;
            writeln!(out, "{}", copy.to_text())?;
            Ok(exit_code(copy.verdict))
        }
        Command::Probe { file } => {
            let tools = Tools::locate().context("locating ffmpeg")?;
            let facts =
                probe::probe(&tools, &file).with_context(|| format!("probing {}", shown(&file)))?;
            let json = serde_json::to_string_pretty(&facts).context("serialising file facts")?;
            writeln!(out, "{json}")?;
            Ok(0)
        }
        Command::Presets => {
            for p in preset::bundled() {
                writeln!(out, "{}", preset_line(&p.id, &p.name, p.notes.as_deref()))?;
            }
            Ok(0)
        }
    }
}

/// the recommended fixes, or exactly the ones asked for by id
fn choose(offered: &[fix::FixOption], only: &[String]) -> Result<Vec<FixId>> {
    if only.is_empty() {
        return Ok(offered
            .iter()
            .filter(|o| o.recommended)
            .map(|o| o.id)
            .collect());
    }
    let mut ids = Vec::new();
    for name in only {
        let Some(o) = offered.iter().find(|o| fix_id_name(o.id) == *name) else {
            let known: Vec<String> = offered.iter().map(|o| fix_id_name(o.id)).collect();
            bail!(
                "{name} isn't one of the fixes for this file (offered: {})",
                if known.is_empty() {
                    "none".to_string()
                } else {
                    known.join(", ")
                }
            );
        };
        ids.push(o.id);
    }
    Ok(ids)
}

fn fix_id_name(id: FixId) -> String {
    serde_json::to_value(id)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn stage_label(stage: Stage) -> &'static str {
    match stage {
        Stage::Probe => "probing",
        Stage::Audio => "listening",
        Stage::Picture => "watching and listening",
        Stage::Rules => "writing up",
        Stage::Measure => "measuring",
        Stage::Trial => "trying the graphics card",
        Stage::Fix => "fixing",
        Stage::Recheck => "re-checking",
    }
}

/// a one-line bar on stderr when someone is watching, nothing otherwise
fn progress_bar() -> impl Fn(Progress) + Sync {
    let tty = std::io::stderr().is_terminal();
    move |p: Progress| {
        if tty {
            let pct = (p.fraction * 100.0).round().clamp(0.0, 100.0);
            let left = p.eta.map(time_left).unwrap_or_default();
            eprint!("\r\x1b[2K{:>3}% {}{left}", pct as u8, stage_label(p.stage));
        }
    }
}

/// one of the kebab-case names the core's setting enums use
fn named<T: serde::de::DeserializeOwned>(value: &str, flag: &str) -> Result<T> {
    serde_json::from_value(serde_json::Value::String(value.to_string()))
        .with_context(|| format!("{flag} doesn't know \"{value}\""))
}

/// encodes a few seconds the way the copy will be made and prints what the
/// whole copy comes to. a failed estimate is said and the work goes on
fn print_estimate(
    out: &mut impl Write,
    tools: &Tools,
    report: &preflight_core::report::Report,
    preset: &preflight_core::preset::Preset,
    ids: &[FixId],
    output: &Output,
) -> Result<()> {
    if std::io::stderr().is_terminal() {
        eprint!("encoding a few seconds to see how the copy comes out...");
    }
    let estimate = fix::estimate(tools, report, preset, ids, output, &CANCEL);
    clear_progress();
    match estimate {
        Ok(Some(e)) => writeln!(out, "\n{}", estimate_text(&e))?,
        Ok(None) => {}
        Err(e @ CoreError::Cancelled) => {
            return Err(e).context("estimating the copy");
        }
        Err(e) => writeln!(out, "\ncouldn't estimate the copy: {e}")?,
    }
    Ok(())
}

/// what the copy will cost: "about 1.8 GB, about 25 min to make" and how
/// the picture comes out
fn estimate_text(e: &fix::FixEstimate) -> String {
    let p = &e.picture;
    let mut text = format!(
        "the copy: about {}, about {} to make\npicture: {} ({})",
        about_size(e.bytes),
        about_time(e.seconds),
        p.score.loss().words(),
        p.score.shown()
    );
    if let (Some(hw), Some((_, cpu))) = (&p.hardware, p.processor) {
        text.push_str(&format!(
            "\nencoded on {}: the processor would take about {}",
            hw.kind.name(),
            about_time(cpu)
        ));
    }
    text
}

/// "4.8 GB" or "650 MB"
fn about_size(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 10.0 {
        format!("{gb:.0} GB")
    } else if gb >= 1.0 {
        format!("{gb:.1} GB")
    } else {
        format!("{} MB", ((bytes as f64 / 1e6).round() as u64).max(1))
    }
}

/// "a minute", "25 min", "2 h 10 min"
fn about_time(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round() as u64;
    match minutes {
        0 | 1 => "a minute".to_string(),
        m if m < 60 => format!("{m} min"),
        m => format!("{} h {} min", m / 60, m % 60),
    }
}

fn time_left(s: f64) -> String {
    if s < 60.0 {
        format!(", {}s left", s.ceil() as u64)
    } else {
        let s = s.round() as u64;
        format!(", {}m{:02}s left", s / 60, s % 60)
    }
}

/// a path as the terminal should see it
fn shown(path: &Path) -> String {
    printable(&path.display().to_string())
}

fn clear_progress() {
    if std::io::stderr().is_terminal() {
        eprint!("\r\x1b[2K");
    }
}

fn exit_code(verdict: Verdict) -> u8 {
    match verdict {
        Verdict::Pass => 0,
        Verdict::Warn => 1,
        Verdict::Fail => 2,
    }
}

fn preset_line(id: &str, name: &str, notes: Option<&str>) -> String {
    match notes.map(str::trim).filter(|n| !n.is_empty()) {
        // notes in the TOML may wrap; one line per preset is the contract
        Some(n) => format!(
            "{id}\t{name}\t{}",
            n.split_whitespace().collect::<Vec<_>>().join(" ")
        ),
        None => format!("{id}\t{name}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn check_defaults() {
        let cli = Cli::try_parse_from(["preflight", "check", "film.mov"]).unwrap();
        match cli.command {
            Command::Check {
                file,
                preset,
                json,
                html,
                no_picture,
                audio_stream,
                no_gpu,
            } => {
                assert!(!no_gpu);
                assert_eq!(file, PathBuf::from("film.mov"));
                assert_eq!(preset, "festival-master");
                assert!(json.is_none() && html.is_none());
                assert!(!no_picture);
                assert_eq!(audio_stream, 0);
            }
            other => panic!("parsed as {other:?}"),
        }
    }

    #[test]
    fn check_all_flags() {
        let cli = Cli::try_parse_from([
            "preflight",
            "check",
            "film.mov",
            "--preset",
            "cork",
            "--json",
            "r.json",
            "--html",
            "r.html",
            "--no-picture",
            "--audio-stream",
            "2",
        ])
        .unwrap();
        match cli.command {
            Command::Check {
                preset,
                json,
                html,
                no_picture,
                audio_stream,
                ..
            } => {
                assert_eq!(preset, "cork");
                assert_eq!(json, Some(PathBuf::from("r.json")));
                assert_eq!(html, Some(PathBuf::from("r.html")));
                assert!(no_picture);
                assert_eq!(audio_stream, 2);
            }
            other => panic!("parsed as {other:?}"),
        }
    }

    #[test]
    fn other_subcommands_parse() {
        assert!(matches!(
            Cli::try_parse_from(["preflight", "probe", "a.mp4"])
                .unwrap()
                .command,
            Command::Probe { .. }
        ));
        assert!(matches!(
            Cli::try_parse_from(["preflight", "presets"])
                .unwrap()
                .command,
            Command::Presets
        ));
        assert!(Cli::try_parse_from(["preflight", "check"]).is_err());
        assert!(Cli::try_parse_from(["preflight", "check", "a", "--audio-stream", "-1"]).is_err());
    }

    #[test]
    fn exit_codes_follow_verdict() {
        assert_eq!(exit_code(Verdict::Pass), 0);
        assert_eq!(exit_code(Verdict::Warn), 1);
        assert_eq!(exit_code(Verdict::Fail), 2);
    }

    #[test]
    fn fix_parses_only_as_a_list() {
        let cli = Cli::try_parse_from([
            "preflight",
            "fix",
            "a.mov",
            "--only",
            "loudness,sample-rate",
            "--list",
        ])
        .unwrap();
        match cli.command {
            Command::Fix {
                only, list, preset, ..
            } => {
                assert_eq!(only, vec!["loudness", "sample-rate"]);
                assert!(list);
                assert_eq!(preset, "festival-master");
            }
            other => panic!("parsed as {other:?}"),
        }
    }

    #[test]
    fn convert_needs_a_format_and_takes_the_rest() {
        assert!(Cli::try_parse_from(["preflight", "convert", "a.mov"]).is_err());
        let cli = Cli::try_parse_from([
            "preflight",
            "convert",
            "a.mov",
            "--video",
            "hevc",
            "--estimate",
            "--no-gpu",
        ])
        .unwrap();
        match cli.command {
            Command::Convert {
                video,
                quality,
                estimate,
                no_gpu,
                preset,
                ..
            } => {
                assert_eq!(video, "hevc");
                assert_eq!(quality, "high");
                assert!(estimate && no_gpu);
                assert_eq!(preset, "festival-master");
            }
            other => panic!("parsed as {other:?}"),
        }
    }

    #[test]
    fn fix_ids_use_their_kebab_names() {
        assert_eq!(fix_id_name(FixId::TruePeak), "true-peak");
        assert_eq!(fix_id_name(FixId::ConstantFrameRate), "constant-frame-rate");
    }

    #[test]
    fn preset_line_is_one_line() {
        assert_eq!(preset_line("cork", "Cork", None), "cork\tCork");
        assert_eq!(preset_line("cork", "Cork", Some("  ")), "cork\tCork");
        assert_eq!(
            preset_line("cork", "Cork", Some("assumed\n  -23 LUFS")),
            "cork\tCork\tassumed -23 LUFS"
        );
    }
}
