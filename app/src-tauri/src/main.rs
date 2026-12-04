// the desktop shell: every command is a thin call into preflight-core, run
// off the main thread (async, with file and ffmpeg work on the blocking
// pool) so the window stays responsive while ffmpeg works. closing the
// window during a check or fix cancels it and waits for the core to stop
// ffmpeg and remove its partial files

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use preflight_core::fix::{self, FixEstimate, FixId, FixOption, Output, SoundWrite};
use preflight_core::guides::{self, Guide};
use preflight_core::pipeline::{self, Progress, Stage};
use preflight_core::preset::{self, Preset};
use preflight_core::preview;
use preflight_core::report::Report;
use preflight_core::runs::{Completion, Runs};
use preflight_core::tools::Tools;
use preflight_core::types::{CheckId, Finding};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WindowEvent};

#[derive(Default)]
struct AppState {
    /// which check or fix owns the result
    runs: Mutex<Runs>,
    /// the report on screen
    last: Mutex<Option<Shown>>,
    /// films measured this session; another destination only needs judging
    measured: Mutex<Vec<Remembered>>,
    /// a film passed on the command line ("open with" in a file manager)
    opened: Mutex<Option<PathBuf>>,
    /// checks and fixes running, which closing the window waits for
    busy: Arc<AtomicUsize>,
    /// the fix sheet's estimate, which a newer one, a fix or closing the
    /// window stops
    estimating: Mutex<Arc<AtomicBool>>,
}

/// a cancel flag for a new estimate, with the one before it set
fn next_estimate(state: &AppState) -> Arc<AtomicBool> {
    let fresh = Arc::new(AtomicBool::new(false));
    if let Ok(mut e) = state.estimating.lock() {
        e.store(true, Ordering::SeqCst);
        *e = fresh.clone();
    }
    fresh
}

fn stop_estimate(state: &AppState) {
    if let Ok(e) = state.estimating.lock() {
        e.store(true, Ordering::SeqCst);
    }
}

/// a report and the file as it was when it was measured, so a fix never
/// plans from numbers that belong to an older export
#[derive(Clone)]
struct Shown {
    key: Option<FilmKey>,
    report: Report,
}

struct Remembered {
    key: FilmKey,
    report: Report,
    /// a fixed copy's findings about its original, which judging its own
    /// measurements again would drop
    carried: Vec<Finding>,
}

/// counts a long command as running until it's dropped
struct Busy(Arc<AtomicUsize>);

impl Busy {
    fn start(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count.clone())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// how long closing waits for a cancelled command before giving up on it
const CLOSE_WAIT: Duration = Duration::from_secs(20);

/// reports kept for judging again, newest last
const REMEMBERED: usize = 6;

/// the same file, unchanged since it was measured
#[derive(Debug, Clone, PartialEq, Eq)]
struct FilmKey {
    path: PathBuf,
    size: u64,
    modified: Option<std::time::SystemTime>,
}

impl FilmKey {
    fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            path: path.to_path_buf(),
            size: meta.len(),
            modified: meta.modified().ok(),
        })
    }
}

/// `key` is the file as it was before it was read; a file that changed
/// while it was being read isn't remembered at all
fn remember(state: &AppState, key: Option<FilmKey>, report: &Report) {
    let Some(key) = key.filter(|k| FilmKey::of(&k.path).as_ref() == Some(k)) else {
        return;
    };
    if let Ok(mut m) = state.measured.lock() {
        m.retain(|r| r.key != key);
        m.push(Remembered {
            key,
            report: report.clone(),
            carried: fix::carried_findings(report),
        });
        let excess = m.len().saturating_sub(REMEMBERED);
        m.drain(..excess);
    }
}

fn recall(state: &AppState, path: &Path) -> Option<(Report, Vec<Finding>)> {
    let key = FilmKey::of(path)?;
    let m = state.measured.lock().ok()?;
    m.iter()
        .find(|r| r.key == key)
        .map(|r| (r.report.clone(), r.carried.clone()))
}

fn show(state: &AppState, key: Option<FilmKey>, report: &Report) -> CmdResult<()> {
    *state.last.lock().map_err(err)? = Some(Shown {
        key,
        report: report.clone(),
    });
    Ok(())
}

/// the report on screen, if there is one
fn shown(state: &AppState) -> CmdResult<Report> {
    state
        .last
        .lock()
        .map_err(err)?
        .as_ref()
        .map(|s| s.report.clone())
        .ok_or_else(|| "nothing has been checked yet".to_string())
}

