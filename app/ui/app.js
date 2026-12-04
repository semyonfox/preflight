// the whole app is three screens: start, checking, result. the rust side
// does the work; this file only shows it. outside the app (opened straight
// in a browser) dev.js stands in for the backend with sample data

"use strict";

const EDITORS = [
  { id: "resolve", name: "DaVinci Resolve" },
  { id: "premiere", name: "Premiere Pro" },
  { id: "finalcut", name: "Final Cut Pro" },
  { id: "capcut", name: "CapCut" },
  { id: "other", name: "Something else" },
];

const STAGES = {
  probe: "Opening the file…",
  audio: "Listening to the sound…",
  picture: "Watching and listening…",
  rules: "Writing it up…",
  measure: "Measuring the mix…",
  trial: "Trying the graphics card on a few seconds…",
  fix: "Making the fixed copy…",
  recheck: "Checking the fixed copy…",
};

const VERDICT_COPY = {
  pass: {
    stamp: "Ready<br>to send",
    line: "Good to go.",
    sub: "Nothing here would get your film bounced. Anything listed below is just for your information.",
  },
  warn: {
    stamp: "Have a<br>look",
    line: "Probably fine, but have a look.",
    sub: "Nothing is clearly broken, but a few things could cause trouble at a screening. Each one says why.",
  },
  fail: {
    stamp: "Not yet",
    line: "Needs fixing before you send it.",
    // replaced in renderResult by what the fixes can actually do
    sub: "A festival or lab would likely send this back.",
  },
};

const GROUPS = [
  { severity: "fail", title: "Must fix", note: "a festival would bounce these" },
  { severity: "warn", title: "Worth a look", note: "could cause trouble" },
  { severity: "info", title: "For your information", note: "no action needed" },
];

const VIDEO_EXTENSIONS = ["mov", "mp4", "m4v", "mxf", "mkv", "avi", "webm"];

const api = window.__TAURI__ ? tauriApi() : window.PreflightDev.api;

// how fixed copies are written; field names match fix::Output in the core
const OUTPUT_DEFAULT = { video: "auto", quality: "high", sound: "auto", file_type: "auto", folder: null };

function loadOutput() {
  try {
    const saved = JSON.parse(localStorage.getItem("preflight.output") || "{}");
    return { ...OUTPUT_DEFAULT, ...saved };
  } catch {
    return { ...OUTPUT_DEFAULT };
  }
}

const state = {
  presets: [],
  preset: localStorage.getItem("preflight.preset") || "festival-master",
  editor: localStorage.getItem("preflight.editor") || "resolve",
  path: null,
  outcome: null,
  fixedFrom: null,
  // the copy on screen was made by "Make a copy as", not a fix
  converted: false,
  // what's being written: "fix" or "copy", for the progress line
  making: null,
  output: loadOutput(),
  gpu: localStorage.getItem("preflight.gpu") !== "off",
  // the shell outlives a webview reload, so the sequence does too
  attempt: Number(sessionStorage.getItem("preflight.attempt")) || 0,
};

const $ = (sel) => document.querySelector(sel);

function tauriApi() {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  return {
    presets: () => invoke("presets"),
    check: (path, preset, output, gpu, attempt) => invoke("check", { path, preset, output, gpu, attempt }),
    replan: (preset, output) => invoke("replan", { preset, output }),
    fix: (path, preset, fixes, output, gpu, attempt) => invoke("fix", { path, preset, fixes, output, gpu, attempt }),
    cancel: (attempt) => invoke("cancel", { attempt }),
    frame: (path, seconds) => invoke("frame", { path, seconds }),
    snippet: (path, seconds) => invoke("snippet", { path, seconds }),
    reveal: (path) => invoke("reveal", { path }),
    saveReport: () => invoke("save_report"),
    sizeCheck: (preset, fixes, output) => invoke("size_check", { preset, fixes, output }),
    estimate: (preset, fixes, output, gpu) => invoke("estimate", { preset, fixes, output, gpu }),
    convertPath: (output) => invoke("convert_path", { output }),
    stopEstimating: () => invoke("stop_estimating"),
    openedFile: () => invoke("opened_file"),
    onProgress: (fn) => listen("progress", (e) => fn(e.payload)),
    onFirstLook: (fn) => listen("first-look", (e) => fn(e.payload)),
    // macOS hands "open with" films over while the app is running
    onOpened: (fn) => listen("opened", (e) => fn(e.payload)),
    pickFile: () =>
      window.__TAURI__.dialog.open({
        multiple: false,
        directory: false,
        // gtk's patterns are case-sensitive, and cameras write .MOV
        filters: [{ name: "Video", extensions: VIDEO_EXTENSIONS.flatMap((e) => [e, e.toUpperCase()]) }],
      }),
    pickFolder: () => window.__TAURI__.dialog.open({ multiple: false, directory: true }),
    onDrop: (handlers) =>
      window.__TAURI__.webview.getCurrentWebview().onDragDropEvent((e) => {
        const p = e.payload;
        if (p.type === "enter" || p.type === "over") handlers.over();
        else if (p.type === "leave") handlers.leave();
        else if (p.type === "drop") handlers.drop(p.paths || []);
      }),
  };
}

// screens

// `focus` is what keyboard and screen-reader users land on, so they hear
// where they are instead of starting again from the top
function show(id, focus) {
  for (const s of document.querySelectorAll(".screen")) s.toggleAttribute("data-active", s.id === id);
  window.scrollTo(0, 0);
  if (focus) $(focus).focus({ preventScroll: true });
}

function baseName(path) {
  return String(path).split(/[\\/]/).pop();
}

// start screen

function renderPresets() {
  const box = $("#presets");
  box.replaceChildren();
  if (!state.presets.some((p) => p.id === state.preset) && state.presets.length) {
    state.preset = state.presets[0].id;
  }
  for (const p of state.presets) {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "choice";
    b.setAttribute("role", "radio");
    b.setAttribute("aria-checked", String(p.id === state.preset));
    const name = document.createElement("span");
    name.className = "choice-name";
    name.textContent = p.name;
    const note = document.createElement("span");
    note.className = "choice-note";
    note.textContent = p.summary || "";
    b.append(name, note);
    b.addEventListener("click", () => {
      state.preset = p.id;
      localStorage.setItem("preflight.preset", p.id);
      renderPresets();
    });
    box.append(b);
  }
}

function renderEditors() {
  const box = $("#editors");
  box.replaceChildren();
  for (const e of EDITORS) {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "chip-choice";
    b.setAttribute("role", "radio");
    b.setAttribute("aria-checked", String(e.id === state.editor));
    b.textContent = e.name;
    b.addEventListener("click", () => {
      state.editor = e.id;
      localStorage.setItem("preflight.editor", e.id);
      renderEditors();
      if (state.outcome) renderFindings();
    });
    box.append(b);
  }
}

// an error from friendlyError: the plain sentence, and the raw text tucked
// away for whoever helps
function errorNodes(e) {
  const p = document.createElement("p");
  p.textContent = e.text;
  const nodes = [p];
  if (e.detail && e.detail !== e.text) {
    const d = document.createElement("details");
    d.className = "error-detail";
    const summary = document.createElement("summary");
    summary.textContent = "Details for whoever helps you";
    const pre = document.createElement("pre");
    pre.textContent = e.detail;
    d.append(summary, pre);
    nodes.push(d);
  }
  return nodes;
}

