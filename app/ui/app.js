"use strict";

function showDestination() {
  $("#presets").value = state.preset;
  const preset = state.presets.find((p) => p.id === state.preset);
  $("#preset-note").textContent = preset ? presetLine(preset) : "";
}

async function loadPresets() {
  const retry = !$("#retry-presets").hidden;
  $("#retry-presets").hidden = true;
  showStartError(null);
  $("#presets").options[0].text = "Loading destinations…";
  try {
    state.presets = await api.presets();
    if (!state.presets.length) throw new Error("No destinations available");
  } catch (err) {
    $("#presets").options[0].text = "Destinations unavailable";
    showStartError({ text: "Couldn’t load the delivery presets. Try again to choose a destination.", detail: String(err) });
    $("#retry-presets").hidden = false;
    $("#retry-presets").focus();
    return;
  }
  showPresets();
  $("#presets").disabled = false;
  $("#preset-asks").disabled = false;
  $("#drop").disabled = false;
  if (retry) $("#drop").focus();
  const opened = await api.openedFile().catch(() => null);
  if (opened) runCheck(opened);
}

function nextAttempt() {
  state.attempt += 1;
  sessionStorage.setItem("preflight.attempt", String(state.attempt));
  return state.attempt;
}

async function runCheck(path, dropped = 1) {
  if ($("#peek").open) $("#peek").close();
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
    show("screen-start", "#drop");
    if (!isCancel(err)) {
      showStartError(friendlyError(err, "check"));
      $("#start-error").focus();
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
  wirePresets();
  $("#drop").addEventListener("click", choose);
  $("#again").addEventListener("click", () => {
    state.outcome = null;
    show("screen-start", "#drop");
  });
  $("#cancel").addEventListener("click", () => api.cancel(state.attempt));
  $("#retry-presets").addEventListener("click", loadPresets);
  for (const select of [$("#presets"), $("#verdict-preset")]) {
    select.addEventListener("change", () => {
      choosePreset(select.value);
      if (select.id === "verdict-preset" && state.path) runCheck(state.path);
    });
  }
  for (const select of [$("#editors"), $("#verdict-editor")]) {
    select.addEventListener("change", () => {
      state.editor = select.value;
      localStorage.setItem("preflight.editor", state.editor);
      $("#editors").value = state.editor;
      if (select.id === "verdict-editor") renderFindings();
    });
  }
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
  convertSheet.wire();
  for (const kind of ["fix", "convert"]) {
    const dialog = $(`#${kind}-sheet`);
    $(`#${kind}-folder`).addEventListener("click", () => chooseFolder(kind));
    dialog.addEventListener("close", () => {
      if (dialog.returnValue !== "go") {
        api.stopEstimating().catch(() => {});
        return;
      }
      if (kind === "convert") return runFix(["convert"], convertSheet.output());
      const ids = tickedFixes();
      if (ids.length) runFix(ids);
    });
  }
  $("#peek").addEventListener("close", () => {
    $("#peek-audio").pause();
  });

  const drop = $("#drop");
  api.onDrop({
    over: () => {
      if ($("#screen-edit").hasAttribute("data-active")) $("#sheet-file")?.setAttribute("data-over", "");
      else drop.setAttribute("data-over", "");
    },
    leave: () => {
      drop.removeAttribute("data-over");
      $("#sheet-file")?.removeAttribute("data-over");
    },
    drop: (paths) => {
      drop.removeAttribute("data-over");
      $("#sheet-file")?.removeAttribute("data-over");
      if (!paths.length) return;
      if ($("#screen-edit").hasAttribute("data-active")) {
        editor.importFile?.(paths);
        return;
      }
      const sheet = paths.find((p) => /\.toml$/i.test(p));
      if (sheet) {
        importPreset(sheet);
        return;
      }
      if ($("#screen-checking").hasAttribute("data-active")) {
        note(`Still working on ${$("#checking-file").textContent}. Stop it first, or drop the new film when it's done.`);
        return;
      }
      if (paths.some((p) => /\.(pdf|docx|txt)$/i.test(p))) {
        editPreset(null, false).then(() => editor.importFile(paths));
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

function init() {
  if (!window.__TAURI__) {
    $("#pick-label").textContent = "Check sample film";
    $("#drop-hint").textContent = "Night Ferry";
    $("#file-note").textContent = "Browser preview with sample results. Open the desktop app to check your own film.";
  }
  if (!EDITORS.some((e) => e.id === state.editor)) state.editor = EDITORS[0].id;
  fillSelect($("#editors"), EDITORS, state.editor);
  wire();
  loadPresets();
}

init();
