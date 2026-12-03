//! the check's one read of the film. a single ffmpeg decodes the picture
//! and the chosen sound stream together, so the file comes off the disk
//! once: the picture detectors run inside ffmpeg and log, and the picture
//! samples and the sound come back on one pipe as AVI, the simplest
//! container ffmpeg can stream both raw kinds through.
//!
//! contract:
//! - command: ffmpeg -nostdin -hide_banner -nostats -loglevel level+info
//!   -progress pipe:2 [-hwaccel <accel::pick>] -i <path>, then with the picture
//!   `-filter_complex <each of picture::graphs()> -map [dout] -f null -
//!   -map [mout] -f null - -map [lout]`, then with sound `-map 0:a:<n>`,
//!   then `-c:v rawvideo -c:a pcm_f32le -f avi pipe:1`
//! - the AVI is read as a stream: chunk ids `NNdc`/`NNdb` are picture
//!   samples and `NNwb` sound, NN being the output stream (the picture
//!   samples come first when there are any). RIFF and LIST headers are
//!   stepped into without trusting their sizes (on a pipe ffmpeg can't go
//!   back to fill them in); hdrl, idx1, ix00, JUNK and the rest are skipped
//! - sound goes to the audio analysers on a thread of their own through a
//!   bounded channel, so ffmpeg keeps decoding while the slower side works;
//!   the picture samples are cheap and handled as they arrive
//! - progress: the picture by ffmpeg's out_time_us, the sound by the
//!   samples analysed
//! - cancel kills ffmpeg and returns Error::Cancelled. a non-zero exit is
//!   Error::ToolFailed with the log's tail; an analyser error stops ffmpeg,
//!   and an analyser panic is Error::Crashed, never Cancelled
//! - stderr is read line by line lossily: ffmpeg echoes tags and paths as
//!   raw bytes, and a Latin-1 title must not end the read (it would take
//!   every picture detector with it)

use std::io::{ErrorKind, Read};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::sync_channel;
use std::thread;

use crate::audio::{self, AudioAnalysis};
use crate::decode::Chunks;
use crate::layout::ChannelRole;
use crate::picture::{self, FrameLog, PictureAnalysis, Samples};
use crate::tools::{self, Tools};
use crate::types::{AudioFacts, Seconds};
use crate::{Error, Result};

/// sound chunks in flight between the reader and the audio analysers;
/// ffmpeg writes one per decoded audio frame, so this is a few seconds
const SOUND_QUEUE: usize = 256;
/// stderr lines kept for an error message
const ERROR_TAIL: usize = 20;

pub struct Sound<'a> {
    pub stream: &'a AudioFacts,
    pub roles: &'a [ChannelRole],
}

pub struct Film {
    pub audio: Option<AudioAnalysis>,
    pub picture: Option<PictureAnalysis>,
}