function showStartError(e) {
  const el = $("#start-error");
  el.replaceChildren(...(e ? errorNodes(e) : []));
  el.hidden = !e;
}

// checking screen: an academy leader that is the progress. it counts 10
// down to 1, one number per tenth of the work, and the sweep fills once per
// number, so it reads the same as the bar
function drawLeader(f) {
  const tenths = f * 10;
  const done = Math.min(9, Math.floor(tenths));
  const num = String(10 - done);
  if ($("#leader-num").textContent !== num) $("#leader-num").textContent = num;
  $("#sweep").setAttribute("d", pie(100, 100, 140, tenths - done));
}

function pie(cx, cy, r, frac) {
  if (frac <= 0) return "";
  const a = frac * Math.PI * 2 - Math.PI / 2;
  const x = cx + r * Math.cos(a);
  const y = cy + r * Math.sin(a);
  const large = frac > 0.5 ? 1 : 0;
  return `M${cx},${cy} L${cx},${cy - r} A${r},${r} 0 ${large} 1 ${x.toFixed(2)},${y.toFixed(2)} Z`;
}

// the rust side times each pass and sends its time left. here that's only
// smoothed into a steady countdown, and the bar keeps moving with the clock
// between updates. it never goes backwards
const ETA_EASE = 3; // seconds for a new estimate to take over from the old
const ETA_SETTLE = 1.5; // the first estimates are rough; take them as they come
// seconds for what's shown to catch up with a new figure, so reports and
// revised estimates glide in instead of jumping
const SHOW_EASE = 0.6;

const progress = {
  began: 0,
  shown: 0,
  fraction: 0,
  deadline: null,
  firstHeard: 0,
  lastHeard: 0,
  drawn: 0,
  raf: 0,
  set(p) {
    // a live region re-reads whatever is written to it
    const stage = (state.making === "copy" && p.stage === "fix" ? "Making the copy…" : STAGES[p.stage]) || p.message || "Working…";
    if ($("#checking-stage").textContent !== stage) $("#checking-stage").textContent = stage;
    const now = performance.now();
    if (typeof p.eta === "number" && Number.isFinite(p.eta)) {
      const target = now + Math.max(0, p.eta) * 1000;
      const left = this.deadline === null ? 0 : this.deadline - now;
      if (this.deadline === null) this.firstHeard = now;
      if (this.deadline === null || now - this.firstHeard < ETA_SETTLE * 1000 || Math.abs(target - this.deadline) > 0.5 * Math.max(left, 5000)) {
        // first word, still settling, or way off: take it as it is
        this.deadline = target;
      } else {
        const k = 1 - Math.exp(-(now - this.lastHeard) / 1000 / ETA_EASE);
        this.deadline += (target - this.deadline) * k;
      }
      this.lastHeard = now;
    }
    this.fraction = Math.max(this.fraction, p.fraction || 0);
  },
  // the share done at `now`: what the work reported, or the clock against
  // the estimate when that's further along, held under 100% until the
  // result is in
  target(now) {
    let f = this.fraction;
    if (this.deadline !== null && this.deadline > this.began) {
      f = Math.max(f, (now - this.began) / (this.deadline - this.began));
    }
    return Math.min(0.99, f);
  },
  // one frame: what's shown eases towards the target and never goes back.
  // the bar, the percentage and the leader all draw from it
  frame(now) {
    const dt = Math.max(0, now - this.drawn) / 1000;
    this.drawn = now;
    const gap = this.target(now) - this.shown;
    if (gap > 0) this.shown += gap * (1 - Math.exp(-dt / SHOW_EASE));
    const f = this.shown;
    const pct = Math.floor(f * 100);
    $("#bar-fill").style.width = (f * 100).toFixed(2) + "%";
    $("#bar").setAttribute("aria-valuenow", String(pct));
    const eta = this.deadline === null ? `${pct}%` : `${pct}% · ${timeLeft((this.deadline - now) / 1000)}`;
    if ($("#checking-eta").textContent !== eta) {
      $("#checking-eta").textContent = eta;
      $("#bar").setAttribute("aria-valuetext", eta);
    }
    drawLeader(f);
    this.raf = requestAnimationFrame((t) => this.frame(t));
  },
  reset(file) {
    this.stop();
    firstLook.clear();
    this.began = performance.now();
    this.shown = 0;
    this.fraction = 0;
    this.deadline = null;
    $("#checking-file").textContent = file;
    $("#checking-note").hidden = true;
    this.set({ stage: "probe", fraction: 0 });
    this.drawn = this.began;
    this.raf = requestAnimationFrame((t) => this.frame(t));
  },
  stop() {
    cancelAnimationFrame(this.raf);
  },
};

// what the probe alone could tell, shown while the long read goes on
const firstLook = {
  show(findings) {
    const worth = findings.filter((f) => f.severity !== "info").slice(0, 6);
    const list = $("#first-look-list");
    list.replaceChildren();
    for (const f of worth) {
      const li = document.createElement("li");
      li.dataset.severity = f.severity;
      li.textContent = f.title;
      list.append(li);
    }
    $("#first-look").hidden = worth.length === 0;
  },
  clear() {
    $("#first-look-list").replaceChildren();
    $("#first-look").hidden = true;
  },
};

function timeLeft(s) {
  if (s < 5) return "Almost done";
  if (s < 55) return `About ${Math.ceil(s / 5) * 5} seconds left`;
  if (s < 90) return "About a minute left";
  if (s < 600) {
    const halves = Math.round(s / 30);
    const whole = Math.floor(halves / 2);
    return `About ${whole}${halves % 2 ? "½" : ""} minutes left`;
  }
  if (s < 3600) return `About ${Math.round(s / 60)} minutes left`;
  const m = Math.round(s / 300) * 5;
  const h = Math.floor(m / 60);
  const rest = m % 60;
  return `About ${h} hour${h > 1 ? "s" : ""}${rest ? ` ${rest} minutes` : ""} left`;
}

function note(text) {
  const el = $("#checking-note");
  el.textContent = text;
  el.hidden = !text;
}

function nextAttempt() {
  state.attempt += 1;
  sessionStorage.setItem("preflight.attempt", String(state.attempt));
  return state.attempt;
}

async function runCheck(path, dropped = 1) {
  const mine = nextAttempt();
  state.path = path;
  state.fixedFrom = null;
  state.converted = false;
  state.making = null;
  showStartError(null);
  progress.reset(baseName(path));
  if (dropped > 1) note(`Checking the first of the ${dropped} films you dropped.`);
  show("screen-checking", "#checking-stage");
  const asked = JSON.stringify(state.output);
  try {
    const outcome = await api.check(path, state.preset, state.output, state.gpu, mine);
    if (mine !== state.attempt) return;
    state.outcome = outcome;
    await replanIfChanged(asked);
    if (mine !== state.attempt) return;
    renderResult();
    show("screen-result", "#verdict-line");
  } catch (err) {
    if (mine !== state.attempt) return;
    show("screen-start");
    if (!isCancel(err)) {
      showStartError(friendlyError(err, "check"));
      $("#start-error").focus({ preventScroll: true });
    }
  } finally {
    if (mine === state.attempt) progress.stop();
  }
}

