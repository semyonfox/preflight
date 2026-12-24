use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::Error;

use super::names::free_path;

/// a name for this run alone: two fixes of the same film at once (two
/// windows, or the app and the command line) must not write into one file
pub(super) fn run_tag() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    let run = format!(
        "{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    );
    match pid_space() {
        Some(space) => format!("{space}-{run}"),
        None => run,
    }
}

/// where this run's process id means something: this machine and, in a
/// container, this container. hashed because the machine id is private
pub(super) fn pid_space() -> Option<String> {
    let machine = std::fs::read_to_string("/etc/machine-id").ok()?;
    let machine = Some(machine.trim()).filter(|m| m.len() == 32)?;
    let namespace = std::fs::read_link("/proc/self/ns/pid").ok()?;
    let mut hash = DefaultHasher::new();
    (machine, namespace).hash(&mut hash);
    Some(format!("{:08x}", hash.finish() as u32))
}

/// partial copies and kept sound left beside the output by a run that
/// died before it could clean up (a crash, a killed process, the power):
/// hidden, and up to several GB each. a name carries its run's process id
/// and where that id counts, so one from here whose process is gone is safe
/// to remove. on a shared folder the rest may still be being written by
/// another machine. only linux can tell which processes are alive without
/// another dependency, so elsewhere nothing is removed
pub(super) fn sweep_stale_partials(dir: &Path) {
    let Some(space) = pid_space() else {
        return;
    };
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if let Some(pid) = name.to_str().and_then(|n| partial_owner(n, &space))
            && !Path::new("/proc").join(pid.to_string()).exists()
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// the process id in a partial or kept-sound name from `space`:
/// ".<name>.<space>-<pid>-<n>.partial.<ext>" or
/// ".<stem>.<space>-<pid>-<n>.sound.partial.f32"
pub(super) fn partial_owner(name: &str, space: &str) -> Option<u32> {
    let rest = name.strip_prefix('.')?;
    let (before, _) = rest.rsplit_once(".partial.")?;
    let before = before.strip_suffix(".sound").unwrap_or(before);
    let (_, tag) = before.rsplit_once('.')?;
    let (pid, n) = tag
        .strip_prefix(space)?
        .strip_prefix('-')?
        .split_once('-')?;
    n.parse::<u64>().ok()?;
    pid.parse().ok()
}

pub(super) fn partial_path(out: &Path) -> PathBuf {
    let name = out
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "fixed".into());
    let ext = out
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_else(|| "mov".into());
    // keep the real extension last so ffmpeg picks the right muxer
    out.with_file_name(format!(".{name}.{}.partial.{ext}", run_tag()))
}

pub(super) fn move_into_place(partial: &Path, out: &Path) -> std::io::Result<PathBuf> {
    let mut target = free_path(out);
    for _ in 0..1000 {
        match publish(partial, &target) {
            Ok(()) => return Ok(target),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => target = free_path(out),
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "no free name for the fixed copy",
    ))
}

/// gives `partial` the name `target`, or fails with AlreadyExists if it's taken
fn publish(partial: &Path, target: &Path) -> std::io::Result<()> {
    match std::fs::hard_link(partial, target) {
        Ok(()) => {
            let _ = std::fs::remove_file(partial);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
        // FAT, exFAT and some network drives have no hard links
        Err(_) => rename_new(partial, target),
    }
}

pub(super) fn rename_new(partial: &Path, target: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let from = CString::new(partial.as_os_str().as_bytes())?;
        let to = CString::new(target.as_os_str().as_bytes())?;
        // SAFETY: both paths are nul-terminated and outlive the call
        let renamed = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                from.as_ptr(),
                libc::AT_FDCWD,
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if renamed == 0 {
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        // older FUSE drivers can't take the flag
        if !matches!(
            e.raw_os_error(),
            Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP)
        ) {
            return Err(e);
        }
    }
    claim_and_rename(partial, target)
}

/// an empty file claims the name, then the copy replaces it. a program that
/// overwrites the claim before the rename still loses its file, which only
/// a hard link or renameat2 can prevent
pub(super) fn claim_and_rename(partial: &Path, target: &Path) -> std::io::Result<()> {
    std::fs::File::create_new(target)?;
    std::fs::rename(partial, target).inspect_err(|_| {
        // not ours any more if something wrote to it
        if target.metadata().is_ok_and(|m| m.len() == 0) {
            let _ = std::fs::remove_file(target);
        }
    })
}

/// a write failure in words a filmmaker can act on: FAT32 drives, which
/// many USB sticks are, can't hold a file over 4 GB
pub(super) fn explain_io(e: std::io::Error) -> Error {
    if e.kind() == std::io::ErrorKind::FileTooLarge
        || (cfg!(unix) && e.raw_os_error() == Some(EFBIG))
    {
        return Error::Fix(TOO_LARGE.into());
    }
    if e.kind() == std::io::ErrorKind::StorageFull {
        return Error::Fix(
            "the drive filled up while the copy was being written. Free some space, or choose a fixed-copies folder on another drive in Settings".into(),
        );
    }
    e.into()
}

pub(super) const TOO_LARGE: &str = "the drive the copy goes to can't hold files this big (it's probably formatted FAT32, which stops at 4 GB). Choose a fixed-copies folder on another drive in Settings";
const EFBIG: i32 = 27;