#[derive(Serialize)]
struct PresetInfo {
    id: String,
    name: String,
    summary: Option<String>,
}

/// what the result screen needs in one go
#[derive(Serialize)]
struct Outcome {
    report: Report,
    fixes: Vec<FixOption>,
    fix_output: String,
    guides: BTreeMap<CheckId, &'static Guide>,
}

#[derive(Serialize)]
struct FixDone {
    output: PathBuf,
    outcome: Outcome,
}

#[derive(Clone, Serialize)]
struct ProgressEvent {
    attempt: u64,
    stage: &'static str,
    fraction: f64,
    /// seconds left, once the core has timed enough to say
    eta: Option<f64>,
}

#[derive(Clone, Serialize)]
struct FirstLookEvent {
    attempt: u64,
    findings: Vec<Finding>,
}

type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn runs(state: &AppState) -> std::sync::MutexGuard<'_, Runs> {
    state.runs.lock().unwrap_or_else(|p| p.into_inner())
}

fn stage_name(stage: Stage) -> &'static str {
    match stage {
        Stage::Probe => "probe",
        Stage::Audio => "audio",
        Stage::Picture => "picture",
        Stage::Rules => "rules",
        Stage::Measure => "measure",
        Stage::Trial => "trial",
        Stage::Fix => "fix",
        Stage::Recheck => "recheck",
    }
}

fn emitter(app: &AppHandle, attempt: u64) -> impl Fn(Progress) + Send + Sync + 'static {
    let app = app.clone();
    move |p: Progress| {
        let _ = app.emit(
            "progress",
            ProgressEvent {
                attempt,
                stage: stage_name(p.stage),
                fraction: p.fraction,
                eta: p.eta,
            },
        );
    }
}

fn outcome(report: Report, preset: &Preset, output: &Output) -> Outcome {
    let fixes = fix::options_for(&report, preset, output);
    let fix_output = fix::output_path_for(&report.file.path, &report, preset, output)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let guides = report
        .findings
        .iter()
        .filter_map(|f| guides::guide(f.check).map(|g| (f.check, g)))
        .collect();
    Outcome {
        report,
        fixes,
        fix_output,
        guides,
    }
}

/// runs blocking work on tokio's blocking pool and flattens the join error
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> CmdResult<T> + Send + 'static,
) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(err)?
}

#[tauri::command]
async fn presets() -> Vec<PresetInfo> {
    preset::bundled()
        .into_iter()
        .map(|p| PresetInfo {
            id: p.id,
            name: p.name,
            summary: p.summary,
        })
        .collect()
}

#[tauri::command]
async fn check(
    app: AppHandle,
    state: State<'_, AppState>,
    path: PathBuf,
    preset: String,
    output: Option<Output>,
    gpu: Option<bool>,
    attempt: u64,
) -> CmdResult<Outcome> {
    let output = output.unwrap_or_default();
    // counted before the flag is taken, so closing the window sees the run
    let _busy = Busy::start(&state.busy);
    let cancel = runs(&state).begin(attempt).map_err(err)?;
    // taken before the read, so the measurements and the key describe the
    // same file
    let key = FilmKey::of(&path);
    let cached = recall(&state, &path);
    let measured = cached.is_none();
    let result = async {
        // measured before and unchanged: only the judging is new
        if let Some((known, carried)) = cached {
            let preset = preset::load(&preset).map_err(err)?;
            let mut report = pipeline::judge(known.into(), &preset);
            fix::restore_carried(&mut report, &carried);
            return Ok(outcome(report, &preset, &output));
        }
        let progress = emitter(&app, attempt);
        blocking(move || {
            let tools = Tools::locate().map_err(err)?;
            let preset = preset::load(&preset).map_err(err)?;
            let opts = pipeline::Options {
                gpu: gpu.unwrap_or(true),
                ..pipeline::Options::new(&preset)
            };
            let first_look = |findings| {
                let _ = app.emit("first-look", FirstLookEvent { attempt, findings });
            };
            let m = pipeline::measure(&tools, &path, &opts, &progress, &first_look, &cancel)
                .map_err(err)?;
            Ok(outcome(pipeline::judge(m, &preset), &preset, &output))
        })
        .await
    }
    .await;
    let mut runs = runs(&state);
    if runs.finish(attempt) != Completion::Current {
        return Err(preflight_core::Error::Cancelled.to_string());
    }
    let result = result?;
    if measured {
        remember(&state, key.clone(), &result.report);
    }
    show(&state, key, &result.report)?;
    Ok(result)
}