// Settings can change while a check or fix runs; the plan that came back
// was made with the old ones
async function replanIfChanged(asked) {
  if (JSON.stringify(state.output) === asked || !state.outcome) return;
  try {
    const o = await api.replan(state.preset, state.output);
    state.outcome.fixes = o.fixes;
    state.outcome.fix_output = o.fix_output;
  } catch {
    // the old plan still shows; the fix sheet asks again when it opens
  }
}

// Error::Cancelled is exactly "cancelled"; a path can contain the word too
function isCancel(err) {
  return String(err && err.message ? err.message : err).trim().toLowerCase() === "cancelled";
}

// what went wrong, in words that say what to do next. `context` is what
// was going on: "check" only reads the film, "fix" writes the copy where
// Settings says, "report" writes next to the film or in Documents
function friendlyError(err, context = "check") {
  const raw = String(err && err.message ? err.message : err).trim();
  const plain = (text) => ({ text, detail: raw });
  const where = state.output.folder ? `your fixed-copies folder (${state.output.folder})` : "the folder the film is in";
  if (/not found|ToolNotFound/i.test(raw) && /ffmpeg|ffprobe/i.test(raw)) {
    return plain("Preflight couldn't find its video engine (ffmpeg). Reinstall the app, or install ffmpeg and try again.");
  }
  if (/still picture, not a film/i.test(raw)) {
    return plain("That looks like a still picture, not a film. Drop the video file you exported instead.");
  }
  if (/stopped unexpectedly/i.test(raw)) {
    return plain("Something inside Preflight went wrong. Try again, and if it happens again, send the details below to whoever looks after the app.");
  }
  if (/can't hold files this big|File too large|EFBIG|os error 27/i.test(raw)) {
    return plain("The drive the copy goes to can't hold a file this big. It's probably formatted FAT32, which stops at 4 GB. Choose a fixed-copies folder on another drive in Settings.");
  }
  if (/No space left|ENOSPC|disk full|filled up|os error 28/i.test(raw)) {
    return plain(
      context === "check"
        ? "Your disk is full. Free up some space and try again."
        : `The drive filled up. The copy goes in ${where}. Free some space there, or choose a folder on another drive in Settings.`,
    );
  }
  if (/isn't there any more/i.test(raw)) {
    return plain("The folder for fixed copies isn't there any more. Choose another one in Settings.");
  }
  if (/Permission denied|EACCES|read-only|os error 13|os error 30/i.test(raw)) {
    if (context === "check") return plain("Preflight can't open that file. Copy it to a folder on this computer, like Documents, and try again.");
    if (context === "report") return plain("Preflight can't save the report next to the film or in Documents. Check you can save files in those folders.");
    return plain(`Preflight can't write to ${where}. Choose a folder you can save in, in Settings.`);
  }
  if (/No such file|os error 2\b|ENOENT/i.test(raw)) {
    return plain(
      context === "check"
        ? "That file isn't there any more. It may have been moved or renamed."
        : "The film went missing partway. If it's on a network or USB drive, copy it to this computer and try again.",
    );
  }
  if (/Invalid data|could not find codec|moov atom/i.test(raw)) {
    return plain("That file couldn't be read as a video. It may be unfinished, damaged, or not a video file. Try exporting it again.");
  }
  const prefix = "couldn't make the fixed copy: ";
  if (context === "fix" && raw.startsWith(prefix)) {
    const why = raw.slice(prefix.length);
    return plain(`The fix didn't work: ${why.charAt(0).toUpperCase()}${why.slice(1)}${/[.!?]$/.test(why) ? "" : "."}`);
  }
  const doing = { check: "checking that file", fix: "making the fixed copy", report: "saving the report" }[context];
  return plain(
    `Something went wrong while ${doing || "working"}. If the film is on a network or USB drive, copy it to this computer and try again.`,
  );
}

// result screen

function renderResult() {
  const o = state.outcome;
  const r = o.report;
  const copy = VERDICT_COPY[r.verdict];
  const stamp = $("#stamp");
  stamp.dataset.verdict = r.verdict;
  stamp.innerHTML = copy.stamp;
  // restart the stamp animation on every new result
  stamp.style.animation = "none";
  void stamp.offsetWidth;
  stamp.style.animation = "";
  $("#verdict-file").textContent = baseName(r.file.path);
  const sw = $("#verdict-preset");
  sw.replaceChildren();
  for (const p of state.presets) {
    const opt = document.createElement("option");
    opt.value = p.id;
    opt.textContent = p.name;
    opt.selected = p.id === r.preset.id;
    sw.append(opt);
  }
  if (!state.presets.some((p) => p.id === r.preset.id)) {
    // a preset loaded from a file isn't in the bundled list
    const opt = document.createElement("option");
    opt.value = r.preset.id;
    opt.textContent = r.preset.name;
    opt.selected = true;
    sw.append(opt);
  }
  const ed = $("#verdict-editor");
  ed.replaceChildren();
  for (const e of EDITORS) {
    const opt = document.createElement("option");
    opt.value = e.id;
    opt.textContent = e.name;
    opt.selected = e.id === state.editor;
    ed.append(opt);
  }
  const fixable = fixableFindings();
  $("#verdict-line").textContent = copy.line;
  let sub = copy.sub;
  if (r.verdict === "fail") {
    const failing = r.findings.filter((f) => f.severity === "fail");
    const covered = failing.filter((f) => fixable.has(f)).length;
    sub +=
      covered === failing.length
        ? " Fix it for me can sort these out."
        : covered
          ? " Fix it for me can sort some of it, and each card says how to fix the rest in your editor."
          : " These need a change in your edit, and each card says how.";
  }
  $("#verdict-sub").textContent = sub;

  const fixBtn = $("#fix-open");
  fixBtn.hidden = o.fixes.length === 0;
  fixBtn.textContent = r.verdict === "pass" ? "Tidy it up for me" : "Fix it for me";

  const banner = $("#fixed-banner");
  if (state.fixedFrom) {
    banner.hidden = false;
    banner.dataset.kind = r.verdict === "fail" ? "warn" : "ok";
    banner.replaceChildren();
    const p1 = document.createElement("p");
    p1.textContent = state.converted
      ? r.verdict === "pass"
        ? "Copy saved and checked. It's ready to send."
        : "Copy saved and checked. What's below is about the copy."
      : r.verdict === "pass"
        ? "Fixed copy saved and checked again. It's ready to send."
        : o.fixes.length
          ? "Fixed copy saved and checked again. The cards marked \u201cFix can do this\u201d were left for you to choose. The rest need a change in your editor."
          : "Fixed copy saved and checked again. What's left below needs a change in your editor.";
    const p2 = document.createElement("p");
    p2.className = "mono";
    p2.textContent = r.file.path;
    const open = document.createElement("button");
    open.className = "btn ghost";
    open.type = "button";
    open.textContent = "Show in folder";
    open.addEventListener("click", () => api.reveal(r.file.path));
    banner.append(p1, p2, open);
  } else {
    banner.hidden = true;
  }

  renderFindings(fixable);
  renderSpec();
}

// the findings a fix takes care of. by finding, not by check: a dropout
// and a silent channel share a check, but only the second can be filled
function fixableFindings() {
  const { report, fixes } = state.outcome;
  const set = new Set();
  for (const f of fixes) for (const i of f.covers) if (report.findings[i]) set.add(report.findings[i]);
  return set;
}

