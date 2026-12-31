"use strict";

const EDIT_GROUPS = [
  { name: "The file", hint: "Leave a field empty if they don’t say. Preflight won’t check it.", fields: ["file-type", "file-size"] },
  {
    name: "The picture",
    hint: "Type any name you see on their page, such as AVC or 25p.",
    fields: ["video-codec", "also-accepted", "resolution", "smallest-resolution", "largest-resolution", "frame-rate", "scan", "bitrate"],
  },
  { name: "The sound", hint: "Stereo, 5.1 and how loud it should be.", fields: ["audio-codec", "channels", "sample-rate", "loudness", "true-peak"] },
];

const EDIT_NUMBERS = {
  "file-size": [["max_gb", "", "GB"]],
  bitrate: [["min_mbps", "At least", "Mb/s"], ["max_mbps", "No more than", "Mb/s"]],
  loudness: [["target_lufs", "", "LUFS"], ["tolerance_lu", "give or take", "LU"]],
  "true-peak": [["max_true_peak_dbtp", "", "dBTP"]],
};

const EDIT_NOTES = {
  bitrate: "If they give one number, put it in both. We allow a little either side.",
};

const LEFT_WHY = {
  "partly-read": "We used part of this line. Check the rest.",
  refuses: "This says what they don’t take, and a preset lists what they do.",
  differs: "This gives a different number from an earlier line. We kept the first one.",
  dcp: "This is about a DCP, which Preflight doesn’t check.",
};

const editor = { id: null, form: null, dirty: false, pickers: new Map(), marks: new Map(), importFile: null };

function editField(label, also, control, forId) {
  const field = el("div", "edit-field");
  const name = el("label", "edit-label", label);
  if (forId) name.htmlFor = forId;
  if (also) name.append(" ", el("small", "", also));
  field.append(name, control);
  return field;
}

function textBox(id, value, changed, tag = "input") {
  const input = el(tag, "edit-text");
  input.id = id;
  input.value = value;
  input.addEventListener("input", () => {
    editor.dirty = true;
    changed(input.value);
  });
  return input;
}

function tick(text, on, changed) {
  const label = el("label", "edit-tick");
  const box = el("input");
  box.type = "checkbox";
  box.checked = on;
  box.addEventListener("change", () => {
    editor.dirty = true;
    changed(box.checked);
  });
  label.append(box, ` ${text}`);
  return label;
}

const filled = (field) =>
  !!editor.form.picks[field]?.length || (EDIT_NUMBERS[field] || []).some(([key]) => editor.form.numbers[key] != null);

function recommendMark(field) {
  const form = editor.form;
  const mark = tick("They only recommend this", form.recommended.includes(field), (on) => {
    form.recommended = form.recommended.filter((f) => f !== field);
    if (on) form.recommended.push(field);
  });
  mark.classList.add("edit-recommend");
  mark.hidden = !filled(field);
  editor.marks.set(field, mark);
  return mark;
}

// the rules read one mark for a pair of fields that are one question
const MARKED_BY = { "also-accepted": "video-codec", "smallest-resolution": "resolution", "largest-resolution": "resolution" };

function refreshMarks() {
  const covered = (f) => filled(f) || Object.keys(MARKED_BY).some((k) => MARKED_BY[k] === f && filled(k));
  for (const [field, mark] of editor.marks) mark.hidden = !covered(field);
}

function numberRow(field) {
  const row = el("div", "edit-numbers");
  for (const [key, before, unit] of EDIT_NUMBERS[field]) {
    const label = el("label", "", before);
    const input = el("input", "edit-number");
    input.inputMode = "decimal";
    input.dataset.key = key;
    input.value = editor.form.numbers[key] ?? "";
    input.setAttribute("aria-label", [infoOf(field).label, before, unit].filter(Boolean).join(", "));
    input.addEventListener("input", () => {
      editor.dirty = true;
      const text = input.value.trim().replace(",", ".").replace("−", "-");
      const n = Number(text);
      input.toggleAttribute("aria-invalid", text !== "" && !Number.isFinite(n));
      editor.form.numbers[key] = text !== "" && Number.isFinite(n) ? n : null;
      refreshMarks();
    });
    label.append(input, unit);
    row.append(label);
  }
  return row;
}

const infoOf = (field) => state.vocabulary.find((f) => f.field === field);

