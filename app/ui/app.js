"use strict";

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

async function replan() {
  const o = await api.replan(state.preset, state.output);
  state.outcome.fixes = o.fixes;
  state.outcome.fix_output = o.fix_output;
}

// Settings can change while a check or fix runs; the plan that came back
// was made with the old ones
async function replanIfChanged(asked) {
  if (JSON.stringify(state.output) === asked || !state.outcome) return;
  try {
    await replan();
  } catch {
    // the old plan still shows; the fix sheet asks again when it opens
  }
}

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