function renderFindings(fixable = fixableFindings()) {
  const r = state.outcome.report;
  const box = $("#findings");
  box.replaceChildren();
  const fps = r.file.video ? r.file.video.frame_rate : null;
  const editor = EDITORS.find((e) => e.id === state.editor) || EDITORS[0];
  let delay = 0;

  if (!r.findings.some((f) => f.severity !== "info")) {
    const ok = document.createElement("p");
    ok.className = "all-clear";
    ok.textContent =
      "We checked the codec, frame rate, size, bitrate, colour and brightness levels, interlacing, loudness, peaks, every audio channel, gaps in the sound, and black or frozen picture. All fine.";
    box.append(ok);
  }

  for (const g of GROUPS) {
    const items = r.findings.filter((f) => f.severity === g.severity);
    if (!items.length) continue;
    const h = document.createElement("h2");
    h.className = "group-title";
    h.textContent = g.title + " ";
    const small = document.createElement("small");
    small.textContent = g.note;
    h.append(small);
    box.append(h);

    for (const f of items) {
      const node = $("#t-finding").content.firstElementChild.cloneNode(true);
      node.dataset.severity = f.severity;
      node.style.animationDelay = delay + "ms";
      delay += 50;
      node.querySelector(".finding-title").textContent = f.title;
      node.querySelector(".finding-detail").textContent = keepRanges(f.detail);
      node.querySelector(".finding-why").textContent = f.why;
      node.querySelector(".finding-fixable").hidden = !fixable.has(f);

      const times = node.querySelector(".finding-times");
      const tcButton = (range) => {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "tc";
        b.textContent = timecode(range.start, fps);
        b.title = "See and hear this moment";
        b.addEventListener("click", () => peek(range.start, fps));
        return b;
      };
      const shown = f.ranges.slice(0, 8);
      for (const range of shown) times.append(tcButton(range));
      if (f.ranges.length > shown.length) {
        const more = document.createElement("button");
        more.type = "button";
        more.className = "tc more";
        more.textContent = `+${f.ranges.length - shown.length} more`;
        more.addEventListener("click", () => {
          more.replaceWith(...f.ranges.slice(shown.length).map(tcButton));
        });
        times.append(more);
      }

      // info cards need no action, and some guides only fit the warning
      // (dual mono shares its check id with phase inversion)
      const steps = f.severity === "info" ? [] : guideSteps(f);
      const howto = node.querySelector(".howto");
      if (steps.length) {
        howto.querySelector("summary").textContent =
          editor.id === "other" ? "How to fix it" : `How to fix it in ${editor.name}`;
        const ol = howto.querySelector(".howto-steps");
        for (const s of steps) {
          const li = document.createElement("li");
          li.textContent = s;
          ol.append(li);
        }
        if (f.fix && editor.id === "other") {
          const li = document.createElement("li");
          li.textContent = f.fix;
          ol.append(li);
        }
      } else if (f.fix && f.severity !== "info") {
        howto.querySelector("summary").textContent = "How to fix it";
        const li = document.createElement("li");
        li.textContent = f.fix;
        howto.querySelector(".howto-steps").append(li);
      } else {
        howto.remove();
      }
      box.append(node);
    }
  }
}

// word joiners round the dash keep "00:01:00:00–00:01:12:00" on one line
function keepRanges(text) {
  return text.replace(/(\d\d:\d\d:\d\d[:;.]\d+)–(?=\d\d:)/g, "$1\u2060–\u2060");
}

function guideSteps(finding) {
  const g = state.outcome.guides[finding.check];
  if (!g) return [];
  return g[state.editor] || g.other || [];
}

// frame numbers a drop-frame clock skips each minute, as types::drop_frames
function dropFrames(fps) {
  if (!fps || fps.den !== 1001) return 0;
  return fps.num === 30000 ? 2 : fps.num === 60000 ? 4 : 0;
}

// same arithmetic as the rust timecode(): frames from the exact rate,
// display from the nominal one, drop-frame at 29.97 and 59.94, and
// milliseconds for a rate too far from a whole number for frames to count
// seconds right
function timecode(seconds, fps) {
  const t = Number.isFinite(seconds) ? Math.max(0, seconds) : 0;
  const pad = (n, w = 2) => String(n).padStart(w, "0");
  const exact = fps && fps.den > 0 && fps.num > 0 ? fps.num / fps.den : 0;
  if (exact >= 1 && Math.abs(Math.round(exact) / exact - 1) < 0.01) {
    const nominal = Math.round(exact);
    let frame = Math.round(t * exact);
    const drop = dropFrames(fps);
    if (drop) {
      const perTen = 600 * nominal - 9 * drop;
      const perMinute = 60 * nominal - drop;
      const rest = frame % perTen;
      frame += 9 * drop * Math.floor(frame / perTen);
      if (rest > drop) frame += drop * Math.floor((rest - drop) / perMinute);
    }
    const s = Math.floor(frame / nominal);
    return `${pad(Math.floor(s / 3600))}:${pad(Math.floor((s % 3600) / 60))}:${pad(s % 60)}${drop ? ";" : ":"}${pad(frame % nominal)}`;
  }
  const ms = Math.round(t * 1000);
  const s = Math.floor(ms / 1000);
  return `${pad(Math.floor(s / 3600))}:${pad(Math.floor((s % 3600) / 60))}:${pad(s % 60)}.${pad(ms % 1000, 3)}`;
}

// a reply only lands if it's for the moment on screen now
let peekSeq = 0;

async function peek(seconds, fps) {
  const ticket = ++peekSeq;
  const dlg = $("#peek");
  const current = () => ticket === peekSeq && dlg.open;
  const img = $("#peek-img");
  const audio = $("#peek-audio");
  img.alt = `The frame at ${timecode(seconds, fps)}`;
  img.removeAttribute("src");
  audio.removeAttribute("src");
  $("#peek-loading").textContent = "Grabbing the frame…";
  $("#peek-tc").textContent = timecode(seconds, fps);
  // matches preview::AUDIO_LEAD on the rust side
  $("#peek-note").textContent =
    seconds >= 2 ? "The sound starts two seconds before the moment we flagged." : "The sound starts at the beginning of the film.";
  dlg.showModal();
  const path = state.outcome.report.file.path;
  const hasVideo = !!state.outcome.report.file.video;
  const hasAudio = state.outcome.report.file.audio.length > 0;
  $("#peek-loading").textContent = hasVideo ? "Grabbing the frame…" : "This file has no picture";
  const jobs = [];
  if (hasVideo) {
    jobs.push(
      api.frame(path, seconds).then(
        (url) => { if (current()) img.src = url; },
        () => { if (current()) $("#peek-loading").textContent = "Couldn't grab that frame"; },
      ),
    );
  }
  audio.hidden = !hasAudio;
  if (hasAudio) {
    jobs.push(
      api.snippet(path, seconds).then(
        (url) => { if (current()) audio.src = url; },
        () => { if (current()) $("#peek-note").textContent = "Couldn't load the sound here."; },
      ),
    );
  }
  await Promise.all(jobs);
}

