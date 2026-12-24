use super::*;

use std::path::{Path, PathBuf};
use std::thread;

use crate::fix::level::shaped_path;
use crate::fix::names::{base_stem, convert_path, free_path};
use crate::fix::publish::{
    claim_and_rename, move_into_place, partial_owner, partial_path, pid_space, rename_new,
    sweep_stale_partials,
};

#[test]
fn free_path_never_returns_an_existing_file() {
    let dir = std::env::temp_dir().join(format!("preflight-free-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let want = dir.join("Night - fixed.mov");
    assert_eq!(free_path(&want), want);
    let _ = std::fs::write(&want, b"x");
    assert_eq!(free_path(&want), dir.join("Night - fixed 2.mov"));
    #[cfg(unix)]
    {
        let link = dir.join("Night - fixed 2.mov");
        let _ = std::os::unix::fs::symlink(dir.join("gone"), &link);
        assert_eq!(free_path(&want), dir.join("Night - fixed 3.mov"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_converted_copy_is_named_for_its_format() {
    let dir = crate::tools::test_scratch("convert-name");
    let src = dir.join("Night - fixed 2.mov");
    let as_ = |video, file_type| {
        convert_path(
            &src,
            &Output {
                video,
                file_type,
                ..Output::default()
            },
        )
    };
    assert_eq!(
        as_(VideoFormat::Hevc, FileType::Auto),
        dir.join("Night - H.265.mp4")
    );
    assert_eq!(
        as_(VideoFormat::H264, FileType::Mov),
        dir.join("Night - H.264.mov")
    );
    assert_eq!(
        as_(VideoFormat::ProresLt, FileType::Mp4),
        dir.join("Night - ProRes LT.mov")
    );
    std::fs::write(dir.join("Night - H.265.mp4"), b"x").expect("a file in the way");
    assert_eq!(
        as_(VideoFormat::Hevc, FileType::Auto),
        dir.join("Night - H.265 2.mp4")
    );
    let elsewhere = convert_path(
        &src,
        &Output {
            video: VideoFormat::Hevc,
            folder: Some(PathBuf::from("/copies")),
            ..Output::default()
        },
    );
    assert_eq!(elsewhere, Path::new("/copies/Night - H.265.mp4"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn fixing_a_fixed_copy_counts_up() {
    assert_eq!(base_stem("Night - fixed"), "Night");
    assert_eq!(base_stem("Night - fixed 3"), "Night");
    assert_eq!(base_stem("Night - fixed cut"), "Night - fixed cut");
    assert_eq!(base_stem("Night"), "Night");
}

#[test]
fn partial_keeps_the_extension_last() {
    let p = partial_path(Path::new("/films/Night - fixed.mov"));
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
    let name = name.unwrap_or_default();
    assert!(name.starts_with(".Night - fixed.mov."), "{name}");
    assert!(name.ends_with(".partial.mov"), "{name}");
    assert_ne!(p, partial_path(Path::new("/films/Night - fixed.mov")));
}

#[test]
fn the_finished_copy_never_replaces_a_file() {
    let dir = crate::tools::test_scratch("fix-move");
    let out = dir.join("Night - fixed.mov");
    std::fs::write(&out, b"someone else's").unwrap();
    let partial = partial_path(&out);
    std::fs::write(&partial, b"ours").unwrap();
    let landed = move_into_place(&partial, &out).unwrap();
    assert_eq!(landed, dir.join("Night - fixed 2.mov"));
    assert_eq!(std::fs::read(&out).unwrap(), b"someone else's");
    assert_eq!(std::fs::read(&landed).unwrap(), b"ours");
    assert!(!partial.exists());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn one_writer_wins_a_name_on_a_drive_without_hard_links() {
    let dir = crate::tools::test_scratch("fix-race");
    for take in [rename_new, claim_and_rename] {
        for round in 0..50 {
            let out = dir.join("Night - fixed.mov");
            let partials: Vec<_> = (0..8).map(|_| partial_path(&out)).collect();
            for p in &partials {
                std::fs::write(p, p.to_string_lossy().as_bytes()).unwrap();
            }
            let gate = std::sync::Barrier::new(partials.len());
            let results: Vec<_> = thread::scope(|s| {
                let runs: Vec<_> = partials
                    .iter()
                    .map(|p| {
                        s.spawn(|| {
                            gate.wait();
                            take(p, &out)
                        })
                    })
                    .collect();
                runs.into_iter().map(|r| r.join().unwrap()).collect()
            });
            let mut won = 0;
            for (p, result) in partials.iter().zip(results) {
                let ours = p.to_string_lossy();
                match result {
                    Ok(()) => {
                        won += 1;
                        assert_eq!(std::fs::read(&out).unwrap(), ours.as_bytes());
                    }
                    Err(e) => {
                        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
                        assert_eq!(std::fs::read(p).unwrap(), ours.as_bytes());
                        std::fs::remove_file(p).unwrap();
                    }
                }
            }
            assert_eq!(won, 1, "round {round}");
            std::fs::remove_file(&out).unwrap();
        }
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn partial_names_give_their_owner_away() {
    if let Some(here) = pid_space() {
        let p = partial_path(Path::new("/films/Night - fixed.mov"));
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        assert_eq!(partial_owner(name, &here), Some(std::process::id()));
        let s = shaped_path(Path::new("/films/Night - fixed.mov"));
        let name = s.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        assert_eq!(partial_owner(name, &here), Some(std::process::id()));
    }
    // a film that merely has the word in its name isn't ours
    let owner = |name| partial_owner(name, "0a1b2c3d");
    assert_eq!(owner("Night.partial.mov"), None);
    assert_eq!(owner(".Night.partial.mov"), None);
    assert_eq!(owner(".Night - fixed.mov.0a1b2c3d-12-x.partial.mov"), None);
}

#[test]
fn partials_of_dead_runs_are_swept_and_live_ones_kept() {
    let dir = crate::tools::test_scratch("sweep");
    std::fs::create_dir_all(&dir).unwrap();
    let here = pid_space();
    let space = here.as_deref().unwrap_or("0a1b2c3d");
    // no process has this id: the kernel's limit is lower
    let dead = dir.join(format!(".Night - fixed.mov.{space}-4294967-0.partial.mov"));
    let dead_sound = dir.join(format!(
        ".Night - fixed.{space}-4294967-1.sound.partial.f32"
    ));
    // another machine's, on a shared folder: only it knows if it's alive
    let theirs = dir.join(".Night - fixed.mov.0badc0de-4294967-0.partial.mov");
    let ours = partial_path(&dir.join("Night - fixed.mov"));
    let film = dir.join("Night.mov");
    for f in [&dead, &dead_sound, &theirs, &ours, &film] {
        std::fs::write(f, b"x").unwrap();
    }
    sweep_stale_partials(&dir);
    if here.is_some() {
        assert!(!dead.exists() && !dead_sound.exists());
    }
    assert!(theirs.exists() && ours.exists() && film.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
