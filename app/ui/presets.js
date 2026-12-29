"use strict";

const PRESET_GROUPS = [
  { kind: "own", name: "Your presets" },
  { kind: "festival", name: "Festivals" },
  { kind: "upload", name: "Upload sites" },
  { kind: "guide", name: "Preflight’s own guides" },
];

// where Back goes: the start screen, or a result you were reading
const presetsView = { from: "screen-start", changed: false };

const isActive = (id) => $(`#${id}`).hasAttribute("data-active");
const presetById = (id) => state.presets.find((p) => p.id === id);

function presetLine(p) {
  return p.summary || (p.kind === "own" ? "Your own preset" : p.covers || "");
}

function presetError(err) {
  const raw = String(err?.message || err).trim();
  const said = raw.replace(/^preset .*?: /, "");
  if (/TOML|unknown field|missing field|expected/i.test(said)) return "That file isn’t a Preflight preset, or it’s damaged.";
  if (/unknown preset/i.test(said)) return "That preset isn’t there any more.";
  return `${said.charAt(0).toUpperCase()}${said.slice(1)}${/[.!?]$/.test(said) ? "" : "."}`;
}

function fillPresets(select, extra) {
  const known = !extra || presetById(extra.id);
  const groups = PRESET_GROUPS.map(({ kind, name }) => {
    const group = el("optgroup");
    group.label = name;
    group.append(...state.presets.filter((p) => p.kind === kind).map((p) => new Option(p.name, p.id)));
    return group;
  }).filter((g) => g.childElementCount);
  // a preset that was deleted while its result is on screen
  if (!known) groups.push(new Option(extra.name, extra.id));
  select.replaceChildren(...groups);
  select.value = extra ? extra.id : state.preset;
}

function choosePreset(id) {
  state.preset = id;
  localStorage.setItem("preflight.preset", id);
  showDestination();
}

function showPresets() {
  if (!presetById(state.preset)) choosePreset(presetById("festival-master") ? "festival-master" : state.presets[0].id);
  fillPresets($("#presets"));
  showDestination();
}

async function refreshPresets() {
  state.presets = await api.presets();
  presetsView.changed = true;
  showPresets();
}

function renderReminders(box, reminders) {
  box.hidden = !reminders.length;
  const list = el("ul");
  list.append(...reminders.map((r) => el("li", "", r)));
  box.replaceChildren(el("h2", "", "Check these yourself"), list);
}

function openPresets() {
  if (isActive("screen-checking") || isActive("screen-edit")) return false;
  if (isActive("screen-start") || isActive("screen-result")) {
    presetsView.from = isActive("screen-result") ? "screen-result" : "screen-start";
    presetsView.changed = false;
  }
  return true;
}

function closePresets() {
  if (presetsView.from === "screen-result" && state.path) {
    // the preset it was checked against may have just changed
    if (presetsView.changed || state.outcome?.report.preset.id !== state.preset) runCheck(state.path);
    else show("screen-result", "#verdict-line");
  } else {
    show("screen-start", "#drop");
  }
}

function showPresetList() {
  $("#presets-error").hidden = true;
  const sections = PRESET_GROUPS.map(({ kind, name }) => {
    const mine = state.presets.filter((p) => p.kind === kind);
    const section = el("section", "preset-group");
    section.append(el("h2", "", name));
    if (!mine.length) {
      section.append(el("p", "none", "None yet. Copy a festival’s preset and change it, or start from nothing."));
      return section;
    }
    const list = el("ul");
    for (const p of mine) {
      const row = el("button", "preset-row");
      row.type = "button";
      row.append(el("span", "preset-name", p.name), el("span", "preset-line", presetLine(p)));
      row.addEventListener("click", () => showPreset(p.id));
      const li = el("li");
      li.append(row);
      list.append(li);
    }
    section.append(list);
    return section;
  });
  $("#preset-list").replaceChildren(...sections);
  show("screen-presets", "#presets-title");
}

function readDate(iso) {
  const [y, m, d] = iso.split("-").map(Number);
  return new Date(y, m - 1, d).toLocaleDateString("en-GB", { day: "numeric", month: "long", year: "numeric" });
}

function askRow(ask) {
  const value = el("dd");
  for (const [i, n] of ask.names.entries()) {
    const line = el("span", "ask-name", n.name);
    const small = n.also.join(", ");
    if (small) line.append(" ", el("small", "", small));
    if (i) value.append(el("br"));
    value.append(line);
  }
  if (ask.text) {
    if (ask.names.length) value.append(el("br"));
    value.append(el("span", "", ask.text.charAt(0).toUpperCase() + ask.text.slice(1)));
  }
  if (!value.childNodes.length) {
    value.className = "none";
    value.textContent = "Not stated";
  } else if (ask.recommended) {
    value.append(" ", el("span", "ask-soft", "recommended, not required"));
  }
  return [el("dt", "", ask.label), value];
}

