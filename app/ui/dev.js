// stand-in backend for opening index.html in a plain browser while working
// on the design. inside the app window.__TAURI__ exists and this is unused.
// add ?verdict=pass|warn|fail to the url to pick which sample result shows,
// and ?full=1 to see the fix sheet warn that the copy won't fit

"use strict";

(function () {
  if (window.__TAURI__) return;

  const params = new URLSearchParams(location.search);
  const wanted = params.get("verdict") || "fail";
  const listeners = [];
  const lookers = [];
  // attempts the design preview has been told to stop. starting one never
  // removes it from this set, which is the bug the real shell used to have.
  const cancelled = new Set();
  let live = null;

  const presets = [
    { id: "galway-fleadh", name: "Galway Film Fleadh", summary: "ProRes or H.264, 24/25 fps, 1080p+" },
    { id: "cork", name: "Cork International Film Festival", summary: "ProRes preferred, H.264 accepted" },
    { id: "online-screener", name: "Online screener", summary: "Vimeo, FilmFreeway and similar links" },
    { id: "festival-master", name: "Festival master (for DCP)", summary: "The file a lab turns into a DCP" },
    { id: "cinema-screening", name: "Cinema screening (projector)", summary: "1.85 flat or 2.39 scope, played straight" },
  ];

  const shortTerm = [];
  for (let t = 0; t <= 600; t += 1) {
    const base = -19 + 4 * Math.sin(t / 37) + 2 * Math.sin(t / 7.3);
    shortTerm.push({ t, lufs: t > 300 && t < 304 ? null : base });
  }

  const findings = {
    fail: [
      {
        check: "loudness",
        severity: "fail",
        title: "Mix is too loud",
        detail: "The whole film measures -16.8 LUFS. The target is -23 LUFS ±1, so it needs to come down by 6.2 dB.",
        why: "Festivals play every short at the same level, so a loud mix gets turned down or sent back.",
        fix: "Lower the mix by 6.2 dB.",
        ranges: [],
      },
      {
        check: "true-peak",
        severity: "fail",
        title: "True peak over the limit",
        detail: "The loudest moment reaches +0.4 dBTP, over the -1 dBTP limit by 1.4 dB.",
        why: "Peaks above the limit distort when the file is converted for the cinema or for online.",
        fix: null,
        ranges: [],
      },
      {
        check: "video-codec",
        severity: "fail",
        title: "Video codec not accepted",
        detail: "Video is h264. Festival master (for DCP) wants prores or dnxhd.",
        why: "A lab builds the DCP from a high-quality master, and a compressed export loses detail on a big screen.",
        fix: "Export again as ProRes 422 HQ.",
        ranges: [],
      },
      {
        check: "audio-codec",
        severity: "fail",
        title: "Audio codec not accepted",
        detail: "Audio is AAC. Festival master (for DCP) accepts 16-bit PCM, 24-bit PCM, 32-bit PCM or 32-bit float PCM.",
        why: "The wrong audio codec gets the file rejected, and lossy audio like AAC can't get its detail back when the master is made.",
        fix: "Export uncompressed audio: Resolve Deliver page > Audio > Codec Linear PCM, 24 bit. Premiere: Export > Audio > Audio Format Uncompressed.",
        ranges: [],
      },
      {
        check: "silent-channel",
        severity: "fail",
        title: "Silent right channel",
        detail: "The right speaker plays nothing for the whole film, so everything is heard from the left only.",
        why: "In a cinema half the room would hear the film from one wall.",
        fix: null,
        ranges: [],
      },
    ],
    warn: [
      {
        check: "clipping",
        severity: "warn",
        title: "Audio clipping",
        detail: "2 short clips at full scale on the left channel, the worst 38 samples at 00:04:12:07.",
        why: "Clipping sounds like a crackle or harsh edge on loud sounds.",
        fix: null,
        ranges: [{ start: 252.3, end: 252.31 }, { start: 488.9, end: 488.95 }],
      },
      {
        check: "dropouts",
        severity: "warn",
        title: "Possible gap in the audio",
        detail: "1 gap of digital silence, 120 ms at 00:05:00:02.",
        why: "A short hole in the sound is usually a gap between two clips in the timeline.",
        fix: null,
        ranges: [{ start: 300.08, end: 300.2 }],
      },
      {
        check: "one-sided",
        severity: "warn",
        title: "Sound on one side in places",
        detail: "In 2 stretches one speaker carries the sound and the other only quiet room tone: 00:02:10:00–00:02:31:12 (right 31 dB quieter), 00:07:44:05–00:07:52:18 (right only faint room tone).",
        why: "The sound comes from one side of the screen, so people sitting on the other side of the room barely hear it.",
        fix: "Pan those clips to the centre, or let Fix here play those stretches in the middle.",
        ranges: [{ start: 130, end: 151.5 }, { start: 464.2, end: 472.7 }],
      },
      {
        check: "one-sided",
        severity: "warn",
        title: "One side much quieter in places",
        detail: "In one stretch one side is 10 dB or more quieter than the other: 00:05:02:00–00:05:14:08 (left 14 dB quieter).",
        why: "If it's dialogue, it comes from one side of the screen and people on the other side barely hear it. Fine if it's a deliberate effect or music panned that way.",
        fix: "Go to each timecode and check the pan and channel settings of the clips there. Dialogue belongs in the centre.",
        ranges: [{ start: 302, end: 314.3 }],
      },
      {
        check: "bitrate",
        severity: "warn",
        title: "Low bitrate for the picture size",
        detail: "6.1 Mb/s for 1920×1080 at 25 fps with H.264. We'd expect at least 12 Mb/s.",
        why: "Low bitrate shows as blocky shadows and smeared motion on a big screen.",
        fix: null,
        ranges: [],
      },
    ],
    info: [
      {
        check: "black-frames",
        severity: "info",
        title: "Black at head or tail",
        detail: "1.0 s of black at the start and 2.4 s at the end.",
        why: "Normal for most films, mentioned so you know it's there.",
        fix: null,
        ranges: [{ start: 0, end: 1 }, { start: 597.6, end: 600 }],
      },
      {
        check: "fast-start",
        severity: "info",
        title: "Slow to start when played from a link",
        detail: "The file's index sits at the end, after the picture and sound.",
        why: "Upload sites re-encode the file, so they don't mind. But if you share the file itself (Dropbox, Drive, your own site), a player has to download all of it before it can start.",
        fix: "Fix can move the index to the front in seconds, or tick Fast Start / Web optimised when exporting.",
        ranges: [],
      },
    ],
  };

  // what the backend would offer for these findings, each with the indexes
  // of the findings it takes care of
  const FIXES = [
    { id: "loudness", title: "Set the loudness to -23 LUFS", description: "Turns the whole mix down by about 6.2 dB. The balance of your mix stays the same, and the picture is copied untouched.", slow: false, checks: ["loudness", "true-peak"], recommended: true },
    { id: "fill-right", title: "Play the left channel on both sides", description: "Copies the left channel into the silent right one, so everyone in the room hears it.", slow: false, checks: ["silent-channel"], recommended: true },
    { id: "centre-one-sided", title: "Play 2 one-sided stretches in the middle", description: "In the 2 stretches where one side only has room tone, puts the sound in the middle so it comes from both speakers equally. The rest of the film isn't touched.", slow: false, checks: ["one-sided"], recommended: false, only: "Sound on one side in places" },
    { id: "prores", title: "Convert the picture to ProRes 422 HQ", description: "Meets the codec rule. It can't bring back detail an earlier, smaller export lost.", slow: true, checks: ["video-codec"], recommended: false },
    { id: "audio-pcm", title: "Write the sound as uncompressed PCM", description: "Stores the sound as 24-bit PCM, which labs and festivals expect. It can't restore detail the aac compression already removed, but it stops it getting worse.", slow: false, checks: ["audio-codec"], recommended: true },
    // offered on a note as well, like the real thing, but never ticked
    { id: "fast-start", title: "Let it play straight away online", description: "Moves the file's index to the front. Takes seconds, and picture and sound are copied exactly.", slow: false, checks: ["fast-start"], recommended: false, any: true },
  ];

  // like fix::options_for: a fix is offered when its finding is there, and
  // covers only the warnings and failures it takes care of
  function offered(list, output) {
    const out = [];
    for (const { only, any, ...fix } of FIXES) {
      const matches = (f) => fix.checks.includes(f.check) && (!only || f.title === only);
      const covers = [];
      list.forEach((f, i) => {
        if (f.severity !== "info" && matches(f)) covers.push(i);
      });
      if (covers.length || (any && list.some(matches))) {
        const named = { ...fix, covers };
        // app.js's VIDEO_NAMES is a top-level const, so not on window
        if (fix.id === "prores" && output && typeof VIDEO_NAMES !== "undefined" && String(output.video).startsWith("prores")) {
          named.title = `Convert the picture to ${VIDEO_NAMES[output.video]}`;
        }
        out.push(named);
      }
    }
    return out;
  }

  // rules::sort: worst first, file-level before timed, then by time, title
  function sorted(list) {
    const rank = { fail: 0, warn: 1, info: 2 };
    const start = (f) => (f.ranges.length ? f.ranges[0].start : -1);
    return [...list].sort(
      (a, b) => rank[a.severity] - rank[b.severity] || start(a) - start(b) || a.title.localeCompare(b.title),
    );
  }

  function fixOutput(output) {
    const ext = output && output.file_type === "mp4" ? "mp4" : "mov";
    return `Night Ferry - final v3 - fixed.${ext}`;
  }

  function sample(verdict, presetId = "festival-master", output = null) {
    const list = sorted(
      verdict === "pass" ? findings.info : verdict === "warn" ? [...findings.warn, ...findings.info] : [...findings.fail, ...findings.warn, ...findings.info],
    );
    const p = presets.find((x) => x.id === presetId) || presets[3];
    // the failing sample is a web export; the others are a proper master,
    // which the master preset passes on codecs
    const web = verdict === "fail";
    return {
      report: {
        preflight_version: "0.1.0",
        ffmpeg_version: "dev",
        preset: { id: p.id, name: p.name, target_lufs: p.id === "online-screener" ? null : -23 },
        file: {
          path: "/home/you/Films/Night Ferry - final v3.mov",
          container: "mov,mp4,m4a,3gp,3g2,mj2",
          size_bytes: 14.2 * 1024 ** 3,
          duration: 600,
          video: {
            stream_index: 0,
            codec: web ? "h264" : "prores",
            profile: web ? "High" : "HQ",
            width: 1920,
            height: 1080,
            frame_rate: { num: 25, den: 1 },
            display_aspect_ratio: "16:9",
            pix_fmt: web ? "yuv420p" : "yuv422p10le",
            field_order: "progressive",
            color_primaries: "bt709",
            color_transfer: "bt709",
            color_space: "bt709",
            bit_rate: web ? 6100000 : 184000000,
          },
          audio: [
            web
              ? { stream_index: 1, audio_index: 0, codec: "aac", sample_rate: 48000, channels: 2, layout: "stereo", bits_per_sample: null, bit_rate: 320000, duration: 600 }
              : { stream_index: 1, audio_index: 0, codec: "pcm_s24le", sample_rate: 48000, channels: 2, layout: "stereo", bits_per_sample: 24, bit_rate: 2304000, duration: 600 },
          ],
          subtitles: [],
        },
        audio: {
          start: 0,
          duration: 600,
          loudness: {
            integrated_lufs: verdict === "fail" ? -16.8 : -23.2,
            range_lu: 9.4,
            true_peak_dbtp: verdict === "fail" ? 0.4 : -1.6,
            true_peak_per_channel_dbtp: [0.4, -1.2],
            sample_peak_dbfs: -0.1,
            short_term: shortTerm,
          },
          channels: { stereo: { kind: "stereo", correlation: 0.42, balance_db: verdict === "fail" ? 94 : 1.2 } },
        },
        picture: { black: [], frozen: [] },
        findings: list,
        verdict,
      },
      fixes: offered(list, output),
      fix_output: fixOutput(output),
      guides: GUIDES,
    };
  }

  const GUIDES = {
    loudness: {
      resolve: ["Easiest: click Fix here. It adjusts the whole mix to the target and leaves the picture untouched.", "By hand: Project Settings > Fairlight, set Target Loudness Level to the target we show, then play the film on the Fairlight page and watch the Loudness meter's Integrated value."],
      other: ["Click Fix here, or use your app's loudness meter to bring the whole film to the target we show."],
    },
    clipping: {
      resolve: ["Jump to each timecode listed. On the Edit page, red tops on the clip waveform mean the sound was already broken in the recording.", "Turn those clips down (Inspector > Audio > Volume) so the mix stops hitting the ceiling."],
      other: ["Lower the volume of the clips at the timecodes listed until they stop hitting the top of the meter."],
    },
    "one-sided": {
      resolve: ["Usually a mic recorded on one channel of a stereo clip, or a clip panned to one side.", "Edit page: find each timecode, right-click the clip > Clip Attributes > Audio, set Format to Mono and pick the channel with the voice. It then plays in both speakers.", "When the quiet side is only room tone, Fix here can play those stretches in the middle instead."],
      other: ["Find each timecode and check the clip there: use only the channel with the voice (mono) or pan it to the centre.", "When the quiet side is only room tone, Fix here can play those stretches in the middle instead."],
    },
    bitrate: {
      resolve: ["Deliver page > Video: with H.264 or H.265, change Quality from Automatic to Restrict to and enter at least 20000 Kb/s for 1080p, or 50000 Kb/s for 4K."],
      other: ["Export again at a higher bitrate: at least 20 Mbps for 1080p H.264, or use ProRes."],
    },
    "true-peak": {
      resolve: ["Fairlight page > Mixer: on the main bus (Bus 1), click an Effects slot > Fairlight FX > Limiter.", "Or click Fix here: it applies a true-peak limiter without touching the picture."],
      other: ["Put a true-peak limiter on the main mix at the limit we show, or click Fix here."],
    },
    "video-codec": {
      resolve: ["Export in the codec the card asks for. A festival master usually wants ProRes 422 HQ, an online screener H.264.", "For ProRes: go to the Deliver page, pick Custom Export, then set Format to QuickTime and Codec to Apple ProRes 422 HQ."],
      other: ["Export in the codec the card asks for: QuickTime (.mov) with Apple ProRes 422 HQ for a festival master, or MP4 with H.264 for an online screener."],
    },
    "audio-codec": {
      resolve: ["Deliver page > Audio tab: set Codec to Linear PCM, Bit Depth to 24 and Sample Rate to 48000."],
      other: ["Export audio as uncompressed PCM (also called Linear PCM or WAV-style), 24 bit, 48 kHz."],
    },
    "silent-channel": {
      resolve: ["If one side is silent for the whole film, it's usually a mono recording that only landed on that side.", "Edit page: select those clips, right-click > Clip Attributes > Audio, set Format to Mono and pick the channel that has sound. Or click Fix here to copy the working side into the silent one."],
      other: ["If one side is silent for the whole film, copy the channel with sound into the silent one (often called fill left/right or mono), or click Fix here."],
    },
    dropouts: {
      resolve: ["Jump to each timecode listed and listen. A short silent hole usually means a gap between two audio clips or a missing piece of a clip.", "On the Edit page, extend the clip across the gap, crossfade over it, or lay room tone under it."],
      other: ["Jump to each timecode listed and listen. Fill the hole with the missing audio or room tone."],
    },
  };

  // what the probe alone can say, as the real first look does
  const PROBE_CHECKS = ["video-codec", "frame-rate", "resolution", "interlaced", "audio-codec", "sample-rate", "channel-layout", "multiple-audio-streams", "bitrate", "fast-start", "subtitles"];

  function emit(p) {
    for (const fn of listeners) fn(p);
  }

  function claim(attempt) {
    const id = Number(attempt) || 0;
    if (live !== null && live !== id) cancelled.add(live);
    live = id;
    return id;
  }

  function fakeWork(stages, attempt) {
    const mine = claim(attempt);
    return new Promise((resolve, reject) => {
      if (cancelled.has(mine)) {
        reject(new Error("cancelled"));
        return;
      }
      let i = 0;
      let f = 0;
      const timer = setInterval(() => {
        if (cancelled.has(mine)) {
          clearInterval(timer);
          reject(new Error("cancelled"));
          return;
        }
        f += 0.08;
        if (f >= 1) {
          f = 0;
          i += 1;
        }
        if (i >= stages.length) {
          clearInterval(timer);
          resolve();
          return;
        }
        const tick = window.PREFLIGHT_DEV_TICK || 120;
        const ticksLeft = (stages.length - i - f) / 0.08;
        emit({ stage: stages[i], fraction: (i + f) / stages.length, eta: (ticksLeft * tick) / 1000 });
      }, window.PREFLIGHT_DEV_TICK || 120);
    });
  }

  const tinyFrame =
    "data:image/svg+xml;utf8," +
    encodeURIComponent("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 9'><rect width='16' height='9' fill='#334'/><circle cx='11' cy='3' r='1.4' fill='#dca'/><rect y='6' width='16' height='3' fill='#223'/></svg>");

  window.PreflightDev = {
    api: {
      presets: async () => presets,
      check: async (path, preset, output, gpu, attempt) => {
        const mine = claim(attempt);
        setTimeout(() => {
          if (cancelled.has(mine)) return;
          const look = sample(wanted, preset).report.findings.filter((f) => PROBE_CHECKS.includes(f.check));
          for (const fn of lookers) fn(look);
        }, 300);
        await fakeWork(["probe", "audio", "picture", "rules"], mine);
        return sample(wanted, preset, output);
      },
      fix: async (path, preset, ids, output, gpu, attempt) => {
        await fakeWork(["measure", "fix", "recheck"], attempt);
        const o = sample("pass", preset, output);
        const dir = output && output.folder ? output.folder : path.replace(/[\\/][^\\/]*$/, "");
        o.report.file.path = `${dir}/${fixOutput(output)}`;
        return { output: o.report.file.path, outcome: o };
      },
      replan: async (preset, output) => sample(wanted, preset, output),
      sizeCheck: async (preset, ids, output) => ({
        bytes: ids.includes("prores") || (output && String(output.video).startsWith("prores")) ? 14.8e9 : 1.2e9,
        free: params.get("full") ? 4e9 : 120e9,
        sound: ids.some((id) => ["loudness", "true-peak", "downmix"].includes(id)) ? { codec: "pcm_s24le", bit_rate: null } : null,
      }),
      // ?loss=visible shows a lossy copy, ?gpu=off one made on the processor
      estimate: async (preset, ids, output, gpu) => {
        await new Promise((r) => setTimeout(r, 1500));
        const loss = params.get("loss") || "none";
        const worst = { none: 96.4, slight: 90.2, visible: 81.5, clear: 64 }[loss];
        const prores = ids.includes("prores") || String(output && output.video).startsWith("prores");
        const format = ids.includes("prores") ? "prores-hq" : output && output.video !== "auto" ? output.video : "h264";
        const card = !prores && gpu && params.get("gpu") !== "off";
        return {
          bytes: prores ? 14.2e9 : 1.9e9,
          seconds: card ? 6 * 60 : 41 * 60,
          format,
          picture: {
            picture_bytes: prores ? 14.1e9 : 1.8e9,
            encode_seconds: card ? 5 * 60 : 40 * 60,
            score: { metric: "vmaf", worst, mean: worst + 1.5 },
            loss,
            hardware: card ? { kind: "nvenc", device: null, notch: 0 } : null,
            processor: card ? [1.4e9, 40 * 60] : null,
          },
        };
      },
      stopEstimating: async () => {},
      convertPath: async (output) => {
        const label = { hevc: "H.265", h264: "H.264", "prores-hq": "ProRes HQ", prores: "ProRes 422", "prores-lt": "ProRes LT", "dnxhr-hq": "DNxHR HQ" }[output.video] || "copy";
        const mp4 = ["h264", "hevc"].includes(output.video) && output.file_type !== "mov";
        return `${output.folder || "/home/you/Films"}/Night Ferry - final v3 - ${label}.${mp4 ? "mp4" : "mov"}`;
      },
      pickFolder: async () => "/home/you/Films/Fixed copies",
      cancel: async (attempt) => { cancelled.add(Number(attempt) || 0); },
      frame: async () => tinyFrame,
      snippet: async () => "",
      reveal: async () => {},
      openedFile: async () => params.get("open"),
      saveReport: async () => "/home/you/Films/Night Ferry - preflight report.html",
      onProgress: (fn) => listeners.push(fn),
      onFirstLook: (fn) => lookers.push(fn),
      onOpened: () => {},
      pickFile: async () => "/home/you/Films/Night Ferry - final v3.mov",
      onDrop: () => {},
    },
  };
})();