function fieldRow(field) {
  const info = infoOf(field);
  const also = info.also.slice(0, 2).join(", ");
  let row;
  if (EDIT_NUMBERS[field]) {
    row = editField(info.label, also, numberRow(field));
    if (EDIT_NOTES[field]) row.append(el("p", "edit-note", EDIT_NOTES[field]));
  } else {
    const pick = picker(info, editor.form.picks[field] || [], (ids) => {
      editor.dirty = true;
      editor.form.picks[field] = ids;
      refreshMarks();
    });
    editor.pickers.set(field, pick);
    row = editField(info.label, also, pick.box, pick.id);
  }
  if (!MARKED_BY[field]) row.append(recommendMark(field));
  return row;
}

function drawEditor() {
  const form = editor.form;
  editor.pickers.clear();
  editor.marks.clear();
  const parts = [
    editField("Name", "", textBox("edit-name", form.name, (v) => (form.name = v)), "edit-name"),
    editField("The festival’s page", "so you can check it again", textBox("edit-source", form.source, (v) => (form.source = v)), "edit-source"),
    pasteBox(),
  ];
  for (const group of EDIT_GROUPS) {
    const set = el("fieldset", "edit-group");
    set.append(el("legend", "", group.name), el("p", "edit-hint", group.hint));
    const grid = el("div", "edit-grid");
    grid.append(...group.fields.map(fieldRow));
    set.append(grid);
    if (group.name === "The picture") {
      set.append(
        tick("It has to be a cinema frame, 1.85 flat or 2.39 scope", form.cinema_container, (on) => (form.cinema_container = on)),
        tick("HDR is fine", form.allow_hdr, (on) => (form.allow_hdr = on)),
      );
    }
    parts.push(set);
  }
  parts.push(screenChoice());
  const reminders = textBox("edit-reminders", form.reminders.join("\n"), (v) => (form.reminders = v.split("\n")), "textarea");
  reminders.rows = 3;
  parts.push(editField("Things to check yourself", "one on each line, shown with every result", reminders, "edit-reminders"));
  const error = el("div", "error");
  error.id = "edit-error";
  error.setAttribute("role", "alert");
  error.hidden = true;
  const actions = el("div", "preset-actions");
  const save = el("button", "btn primary", "Save preset");
  save.type = "submit";
  const cancel = el("button", "btn ghost", "Cancel");
  cancel.type = "button";
  cancel.addEventListener("click", leaveEditor);
  actions.append(save, cancel);
  $("#edit-form").replaceChildren(...parts, error, actions);
  refreshMarks();
}

function screenChoice() {
  const set = el("fieldset", "edit-group");
  set.append(el("legend", "", "Where will this file be watched?"));
  for (const [value, text] of [
    ["online", "Online, by a jury or as an upload"],
    ["cinema", "On a cinema screen"],
    ["", "I don’t know"],
  ]) {
    const label = el("label", "radio-line");
    const radio = el("input");
    Object.assign(radio, { type: "radio", name: "edit-screen", value, checked: (editor.form.screen || "") === value });
    radio.addEventListener("change", () => {
      editor.dirty = true;
      editor.form.screen = value || null;
    });
    label.append(radio, ` ${text}`);
    set.append(label);
  }
  return set;
}

function pasteBox() {
  const box = el("section", "paste");
  const text = el("textarea", "edit-text");
  text.id = "edit-paste";
  text.rows = 5;
  text.placeholder = "For example: H.264 in an MP4, 1920 x 1080, 24 or 25 fps, stereo, no bigger than 10 GB";
  const go = el("button", "btn ghost", "Fill in the fields");
  go.type = "button";
  const said = el("div", "paste-said");
  said.setAttribute("role", "status");
  const file = sheetFile(text, go, said);
  go.addEventListener("click", async () => {
    if (!text.value.trim()) {
      text.focus();
      return;
    }
    go.disabled = true;
    try {
      await fillFrom(text, said);
    } catch (err) {
      said.replaceChildren(el("p", "", `Couldn’t read that: ${presetError(err)}`));
    } finally {
      go.disabled = false;
    }
  });
  box.append(
    file,
    editField("Or paste what the festival’s page says", "you can correct the text from a file here too", text, "edit-paste"),
    go,
    said,
  );
  return box;
}

