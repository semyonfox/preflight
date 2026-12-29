# preflight

Checks a finished film export against a festival or lab spec before you
send it, and fixes what it safely can. Everything runs on your computer:
ffmpeg and ffprobe read the file, and the checks and fixes are ours.

Working title.

## Install on Linux

The [releases page](https://github.com/semyonfox/preflight/releases) has two
downloads for 64-bit Intel and AMD computers. Both are early test versions.

- **.deb**, for Ubuntu 24.04 or newer and systems based on it:
  `sudo apt install ./Preflight_*_amd64.deb`. It installs ffmpeg too.
- **AppImage**, for most other systems with glibc 2.39 or newer. Install
  ffmpeg 6.1 or newer first, then allow the file to run
  (`chmod +x Preflight_*.AppImage`) and open it.

`sha256sum -c SHA256SUMS --ignore-missing`, next to the download, says
whether it arrived intact.

Your settings are in `~/.local/share/ie.semyon.preflight` and your own
presets in `~/.config/ie.semyon.preflight/presets`. Installing a newer
version keeps both.

## Using the app

Choose the destination and the app you edited in. Preflight remembers
both. Follow the latest instructions from the festival or lab if they
differ from a preset. See [Presets](#presets) for what's built in and how
to make your own.

Drop your export onto the window or select **Choose a film**. The check
starts straight away. It runs on your computer and leaves the original
untouched.

The top line says how many things to fix before you send it, and how many are
only worth a look. Under it is the whole film as a strip, with a mark at each
problem. The worst come first, and the first one is open. An open card shows
the frame, the ones just before and after, what we measured, why a festival
would care, and how to fix it in DaVinci Resolve, Premiere Pro, Final Cut Pro,
CapCut or any other app. **See and hear it** shows the frame and lets you
listen to a few seconds around it.

**Review moments** steps through the flagged times in order, even when
several share a mark on the strip. Use **Previous** and **Next** or the
left and right arrow keys. Esc returns to the report. The review skips
whole-file issues, small notes and anything you marked as intentional.

If something worth a look is meant to be there, say **It's on purpose** and it
moves off the list. Preflight remembers that for the film. If an export moves
the problem, it comes back. The saved report still lists it.

When a newer check or fix starts, it stops the previous one. Only the
latest run can update the progress or result shown in the window.

**Fix it for me** writes a new copy next to your file, or in the folder
chosen in Settings, and checks it again. Your original is never touched. The
copy is called `<name> - fixed.mov` (or `.mp4` for a web file), with a
number added if that name is taken.
The fixes it can make:

- loudness to the festival's target, with a limiter only if peaks need it
- true peaks over the limit
- sample rate, compressed audio to uncompressed PCM (or AAC if the preset
  asks for it), missing channel labels, mono to stereo, 5.1 down to stereo
- a silent left or right channel, filled from the other side
- a mix that leans to one side all the way through: the quieter side is
  turned up to match, with a limiter only if that pushes peaks over. If the
  film already meets the loudness target, the whole mix comes down a touch
  so it still does
- stretches where one side carries the sound and the other only room tone,
  however faint: those stretches play in the middle, the same on both
  speakers
- a right channel that's the left one upside down (phase inverted)
- mains hum at 50 or 60 Hz, with narrow notches on it and its harmonics
- a DC offset, with a low cut far below hearing
- missing colour labels, and an index at the end of the file that stops it
  playing from a link (both without re-encoding)
- full-range levels, interlacing, a progressive picture labelled
  interlaced (relabelled, not deinterlaced), variable frame rate,
  non-square pixels, 23.976 to 24 fps (the 0.1% speed change labs make), a
  phone clip stored sideways, an odd frame size, H.264 that won't play
  everywhere, the wrong codec, a frame that isn't the cinema's 1.85 flat
  (1998x1080, 3996x2160) or 2.39 scope (2048x858, 4096x1716) one (any
  baked-in bars cropped off, then scaled to fill the width), and a countdown, slate or sync beep left at
  either end (cut off, keeping a second of black). These re-encode the
  picture, and the app says so

Before a re-encode starts, the fix sheet encodes a few seconds of the film
the same way and says how big the copy will be, how long it takes to make
and how close the picture stays to the original: no visible difference, a
slight difference you'd only see side by side, a difference you can see on
a close look, or a clear drop in quality, with the VMAF score behind it. It
says what happens to the sound too: copied, rewritten uncompressed, or
rewritten as AAC. If the copy won't fit on the drive, it offers another
folder.

**Make a copy as…** writes the film in another format whatever the check
found, such as an H.265 screener from a ProRes master, named for its format
(`<name> - H.265.mp4`), with the same estimate first and a check of the copy
after. H.264 and H.265 go in an .mp4 unless .mov is chosen, ProRes and DNxHR
in a .mov.

H.265 from a master with more than 8 bits a channel (any ProRes, or a 10-bit
export) stays 10-bit (Main 10). On a 10-bit render, 8-bit H.265 banded in
smooth gradients (Netflix's CAMBI 9.4 against 4.5 at 10 bits, where VMAF
scored both alike) and came out 6% bigger. H.264 stays 8-bit, as most
players can't decode its 10-bit profile.

**Settings** (top right) choose what a re-encoded copy is written as:
ProRes 422 HQ, 422 or LT, DNxHR HQ, H.264 or H.265, a quality for the last
two, uncompressed or AAC sound, .mov or .mp4, and a folder for fixed copies.
Left on Automatic, it writes what the destination prefers.

Some things need the edit itself and are explained instead: clipping, holes
in the sound, one side much quieter in some scenes (unless the quiet side is
only room tone), black or frozen picture mid-film, stray frames, stutter,
flashing, black bars, test tone, subtitles kept as a separate track, stretches out of phase, the wrong frame
rate or resolution, low bitrate, damaged frames or sound, and shots past
legal black or white.

**Save report** writes a standalone HTML page next to the film (or in
Documents when that folder can't be written to), with every finding and the
steps for every editor, to send to your editor or colourist. It names the
file but not the folder it's in, and it prints cleanly.

## Presets

A preset is one destination's rules. **See what it asks for** on the start
screen shows the chosen one line by line. Anything the festival doesn't
publish says "Not stated" and isn't checked against a number of theirs.
Something they only recommend is marked, and missing it is a note, never a
failure.

Built in, each with the page it came from and the day it was read:

| Preset | For |
| --- | --- |
| Berlinale: selection screener | the upload for selection, 2027 |
| Berlinale: ProRes screening file | selected films sending ProRes, 2027 |
| Cannes: short film upload | short films and La Cinef, 2027 |
| Venice: selection screener | the upload for selection, 2026 rules |
| Galway Film Fleadh: shorts for screening | selected shorts, 2027 |
| Cork: file for their DCP, Cork: online screening | selected films, 2027 |
| FilmFreeway: upload | any festival that takes entries there, such as Sundance and Toronto |
| Vimeo: private link | any festival that takes a link, such as SXSW and Tribeca |

Three more are Preflight's own advice, for when a festival says little:
the online screener for a submission link, the festival master for a file
going to a DCP lab, and the cinema screening for direct projection.
Preflight doesn't check a DCP itself.

**Make your own** starts empty, and **Copy and change** starts from any
preset. Paste the lines from the festival's page and **Fill in the fields**
puts what it recognises in the right place: codecs, sizes, frame rates,
bitrates, sound. The lines it can't place are listed, and you can keep one
as a reminder that shows with every result. Each field also takes any name
for a thing, so AVC, x264 and MPEG-4 Part 10 all find H.264. It matches
words and numbers on your computer and guesses at nothing.

If the festival gives you a file, **Choose a rules file** reads a PDF,
Word (.docx) or plain text (.txt) file. You can drop it on the window too.
It fills the same fields and shows the extracted text above them. Check
that text against the sheet, especially tables and documents with separate
rules for cinema and online screenings. You can correct the text and use
**Fill in the fields** again, or change any field yourself.

Nothing is uploaded. Files must be under 10 MB, and the reader stops after
ten seconds. It reads text already in a PDF, so a scan needs a text version
or pasting instead. Password-protected and damaged files offer the same
option. Older Word .doc files need saving as .docx first.

**Save to a file** writes a preset to send to someone. They open it with
**Open a preset file** or drop it on the window. Your own presets are TOML
files in the app's settings folder (`~/.config/ie.semyon.preflight/presets`
on Linux).

## What it checks

- **file**: codec and profile, resolution, frame rate, scan type, pixel
  shape, audio codec, layout and sample rate, extra audio streams, vertical
  video, a picture stored sideways (phones), odd frame sizes, 10-bit or
  4:2:2 H.264 that browsers can't play, an index at the end of an mp4 or
  mov (won't stream from a link), sound and picture starting at different
  times, an alpha channel, subtitles and captions carried as a separate
  track (a DCP won't show them), and the file type and size when the
  destination limits them
- **sound**: EBU R128 loudness and range, true peak, clipping (including
  flat tops from clipping before the mix, and clipping smeared by AAC),
  silent channels, dual-mono and phase-inverted stereo, stretches of 3
  seconds or more that cancel in mono, left/right balance, stretches of 5
  seconds or more where one side is 10 dB quieter than the other, 5.1
  sanity (dialogue in the centre, LFE not full-band), dropouts and holes,
  mains hum, DC offset, line-up tone left at the head or tail, a
  countdown's sync beep (2-pop) left in, AAC bitrate
- **picture**: bitrate for the size and codec, colour labels (missing,
  SD labels on HD, Rec.2020 without HDR), HDR in an SDR delivery,
  full-range levels, levels that look like full range behind a video-range
  label, a washed-out picture from levels converted twice, shots past legal
  black or white, hidden interlacing, variable frame rate, black and frozen
  frames away from head and tail (black with silence is called a timeline
  gap, black with sound a fade), gaps as short as two frames where the
  picture cuts straight to black and back, long black at the head or tail, sound and
  picture of different lengths, damaged frames, damaged sound and files
  that stop early, a still slate with no sound at the head,
  single stray frames left by a trim, stutter from footage stretched to
  another frame rate, flashing fast enough to matter for photosensitive
  viewers (the broadcast 3-a-second limit, judged on screen brightness), and
  black bars on all four sides

All of it is judged against a preset. Where a festival doesn't publish a
number (most don't publish loudness), the preset says what we assumed.

## Layout

```
crates/preflight-core   library: probe → one read of the film → analysers →
                        rules → report, plus pipeline (the whole check), fix,
                        guides, preview. rules/ has a file per family of
                        checks and fix/ one per part of the job
crates/preflight-cli    preflight check | fix | convert | probe | presets
app/                    the desktop app (Tauri 2): src-tauri/ and a plain
                        HTML/CSS/JS ui/ with no build step. its scripts share
                        one scope and load in the order index.html lists
.githooks/              the pre-commit file size check and its baseline
docs/adr/               decisions that need more than a local comment
```

A check reads the file once: one ffmpeg decodes picture and sound together,
the picture detectors run inside it, and the sound and small picture samples
come back on one pipe (`read.rs`). A fix reads the original once more to
write the copy, and the copy once to check it again; measuring the mix for a
limiter works from a raw copy of the sound kept beside the output, not from
the film. A fix that leaves the picture alone (anything to do with sound,
colour labels, the index) keeps the original's picture measurements, so its
re-check only reads the sound.

The app remembers the films it measured this session, so switching the
destination re-judges in an instant instead of reading the film again. The
probe's findings (codec, size, frame rate, sound format, shape) show on the
checking screen within a second, while the long read goes on.

On long films (about five minutes of 1080p or more) Preflight tries twelve
seconds of the film on the processor and on the graphics card, and uses the
graphics card only if it's at least 25% faster. If the card gives up part
way, the check reads the film again on the processor.

A fix that writes H.264 or H.265 gives the graphics card the same kind of
trial (`estimate.rs`): six two-second stretches spread through the film are
encoded on the processor and on each hardware encoder this ffmpeg has
(NVIDIA, Intel or AMD through VA-API on Linux, NVIDIA, Intel or AMD on
Windows, VideoToolbox on a Mac), and each is scored against the original.
The card is used only when it's at least twice as fast, its worst stretch
scores within a point of the processor's, and the copy is at most twice
the size. On 20 seconds of three films, Intel graphics on a laptop
(through VA-API) matched libx264 and libx265 to within 0.8 VMAF at about the
same size or smaller, and on that laptop encoded H.265 seven times and
H.264 twenty times faster. A GTX 1050 matched them at 1.8 times the size. The fix sheet's estimate
decides it, or a fix of three minutes of 1080p or more runs the trial
itself. Settings > Use the graphics card, or `--no-gpu`, turns both off. ProRes 422 HQ is written with
ffmpeg's prores_aw encoder, under half the time of prores_ks and slightly
closer to the source; 422 and LT stay on prores_ks.

Presets are TOML files in `crates/preflight-core/presets/`, bundled into the
binary. `--preset path/to/custom.toml` works too, including a file saved
from the app. `preset/mod.rs` documents every key. A festival's preset has
its `source`, the date in `read_on`, the `edition` and what it `covers`.
`recommended` lists the fields the festival doesn't insist on, and an unset
field is one it doesn't state. The names people use for each codec, size and
rate are in one list, `vocab.rs`, which the preset screens, the paste reader
(`sheet/`) and the findings share. The per-editor steps live in
`crates/preflight-core/guides.toml`.

## Command line

```
preflight check film.mov --preset galway-fleadh --html report.html
preflight fix film.mov --preset festival-master --list    # what it would do
preflight fix film.mov --preset festival-master           # recommended fixes
preflight fix film.mov --only loudness,sample-rate
preflight fix film.mov --video prores-lt --sound pcm --out-dir ~/Fixed
preflight fix film.mov --preset online-screener --video hevc --file-type mp4
preflight convert master.mov --video hevc --estimate        # what it would come to
preflight convert master.mov --video hevc --out-dir ~/Screeners
```

`check` also takes `--json report.json`, `--no-picture` to skip the picture
checks, and `--audio-stream 1` to listen to another sound track, counting
from 0. `preflight <command> --help` lists every option.

`--video` takes auto, prores-hq, prores, prores-lt, dnxhr-hq, h264 or hevc,
`--quality` best, high or smaller (H.264 and H.265), `--sound` auto, pcm or
aac, `--file-type` auto, mov or mp4. A fix that re-encodes the picture first
prints the copy's size, time and picture quality from a few seconds encoded,
with `--list` too. The terminal shows a progress bar with the time left.
Ctrl-C stops a check or fix and removes its partial files.

Timecodes count from 00:00:00:00, and at 29.97 and 59.94 they're
drop-frame (00:01:00;02), the way Premiere and Final Cut number those
timelines. On Linux, ffmpeg is stopped if Preflight itself crashes or is
killed, and the next fix in that folder on the same machine removes what it
left half-written.

Exit codes: 0 ready, 1 have a look, 2 not yet, 3 error.

## Build

Needs Rust 1.88+ and ffmpeg/ffprobe 6.1 or newer, built with libx264 and
libx265 for the fixes that re-encode (on Fedora, the RPM Fusion ffmpeg
rather than ffmpeg-free). `PREFLIGHT_FFMPEG` / `PREFLIGHT_FFPROBE` win if
they're set, then `ffmpeg` and `ffprobe` next to the executable (how a
bundled build ships its own), then PATH, then on a Mac Homebrew's and
MacPorts' folders, which an app opened from Finder doesn't get on its PATH.
With libvmaf in ffmpeg (Homebrew, Arch and most Windows builds have it)
the estimate scores the picture with VMAF, otherwise with SSIM.

```
git config core.hooksPath .githooks   # once per clone
cargo build --release
cargo test            # builds its test films with ffmpeg; about a minute
```

The hook in `.githooks/pre-commit` stops a commit that stages a file over
5,000 tokens (bytes / 4), and says how to split it. Lockfiles, binaries,
generated and vendored files don't count. Files that were already over when
it came in are listed in `.githooks/token-baseline`, which may only shrink:
delete a line once its file is split. CI runs the same check on every file.

CI also checks how many comment lines each source file has. Keep short
comments that explain decisions and use [the ADRs](docs/adr/) for longer
reasoning shared across files. The check covers the languages used in this
repo and skips generated and vendored files, fixtures and migrations.
Tool directives, licence headers, shebangs and `ADR-NNNN` pointers are
exempt. A new file starts with zero. When you remove comments, lower the
file's count. When you need to add lines, raise that file's count in the
same PR so reviewers can see it. Run
`python3 scripts/check-comments.py --update` after adding new files to
Git, then `python3 scripts/check-comments.py` to verify the counts.

The app needs Rust 1.94+, which its Tauri version asks for, the Tauri
prerequisites (on Linux, webkit2gtk-4.1) and the Tauri CLI:

```
cargo install tauri-cli --version '^2' --locked
cd app/src-tauri
cargo tauri dev        # run it
cargo tauri build      # AppImage and .deb
```

`cargo tauri build` makes an AppImage and a .deb under the target
directory's `release/bundle/`. The app takes a film as its first argument,
and the .deb registers it for .mov, .mp4, .m4v, .mkv, .webm and .mxf, so
"Open with Preflight" from a file manager checks it straight away. An
AppImage only gets that once a tool such as Gear Lever or AppImageLauncher
installs its desktop entry.

[Making a release](docs/release.md) covers the files on the releases page.

Open `app/ui/index.html` in a browser and select **Check sample film** to
try the interface without a build. It uses sample results and illustrations
with no audio preview. Add `?verdict=pass`, `?verdict=warn` or
`?verdict=fail` to choose a result.

## Not done yet

- shipping ffmpeg inside the app for Windows and macOS (Linux packages
  depend on the system ffmpeg). Static builds of ffmpeg with libx264 are
  GPL, which affects how the app can be distributed
- Windows and macOS builds haven't been tried. Linux was tested on CachyOS
  (Hyprland, Wayland, ffmpeg 9) and Ubuntu (ffmpeg 6.1). The hardware
  encoders were tried on Intel graphics through VA-API and an NVIDIA GTX
  1050. QSV, AMF and VideoToolbox are written from their documentation,
  and the quality check before the card is used is what keeps a bad setting
  from reaching a copy
- de-clipping isn't offered: ffmpeg's adeclip took minutes for seconds of
  sound, so clipped recordings get repair steps instead
- the festival presets are from public pages read in December 2026, and
  nothing tells you when a festival changes its page. The Berlinale,
  FilmFreeway and Galway pages refuse automated reads, so those three were
  read from a search engine's copy
