"use strict";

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

function aboutSize(bytes) {
  const gb = bytes / 1e9;
  if (gb >= 10) return `${gb.toFixed(0)} GB`;
  if (gb >= 1) return `${gb.toFixed(1)} GB`;
  return `${Math.max(1, Math.round(bytes / 1e6))} MB`;
}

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

function scoreText(score) {
  return score.metric === "vmaf" ? `VMAF ${Math.floor(score.worst)} of 100` : `SSIM ${score.worst.toFixed(3)}`;
}

function soundText(sound, hasSound) {
  if (!hasSound) return null;
  if (!sound) return "Sound: copied exactly as it is.";
  if (sound.codec === "aac") return `Sound: rewritten as AAC at ${Math.round(sound.bit_rate / 1000)} kb/s, a loss almost nobody can hear.`;
  return "Sound: rewritten uncompressed, so nothing is lost.";
}

// show the rough estimate first, then replace it with the sample encode when it finishes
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
    if ((loss === "visible" || loss === "clear") && ["h264", "hevc"].includes(e.format)) {
      said += output.quality === "best" ? " For a closer copy, choose ProRes." : " For a closer copy, choose Best quality or ProRes.";
    }
    pictureText.textContent = said;
  } catch (err) {
    if (ticket !== sizeSeq || isCancel(err)) return;
    pictureText.textContent = "Picture: re-encoded. Preflight couldn't try it out first, so the size is a rough guess.";
  }
}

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
    await replan();
  } catch (err) {
    alertBanner(friendlyError(err, "fix"));
  }
  showWhere(state.outcome);
  sizeCheck();
}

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

const VIDEO_NAMES = {
  auto: "whatever the destination prefers",
  "prores-hq": "ProRes 422 HQ",
  prores: "ProRes 422",
  "prores-lt": "ProRes 422 LT",
  "dnxhr-hq": "DNxHR HQ",
  h264: "H.264",
  hevc: "H.265 (HEVC)",
};
