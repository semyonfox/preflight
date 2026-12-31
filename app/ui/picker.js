"use strict";

let pickers = 0;

// the one field that takes both typing and picking: what's chosen sits in it
// as chips, and any name the festival uses for a thing finds it
function picker(info, chosen, changed) {
  const id = `pick-${(pickers += 1)}`;
  const box = el("div", "picker");
  const chips = el("span", "chips");
  const input = el("input", "picker-input");
  const list = el("ul", "picker-list");
  Object.assign(input, { type: "text", id, spellcheck: false });
  input.setAttribute("role", "combobox");
  input.setAttribute("aria-controls", `${id}-list`);
  input.setAttribute("aria-autocomplete", "list");
  input.setAttribute("aria-expanded", "false");
  list.id = `${id}-list`;
  list.setAttribute("role", "listbox");
  list.hidden = true;
  let ids = [...chosen];
  let at = -1;
  let asked = 0;

  const nameOf = (pick) => info.choices.find((c) => c.id === pick)?.name || pick.replace(/^(\d+)x(\d+)$/, "$1 x $2");

  function draw() {
    chips.replaceChildren(
      ...ids.map((pick) => {
        const chip = el("span", "chip", nameOf(pick));
        const off = el("button", "chip-off", "×");
        off.type = "button";
        off.setAttribute("aria-label", `Remove ${nameOf(pick)}`);
        off.addEventListener("click", () => {
          set(ids.filter((i) => i !== pick));
          input.focus();
        });
        chip.append(off);
        return chip;
      }),
    );
    input.placeholder = ids.length ? "" : "Type or pick";
  }

  function set(next) {
    ids = [...new Set(next)];
    draw();
    changed(ids);
  }

  function close() {
    asked += 1;
    list.hidden = true;
    at = -1;
    input.setAttribute("aria-expanded", "false");
    input.removeAttribute("aria-activedescendant");
  }

  function mark(next) {
    const options = [...list.querySelectorAll("[role=option]")];
    if (!options.length) return;
    at = (next + options.length) % options.length;
    options.forEach((o, i) => o.setAttribute("aria-selected", String(i === at)));
    input.setAttribute("aria-activedescendant", options[at].id);
    options[at].scrollIntoView({ block: "nearest" });
  }

  function take(picks) {
    input.value = "";
    set([...ids, ...picks]);
    close();
  }

  function open(suggestions, typed) {
    const options = suggestions
      .filter((s) => !ids.includes(s))
      .map((s, i) => {
        const choice = info.choices.find((c) => c.id === s);
        const option = el("li", "", choice.name);
        option.id = `${id}-${i}`;
        option.setAttribute("role", "option");
        option.dataset.id = s;
        if (choice.also.length) option.append(" ", el("small", "", choice.also.slice(0, 3).join(", ")));
        // before the blur, which closes the list
        option.addEventListener("mousedown", (e) => {
          e.preventDefault();
          take([s]);
        });
        return option;
      });
    if (!options.length && typed) options.push(el("li", "none", "We don't know that one. Try another name for it."));
    list.replaceChildren(...options);
    list.hidden = !options.length;
    input.setAttribute("aria-expanded", String(!list.hidden));
    at = -1;
    if (typed && options.length && suggestions.length) mark(0);
  }

  async function match(text, commit) {
    close();
    if (!text) {
      if (!commit) open(info.choices.map((c) => c.id), false);
      return;
    }
    const mine = asked;
    const found = await api.matchChoice(info.field, text);
    if (mine !== asked || !input.isConnected) return;
    if (commit && found.ids.length) take(found.ids);
    else if (document.activeElement === input) open(found.suggestions, true);
  }

  const look = () => match(input.value.trim(), false);
  // what's typed counts when you leave the field, if we know what it is
  const settle = () => match(input.value.trim(), true);

  input.addEventListener("input", look);
  input.addEventListener("focus", look);
  input.addEventListener("click", () => list.hidden && look());
  input.addEventListener("blur", settle);
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (list.hidden) look();
      else mark(at + (e.key === "ArrowDown" ? 1 : -1));
    } else if (e.key === "Enter") {
      e.preventDefault();
      const option = list.querySelectorAll("[role=option]")[at];
      if (option && !list.hidden) take([option.dataset.id]);
      else settle();
    } else if (e.key === "Escape") {
      if (!list.hidden) e.preventDefault();
      close();
    } else if (e.key === "Backspace" && !input.value && ids.length) {
      set(ids.slice(0, -1));
    }
  });
  // "ProRes 422 HQ or DNxHR, 24 fps" pasted into one field fills all it can
  input.addEventListener("paste", (e) => {
    const text = e.clipboardData?.getData("text").trim();
    if (!text) return;
    e.preventDefault();
    input.value = text.replace(/\s+/g, " ");
    match(text, true);
  });
  box.addEventListener("click", (e) => {
    if (e.target === box || e.target === chips) input.focus();
  });
  box.append(chips, input, list);
  draw();
  return { box, id, set, settle };
}