async function fillFrom(text, said) {
  const original = text.value;
  const reading = await api.readSheet(original);
  if (!text.isConnected || !isActive("screen-edit") || text.value !== original) return;
  const form = editor.form;
  const touched = new Set();
  for (const [field, ids] of Object.entries(reading.picks)) {
    editor.pickers.get(field)?.set([...(form.picks[field] || []), ...ids]);
    touched.add(field);
  }
  for (const [key, value] of Object.entries(reading.numbers)) {
    if (value == null) continue;
    const input = $(`#edit-form [data-key=${key}]`);
    input.value = value;
    input.removeAttribute("aria-invalid");
    form.numbers[key] = value;
    touched.add(Object.keys(EDIT_NUMBERS).find((f) => EDIT_NUMBERS[f].some(([k]) => k === key)));
  }
  for (const field of touched) {
    const mark = editor.marks.get(field)?.querySelector("input");
    const on = reading.recommended.includes(field);
    if (mark && mark.checked !== on) mark.click();
  }
  if (touched.size) editor.dirty = true;
  refreshMarks();
  const names = [...touched].map((f) => infoOf(f).label.toLowerCase());
  const line = touched.size
    ? `Filled in ${names.length > 1 ? `${names.slice(0, -1).join(", ")} and ${names.at(-1)}` : names[0]}. Check it below.`
    : "We didn’t recognise anything in that. You can still fill in the fields below.";
  const rules = reading.leftovers.filter((l) => l.rule);
  const rest = reading.leftovers.filter((l) => !l.rule);
  said.replaceChildren(el("p", "paste-done", line));
  if (rules.length) said.append(leftovers("Read these yourself", rules));
  if (rest.length) {
    const more = el("details", "paste-rest");
    more.append(el("summary", "", `${rest.length} other ${rest.length === 1 ? "line" : "lines"} we didn’t use`), leftovers("", rest));
    said.append(more);
  }
}

function leftovers(title, items) {
  const box = el("div", "leftovers");
  if (title) box.append(el("h3", "", title));
  const keeps = [];
  const list = el("ul");
  for (const { text, why } of items) {
    const li = el("li", "", text);
    if (LEFT_WHY[why]) li.append(el("small", "", LEFT_WHY[why]));
    const keep = el("button", "link", "Keep as a reminder");
    keep.type = "button";
    keep.addEventListener("click", () => {
      const reminders = $("#edit-reminders");
      reminders.value = [reminders.value.trim(), text].filter(Boolean).join("\n");
      reminders.dispatchEvent(new Event("input"));
      keep.replaceWith(el("span", "kept", "Kept as a reminder"));
    });
    keeps.push(keep);
    li.append(keep);
    list.append(li);
  }
  box.append(list);
  if (title && keeps.length > 1) {
    const all = el("button", "link", "Keep them all as reminders");
    all.type = "button";
    all.addEventListener("click", () => {
      for (const keep of keeps) if (keep.isConnected) keep.click();
      all.remove();
    });
    box.append(all);
  }
  return box;
}

const EMPTY_FORM = { name: "", source: "", screen: null, reminders: [], recommended: [], picks: {}, numbers: {}, allow_hdr: false, cinema_container: false };

// `from` is the preset to start with; a copy is saved as a new one
async function editPreset(from, copy) {
  const form = from ? await api.presetForm(from.id) : structuredClone(EMPTY_FORM);
  if (copy && from) form.name = `${from.name} (my copy)`;
  Object.assign(editor, { id: from && !copy ? from.id : null, from, form, dirty: false });
  $("#edit-title").textContent = from ? (copy ? "Copy and change" : "Change your preset") : "Make your own preset";
  drawEditor();
  show("screen-edit", from ? "#edit-title" : "#edit-name");
}

async function leaveEditor() {
  if (editor.dirty && !(await confirmSheet("Leave without saving?", "What you changed here will be lost.", "Leave"))) return;
  if (editor.from) showPreset(editor.from.id);
  else showPresetList();
}

async function saveEditor(event) {
  event.preventDefault();
  const form = editor.form;
  const current = () => editor.form === form && isActive("screen-edit");
  const error = $("#edit-error");
  const fail = (text, target) => {
    error.textContent = text;
    error.hidden = false;
    target?.focus();
  };
  error.hidden = true;
  await Promise.all([...editor.pickers.values()].map((p) => p.settle()));
  if (!current()) return;
  const stuck = [...document.querySelectorAll("#edit-form .picker-input")].find((i) => i.value.trim());
  if (stuck) return fail(`We don’t know “${stuck.value.trim()}”. Pick one from the list, or clear it and add it as a reminder.`, stuck);
  const bad = $("#edit-form [aria-invalid]");
  if (bad) return fail(`“${bad.value}” isn’t a number.`, bad);
  if (!form.name.trim()) return fail("Give your preset a name first.", $("#edit-name"));
  try {
    const id = await api.savePreset(form, editor.id);
    await refreshPresets();
    if (current()) showPreset(id);
  } catch (err) {
    if (current()) fail(presetError(err));
  }
}