#[allow(clippy::too_many_arguments)]
pub fn film(
    tools: &Tools,
    path: &Path,
    sound: Option<Sound<'_>>,
    picture: bool,
    hwaccel: Option<&str>,
    duration: Seconds,
    on_sound: &(dyn Fn(Seconds) + Sync),
    on_picture: &(dyn Fn(Seconds) + Sync),
    cancel: &AtomicBool,
) -> Result<Film> {
    if sound.is_none() && !picture {
        return Ok(Film {
            audio: None,
            picture: None,
        });
    }
    let mut cmd = tools::command(&tools.ffmpeg);
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-nostats",
        "-loglevel",
        "level+info",
        "-progress",
        "pipe:2",
    ]);
    if let Some(h) = hwaccel.filter(|_| picture) {
        cmd.args(["-hwaccel", h]);
    }
    cmd.arg("-i").arg(tools::media_path(path));
    if picture {
        for graph in picture::graphs() {
            cmd.arg("-filter_complex").arg(graph);
        }
        cmd.args(["-map", "[dout]", "-f", "null", "-"])
            .args(["-map", "[mout]", "-f", "null", "-"])
            .args(["-map", "[lout]"]);
    }
    if let Some(s) = &sound {
        cmd.arg("-map").arg(format!("0:a:{}", s.stream.audio_index));
    }
    cmd.args([
        "-c:v",
        "rawvideo",
        "-c:a",
        "pcm_f32le",
        "-f",
        "avi",
        "pipe:1",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let out_time_us = AtomicU64::new(0);
    let sound_index = if picture { 1 } else { 0 };
    let failed = AtomicBool::new(false);

    let sound_codec = sound.as_ref().map(|s| s.stream.codec.clone());
    let (audio, read, log) = thread::scope(|scope| {
        let out_time = &out_time_us;
        let log = scope.spawn(move || {
            let mut kept = String::new();
            let mut frames = FrameLog::new(sound_codec);
            if let Some(e) = stderr {
                for line in tools::lossy_lines(e) {
                    if let Some(us) = line.strip_prefix("out_time_us=") {
                        if let Ok(us) = us.trim().parse::<u64>() {
                            out_time.store(us, Ordering::Relaxed);
                        }
                    } else if picture::is_progress_line(&line) || frames.take(&line) {
                        // per-frame lines are used up as they come; a long
                        // film writes millions of them
                    } else {
                        kept.push_str(&line);
                        kept.push('\n');
                    }
                }
            }
            (kept, frames)
        });

        let (tx, rx) = sync_channel::<Vec<u8>>(SOUND_QUEUE);
        let failed = &failed;
        let audio = sound.as_ref().map(|s| {
            let source = Chunks::new(rx, usize::from(s.stream.channels), s.stream.sample_rate);
            let index = s.stream.audio_index;
            let roles = s.roles;
            let lossy = audio::clipping::lossy_codec(&s.stream.codec);
            scope.spawn(move || {
                let r =
                    audio::analyse_with(source, index, roles, lossy, &mut |t| on_sound(t), cancel);
                if r.is_err() {
                    failed.store(true, Ordering::SeqCst);
                }
                r
            })
        });

        let mut samples = Samples::new();
        let read = stdout.map_or(Ok(()), |out| {
            let mut tx = audio.is_some().then_some(tx);
            let r = each_chunk(out, |stream, data| {
                if cancel.load(Ordering::Relaxed) || failed.load(Ordering::SeqCst) {
                    return false;
                }
                match (stream, data.kind) {
                    (n, Kind::Picture) if picture && n == 0 => {
                        samples.feed(&data.bytes);
                        on_picture(out_time.load(Ordering::Relaxed) as f64 / 1e6);
                    }
                    (n, Kind::Sound) if n == sound_index => {
                        // the analysers stopping (an error) ends the read too
                        if let Some(t) = &tx
                            && t.send(data.bytes).is_err()
                        {
                            tx = None;
                            return false;
                        }
                    }
                    _ => {}
                }
                true
            });
            drop(tx);
            r
        });
        if read.is_err() || cancel.load(Ordering::Relaxed) || failed.load(Ordering::SeqCst) {
            let _ = child.kill();
        }
        // a panic on the sound side is a bug, never a cancel: say so, and
        // stop ffmpeg, which the analysers going away doesn't do by itself
        let audio = audio.map(|h| {
            h.join().unwrap_or_else(|p| {
                let _ = child.kill();
                Err(Error::Crashed {
                    what: "sound",
                    detail: panic_text(&p),
                })
            })
        });
        let log = log.join().unwrap_or_default();
        (audio, read.map(|()| samples), log)
    });

    let status = child.wait()?;
    if cancel.load(Ordering::SeqCst) {
        return Err(Error::Cancelled);
    }
    // the analysers' own error says more than the broken pipe it caused
    let audio = match audio {
        Some(Err(e)) if !matches!(e, Error::Io(_)) => return Err(e),
        other => other,
    };
    let (kept, frames) = log;
    if !status.success() {
        let tail: Vec<&str> = kept.lines().rev().take(ERROR_TAIL).collect();
        return Err(Error::ToolFailed {
            tool: "ffmpeg",
            status: status.to_string(),
            stderr: tail.into_iter().rev().collect::<Vec<_>>().join("\n"),
        });
    }
    let samples = read?;
    let audio = audio.transpose()?;
    if picture {
        on_picture(duration);
    }
    Ok(Film {
        audio,
        picture: picture.then(|| picture::assemble(&kept, samples, frames)),
    })
}

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no message".into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Picture,
    Sound,
}