function renderSpec() {
  const r = state.outcome.report;
  const f = r.file;
  const v = f.video;
  const fps = v ? v.frame_rate : null;
  const rows = [
    ["File", baseName(f.path)],
    ["Length", timecode(f.duration, fps)],
    ["Size", fileSize(f.size_bytes)],
    ["Container", containerName(f)],
  ];
  if (v) {
    rows.push(
      ["Video", [codecName(v.codec), v.profile].filter(Boolean).join(" · ")],
      ["Picture size", `${v.width} × ${v.height}`],
      ["Frame rate", fpsText(v.frame_rate) + " fps"],
      ["Bitrate", v.bit_rate ? (v.bit_rate / 1e6).toFixed(1) + " Mb/s" : "not stated"],
      ["Colour", colourName(v)],
      ["Scan", v.field_order || "unknown"],
      ["Timecodes", dropFrames(v.frame_rate) ? "from 00:00:00;00, drop-frame" : "from 00:00:00:00"],
    );
    if (v.closed_captions) rows.push(["Captions", "inside the picture stream"]);
  } else {
    rows.push(["Video", "none"]);
  }
  f.audio.forEach((a, i) => {
    rows.push([
      f.audio.length > 1 ? `Audio ${i + 1}` : "Audio",
      `${codecName(a.codec)} · ${a.layout || a.channels + " channels"} · ${(a.sample_rate / 1000).toString()} kHz${a.bits_per_sample ? " · " + a.bits_per_sample + " bit" : ""}`,
    ]);
  });

  for (const t of f.subtitles || []) {
    rows.push(["Subtitles", `${t.codec}${t.language ? " · " + t.language : ""} · a separate track`]);
  }

  const box = $("#spec");
  box.replaceChildren();
  box.append(table(rows));

  const a = r.audio;
  if (a) {
    const l = a.loudness;
    const h = document.createElement("h4");
    h.textContent = "Sound";
    box.append(h);
    const lrows = [
      ["Loudness (whole film)", l.integrated_lufs == null ? "silent" : l.integrated_lufs.toFixed(1) + " LUFS"],
      ["Loudness range", l.range_lu == null ? "–" : l.range_lu.toFixed(1) + " LU"],
      ["Highest true peak", db(l.true_peak_dbtp, "dBTP")],
      ["Highest sample", db(l.sample_peak_dbfs, "dBFS")],
    ];
    if (a.channels.stereo) {
      const s = a.channels.stereo;
      lrows.push(["Left and right", `${stereoName(s.kind)}, ${leanName(s.balance_db)} (correlation ${s.correlation.toFixed(2)})`]);
    }
    box.append(table(lrows));
    if (l.short_term && l.short_term.length > 1) {
      // the points are on the file's clock, which a late sound start moves
      box.append(loudnessGraph(l.short_term, r.preset.target_lufs, (a.start || 0) + a.duration));
      const caption = document.createElement("p");
      caption.className = "loud-caption";
      caption.textContent = "LUFS, short-term. The dashed line is the target.";
      box.append(caption);
    }
  }
}

function table(rows) {
  const t = document.createElement("table");
  for (const [k, v] of rows) {
    const tr = document.createElement("tr");
    const th = document.createElement("th");
    th.textContent = k;
    const td = document.createElement("td");
    td.textContent = v;
    tr.append(th, td);
    t.append(tr);
  }
  return t;
}

function loudnessGraph(points, target, duration) {
  const W = 760, H = 180, top = 10, bottom = 10, left = 40;
  const lo = -40, hi = 0;
  const y = (lufs) => top + ((hi - Math.max(lo, Math.min(hi, lufs))) / (hi - lo)) * (H - top - bottom);
  const span = Math.max(duration || points[points.length - 1].t, 1);
  const x = (t) => left + (t / span) * (W - left - 4);
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", `0 0 ${W} ${H}`);
  svg.setAttribute("role", "img");
  svg.setAttribute("aria-label", "Loudness over time");
  for (const v of [-40, -30, -20, -10, 0]) {
    const g = document.createElementNS(ns, "line");
    g.setAttribute("x1", left); g.setAttribute("x2", W);
    g.setAttribute("y1", y(v)); g.setAttribute("y2", y(v));
    g.setAttribute("class", "loud-grid");
    const tx = document.createElementNS(ns, "text");
    tx.setAttribute("x", 0); tx.setAttribute("y", y(v) + 5);
    tx.setAttribute("class", "loud-label");
    tx.textContent = String(v);
    svg.append(g, tx);
  }
  if (target != null) {
    const t = document.createElementNS(ns, "line");
    t.setAttribute("x1", left); t.setAttribute("x2", W);
    t.setAttribute("y1", y(target)); t.setAttribute("y2", y(target));
    t.setAttribute("class", "loud-target");
    svg.append(t);
  }
  // gaps where short-term loudness is gated out (silence) break the line
  let d = "";
  let pen = false;
  for (const p of points) {
    if (p.lufs == null || !Number.isFinite(p.lufs)) { pen = false; continue; }
    d += (pen ? "L" : "M") + x(p.t).toFixed(1) + "," + y(p.lufs).toFixed(1);
    pen = true;
  }
  const path = document.createElementNS(ns, "path");
  path.setAttribute("d", d);
  path.setAttribute("class", "loud-line");
  svg.append(path);
  return svg;
}

function db(v, unit) {
  if (!Number.isFinite(v)) return "silent";
  // no "-0.0"
  const r = Math.abs(v) < 0.05 ? 0 : v;
  return `${r.toFixed(1)} ${unit}`;
}

// plain names first, the technical name in brackets for anyone who needs it
const CODECS = {
  prores: "Apple ProRes",
  dnxhd: "Avid DNxHD/DNxHR",
  h264: "H.264",
  hevc: "H.265 (HEVC)",
  av1: "AV1",
  vp9: "VP9",
  mpeg4: "MPEG-4",
  mpeg2video: "MPEG-2",
  aac: "AAC (compressed)",
  opus: "Opus (compressed)",
  mp3: "MP3 (compressed)",
  ac3: "Dolby Digital (AC-3)",
  eac3: "Dolby Digital Plus",
  flac: "FLAC (lossless)",
};

function codecName(codec) {
  if (CODECS[codec]) return `${CODECS[codec]} [${codec}]`;
  if (/^pcm_/.test(codec)) return `Uncompressed PCM [${codec}]`;
  return codec;
}

function containerName(f) {
  const ext = String(f.path).split(".").pop().toLowerCase();
  const fmt = f.container || "";
  if (/mov/.test(fmt) && ext === "mov") return "QuickTime (.mov)";
  if (/mp4/.test(fmt) && (ext === "mp4" || ext === "m4v")) return "MP4";
  if (/matroska|webm/.test(fmt)) return ext === "webm" ? "WebM" : "Matroska (.mkv)";
  if (/mxf/.test(fmt)) return "MXF";
  return fmt;
}

function colourName(v) {
  const tags = [v.color_primaries, v.color_transfer, v.color_space];
  if (tags.every((t) => t === "bt709")) return "Rec.709 (standard HD)";
  if (tags.every((t) => !t)) return "not labelled";
  return tags.map((t) => t || "not labelled").join(" / ") + (v.color_range === "pc" ? " · full range" : "");
}

function stereoName(kind) {
  return (
    {
      stereo: "normal stereo",
      "dual-mono": "the same on both sides",
      "phase-inverted": "one side upside down",
    }[kind] || kind
  );
}

