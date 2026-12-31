"use strict";

const EDITORS = [
  { id: "resolve", name: "DaVinci Resolve" },
  { id: "premiere", name: "Premiere Pro" },
  { id: "finalcut", name: "Final Cut Pro" },
  { id: "capcut", name: "CapCut" },
  { id: "other", name: "Something else" },
];

const VIDEO_EXTENSIONS = ["mov", "mp4", "m4v", "mxf", "mkv", "avi", "webm"];
const PRESET_FILES = [{ name: "Preflight preset", extensions: ["toml"] }];

const api = window.__TAURI__ ? tauriApi() : window.PreflightDev.api;

// how fixed copies are written; field names match fix::Output in the core
const OUTPUT_DEFAULT = { video: "auto", quality: "high", sound: "auto", file_type: "auto", folder: null };

function loadOutput(key, defaults) {
  try {
    const saved = JSON.parse(localStorage.getItem(key) || "{}");
    return { ...defaults, ...saved };
  } catch {
    return { ...defaults };
  }
}

function saveOutput(output) {
  state.output = output;
  localStorage.setItem("preflight.output", JSON.stringify(output));
}

async function pickFolder(current) {
  try {
    const picked = await api.pickFolder();
    if (picked) return Array.isArray(picked) ? picked[0] : picked;
  } catch {
    // closing the picker isn't an error
  }
  return current;
}

function openDialog(dialog) {
  // a dialog keeps its last returnValue, and Escape doesn't reset it
  dialog.returnValue = "";
  dialog.showModal();
}

const state = {
  presets: [],
  vocabulary: [],
  preset: localStorage.getItem("preflight.preset") || "festival-master",
  editor: localStorage.getItem("preflight.editor") || "resolve",
  path: null,
  outcome: null,
  fixedFrom: null,
  converted: false,
  making: null,
  output: loadOutput("preflight.output", OUTPUT_DEFAULT),
  gpu: localStorage.getItem("preflight.gpu") !== "off",
  // the shell outlives a webview reload, so the sequence does too
  attempt: Number(sessionStorage.getItem("preflight.attempt")) || 0,
};

const $ = (sel) => document.querySelector(sel);

// an AppImage runs from its own read-only folder, where linux's file windows
// would open. the others remember the last folder
function startFolder() {
  return navigator.userAgent.includes("Linux") ? window.__TAURI__.path.homeDir().catch(() => undefined) : undefined;
}

function tauriApi() {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  return {
    presets: () => invoke("presets"),
    vocabulary: () => invoke("vocabulary"),
    presetForm: (id) => invoke("preset_form", { id }),
    savePreset: (form, id) => invoke("save_preset", { form, id }),
    deletePreset: (id) => invoke("delete_preset", { id }),
    exportPreset: (id, path) => invoke("export_preset", { id, path }),
    importPreset: (path) => invoke("import_preset", { path }),
    readSheet: (text) => invoke("read_sheet", { text }),
    importSheet: async (path) => /\.pdf$/i.test(path)
      ? pdfSheet(await invoke("sheet_pdf", { path }))
      : invoke("import_sheet", { path }),
    matchChoice: (field, text) => invoke("match_choice", { field, text }),
    openSource: (id) => invoke("open_source", { id }),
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
    pickFile: async () =>
      window.__TAURI__.dialog.open({
        defaultPath: await startFolder(),
        multiple: false,
        directory: false,
        // gtk's patterns are case-sensitive, and cameras write .MOV
        filters: [{ name: "Video", extensions: VIDEO_EXTENSIONS.flatMap((e) => [e, e.toUpperCase()]) }],
      }),
    pickPreset: async () =>
      window.__TAURI__.dialog.open({ defaultPath: await startFolder(), multiple: false, directory: false, filters: PRESET_FILES }),
    pickPresetTarget: async (name) => {
      const folder = await startFolder();
      return window.__TAURI__.dialog.save({ defaultPath: folder ? `${folder}/${name}.toml` : `${name}.toml`, filters: PRESET_FILES });
    },
    pickFolder: async () => window.__TAURI__.dialog.open({ defaultPath: await startFolder(), multiple: false, directory: true }),
    pickSheet: async () =>
      window.__TAURI__.dialog.open({
        defaultPath: await startFolder(),
        multiple: false,
        directory: false,
        filters: [{ name: "Festival rules", extensions: ["pdf", "docx", "txt", "PDF", "DOCX", "TXT"] }],
      }),

    onDrop: (handlers) =>
      window.__TAURI__.webview.getCurrentWebview().onDragDropEvent((e) => {
        const p = e.payload;
        if (p.type === "enter" || p.type === "over") handlers.over();
        else if (p.type === "leave") handlers.leave();
        else if (p.type === "drop") handlers.drop(p.paths || []);
      }),
  };
}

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