function showPreset(id) {
  const p = presetById(id);
  if (!p) {
    showPresetList();
    return;
  }
  $("#preset-title").textContent = p.name;
  $("#preset-covers").textContent = [p.edition, p.covers].filter(Boolean).join(" · ") || presetLine(p);
  const source = $("#preset-source");
  source.replaceChildren();
  source.hidden = !p.source;
  if (p.source) {
    const open = el("button", "link", p.source.replace(/^https?:\/\/(www\.)?/, "").replace(/\/.*/, ""));
    open.type = "button";
    open.title = p.source;
    open.addEventListener("click", () => api.openSource(p.id).catch((err) => said(presetError(err))));
    source.append("From ", open, p.read_on ? `, read on ${readDate(p.read_on)}. Check it hasn’t changed.` : "");
  }
  $("#preset-said").hidden = true;
  const actions = [
    action("Use this", "primary", () => {
      choosePreset(p.id);
      $("#presets").value = p.id;
      closePresets();
    }),
  ];
  if (p.kind === "own") {
    actions.push(action("Change it", "ghost", () => editPreset(p, false)), action("Copy it", "ghost", () => editPreset(p, true)));
  } else {
    actions.push(action("Copy and change", "ghost", () => editPreset(p, true)));
  }
  actions.push(action("Save to a file", "ghost", () => exportPreset(p)));
  if (p.kind === "own") actions.push(action("Delete", "ghost", () => removePreset(p)));
  $("#preset-actions").replaceChildren(...actions);
  $("#preset-asks-list").replaceChildren(...p.asks.flatMap(askRow));
  renderReminders($("#preset-reminders"), p.reminders);
  $("#preset-notes").textContent = p.notes || "";
  show("screen-preset", "#preset-title");
}

function said(text, good = false) {
  $("#preset-said").className = good ? "preset-saved" : "error";
  $("#preset-said").textContent = text;
  $("#preset-said").hidden = false;
}

function action(text, look, run) {
  const button = el("button", `btn ${look}`, text);
  button.type = "button";
  button.addEventListener("click", async () => {
    try {
      await run();
    } catch (err) {
      said(presetError(err));
    }
  });
  return button;
}

async function exportPreset(p) {
  const path = await api.pickPresetTarget(p.name.replace(/[\\/:*?"<>|]+/g, " ").replace(/\s+/g, " ").trim());
  if (!path) return;
  await api.exportPreset(p.id, path);
  said(`Saved as ${baseName(path)}. Send it to anyone who has Preflight.`, true);
}

async function removePreset(p) {
  if (!(await confirmSheet("Delete this preset?", `“${p.name}” will be gone for good.`, "Delete"))) return;
  await api.deletePreset(p.id);
  await refreshPresets();
  showPresetList();
}

async function importPreset(path) {
  if (!openPresets()) return;
  try {
    const picked = path || (await api.pickPreset());
    if (!picked) return;
    const id = await api.importPreset(picked);
    await refreshPresets();
    showPreset(id);
  } catch (err) {
    showPresetList();
    $("#presets-error").textContent = `Couldn’t open that preset. ${presetError(err)}`;
    $("#presets-error").hidden = false;
  }
}

function confirmSheet(title, text, yes) {
  const dialog = $("#confirm");
  $("#confirm-title").textContent = title;
  $("#confirm-text").textContent = text;
  $("#confirm-yes").textContent = yes;
  dialog.returnValue = "";
  dialog.showModal();
  return new Promise((done) => {
    dialog.addEventListener("close", () => done(dialog.returnValue === "go"), { once: true });
  });
}

function wirePresets() {
  api.vocabulary().then((v) => (state.vocabulary = v)).catch(() => {});
  $("#presets-open").addEventListener("click", () => openPresets() && showPresetList());
  $("#preset-asks").addEventListener("click", () => openPresets() && showPreset(state.preset));
  $("#preset-new").addEventListener("click", () => openPresets() && editPreset(null));
  $("#presets-new").addEventListener("click", () => editPreset(null));
  $("#presets-import").addEventListener("click", () => importPreset());
  $("#preset-back").addEventListener("click", showPresetList);
  $("[data-back]").addEventListener("click", closePresets);
  $("#edit-cancel-top").addEventListener("click", leaveEditor);
  $("#edit-form").addEventListener("submit", saveEditor);
}