// a dead side reads as the analyser's silence floor, 90-odd dB, which the
// silent channel card already explains
function leanName(db) {
  if (db == null || Math.abs(db) < 0.5) return "even";
  if (Math.abs(db) > 60) return db > 0 ? "right silent" : "left silent";
  return `${db > 0 ? "left" : "right"} ${Math.abs(db).toFixed(1)} dB louder`;
}

function fpsText(fr) {
  return String(Number((fr.num / fr.den).toFixed(3)));
}

function fileSize(bytes) {
  const gib = bytes / 1024 ** 3;
  return gib >= 1 ? gib.toFixed(2) + " GB" : (bytes / 1024 ** 2).toFixed(1) + " MB";
}

// fixing

function openFixSheet() {
  const o = state.outcome;
  const list = $("#fix-list");
  list.replaceChildren();
  for (const f of o.fixes) {
    const label = document.createElement("label");
    label.className = "fix-item";
    const box = document.createElement("input");
    box.type = "checkbox";
    box.value = f.id;
    box.checked = f.recommended;
    const name = document.createElement("span");
    name.className = "fix-name";
    name.textContent = f.title;
    const desc = document.createElement("span");
    desc.className = "fix-desc";
    desc.textContent = f.description;
    if (f.slow) {
      const slow = document.createElement("span");
      slow.className = "fix-slow";
      slow.textContent = " Re-encodes the picture, which takes longer.";
      desc.append(slow);
    }
    label.append(box, name, desc);
    list.append(label);
  }
  showWhere(o);
  const fixable = fixableFindings();
  const left = o.report.findings.filter((f) => f.severity !== "info" && !fixable.has(f));
  const unfixable = $("#fix-unfixable");
  unfixable.replaceChildren();
  unfixable.hidden = left.length === 0;
  if (left.length) {
    const lead = document.createElement("span");
    lead.textContent = left.length === 1 ? "Not covered here, so change it in your editor:" : "Not covered here, so change these in your editor:";
    const ul = document.createElement("ul");
    ul.className = "unfixable-list";
    for (const f of left.slice(0, 4)) {
      const li = document.createElement("li");
      li.textContent = f.title;
      ul.append(li);
    }
    if (left.length > 4) {
      const li = document.createElement("li");
      li.textContent = `and ${left.length - 4} more`;
      ul.append(li);
    }
    const tail = document.createElement("span");
    tail.textContent = "The how-to steps on each card explain how.";
    unfixable.append(lead, ul, tail);
  }
  sizeCheck();
  // a dialog keeps its last returnValue, and Escape doesn't reset it
  $("#fix-sheet").returnValue = "";
  $("#fix-sheet").showModal();
}

function showWhere(o) {
  $("#fix-where").textContent = state.output.folder
    ? "Your original file is never changed. We save a new copy in your fixed-copies folder and check it again."
    : "Your original file is never changed. We save a new copy next to it and check it again.";
  $("#fix-output").textContent = "Saved as: " + o.fix_output + (state.output.folder ? ` in ${state.output.folder}` : "");
}

function tickedFixes() {
  return [...document.querySelectorAll("#fix-list input:checked")].map((i) => i.value);
}

// "4.8 GB" or "650 MB", like the size in the fix descriptions
function aboutSize(bytes) {
  const gb = bytes / 1e9;
  if (gb >= 10) return `${gb.toFixed(0)} GB`;
  if (gb >= 1) return `${gb.toFixed(1)} GB`;
  return `${Math.max(1, Math.round(bytes / 1e6))} MB`;
}

// "about a minute", "about 25 minutes", "about 2 hours 10 minutes"
function aboutTime(seconds) {
  const minutes = Math.round(seconds / 60);
  if (minutes <= 1) return "about a minute";
  if (minutes < 60) return `about ${minutes} minutes`;
  const h = Math.floor(minutes / 60);
  const m = Math.round((minutes % 60) / 5) * 5;
  const hours = `${h} hour${h === 1 ? "" : "s"}`;
  return m && m < 60 ? `about ${hours} ${m} minutes` : `about ${hours}`;
}

const LOSS_WORDS = {
  none: "no visible difference",
  slight: "a slight difference you'd only see side by side",
  visible: "a difference you can see on a close look",
  clear: "a clear drop in quality",
};

// "VMAF 96 of 100" or "SSIM 0.985", on the hardest part sampled
function scoreText(score) {
  return score.metric === "vmaf" ? `VMAF ${Math.floor(score.worst)} of 100` : `SSIM ${score.worst.toFixed(3)}`;
}

function soundText(sound, hasSound) {
  if (!hasSound) return null;
  if (!sound) return "Sound: copied exactly as it is.";
  if (sound.codec === "aac") return `Sound: rewritten as AAC at ${Math.round(sound.bit_rate / 1000)} kb/s, a loss almost nobody can hear.`;
  return "Sound: rewritten uncompressed, so nothing is lost.";
}

// what a copy comes to: its size against the room where it goes, how long
// it takes, and what happens to picture and sound. the quick guess shows at
// once; a few seconds encoded replace it when the picture is re-encoded.
// `sheet` is "fix" or "convert", the prefix of that sheet's lines
let sizeSeq = 0;
async function copyLines(sheet, ids, output, reencodes) {
  const part = (name) => $(`#${sheet}-${name}`);
  const line = part("size");
  const text = part("size-text");
  const picture = part("picture");
  const pictureText = part("picture-text");
  const sound = part("sound");
  const change = part("settings");
  line.removeAttribute("data-tight");
  part("folder").hidden = true;
  const ticket = ++sizeSeq;
  const report = state.outcome.report;
  const showSize = (bytes, free, seconds) => {
    if (bytes == null) {
      line.hidden = true;
      return;
    }
    const tight = free != null && bytes > free;
    const time = seconds != null ? ` and takes ${aboutTime(seconds)} to make` : "";
    line.hidden = false;
    line.toggleAttribute("data-tight", tight);
    part("folder").hidden = !tight;
    text.textContent = tight
      ? `The copy will be about ${aboutSize(bytes)}${time}, but there's only ${aboutSize(free)} free where it goes. Free some space, or save it somewhere else.`
      : `The copy will be about ${aboutSize(bytes)}${time}.` + (free != null ? ` There's ${aboutSize(free)} free where it goes.` : "");
  };
  let free = null;
  try {
    const s = await api.sizeCheck(state.preset, ids, output);
    if (ticket !== sizeSeq) return;
    free = s.free;
    showSize(s.bytes, s.free, null);
    const said = soundText(s.sound, report.file.audio.length > 0);
    sound.hidden = !said;
    sound.textContent = said || "";
  } catch {
    if (ticket === sizeSeq) line.hidden = sound.hidden = true;
  }
  picture.hidden = false;
  // the format is only worth changing for a picture that's re-encoded
  if (change) change.hidden = !reencodes;
  if (!reencodes) {
    pictureText.textContent = "Picture: copied exactly as it is, so nothing is lost.";
    api.stopEstimating().catch(() => {});
    return;
  }
  pictureText.textContent = "Picture: re-encoded. Trying a few seconds to see how it comes out…";
  try {
    const e = await api.estimate(state.preset, ids, output, state.gpu);
    if (ticket !== sizeSeq || !e) return;
    showSize(e.bytes, free, e.seconds);
    const p = e.picture;
    const loss = p.loss;
    let said = `Picture: re-encoded as ${VIDEO_NAMES[e.format]}, with ${LOSS_WORDS[loss]} (${scoreText(p.score)} on the hardest part).`;
    if (p.hardware && p.processor) {
      const times = Math.round(p.processor[1] / Math.max(p.encode_seconds, 1));
      if (times >= 2) said += ` The graphics card does it about ${times} times faster than the processor.`;
    }
    // only H.264 and H.265 have a quality to turn up
    if ((loss === "visible" || loss === "clear") && ["h264", "hevc"].includes(e.format)) {
      said += output.quality === "best" ? " For a closer copy, choose ProRes." : " For a closer copy, choose Best quality or ProRes.";
    }
    pictureText.textContent = said;
  } catch (err) {
    if (ticket !== sizeSeq || isCancel(err)) return;
    pictureText.textContent = "Picture: re-encoded. Preflight couldn't try it out first, so the size is a rough guess.";
  }
}