/// the fix list and file name again after the settings change, from the
/// report already on screen
#[tauri::command]
async fn replan(state: State<'_, AppState>, preset: String, output: Output) -> CmdResult<Outcome> {
    let report = shown(&state)?;
    // output_path_for looks for a free name in the output folder
    blocking(move || {
        let preset = preset::load(&preset).map_err(err)?;
        Ok(outcome(report, &preset, &output))
    })
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn fix(
    app: AppHandle,
    state: State<'_, AppState>,
    path: PathBuf,
    preset: String,
    fixes: Vec<FixId>,
    output: Option<Output>,
    gpu: Option<bool>,
    attempt: u64,
) -> CmdResult<FixDone> {
    // the card is tried for an encode only where checks may use it
    let output = Output {
        cpu_only: !gpu.unwrap_or(true),
        ..output.unwrap_or_default()
    };
    let _busy = Busy::start(&state.busy);
    let cancel = runs(&state).begin(attempt).map_err(err)?;
    // a sample encode would only slow the real one down
    stop_estimate(&state);
    let progress = emitter(&app, attempt);
    let done = blocking(move || {
        // the report on screen only if the film hasn't been exported again
        // since it was measured
        let now = FilmKey::of(&path);
        let source = app
            .state::<AppState>()
            .last
            .lock()
            .map_err(err)?
            .clone()
            .filter(|s| s.report.file.path == path && s.key.is_some() && s.key == now)
            .map(|s| s.report);
        let tools = Tools::locate().map_err(err)?;
        let preset = preset::load(&preset).map_err(err)?;
        // the fix plan needs the measurements, so re-check if the window
        // somehow lost the report it showed
        let report = match source {
            Some(r) => r,
            None => pipeline::check(
                &tools,
                &path,
                &pipeline::Options {
                    gpu: gpu.unwrap_or(true),
                    ..pipeline::Options::new(&preset)
                },
                &progress,
                &cancel,
            )
            .map_err(err)?,
        };
        // "convert" makes a copy named for its format, a fix "- fixed"
        let out = fix::copy_path(&report, &preset, &fixes, &output);
        let fixed = fix::apply_with(
            &tools, &report, &preset, &fixes, &out, &output, &progress, &cancel,
        )
        .map_err(err)?;
        // apply moves to a fresh name if `out` got taken meanwhile
        Ok(FixDone {
            output: fixed.file.path.clone(),
            outcome: outcome(fixed, &preset, &output),
        })
    })
    .await;
    let mut runs = runs(&state);
    // a copy already saved still belongs to this run if no newer one took over
    if runs.finish(attempt) == Completion::Superseded {
        return Err(preflight_core::Error::Cancelled.to_string());
    }
    let done = done?;
    let key = FilmKey::of(&done.output);
    remember(&state, key.clone(), &done.outcome.report);
    show(&state, key, &done.outcome.report)?;
    Ok(done)
}

/// where "Make a copy as" would save the film on screen in `output`'s format
#[tauri::command]
fn convert_path(state: State<'_, AppState>, output: Output) -> CmdResult<PathBuf> {
    let report = shown(&state)?;
    Ok(fix::convert_path(&report.file.path, &output))
}

/// the film the app was opened with, once; the window checks it straight away
#[tauri::command]
fn opened_file(state: State<'_, AppState>) -> Option<PathBuf> {
    state.opened.lock().ok().and_then(|mut o| o.take())
}

#[tauri::command]
fn cancel(state: State<'_, AppState>, attempt: u64) {
    runs(&state).cancel(attempt);
}

#[tauri::command]
async fn frame(path: PathBuf, seconds: f64) -> CmdResult<String> {
    blocking(move || {
        let tools = Tools::locate().map_err(err)?;
        let jpeg = preview::frame_jpeg(&tools, &path, seconds).map_err(err)?;
        Ok(format!("data:image/jpeg;base64,{}", B64.encode(jpeg)))
    })
    .await
}

#[tauri::command]
async fn snippet(state: State<'_, AppState>, path: PathBuf, seconds: f64) -> CmdResult<String> {
    let audio_index = shown(&state)
        .ok()
        .and_then(|r| r.audio.as_ref().map(|a| a.audio_index))
        .unwrap_or(0);
    blocking(move || {
        let tools = Tools::locate().map_err(err)?;
        let wav = preview::audio_wav(&tools, &path, audio_index, seconds).map_err(err)?;
        Ok(format!("data:audio/wav;base64,{}", B64.encode(wav)))
    })
    .await
}

#[derive(Serialize)]
struct SizeCheck {
    /// about how big the copy will be
    bytes: Option<u64>,
    /// room left where it goes
    free: Option<u64>,
    /// what the sound is rewritten as, None when it's copied
    sound: Option<SoundWrite>,
}

/// for the fix sheet: whether the copy the ticked fixes make will fit
#[tauri::command]
async fn size_check(
    state: State<'_, AppState>,
    preset: String,
    fixes: Vec<FixId>,
    output: Output,
) -> CmdResult<SizeCheck> {
    let report = shown(&state)?;
    blocking(move || {
        let preset = preset::load(&preset).map_err(err)?;
        let bytes = fix::estimated_size(&report, &preset, &fixes, &output);
        let sound = fix::sound_written(&report, &preset, &fixes, &output);
        let folder = output
            .folder
            .clone()
            .or_else(|| report.file.path.parent().map(Path::to_path_buf));
        let free = folder.and_then(|d| fs4::available_space(d).ok());
        Ok(SizeCheck { bytes, free, sound })
    })
    .await
}

/// for the fix sheet: how big the copy gets, how long it takes and how the
/// picture comes out, from a few seconds encoded. None when the ticked
/// fixes copy the picture
#[tauri::command]
async fn estimate(
    state: State<'_, AppState>,
    preset: String,
    fixes: Vec<FixId>,
    output: Output,
    gpu: Option<bool>,
) -> CmdResult<Option<FixEstimate>> {
    let report = shown(&state)?;
    let cancel = next_estimate(&state);
    let _busy = Busy::start(&state.busy);
    blocking(move || {
        let tools = Tools::locate().map_err(err)?;
        let preset = preset::load(&preset).map_err(err)?;
        let output = Output {
            cpu_only: !gpu.unwrap_or(true),
            ..output
        };
        fix::estimate(&tools, &report, &preset, &fixes, &output, &cancel).map_err(err)
    })
    .await
}

/// the fix sheet closed: its estimate has nothing left to show
#[tauri::command]
fn stop_estimating(state: State<'_, AppState>) {
    stop_estimate(&state);
}

#[tauri::command]
async fn reveal(path: PathBuf) -> CmdResult<()> {
    blocking(move || tauri_plugin_opener::reveal_item_in_dir(&path).map_err(err)).await
}

/// writes the html report next to the film, or in Documents when that
/// folder can't be written to, and returns where it went
#[tauri::command]
async fn save_report(app: AppHandle, state: State<'_, AppState>) -> CmdResult<PathBuf> {
    let report = shown(&state)?;
    let documents = app.path().document_dir().ok();
    blocking(move || {
        let html = report.to_html();
        let name = report_name(&report.file.path, &report.preset.id);
        let beside = report.file.path.with_file_name(&name);
        match std::fs::write(&beside, &html) {
            Ok(()) => Ok(beside),
            Err(first) => {
                let Some(dir) = documents else {
                    return Err(format!("couldn't write next to the film: {first}"));
                };
                let out = dir.join(&name);
                std::fs::write(&out, &html).map_err(|e| {
                    format!("couldn't write next to the film ({first}) or in Documents ({e})")
                })?;
                Ok(out)
            }
        }
    })
    .await
}

/// one report per film and destination, so checking against another
/// destination doesn't overwrite the first
fn report_name(film: &Path, preset_id: &str) -> String {
    let stem = film
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "film".into());
    format!("{stem} - preflight report ({preset_id}).html")
}

