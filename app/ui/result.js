"use strict";

const NUMBERS = ["No", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine", "Ten"];

function count(n) {
  return NUMBERS[n] || String(n);
}

function renderHeadline(items) {
  const fails = items.filter((i) => i.group === "fail");
  const warns = items.filter((i) => i.group === "warn").length;
  const things = (n) => `${count(n)} ${n === 1 ? "thing" : "things"}`;
  let line = "No issues left to fix";
  let sub = "Check your festival or lab’s latest delivery instructions before you send the file.";
  if (fails.length) {
    line = `${things(fails.length)} to fix before you send it`;
    const covered = fails.filter((i) => i.fixable).length;
    const help =
      covered === fails.length
        ? "“Fix it for me” can sort this out."
        : covered
          ? "“Fix it for me” can sort some of it, and each card says how to do the rest."
          : "Each card says how to do it in your editor.";
    sub = warns ? `${help} Another ${count(warns).toLowerCase()} ${warns === 1 ? "is" : "are"} worth a look.` : help;
  } else if (warns) {
    line = `${things(warns)} worth a look`;
    sub = "Nothing is clearly broken, but this could cause trouble at a screening. If it's on purpose, say so and it moves off the list.";
  }
  $("#verdict-line").textContent = line;
  $("#verdict-sub").textContent = sub;
}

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
  pictures.reset(r.file.path);
  opened = { key: null, moment: 0 };
  $("#verdict-file").textContent = baseName(r.file.path);
  const known = state.presets.some((p) => p.id === r.preset.id);
  fillSelect($("#verdict-preset"), known ? state.presets : [...state.presets, r.preset], r.preset.id);
  fillSelect($("#verdict-editor"), EDITORS, state.editor);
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
        ? "Copy saved. It passed this preset’s checks."
        : "Copy saved and checked. What's below is about the copy."
      : r.verdict === "pass"
        ? "Fixed copy saved. It passed this preset’s checks."
        : o.fixes.length
          ? "Fixed copy saved and checked again. Some of what's left can still be fixed for you. The rest need a change in your editor."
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

  renderFindings();
  renderSpec();
}

function peek(moments, selected = moments[0]) {
  const dlg = $("#peek");
  const prev = $("#peek-prev");
  const next = $("#peek-next");
  let index = moments.indexOf(selected);
  const showAt = (n) => {
    if (n < 0 || n >= moments.length) return;
    index = n;
    prev.setAttribute("aria-disabled", String(n === 0));
    next.setAttribute("aria-disabled", String(n === moments.length - 1));
    $("#peek-count").textContent = `${n + 1} of ${moments.length}`;
    loadMoment(moments[n]);
  };
  $("#peek-nav").hidden = moments.length < 2;
  prev.onclick = () => showAt(index - 1);
  next.onclick = () => showAt(index + 1);
  dlg.onkeydown = (event) => {
    if (event.target === $("#peek-audio") || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    event.preventDefault();
    if (!event.repeat) showAt(index + (event.key === "ArrowLeft" ? -1 : 1));
  };
  showAt(index);
  dlg.showModal();
}

// a reply only lands if it's for the moment on screen now
let peekSeq = 0;

async function loadMoment({ start: seconds, label, title }) {
  const ticket = ++peekSeq;
  const current = () => ticket === peekSeq && $("#peek").open;
  const img = $("#peek-img");
  const audio = $("#peek-audio");
  img.alt = `The frame at ${label}`;
  img.removeAttribute("src");
  audio.pause();
  audio.removeAttribute("src");
  audio.load();
  $("#peek-title").textContent = title;
  $("#peek-tc").textContent = label;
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
  audio.hidden = true;
  $("#peek-note").textContent = hasAudio ? "Loading the sound…" : "This file has no sound.";
  if (hasAudio) {
    jobs.push(
      api.snippet(path, seconds).then(
        (url) => {
          if (!current()) return;
          if (!url) {
            $("#peek-note").textContent = "The sample film has no audio preview.";
            return;
          }
          audio.src = url;
          audio.hidden = false;
          // matches preview::AUDIO_LEAD on the rust side
          $("#peek-note").textContent =
            seconds >= 2 ? "The sound starts two seconds before the moment we flagged." : "The sound starts at the beginning of the film.";
        },
        () => { if (current()) $("#peek-note").textContent = "Couldn't load the sound here."; },
      ),
    );
  }
  await Promise.all(jobs);
}
