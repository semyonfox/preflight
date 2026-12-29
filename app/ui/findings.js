"use strict";

const GROUPS = [
  { id: "fail", title: (n) => (n === 1 ? "Fix this" : "Fix these"), note: "outside this preset’s requirements" },
  { id: "warn", title: () => "Have a look", note: "may be on purpose" },
  { id: "purpose", title: () => "On purpose", note: "you said these are meant to be there" },
];

// the open card, and which of its moments is showing
let opened = { key: null, moment: 0 };

// the findings a fix takes care of. by finding, not by check: a dropout
// and a silent channel share a check, but only the second can be filled
function fixableFindings() {
  const { report, fixes } = state.outcome;
  const set = new Set();
  for (const f of fixes) for (const i of f.covers) if (report.findings[i]) set.add(report.findings[i]);
  return set;
}

function sortedFindings() {
  const { report, timecodes } = state.outcome;
  const purpose = onPurpose.forFilm(report.file.path);
  const fixable = fixableFindings();
  return report.findings.map((finding, i) => {
    const labels = timecodes.findings[i];
    const key = onPurpose.key(finding, labels);
    return {
      finding,
      key,
      group: finding.severity === "warn" && purpose.has(key) ? "purpose" : finding.severity,
      fixable: fixable.has(finding),
      moments: finding.ranges.map((range, n) => ({ ...range, label: labels[n], title: finding.title })),
    };
  });
}

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text != null) node.textContent = text;
  return node;
}

function button(className, text, onClick) {
  const b = el("button", className, text);
  b.type = "button";
  b.addEventListener("click", onClick);
  return b;
}

function openCard(key, moment = 0) {
  opened = { key, moment };
  renderFindings();
  const title = $(".finding[data-open] .finding-title");
  title.focus({ preventScroll: true });
  title.closest(".finding").scrollIntoView({ block: "nearest" });
}

function renderFindings() {
  const items = sortedFindings();
  const box = $("#findings");
  const notesOpen = !!$(".notes[open]");
  box.replaceChildren();
  const todo = items.filter((i) => i.group === "fail" || i.group === "warn");
  const moments = todo.flatMap((item) => item.moments).sort((a, b) => a.start - b.start);
  const review = $("#review-moments");
  review.hidden = !moments.length;
  review.textContent = moments.length === 1 ? "Review moment" : `Review ${moments.length} moments`;
  review.onclick = () => peek(moments);
  if (!items.some((i) => i.key === opened.key)) opened = { key: todo.length ? todo[0].key : null, moment: 0 };
  // its pictures are asked for before the small ones
  const open = items.find((i) => i.key === opened.key);
  const card = open && openedCard(open, moments);
  const draw = (item) => (item === open ? card : closedCard(item));

  renderHeadline(items);
  renderFilmBar(todo);
  for (const g of GROUPS) {
    const mine = items.filter((i) => i.group === g.id);
    if (!mine.length) continue;
    const h = el("h2", "group-title", g.title(mine.length) + " ");
    h.append(el("small", "", g.note));
    const group = el("section");
    group.dataset.group = g.id;
    group.append(h, ...mine.map(draw));
    box.append(group);
  }

  const notes = items.filter((i) => i.group === "info");
  if (notes.length) {
    const fold = el("details", "notes");
    fold.dataset.group = "info";
    fold.open = notesOpen || notes.includes(open);
    fold.append(el("summary", "", notes.length === 1 ? "One small note, nothing to do about it" : `${count(notes.length)} small notes, nothing to do about them`), ...notes.map(draw));
    box.append(fold);
  }
  if (!todo.length) {
    box.append(
      el(
        "p",
        "all-clear",
        "We checked the codec, frame rate, size, bitrate, colour and brightness levels, interlacing, loudness, peaks, every audio channel, gaps in the sound, and black or frozen picture. Nothing else came up.",
      ),
    );
  }
}

function renderFilmBar(todo) {
  const { report, timecodes } = state.outcome;
  const strip = $("#film-strip");
  strip.replaceChildren();
  const at = (m) => Math.min(99.5, Math.max(0.5, (100 * m.start) / report.file.duration));
  const spots = todo.flatMap((item) => item.moments.slice(0, 40).map((m, n) => ({ item, n, at: at(m), label: `${item.finding.title}, ${m.label}` })));
  // marks this close would cover each other, so they share one and take turns
  const marks = [];
  for (const spot of spots.sort((x, y) => x.at - y.at)) {
    const last = marks.at(-1);
    if (last && spot.at - last[0].at < 1.2) last.push(spot);
    else marks.push([spot]);
  }
  for (const mark of marks) {
    const now = mark.findIndex((s) => s.item.key === opened.key && s.n === opened.moment);
    const next = mark[(now + 1) % mark.length];
    const b = button("film-mark", "", () => openCard(next.item.key, next.n));
    b.dataset.severity = mark.some((s) => s.item.group === "fail") ? "fail" : "warn";
    b.style.left = `${mark[0].at}%`;
    b.title = mark.map((s) => s.label).join("\n");
    b.setAttribute("aria-label", mark.map((s) => s.label).join(". "));
    if (now >= 0) b.setAttribute("aria-current", "true");
    strip.append(b);
  }
  $("#film-length").textContent = `the whole film, ${timecodes.length}`;
  $("#film-bar").hidden = !strip.childElementCount;
}

