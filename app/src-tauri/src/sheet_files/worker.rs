use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::Duration;

use super::{BROKEN, TEXT_LIMIT};
use crate::{CmdResult, blocking};

const FLAG: &str = "--preflight-read-sheet";
const WAIT: Duration = Duration::from_secs(10);
const REPLY_LIMIT: u64 = (TEXT_LIMIT * 6 + 4096) as u64;
static READING: Mutex<()> = Mutex::new(());

#[tauri::command]
pub async fn sheet_pdf(path: PathBuf) -> CmdResult<String> {
    use base64::Engine;
    blocking(
        move || Ok(base64::engine::general_purpose::STANDARD.encode(super::read_bytes(&path)?)),
    )
    .await
}

pub fn command_line() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(FLAG)) {
        return false;
    }
    let result = memory_limit().and_then(|()| {
        args.next()
            .ok_or_else(|| BROKEN.to_owned())
            .and_then(|p| super::extract(&PathBuf::from(p)))
    });
    if let Ok(bytes) = serde_json::to_vec(&result) {
        let _ = std::io::stdout().write_all(&bytes);
    }
    true
}

#[tauri::command]
pub async fn import_sheet(path: PathBuf) -> CmdResult<String> {
    blocking(move || {
        let _reading = READING.try_lock().map_err(|_| String::from("A rules file is still being read. Try again in a moment, or paste the rules below."))?;
        run(path).map_err(Into::into)
    }).await
}

fn memory_limit() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let limit = libc::rlimit {
            rlim_cur: 512 * 1024 * 1024,
            rlim_max: 512 * 1024 * 1024,
        };
        // only the short-lived reader gets a heap limit, never the app
        if unsafe { libc::setrlimit(libc::RLIMIT_DATA, &limit) } != 0 {
            return Err(BROKEN.into());
        }
    }
    Ok(())
}

fn run(path: PathBuf) -> Result<String, String> {
    let executable = std::env::current_exe().map_err(|_| BROKEN)?;
    let mut command = Command::new(executable);
    command.arg(FLAG).arg(path);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    read_command(command, WAIT)
}

pub(super) fn read_command(mut command: Command, wait: Duration) -> Result<String, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().map_err(|_| BROKEN)?;
    let stdout = child.stdout.take().ok_or(BROKEN)?;
    let (send, receive) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout
            .take(REPLY_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes);
        let _ = send.send(result);
    });
    let received = receive.recv_timeout(wait);
    // kill on success too: a closed stdout doesn't prove the process exited
    let _ = child.kill();
    let _ = child.wait();
    let _ = reader.join();
    let bytes = received
        .map_err(|_| "Reading that file took too long. Paste just the relevant rules below.")?
        .map_err(|_| BROKEN)?;
    if bytes.len() as u64 > REPLY_LIMIT {
        return Err(super::TOO_LONG.into());
    }
    serde_json::from_slice::<Result<String, String>>(&bytes).map_err(|_| BROKEN)?
}