struct Chunk {
    kind: Kind,
    bytes: Vec<u8>,
}

/// walks an AVI stream, handing each picture or sound chunk to `f` with its
/// stream number; `f` returns false to stop early
fn each_chunk(mut r: impl Read, mut f: impl FnMut(usize, Chunk) -> bool) -> Result<()> {
    let mut head = [0u8; 12];
    if !read_exact_or_eof(&mut r, &mut head)? {
        return Ok(());
    }
    if &head[..4] != b"RIFF" || &head[8..12] != b"AVI " {
        return Err(Error::Probe {
            what: "decoded stream",
            detail: "ffmpeg didn't send AVI".into(),
        });
    }
    let mut id = [0u8; 8];
    loop {
        if !read_exact_or_eof(&mut r, &mut id)? {
            return Ok(());
        }
        let size = u32::from_le_bytes([id[4], id[5], id[6], id[7]]) as usize;
        match &id[..4] {
            // a list or a further RIFF segment: step inside, its size may
            // be a placeholder
            b"LIST" | b"RIFF" => {
                let mut kind = [0u8; 4];
                if !read_exact_or_eof(&mut r, &mut kind)? {
                    return Ok(());
                }
                if &kind == b"movi" || &kind == b"AVIX" {
                    continue;
                }
                skip(&mut r, size.saturating_sub(4))?;
            }
            [a, b, c, d] if a.is_ascii_digit() && b.is_ascii_digit() => {
                let stream = usize::from(a - b'0') * 10 + usize::from(b - b'0');
                let kind = match [*c, *d] {
                    [b'd', b'c'] | [b'd', b'b'] => Some(Kind::Picture),
                    [b'w', b'b'] => Some(Kind::Sound),
                    _ => None,
                };
                let mut bytes = vec![0u8; size];
                if !read_exact_or_eof(&mut r, &mut bytes)? {
                    return Ok(());
                }
                skip(&mut r, size & 1)?;
                if let Some(kind) = kind
                    && !f(stream, Chunk { kind, bytes })
                {
                    return Ok(());
                }
            }
            _ => skip(&mut r, size + (size & 1))?,
        }
    }
}

/// Ok(false) at a clean end of stream, including one part way through
/// (ffmpeg stopping is reported by its exit status, not here)
fn read_exact_or_eof(r: &mut impl Read, buf: &mut [u8]) -> Result<bool> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..]) {
            Ok(0) => return Ok(false),
            Ok(n) => got += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(true)
}