// the fix sheet's lines for the ticked fixes
function sizeCheck() {
  const ids = tickedFixes();
  $("#fix-go").disabled = ids.length === 0;
  if (!ids.length) {
    ++sizeSeq;
    $("#fix-size").hidden = false;
    $("#fix-size").removeAttribute("data-tight");
    $("#fix-folder").hidden = true;
    $("#fix-size-text").textContent = "Tick at least one fix.";
    $("#fix-picture").hidden = $("#fix-sound").hidden = true;
    api.stopEstimating().catch(() => {});
    return;
  }
  const reencodes = state.outcome.fixes.some((f) => f.slow && ids.includes(f.id));
  copyLines("fix", ids, state.output, reencodes);
}

// a copy won't fit where it goes: save copies in another folder from now on
async function chooseFolder(sheet) {
  let folder;
  try {
    const picked = await api.pickFolder();
    folder = Array.isArray(picked) ? picked[0] : picked;
  } catch {
    // closing the picker isn't an error
  }
  if (!folder) return;
  state.output = { ...state.output, folder };
  localStorage.setItem("preflight.output", JSON.stringify(state.output));
  if (sheet === "convert") {
    convertSheet.refresh();
    return;
  }
  try {
    const o = await api.replan(state.preset, state.output);
    state.outcome.fixes = o.fixes;
    state.outcome.fix_output = o.fix_output;
  } catch (err) {
    alertBanner(friendlyError(err, "fix"));
  }
  showWhere(state.outcome);
  sizeCheck();
}

// "Make a copy as": the film in another format, whatever the findings.
// the format and quality picked here are remembered apart from Settings
const convertSheet = {
  choice: (() => {
    try {
      return { video: "hevc", quality: "high", ...JSON.parse(localStorage.getItem("preflight.convert") || "{}") };
    } catch {
      return { video: "hevc", quality: "high" };
    }
  })(),
  output() {
    return { ...state.output, video: this.choice.video, quality: this.choice.quality };
  },
  open() {
    $("#convert-video").value = this.choice.video;
    for (const r of document.querySelectorAll("#convert-sheet input[name=convert-quality]")) r.checked = r.value === this.choice.quality;
    this.refresh();
    $("#convert-sheet").returnValue = "";
    $("#convert-sheet").showModal();
  },
  async refresh() {
    const crf = ["h264", "hevc"].includes(this.choice.video);
    $("#convert-quality-field").disabled = !crf;
    const output = this.output();
    try {
      const path = await api.convertPath(output);
      $("#convert-output").textContent = "Saved as: " + baseName(path) + (state.output.folder ? ` in ${state.output.folder}` : "");
    } catch {
      $("#convert-output").textContent = "";
    }
    copyLines("convert", ["convert"], output, true);
  },
  read() {
    const q = document.querySelector("#convert-sheet input[name=convert-quality]:checked");
    this.choice = { video: $("#convert-video").value, quality: q ? q.value : "high" };
    localStorage.setItem("preflight.convert", JSON.stringify(this.choice));
    this.refresh();
  },
  wire() {
    $("#convert-open").addEventListener("click", () => this.open());
    $("#convert-video").addEventListener("change", () => this.read());
    for (const r of document.querySelectorAll("#convert-sheet input[name=convert-quality]")) r.addEventListener("change", () => this.read());
    $("#convert-folder").addEventListener("click", () => chooseFolder("convert"));
    $("#convert-sheet").addEventListener("close", () => {
      if ($("#convert-sheet").returnValue !== "go") {
        api.stopEstimating().catch(() => {});
        return;
      }
      runFix(["convert"], this.output());
    });
  },
};

// a fixed copy, or with `output` a converted one
async function runFix(ids, output = state.output) {
  const source = state.path;
  const mine = nextAttempt();
  state.making = output === state.output ? "fix" : "copy";
  progress.reset(baseName(source));
  progress.set({ stage: "fix", fraction: 0 });
  show("screen-checking", "#checking-stage");
  const asked = JSON.stringify(state.output);
  try {
    const res = await api.fix(source, state.preset, ids, output, state.gpu, mine);
    if (mine !== state.attempt) return;
    state.fixedFrom = source;
    state.converted = state.making === "copy";
    state.outcome = res.outcome;
    state.path = res.output;
    await replanIfChanged(asked);
    if (mine !== state.attempt) return;
    renderResult();
    show("screen-result", "#verdict-line");
  } catch (err) {
    if (mine !== state.attempt) return;
    show("screen-result", "#fixed-banner");
    if (isCancel(err)) alertBanner({ text: "Stopped. Nothing was saved and your original is untouched." }, "ok");
    else alertBanner(friendlyError(err, "fix"));
  } finally {
    if (mine === state.attempt) progress.stop();
  }
}

// `e` is a friendlyError result, or just { text }
function alertBanner(e, kind = "warn") {
  const banner = $("#fixed-banner");
  banner.hidden = false;
  banner.dataset.kind = kind;
  banner.replaceChildren(...errorNodes(e));
}


// settings

const VIDEO_NAMES = {
  auto: "whatever the destination prefers",
  "prores-hq": "ProRes 422 HQ",
  prores: "ProRes 422",
  "prores-lt": "ProRes 422 LT",
  "dnxhr-hq": "DNxHR HQ",
  h264: "H.264",
  hevc: "H.265 (HEVC)",
};

const VIDEO_HINTS = {
  auto: "ProRes 422 HQ for a festival master, H.264 for a screener link.",
  "prores-hq": "What labs ask for. About 1 GB a minute at 1080p.",
  prores: "Most festivals accept it. About two thirds the size of HQ.",
  "prores-lt": "Still edit-quality, under half the size of HQ. Check the festival takes LT.",
  "dnxhr-hq": "Avid's master format. Some festivals only list ProRes, so check first.",
  h264: "Small and plays anywhere. A master copy loses a little detail.",
  hevc: "About half the size of H.264 for the same quality, but older computers and some festival portals can't play it.",
};

