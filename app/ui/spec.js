"use strict";

function renderSpec() {
  const { report: r, timecodes } = state.outcome;
  const f = r.file;
  const v = f.video;
  const rows = [
    ["File", baseName(f.path)],
    ["Length", timecodes.length],
    ["Size", fileSize(f.size_bytes)],
    ["Container", containerName(f)],
  ];
  if (v) {
    rows.push(
      ["Video", [codecName(v.codec), v.profile].filter(Boolean).join(" · ")],
      ["Picture size", `${v.width} × ${v.height}`],
      ["Frame rate", fpsText(v.frame_rate) + " fps"],
      ["Bitrate", v.bit_rate ? (v.bit_rate / 1e6).toFixed(1) + " Mb/s" : "not stated"],
      ["Colour", colourName(v)],
      ["Scan", v.field_order || "unknown"],
      ["Timecodes", timecodes.count],
    );
    if (v.closed_captions) rows.push(["Captions", "inside the picture stream"]);
  } else {
    rows.push(["Video", "none"]);
  }
  f.audio.forEach((a, i) => {
    rows.push([
      f.audio.length > 1 ? `Audio ${i + 1}` : "Audio",
      `${codecName(a.codec)} · ${a.layout || a.channels + " channels"} · ${(a.sample_rate / 1000).toString()} kHz${a.bits_per_sample ? " · " + a.bits_per_sample + " bit" : ""}`,
    ]);
  });

  for (const t of f.subtitles || []) {
    rows.push(["Subtitles", `${t.codec}${t.language ? " · " + t.language : ""} · a separate track`]);
  }

  const box = $("#spec");
  box.replaceChildren();
  box.append(table(rows));

  const a = r.audio;
  if (a) {
    const l = a.loudness;
    const h = document.createElement("h4");
    h.textContent = "Sound";
    box.append(h);
    const lrows = [
      ["Loudness (whole film)", l.integrated_lufs == null ? "silent" : l.integrated_lufs.toFixed(1) + " LUFS"],
      ["Loudness range", l.range_lu == null ? "–" : l.range_lu.toFixed(1) + " LU"],
      ["Highest true peak", db(l.true_peak_dbtp, "dBTP")],
      ["Highest sample", db(l.sample_peak_dbfs, "dBFS")],
    ];
    if (a.channels.stereo) {
      const s = a.channels.stereo;
      lrows.push(["Left and right", `${stereoName(s.kind)}, ${leanName(s.balance_db)} (correlation ${s.correlation.toFixed(2)})`]);
    }
    box.append(table(lrows));
    if (l.short_term && l.short_term.length > 1) {
      // the points are on the file's clock, which a late sound start moves
      box.append(loudnessGraph(l.short_term, r.preset.target_lufs, (a.start || 0) + a.duration));
      const caption = document.createElement("p");
      caption.className = "loud-caption";
      caption.textContent = "LUFS, short-term. The dashed line is the target.";
      box.append(caption);
    }
  }
}

function table(rows) {
  const t = document.createElement("table");
  for (const [k, v] of rows) {
    const tr = document.createElement("tr");
    const th = document.createElement("th");
    th.textContent = k;
    const td = document.createElement("td");
    td.textContent = v;
    tr.append(th, td);
    t.append(tr);
  }
  return t;
}

