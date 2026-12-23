"use strict";

function errorNodes(e) {
  const p = document.createElement("p");
  p.textContent = e.text;
  const nodes = [p];
  if (e.detail && e.detail !== e.text) {
    const d = document.createElement("details");
    d.className = "error-detail";
    const summary = document.createElement("summary");
    summary.textContent = "Details for whoever helps you";
    const pre = document.createElement("pre");
    pre.textContent = e.detail;
    d.append(summary, pre);
    nodes.push(d);
  }
  return nodes;
}

function showStartError(e) {
  const el = $("#start-error");
  el.replaceChildren(...(e ? errorNodes(e) : []));
  el.hidden = !e;
}

function isCancel(err) {
  return err?.code === "cancelled";
}

// the same write failure needs different advice for a copy and a report
function friendlyError(err, context = "check") {
  const raw = String(err && err.message ? err.message : err).trim();
  const plain = (text) => ({ text, detail: raw });
  const where = state.output.folder ? `your fixed-copies folder (${state.output.folder})` : "the folder the film is in";
  if (/not found|ToolNotFound/i.test(raw) && /ffmpeg|ffprobe/i.test(raw)) {
    return plain("Preflight couldn't find its video engine (ffmpeg). Reinstall the app, or install ffmpeg and try again.");
  }
  if (/still picture, not a film/i.test(raw)) {
    return plain("That looks like a still picture, not a film. Drop the video file you exported instead.");
  }
  if (/stopped unexpectedly/i.test(raw)) {
    return plain("Something inside Preflight went wrong. Try again, and if it happens again, send the details below to whoever looks after the app.");
  }
  if (/can't hold files this big|File too large|EFBIG|os error 27/i.test(raw)) {
    return plain("The drive the copy goes to can't hold a file this big. It's probably formatted FAT32, which stops at 4 GB. Choose a fixed-copies folder on another drive in Settings.");
  }
  if (/No space left|ENOSPC|disk full|filled up|os error 28/i.test(raw)) {
    return plain(
      context === "check"
        ? "Your disk is full. Free up some space and try again."
        : `The drive filled up. The copy goes in ${where}. Free some space there, or choose a folder on another drive in Settings.`,
    );
  }
  if (/isn't there any more/i.test(raw)) {
    return plain("The folder for fixed copies isn't there any more. Choose another one in Settings.");
  }
  if (/Permission denied|EACCES|read-only|os error 13|os error 30/i.test(raw)) {
    if (context === "check") return plain("Preflight can't open that file. Copy it to a folder on this computer, like Documents, and try again.");
    if (context === "report") return plain("Preflight can't save the report next to the film or in Documents. Check you can save files in those folders.");
    return plain(`Preflight can't write to ${where}. Choose a folder you can save in, in Settings.`);
  }
  if (/No such file|os error 2\b|ENOENT/i.test(raw)) {
    return plain(
      context === "check"
        ? "That file isn't there any more. It may have been moved or renamed."
        : "The film went missing partway. If it's on a network or USB drive, copy it to this computer and try again.",
    );
  }
  if (/Invalid data|could not find codec|moov atom/i.test(raw)) {
    return plain("That file couldn't be read as a video. It may be unfinished, damaged, or not a video file. Try exporting it again.");
  }
  const prefix = "couldn't make the fixed copy: ";
  if (context === "fix" && raw.startsWith(prefix)) {
    const why = raw.slice(prefix.length);
    return plain(`The fix didn't work: ${why.charAt(0).toUpperCase()}${why.slice(1)}${/[.!?]$/.test(why) ? "" : "."}`);
  }
  const doing = { check: "checking that file", fix: "making the fixed copy", report: "saving the report" }[context];
  return plain(
    `Something went wrong while ${doing || "working"}. If the film is on a network or USB drive, copy it to this computer and try again.`,
  );
}

function alertBanner(e, kind = "warn") {
  const banner = $("#fixed-banner");
  banner.hidden = false;
  banner.dataset.kind = kind;
  banner.replaceChildren(...errorNodes(e));
}