/// the first local file among the urls an "open with" hands over: Finder
/// sends file:// urls, and anything else isn't a film we can read
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn opened_film(urls: &[tauri::Url]) -> Option<PathBuf> {
    urls.iter()
        .filter(|u| u.scheme() == "file")
        .find_map(|u| u.to_file_path().ok())
}

/// cancels what's running and calls `then` once it has stopped (or after
/// CLOSE_WAIT, so a stuck command can't keep the app open)
fn when_idle(app: &AppHandle, then: impl FnOnce(&AppHandle) + Send + 'static) {
    let state = app.state::<AppState>();
    runs(&state).close();
    stop_estimate(&state);
    let busy = state.busy.clone();
    let app = app.clone();
    std::thread::spawn(move || {
        let start = Instant::now();
        while busy.load(Ordering::SeqCst) > 0 && start.elapsed() < CLOSE_WAIT {
            std::thread::sleep(Duration::from_millis(50));
        }
        then(&app);
    });
}

fn main() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(AppState {
            opened: Mutex::new(
                std::env::args_os()
                    .nth(1)
                    .map(PathBuf::from)
                    .filter(|p| p.is_file()),
            ),
            ..AppState::default()
        })
        .invoke_handler(tauri::generate_handler![
            presets,
            check,
            replan,
            fix,
            cancel,
            opened_file,
            frame,
            snippet,
            reveal,
            save_report,
            size_check,
            estimate,
            stop_estimating,
            convert_path
        ])
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| {
            eprintln!("preflight could not start: {e}");
            std::process::exit(1);
        });
    app.run(|app, event| match event {
        // a fix killed by the window closing would leave ffmpeg writing a
        // hidden partial copy. cancel first, including a run that has not
        // counted itself yet, then wait if one is in progress.
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::CloseRequested { api, .. },
            ..
        } => {
            runs(&app.state::<AppState>()).close();
            if app.state::<AppState>().busy.load(Ordering::SeqCst) > 0 {
                api.prevent_close();
                when_idle(app, move |app| {
                    if let Some(w) = app.get_webview_window(&label) {
                        let _ = w.destroy();
                    }
                });
            }
        }
        RunEvent::ExitRequested { api, code, .. } => {
            runs(&app.state::<AppState>()).close();
            if app.state::<AppState>().busy.load(Ordering::SeqCst) > 0 {
                api.prevent_exit();
                when_idle(app, move |app| app.exit(code.unwrap_or(0)));
            }
        }
        // Finder hands over "open with" films as an event, not as argv
        #[cfg(target_os = "macos")]
        RunEvent::Opened { urls } => {
            if let Some(path) = opened_film(&urls) {
                if let Ok(mut o) = app.state::<AppState>().opened.lock() {
                    *o = Some(path.clone());
                }
                let _ = app.emit("opened", path);
            }
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use preflight_core::pipeline::Measurements;
    use preflight_core::types::FileFacts;

    fn report_for(path: &Path) -> Report {
        let m = Measurements {
            ffmpeg_version: "test".into(),
            facts: FileFacts {
                path: path.to_path_buf(),
                container: "mov".into(),
                size_bytes: 0,
                duration: 1.0,
                bit_rate: None,
                video: None,
                audio: vec![],
                fast_start: None,
                subtitles: vec![],
            },
            audio: None,
            picture: None,
            seconds: 1.0,
            decoded_on: None,
        };
        let preset = preset::load("festival-master").expect("bundled preset");
        pipeline::judge(m, &preset)
    }

    #[test]
    fn a_film_is_recalled_until_it_changes() {
        let dir = std::env::temp_dir().join(format!("preflight-app-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let film = dir.join("film.mov");
        std::fs::write(&film, b"one").expect("write");
        let state = AppState::default();
        remember(&state, FilmKey::of(&film), &report_for(&film));
        assert!(recall(&state, &film).is_some());
        // a new export over the same name is a different film
        std::fs::write(&film, b"longer now").expect("rewrite");
        assert!(recall(&state, &film).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_last_few_are_kept() {
        let dir = std::env::temp_dir().join(format!("preflight-app-keep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let state = AppState::default();
        for i in 0..REMEMBERED + 2 {
            let f = dir.join(format!("{i}.mov"));
            std::fs::write(&f, b"x").expect("write");
            remember(&state, FilmKey::of(&f), &report_for(&f));
        }
        assert_eq!(
            state.measured.lock().map(|m| m.len()).unwrap_or(0),
            REMEMBERED
        );
        assert!(recall(&state, &dir.join("0.mov")).is_none());
        assert!(recall(&state, &dir.join(format!("{}.mov", REMEMBERED + 1))).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_changed_while_it_was_read_isnt_remembered() {
        let dir = std::env::temp_dir().join(format!("preflight-app-grow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let film = dir.join("film.mov");
        std::fs::write(&film, b"half").expect("write");
        let before = FilmKey::of(&film);
        std::fs::write(&film, b"half and the rest").expect("rewrite");
        let state = AppState::default();
        remember(&state, before, &report_for(&film));
        assert!(recall(&state, &film).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn report_names_carry_the_destination() {
        assert_eq!(
            report_name(Path::new("/films/short.mov"), "cork"),
            "short - preflight report (cork).html"
        );
    }

    #[test]
    fn an_open_with_url_becomes_the_film_path() {
        let urls: Vec<tauri::Url> = [
            "https://example.com/a.mov",
            "file:///Users/you/Films/My%20Film.mov",
        ]
        .iter()
        .filter_map(|u| tauri::Url::parse(u).ok())
        .collect();
        assert_eq!(
            opened_film(&urls),
            Some(PathBuf::from("/Users/you/Films/My Film.mov"))
        );
        assert_eq!(opened_film(&urls[..1]), None);
    }
}
