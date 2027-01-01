use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::sync::{Mutex, OnceLock};

use crate::{Error, Result};

#[derive(Debug, Clone)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

/// where package managers put ffmpeg on a Mac (Homebrew on Apple and Intel
/// chips, MacPorts). an app opened from Finder gets a PATH without them
const MAC_DIRS: [&str; 3] = ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"];

impl Tools {
    /// resolution order: PREFLIGHT_FFMPEG / PREFLIGHT_FFPROBE, a binary next
    /// to the running executable (the bundled sidecar), then PATH, then on
    /// a Mac the package managers' folders
    pub fn locate() -> Result<Self> {
        Ok(Self {
            ffmpeg: find("ffmpeg", "PREFLIGHT_FFMPEG")?,
            ffprobe: find("ffprobe", "PREFLIGHT_FFPROBE")?,
        })
    }

    pub fn ffmpeg_version(&self) -> Result<String> {
        let out = run_checked("ffmpeg", command(&self.ffmpeg).arg("-version"))?;
        let first = String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .unwrap_or_default()
            .to_string();
        Ok(first
            .strip_prefix("ffmpeg version ")
            .and_then(|rest| rest.split_whitespace().next())
            .unwrap_or(&first)
            .to_string())
    }

    /// whether this ffmpeg was built with an encoder, from `ffmpeg
    /// -encoders`, asked once per ffmpeg
    pub fn has_encoder(&self, name: &str) -> bool {
        self.lists("-encoders", name)
    }

    pub fn has_filter(&self, name: &str) -> bool {
        self.lists("-filters", name)
    }

    fn lists(&self, which: &'static str, name: &str) -> bool {
        type Lists = Mutex<HashMap<(PathBuf, &'static str), Vec<String>>>;
        static L: OnceLock<Lists> = OnceLock::new();
        let Ok(mut lists) = L.get_or_init(Default::default).lock() else {
            return false;
        };
        lists
            .entry((self.ffmpeg.clone(), which))
            .or_insert_with(|| {
                command(&self.ffmpeg)
                    .args(["-hide_banner", which])
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
                    .map(|o| listed_names(&String::from_utf8_lossy(&o.stdout)))
                    .unwrap_or_default()
            })
            .iter()
            .any(|n| n == name)
    }
}

/// the name on each line of `ffmpeg -encoders` or `-filters`, the word
/// after the flags: " V....D libx264   libx264 H.264 ..." is "libx264"
fn listed_names(list: &str) -> Vec<String> {
    list.lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .map(String::from)
        .collect()
}

/// an AppImage starts with its own folders in LD_LIBRARY_PATH and the like. the
/// computer's programs would load its older libraries and fail, so they go
pub fn without_appimage(cmd: &mut Command) {
    let Some(appdir) = std::env::var_os("APPDIR").filter(|d| !d.is_empty()) else {
        return;
    };
    for (name, value) in std::env::vars_os() {
        let parts: Vec<PathBuf> = std::env::split_paths(&value).collect();
        let kept: Vec<&PathBuf> = parts.iter().filter(|p| !p.starts_with(&appdir)).collect();
        if kept.len() == parts.len() {
            continue;
        }
        match std::env::join_paths(kept.iter().filter(|p| !p.as_os_str().is_empty())) {
            Ok(rest) if !rest.is_empty() => cmd.env(name, rest),
            _ => cmd.env_remove(name),
        };
    }
}

/// a command for ffmpeg or ffprobe. on windows the child gets no console of
/// its own: the app has none, so every run would otherwise flash one up,
/// and closing it would kill the run. on linux the child is killed when the
/// thread that started it goes, which is a crash or a kill of preflight
/// (every caller waits on its child): otherwise ffmpeg would carry on
/// writing a hidden partial copy for hours
pub(crate) fn command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    without_appimage(&mut cmd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let parent = std::process::id();
        // SAFETY: between fork and exec only async-signal-safe calls are
        // allowed, and prctl and getppid are plain system calls
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                // preflight may have gone between the fork and the prctl
                if u32::try_from(libc::getppid()).ok() != Some(parent) {
                    return Err(std::io::Error::other("preflight has exited"));
                }
                Ok(())
            });
        }
    }
    cmd
}

/// a path as ffmpeg should get it: absolute, so a relative name with a
/// colon in it ("Final:v2.mov", which is how macOS stores a slash typed in
/// Finder) isn't read as a protocol
pub(crate) fn media_path(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// a child's output line by line, each decoded lossily. ffmpeg echoes paths
/// and metadata tags as raw bytes, and one byte that isn't UTF-8 mustn't end
/// the read. stops at the end or a read error
pub(crate) fn lossy_lines(r: impl Read) -> impl Iterator<Item = String> {
    let mut r = BufReader::new(r);
    let mut buf = Vec::new();
    std::iter::from_fn(move || {
        buf.clear();
        match r.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => None,
            Ok(_) => {
                while matches!(buf.last(), Some(b'\n' | b'\r')) {
                    buf.pop();
                }
                Some(String::from_utf8_lossy(&buf).into_owned())
            }
        }
    })
}