function closedCard(item) {
  const node = $("#t-row").content.firstElementChild.cloneNode(true);
  const { finding, moments } = item;
  const picture = node.querySelector(".picture");
  if (moments.length && item.group !== "info" && state.outcome.report.file.video) {
    pictures.fill(picture, moments[0].start, "");
  } else {
    picture.append(icon(finding));
  }
  node.querySelector(".finding-title").textContent = finding.title;
  node.querySelector(".finding-brief").textContent = keepRanges(finding.detail);
  node.querySelector(".finding-row").addEventListener("click", () => openCard(item.key));
  return node;
}

function openedCard(item, review) {
  const node = $("#t-open").content.firstElementChild.cloneNode(true);
  const { finding, moments } = item;
  const moment = moments[opened.moment] || moments[0];
  const { file } = state.outcome.report;
  if (moment && file.video) {
    node.dataset.pictures = "";
    showMoment(node.querySelector(".finding-look"), finding, moment);
  }
  node.querySelector(".finding-title").textContent = finding.title;
  node.querySelector(".finding-detail").textContent = keepRanges(finding.detail);
  node.querySelector(".finding-why").textContent = finding.why;

  const steps = finding.severity === "info" ? [] : whatToDo(finding);
  if (steps.length) node.querySelector(".finding-steps").append(...steps.map((s) => el("li", "", nameButton(s))));
  else node.querySelectorAll(".finding-do, .finding-steps").forEach((n) => n.remove());

  const times = node.querySelector(".finding-times");
  const time = (m, n) => {
    const b = button("tc", m.label, () => openCard(item.key, n));
    b.setAttribute("aria-pressed", String(m === moment));
    return b;
  };
  const shown = Math.max(8, opened.moment + 1);
  times.append(...moments.slice(0, shown).map(time));
  if (moments.length > shown) {
    const more = button("tc more", `+${moments.length - shown} more`, () =>
      more.replaceWith(...moments.slice(shown).map((m, n) => time(m, n + shown))),
    );
    times.append(more);
  }
  if (!moments.length) times.remove();

  const actions = node.querySelector(".finding-actions");
  if (item.fixable) actions.append(button("btn ghost", "Fix it for me", openFixSheet));
  if (moment) {
    const label = !file.video ? "Hear this moment" : file.audio.length ? "See and hear it" : "See it bigger";
    const list = review.includes(moment) ? review : moments;
    actions.append(button(item.fixable ? "btn ghost" : "btn primary", label, () => peek(list, moment)));
  }
  if (item.finding.severity === "warn") {
    const on = item.group !== "purpose";
    actions.append(
      button("btn ghost", on ? "It's on purpose" : "Put it back on the list", () => {
        onPurpose.set(file.path, item.key, on);
        opened = { key: null, moment: 0 };
        renderFindings();
        $("#verdict-line").focus({ preventScroll: true });
      }),
    );
  }
  if (!actions.childElementCount) actions.remove();
  return node;
}

function showMoment(look, finding, moment) {
  const { num, den } = state.outcome.report.file.video.frame_rate;
  const frame = num > 0 ? den / num : 0.04;
  look.hidden = false;
  pictures.fill(look.querySelector(".picture"), moment.start, `The frame at ${moment.label}`, true);
  if (SOUND_CHECKS.has(finding.check)) return;
  const frames = Math.max(1, Math.round((moment.end - moment.start) / frame));
  const long = frames * frame > 1 ? `${(moment.end - moment.start).toFixed(1)} s` : frames === 1 ? "1 frame" : `${frames} frames`;
  const last = state.outcome.report.file.duration - frame;
  const around = look.querySelector(".around");
  for (const [at, says] of [
    [moment.start - frame, "just before"],
    [moment.start, long],
    [moment.end, "just after"],
  ]) {
    if (at < 0 || at > last) continue;
    const figure = el("figure");
    const picture = el("div", "picture");
    pictures.fill(picture, at, "", true);
    figure.append(picture, el("figcaption", "", says));
    around.append(figure);
  }
  around.hidden = false;
}

function whatToDo(finding) {
  const guide = state.outcome.guides[finding.check];
  const steps = guide ? guide[state.editor] || guide.other || [] : [];
  if (finding.fix && (!steps.length || state.editor === "other")) return [...steps, finding.fix];
  return steps;
}

// the steps are shared with the saved report, which has no button
function nameButton(step) {
  return step.replace("Fix button here", "“Fix it for me” button").replace("Fix here", "“Fix it for me”");
}

function keepRanges(text) {
  return text.replace(/(\d\d:\d\d:\d\d[:;.]\d+)–(?=\d\d:)/g, "$1\u2060–\u2060");
}