fn skip(r: &mut impl Read, n: usize) -> Result<()> {
    std::io::copy(&mut r.take(n as u64), &mut std::io::sink())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout;

    fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut v = id.to_vec();
        v.extend_from_slice(&(data.len() as u32).to_le_bytes());
        v.extend_from_slice(data);
        if data.len() % 2 == 1 {
            v.push(0);
        }
        v
    }

    #[test]
    fn walks_an_avi_streamed_to_a_pipe() {
        let mut avi = b"RIFF\xff\xff\xff\xffAVI ".to_vec();
        avi.extend(chunk(b"LIST", b"hdrlxxxxxxxx"));
        avi.extend(chunk(b"JUNK", b"pad"));
        // movi's size is a placeholder on a pipe
        avi.extend_from_slice(b"LIST\xff\xff\xff\xffmovi");
        avi.extend(chunk(b"00dc", &[1, 2, 3, 4]));
        avi.extend(chunk(b"01wb", &[5, 6, 7]));
        avi.extend(chunk(b"ix00", &[0; 6]));
        avi.extend(chunk(b"01wb", &[8, 9]));
        avi.extend(chunk(b"idx1", &[0; 16]));
        let mut seen = Vec::new();
        each_chunk(&avi[..], |n, c| {
            seen.push((n, c.kind, c.bytes));
            true
        })
        .unwrap();
        assert_eq!(
            seen,
            vec![
                (0, Kind::Picture, vec![1, 2, 3, 4]),
                (1, Kind::Sound, vec![5, 6, 7]),
                (1, Kind::Sound, vec![8, 9]),
            ]
        );
    }

    #[test]
    fn a_stream_that_stops_mid_chunk_just_ends() {
        let mut avi = b"RIFF\x00\x00\x00\x00AVI ".to_vec();
        avi.extend_from_slice(b"00dc\x10\x00\x00\x00abc");
        let mut n = 0;
        each_chunk(&avi[..], |_, _| {
            n += 1;
            true
        })
        .unwrap();
        assert_eq!(n, 0);
    }

    fn tools() -> Option<Tools> {
        Tools::locate().map_err(|e| eprintln!("skipping: {e}")).ok()
    }

    #[test]
    fn one_read_gives_both_picture_and_sound() {
        let Some(tools) = tools() else { return };
        let dir = tools::test_scratch("read");
        let clip = dir.join("black.mov");
        let mut cmd = tools::command(&tools.ffmpeg);
        cmd.args(["-y", "-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("testsrc=duration=10:size=320x240:rate=25")
            .args(["-f", "lavfi", "-i", "sine=f=440:d=10:sample_rate=48000"])
            .arg("-vf")
            .arg("drawbox=enable='between(t,4,5)':x=0:y=0:w=iw:h=ih:c=black:t=fill");
        // a Latin-1 title, as older tools write: ffmpeg echoes it to stderr
        // as raw bytes, and the picture detectors' lines come after it
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            cmd.arg("-metadata")
                .arg(std::ffi::OsStr::from_bytes(b"title=Caf\xe9"));
        }
        let status = cmd
            .args([
                "-c:v",
                "mpeg4",
                "-q:v",
                "3",
                "-c:a",
                "pcm_s16le",
                "-ac",
                "2",
            ])
            .arg(&clip)
            .status()
            .expect("run ffmpeg");
        assert!(status.success(), "ffmpeg could not generate the clip");

        let facts = crate::probe::probe(&tools, &clip).expect("probe");
        let stream = &facts.audio[0];
        let roles = layout::channel_roles(stream.layout.as_deref(), stream.channels);
        let film = film(
            &tools,
            &clip,
            Some(Sound {
                stream,
                roles: &roles,
            }),
            true,
            None,
            facts.duration,
            &|_| {},
            &|_| {},
            &AtomicBool::new(false),
        )
        .expect("read");
        let p = film.picture.expect("picture");
        assert_eq!(p.black.len(), 1, "{p:?}");
        assert!((p.black[0].start - 4.0).abs() <= 0.15, "{p:?}");
        assert!((p.black[0].end - 5.0).abs() <= 0.15, "{p:?}");
        assert!(p.frozen.is_empty(), "{p:?}");
        assert_eq!(p.levels.as_ref().map(|l| l.frames), Some(20));
        let a = film.audio.expect("audio");
        assert!((a.duration - 10.0).abs() < 0.05, "{}", a.duration);
        assert!(a.loudness.integrated_lufs.is_some());
    }

    #[test]
    fn a_missing_file_is_an_error() {
        let Some(tools) = tools() else { return };
        let missing = tools::test_scratch("read-missing").join("does-not-exist.mov");
        let r = film(
            &tools,
            &missing,
            None,
            true,
            None,
            0.0,
            &|_| {},
            &|_| {},
            &AtomicBool::new(false),
        );
        assert!(r.is_err());
    }
}