pub(crate) fn read_lossy(mut r: impl Read) -> String {
    let mut bytes = Vec::new();
    let _ = r.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

pub(crate) fn succeeded(tool: &'static str, status: ExitStatus, stderr: String) -> Result<()> {
    if status.success() {
        return Ok(());
    }
    Err(Error::ToolFailed {
        tool,
        status: status.to_string(),
        stderr,
    })
}

pub(crate) fn run_checked(tool: &'static str, cmd: &mut Command) -> Result<Output> {
    let out = cmd.output()?;
    let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
    succeeded(tool, out.status, said)?;
    Ok(out)
}

fn find(tool: &'static str, env: &'static str) -> Result<PathBuf> {
    // an explicit override is trusted as-is; a bad path fails loudly when run
    if let Some(p) = std::env::var_os(env) {
        return Ok(PathBuf::from(p));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sidecar = dir.join(exe_name(tool));
        if sidecar.is_file() {
            return Ok(sidecar);
        }
    }
    let path = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .unwrap_or_default();
    let mac = if cfg!(target_os = "macos") {
        MAC_DIRS.iter().map(PathBuf::from).collect()
    } else {
        Vec::new()
    };
    first_in(path.into_iter().chain(mac), tool).ok_or(Error::ToolNotFound { tool, env })
}

fn first_in(dirs: impl IntoIterator<Item = PathBuf>, tool: &str) -> Option<PathBuf> {
    dirs.into_iter()
        .map(|dir| dir.join(exe_name(tool)))
        .find(|p| p.is_file())
}

fn exe_name(tool: &str) -> String {
    if cfg!(windows) {
        format!("{tool}.exe")
    } else {
        tool.to_string()
    }
}

/// a scratch folder for tests that build films: PREFLIGHT_TEST_DIR when it's
/// set (as the end-to-end tests take it), else tmpfs where there is one,
/// else the system temp folder. one per process, so runs don't collide
#[cfg(test)]
pub(crate) fn test_scratch(name: &str) -> PathBuf {
    let base = match std::env::var_os("PREFLIGHT_TEST_DIR") {
        Some(d) => PathBuf::from(d),
        None if Path::new("/dev/shm").is_dir() => PathBuf::from("/dev/shm/preflight-tmp"),
        None => std::env::temp_dir().join("preflight-tmp"),
    };
    let dir = base.join(format!("{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create a scratch dir");
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_byte_that_isnt_utf8_garbles_one_line_and_the_read_goes_on() {
        let log = b"[info] title: Caf\xe9\r\nout_time_us=1000\nblack_start:1\n";
        let lines: Vec<String> = lossy_lines(&log[..]).collect();
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert_eq!(lines[0], "[info] title: Caf\u{fffd}");
        assert_eq!(lines[1], "out_time_us=1000");
        assert_eq!(lines[2], "black_start:1");
    }

    #[test]
    fn encoder_and_filter_names_come_from_the_second_column() {
        let encoders = "Encoders:\n V..... = Video\n ------\n V....D libx264              libx264 H.264 / AVC\n V....D hevc_vaapi           H.265/HEVC (VAAPI) (codec hevc)\n A....D aac                  AAC (Advanced Audio Coding)\n";
        let names = listed_names(encoders);
        assert!(names.iter().any(|n| n == "libx264"));
        assert!(names.iter().any(|n| n == "hevc_vaapi"));
        assert!(!names.iter().any(|n| n == "H.264"));
        let filters = " ... libvmaf           VV->V      Calculate the VMAF between two video streams.\n TS. ssim              VV->V      Calculate the SSIM between two video streams.\n";
        assert_eq!(listed_names(filters), ["libvmaf", "ssim"]);
    }

    #[test]
    fn the_first_folder_holding_the_tool_wins() {
        let dir = test_scratch("first-in");
        let (a, b, c) = (dir.join("a"), dir.join("b"), dir.join("c"));
        for d in [&a, &b, &c] {
            std::fs::create_dir_all(d).expect("make a folder");
        }
        std::fs::write(b.join(exe_name("ffmpeg")), b"").expect("place a tool");
        std::fs::write(c.join(exe_name("ffmpeg")), b"").expect("place a tool");
        assert_eq!(
            first_in([a.clone(), b.clone(), c], "ffmpeg"),
            Some(b.join(exe_name("ffmpeg")))
        );
        assert_eq!(first_in([a], "ffmpeg"), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_relative_name_with_a_colon_becomes_an_absolute_path() {
        let p = media_path(Path::new("Final:v2.mov"));
        assert!(p.is_absolute(), "{}", p.display());
        assert!(p.ends_with("Final:v2.mov"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_child_dies_with_the_thread_that_started_it() {
        // started from a thread that then ends without waiting, as a
        // crashed check would
        let pid = std::thread::spawn(|| {
            command(Path::new("sleep"))
                .arg("30")
                .spawn()
                .map(|c| c.id())
        })
        .join()
        .expect("the thread ran")
        .expect("sleep started");
        let stat = format!("/proc/{pid}/stat");
        let dead = || {
            std::fs::read_to_string(&stat)
                .map(|s| {
                    s.rsplit_once(')')
                        .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z'))
                })
                .unwrap_or(true)
        };
        let start = std::time::Instant::now();
        while !dead() && start.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(dead(), "the child outlived its thread");
    }
}