const settings = {
  open() {
    const o = state.output;
    $("#set-video").value = o.video;
    $("#set-sound").value = o.sound;
    $("#set-file-type").value = o.file_type;
    for (const r of document.querySelectorAll("#settings input[name=quality]")) r.checked = r.value === o.quality;
    this.folder = o.folder;
    $("#set-gpu").checked = state.gpu;
    this.sync();
    // a dialog keeps its last returnValue, and Escape doesn't reset it
    $("#settings").returnValue = "";
    $("#settings").showModal();
  },
  // keeps the hints and the disabled bits in step with what's picked
  sync() {
    const video = $("#set-video").value;
    $("#set-video-hint").textContent = VIDEO_HINTS[video] || "";
    const crf = video === "h264" || video === "hevc" || video === "auto";
    $("#set-quality-field").disabled = !crf;
    const mp4Blocked = !["auto", "h264", "hevc"].includes(video) || $("#set-sound").value === "pcm";
    $("#set-file-hint").textContent =
      $("#set-file-type").value === "mp4" && mp4Blocked
        ? "MP4 can't hold ProRes, DNxHR or uncompressed sound, so those still come out as .mov."
        : $("#set-file-type").value === "auto"
          ? "MP4 for a web screener made from an MP4, .mov for everything else."
          : "";
    const folder = this.folder;
    $("#set-folder").textContent = folder || "none chosen";
    for (const r of document.querySelectorAll("#settings input[name=where]")) {
      r.checked = r.value === (folder ? "folder" : "beside");
    }
  },
  read() {
    const quality = document.querySelector("#settings input[name=quality]:checked");
    const where = document.querySelector("#settings input[name=where]:checked");
    return {
      video: $("#set-video").value,
      quality: quality ? quality.value : "high",
      sound: $("#set-sound").value,
      file_type: $("#set-file-type").value,
      folder: where && where.value === "folder" ? this.folder : null,
    };
  },
  async save() {
    state.output = this.read();
    localStorage.setItem("preflight.output", JSON.stringify(state.output));
    state.gpu = $("#set-gpu").checked;
    localStorage.setItem("preflight.gpu", state.gpu ? "auto" : "off");
    // the fix list and file name on screen depend on these
    if (state.outcome && $("#screen-result").hasAttribute("data-active")) {
      try {
        const o = await api.replan(state.preset, state.output);
        state.outcome.fixes = o.fixes;
        state.outcome.fix_output = o.fix_output;
        renderResult();
      } catch (err) {
        alertBanner(friendlyError(err, "fix"));
      }
    }
  },
  wire() {
    $("#settings-open").addEventListener("click", () => this.open());
    $("#fix-settings").addEventListener("click", () => {
      $("#fix-sheet").close("cancel");
      this.reopenFix = true;
      this.open();
    });
    for (const id of ["#set-video", "#set-sound", "#set-file-type"]) {
      $(id).addEventListener("change", () => this.sync());
    }
    for (const r of document.querySelectorAll("#settings input[name=where]")) {
      r.addEventListener("change", () => {
        if (r.value === "beside" && r.checked) this.folder = null;
        if (r.value === "folder" && r.checked && !this.folder) this.pick();
        this.sync();
      });
    }
    $("#set-folder-pick").addEventListener("click", () => this.pick());
    $("#settings-reset").addEventListener("click", () => {
      $("#set-video").value = "auto";
      $("#set-sound").value = "auto";
      $("#set-file-type").value = "auto";
      for (const r of document.querySelectorAll("#settings input[name=quality]")) r.checked = r.value === "high";
      $("#set-gpu").checked = true;
      this.folder = null;
      this.sync();
    });
    $("#settings").addEventListener("close", async () => {
      if ($("#settings").returnValue === "done") await this.save();
      if (this.reopenFix) {
        this.reopenFix = false;
        if (state.outcome) openFixSheet();
      }
    });
  },
  async pick() {
    try {
      const picked = await api.pickFolder();
      if (picked) this.folder = Array.isArray(picked) ? picked[0] : picked;
    } catch {
      // closing the picker isn't an error
    }
    this.sync();
  },
  folder: null,
  reopenFix: false,
};

// wiring

async function choose() {
  try {
    const picked = await api.pickFile();
    if (picked) runCheck(Array.isArray(picked) ? picked[0] : picked);
  } catch (err) {
    showStartError(friendlyError(err, "check"));
  }
}

function wire() {
  settings.wire();
  $("#drop").addEventListener("click", choose);
  $("#again").addEventListener("click", () => {
    state.outcome = null;
    show("screen-start");
  });
  $("#cancel").addEventListener("click", () => api.cancel(state.attempt));
  $("#verdict-preset").addEventListener("change", (e) => {
    state.preset = e.target.value;
    localStorage.setItem("preflight.preset", state.preset);
    renderPresets();
    if (state.path) runCheck(state.path);
  });
  $("#verdict-editor").addEventListener("change", (e) => {
    state.editor = e.target.value;
    localStorage.setItem("preflight.editor", state.editor);
    renderEditors();
    renderFindings();
  });
  $("#fix-open").addEventListener("click", openFixSheet);
  $("#fix-list").addEventListener("change", sizeCheck);
  $("#save-report").addEventListener("click", async () => {
    const btn = $("#save-report");
    btn.disabled = true;
    let said = "Report saved";
    try {
      const saved = await api.saveReport();
      const film = state.outcome && state.outcome.report.file.path;
      const dir = (p) => String(p).replace(/[\\/][^\\/]*$/, "");
      if (film && dir(saved) !== dir(film)) {
        alertBanner({ text: `The film's folder can't be saved in, so the report went in ${dir(saved)}.` }, "ok");
      }
      api.reveal(saved).catch(() => {});
    } catch (err) {
      said = "Couldn't save";
      alertBanner(friendlyError(err, "report"));
    }
    // the result reads at full strength while the button waits to reset
    btn.textContent = said;
    btn.dataset.said = "";
    setTimeout(() => {
      btn.disabled = false;
      btn.textContent = "Save report";
      delete btn.dataset.said;
    }, 2500);
  });
  $("#fix-folder").addEventListener("click", () => chooseFolder("fix"));
  convertSheet.wire();
  $("#fix-sheet").addEventListener("close", () => {
    if ($("#fix-sheet").returnValue !== "go") {
      api.stopEstimating().catch(() => {});
      return;
    }
    const ids = tickedFixes();
    if (ids.length) runFix(ids);
  });
  $("#peek").addEventListener("close", () => {
    $("#peek-audio").pause();
  });

  const drop = $("#drop");
  api.onDrop({
    over: () => drop.setAttribute("data-over", ""),
    leave: () => drop.removeAttribute("data-over"),
    drop: (paths) => {
      drop.removeAttribute("data-over");
      if (!paths.length) return;
      if ($("#screen-checking").hasAttribute("data-active")) {
        note(`Still working on ${$("#checking-file").textContent}. Stop it first, or drop the new film when it's done.`);
        return;
      }
      // on the start screen or a result, a new film starts a new check
      runCheck(paths[0], paths.length);
    },
  });
  const isCurrentRun = (attempt) =>
    attempt === state.attempt && $("#screen-checking").hasAttribute("data-active");
  api.onProgress((p) => {
    if (isCurrentRun(p.attempt)) progress.set(p);
  });
  api.onFirstLook(({ attempt, findings }) => {
    if (isCurrentRun(attempt)) firstLook.show(findings);
  });
  api.onOpened((path) => {
    if (!$("#screen-checking").hasAttribute("data-active")) runCheck(path);
  });
}

async function init() {
  renderEditors();
  wire();
  try {
    state.presets = await api.presets();
  } catch (err) {
    showStartError(friendlyError(err, "check"));
  }
  renderPresets();
  const opened = await api.openedFile().catch(() => null);
  if (opened) runCheck(opened);
}

init();
