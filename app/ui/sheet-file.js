"use strict";

let readingSheet = false;

function sheetFile(text, go, said) {
  const box = el("div", "sheet-file");
  box.id = "sheet-file";
  const choose = el("button", "btn ghost", "Choose a rules file");
  choose.type = "button";
  const status = el("p", "sheet-status");
  status.setAttribute("role", "status");
  editor.importFile = async (paths) => {
    if (readingSheet || go.disabled) {
      status.textContent = "The rules are still being read. Try again in a moment.";
      return;
    }
    if (paths.length !== 1) {
      status.textContent = "Choose one rules file at a time, or paste the rules below.";
      return;
    }
    const save = $("#edit-form [type=submit]");
    readingSheet = true;
    try {
      if (text.value.trim() && !(await confirmSheet("Replace the text?", "The file will replace the text above the fields. Your fields will stay, and anything we recognise will be added.", "Read file"))) return;
      if (!box.isConnected || !isActive("screen-edit")) return;
      const original = text.value;
      save.disabled = choose.disabled = go.disabled = true;
      status.textContent = `Reading ${baseName(paths[0])} on this computer…`;
      box.setAttribute("aria-busy", "true");
      const extracted = await api.importSheet(paths[0]);
      if (!box.isConnected || !isActive("screen-edit")) return;
      if (text.value !== original) {
        status.textContent = "You changed the text while the file was being read. We kept your text. Choose the file again to replace it.";
        return;
      }
      text.value = extracted;
      editor.dirty = true;
      status.textContent = `Read ${baseName(paths[0])}. Check the text and fields. Tables and separate sets of rules may need correcting.`;
      await fillFrom(text, said);
    } catch (err) {
      if (box.isConnected) status.textContent = presetError(err);
    } finally {
      readingSheet = false;
      save.disabled = choose.disabled = go.disabled = false;
      box.removeAttribute("aria-busy");
    }
  };
  choose.addEventListener("click", async () => {
    try {
      const path = await api.pickSheet();
      if (path && box.isConnected) await editor.importFile([path]);
    } catch (err) {
      status.textContent = presetError(err);
    }
  });
  box.append(
    choose,
    el("span", "sheet-hint", " or drop it here"),
    el("p", "sheet-types", "PDF, Word (.docx) or plain text · up to 10 MB"),
    el("p", "sheet-local", "Read on this computer. Nothing is uploaded."),
    status,
  );
  return box;
}
