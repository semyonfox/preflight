"use strict";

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
    sub: "A festival or lab would likely send this back.",
  },
};

const GROUPS = [
  { severity: "fail", title: "Must fix", note: "a festival would bounce these" },
  { severity: "warn", title: "Worth a look", note: "could cause trouble" },
  { severity: "info", title: "For your information", note: "no action needed" },
];

function fillSelect(select, items, chosen) {
  select.replaceChildren();
  for (const { id, name } of items) {
    const opt = document.createElement("option");
    opt.value = id;
    opt.textContent = name;
    opt.selected = id === chosen;
    select.append(opt);
  }
}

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
  const known = state.presets.some((p) => p.id === r.preset.id);
  fillSelect($("#verdict-preset"), known ? state.presets : [...state.presets, r.preset], r.preset.id);
  fillSelect($("#verdict-editor"), EDITORS, state.editor);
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
      const labels = state.outcome.timecodes.findings[r.findings.indexOf(f)];
      const moments = f.ranges.map((range, i) => ({ start: range.start, label: labels[i] }));
      const tcButton = ({ start, label }) => {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "tc";
        b.textContent = label;
        b.title = "See and hear this moment";
        b.addEventListener("click", () => peek(start, label));
        return b;
      };
      const shown = moments.slice(0, 8);
      for (const m of shown) times.append(tcButton(m));
      if (moments.length > shown.length) {
        const more = document.createElement("button");
        more.type = "button";
        more.className = "tc more";
        more.textContent = `+${moments.length - shown.length} more`;
        more.addEventListener("click", () => {
          more.replaceWith(...moments.slice(shown.length).map(tcButton));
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

function keepRanges(text) {
  return text.replace(/(\d\d:\d\d:\d\d[:;.]\d+)–(?=\d\d:)/g, "$1\u2060–\u2060");
}

function guideSteps(finding) {
  const g = state.outcome.guides[finding.check];
  if (!g) return [];
  return g[state.editor] || g.other || [];
}

// a reply only lands if it's for the moment on screen now
let peekSeq = 0;

async function peek(seconds, label) {
  const ticket = ++peekSeq;
  const dlg = $("#peek");
  const current = () => ticket === peekSeq && dlg.open;
  const img = $("#peek-img");
  const audio = $("#peek-audio");
  img.alt = `The frame at ${label}`;
  img.removeAttribute("src");
  audio.removeAttribute("src");
  $("#peek-loading").textContent = "Grabbing the frame…";
  $("#peek-tc").textContent = label;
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