function loudnessGraph(points, target, duration) {
  const W = 760, H = 180, top = 10, bottom = 10, left = 40;
  const lo = -40, hi = 0;
  const y = (lufs) => top + ((hi - Math.max(lo, Math.min(hi, lufs))) / (hi - lo)) * (H - top - bottom);
  const span = Math.max(duration || points[points.length - 1].t, 1);
  const x = (t) => left + (t / span) * (W - left - 4);
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", `0 0 ${W} ${H}`);
  svg.setAttribute("role", "img");
  svg.setAttribute("aria-label", "Loudness over time");
  for (const v of [-40, -30, -20, -10, 0]) {
    const g = document.createElementNS(ns, "line");
    g.setAttribute("x1", left); g.setAttribute("x2", W);
    g.setAttribute("y1", y(v)); g.setAttribute("y2", y(v));
    g.setAttribute("class", "loud-grid");
    const tx = document.createElementNS(ns, "text");
    tx.setAttribute("x", 0); tx.setAttribute("y", y(v) + 5);
    tx.setAttribute("class", "loud-label");
    tx.textContent = String(v);
    svg.append(g, tx);
  }
  if (target != null) {
    const t = document.createElementNS(ns, "line");
    t.setAttribute("x1", left); t.setAttribute("x2", W);
    t.setAttribute("y1", y(target)); t.setAttribute("y2", y(target));
    t.setAttribute("class", "loud-target");
    svg.append(t);
  }
  let d = "";
  let pen = false;
  for (const p of points) {
    if (p.lufs == null || !Number.isFinite(p.lufs)) { pen = false; continue; }
    d += (pen ? "L" : "M") + x(p.t).toFixed(1) + "," + y(p.lufs).toFixed(1);
    pen = true;
  }
  const path = document.createElementNS(ns, "path");
  path.setAttribute("d", d);
  path.setAttribute("class", "loud-line");
  svg.append(path);
  return svg;
}

function db(v, unit) {
  if (!Number.isFinite(v)) return "silent";
  const r = Math.abs(v) < 0.05 ? 0 : v;
  return `${r.toFixed(1)} ${unit}`;
}

const CODECS = {
  prores: "Apple ProRes",
  dnxhd: "Avid DNxHD/DNxHR",
  h264: "H.264",
  hevc: "H.265 (HEVC)",
  av1: "AV1",
  vp9: "VP9",
  mpeg4: "MPEG-4",
  mpeg2video: "MPEG-2",
  aac: "AAC (compressed)",
  opus: "Opus (compressed)",
  mp3: "MP3 (compressed)",
  ac3: "Dolby Digital (AC-3)",
  eac3: "Dolby Digital Plus",
  flac: "FLAC (lossless)",
};

function codecName(codec) {
  if (CODECS[codec]) return `${CODECS[codec]} [${codec}]`;
  if (/^pcm_/.test(codec)) return `Uncompressed PCM [${codec}]`;
  return codec;
}

function containerName(f) {
  const ext = String(f.path).split(".").pop().toLowerCase();
  const fmt = f.container || "";
  if (/mov/.test(fmt) && ext === "mov") return "QuickTime (.mov)";
  if (/mp4/.test(fmt) && (ext === "mp4" || ext === "m4v")) return "MP4";
  if (/matroska|webm/.test(fmt)) return ext === "webm" ? "WebM" : "Matroska (.mkv)";
  if (/mxf/.test(fmt)) return "MXF";
  return fmt;
}

function colourName(v) {
  const tags = [v.color_primaries, v.color_transfer, v.color_space];
  if (tags.every((t) => t === "bt709")) return "Rec.709 (standard HD)";
  if (tags.every((t) => !t)) return "not labelled";
  return tags.map((t) => t || "not labelled").join(" / ") + (v.color_range === "pc" ? " · full range" : "");
}

function stereoName(kind) {
  return (
    {
      stereo: "normal stereo",
      "dual-mono": "the same on both sides",
      "phase-inverted": "one side upside down",
    }[kind] || kind
  );
}

// a dead side reads as the analyser's silence floor, 90-odd dB, which the
// silent channel card already explains
function leanName(db) {
  if (db == null || Math.abs(db) < 0.5) return "even";
  if (Math.abs(db) > 60) return db > 0 ? "right silent" : "left silent";
  return `${db > 0 ? "left" : "right"} ${Math.abs(db).toFixed(1)} dB louder`;
}

function fpsText(fr) {
  return String(Number((fr.num / fr.den).toFixed(3)));
}

function fileSize(bytes) {
  const gib = bytes / 1024 ** 3;
  return gib >= 1 ? gib.toFixed(2) + " GB" : (bytes / 1024 ** 2).toFixed(1) + " MB";
}
