"use strict";

const STAGES = {
  probe: "Opening the file…",
  audio: "Listening to the sound…",
  picture: "Watching and listening…",
  rules: "Writing it up…",
  measure: "Measuring the mix…",
  trial: "Trying the graphics card on a few seconds…",
  fix: "Making the fixed copy…",
  recheck: "Checking the fixed copy…",
};

function drawLeader(f) {
  const tenths = f * 10;
  const done = Math.min(9, Math.floor(tenths));
  const num = String(10 - done);
  if ($("#leader-num").textContent !== num) $("#leader-num").textContent = num;
  $("#sweep").setAttribute("d", pie(100, 100, 140, tenths - done));
}

function pie(cx, cy, r, frac) {
  if (frac <= 0) return "";
  const a = frac * Math.PI * 2 - Math.PI / 2;
  const x = cx + r * Math.cos(a);
  const y = cy + r * Math.sin(a);
  const large = frac > 0.5 ? 1 : 0;
  return `M${cx},${cy} L${cx},${cy - r} A${r},${r} 0 ${large} 1 ${x.toFixed(2)},${y.toFixed(2)} Z`;
}

// ADR-0003
const ETA_EASE = 3;
const ETA_SETTLE = 1.5; // the first estimates are rough; take them as they come
const SHOW_EASE = 0.6;

const progress = {
  began: 0,
  shown: 0,
  fraction: 0,
  deadline: null,
  firstHeard: 0,
  lastHeard: 0,
  drawn: 0,
  raf: 0,
  set(p) {
    // a live region re-reads whatever is written to it
    const stage = (state.making === "copy" && p.stage === "fix" ? "Making the copy…" : STAGES[p.stage]) || p.message || "Working…";
    if ($("#checking-stage").textContent !== stage) $("#checking-stage").textContent = stage;
    const now = performance.now();
    if (typeof p.eta === "number" && Number.isFinite(p.eta)) {
      const target = now + Math.max(0, p.eta) * 1000;
      const left = this.deadline === null ? 0 : this.deadline - now;
      if (this.deadline === null) this.firstHeard = now;
      if (this.deadline === null || now - this.firstHeard < ETA_SETTLE * 1000 || Math.abs(target - this.deadline) > 0.5 * Math.max(left, 5000)) {
        this.deadline = target;
      } else {
        const k = 1 - Math.exp(-(now - this.lastHeard) / 1000 / ETA_EASE);
        this.deadline += (target - this.deadline) * k;
      }
      this.lastHeard = now;
    }
    this.fraction = Math.max(this.fraction, p.fraction || 0);
  },
  // hold the display below 100% until the result arrives, even if the estimate runs out
  target(now) {
    let f = this.fraction;
    if (this.deadline !== null && this.deadline > this.began) {
      f = Math.max(f, (now - this.began) / (this.deadline - this.began));
    }
    return Math.min(0.99, f);
  },
  // one frame: what's shown eases towards the target and never goes back.
  // the bar, the percentage and the leader all draw from it
  frame(now) {
    const dt = Math.max(0, now - this.drawn) / 1000;
    this.drawn = now;
    const gap = this.target(now) - this.shown;
    if (gap > 0) this.shown += gap * (1 - Math.exp(-dt / SHOW_EASE));
    const f = this.shown;
    const pct = Math.floor(f * 100);
    $("#bar-fill").style.width = (f * 100).toFixed(2) + "%";
    $("#bar").setAttribute("aria-valuenow", String(pct));
    const eta = this.deadline === null ? `${pct}%` : `${pct}% · ${timeLeft((this.deadline - now) / 1000)}`;
    if ($("#checking-eta").textContent !== eta) {
      $("#checking-eta").textContent = eta;
      $("#bar").setAttribute("aria-valuetext", eta);
    }
    drawLeader(f);
    this.raf = requestAnimationFrame((t) => this.frame(t));
  },
  reset(file) {
    this.stop();
    firstLook.clear();
    this.began = performance.now();
    this.shown = 0;
    this.fraction = 0;
    this.deadline = null;
    $("#checking-file").textContent = file;
    $("#checking-note").hidden = true;
    this.set({ stage: "probe", fraction: 0 });
    this.drawn = this.began;
    this.raf = requestAnimationFrame((t) => this.frame(t));
  },
  stop() {
    cancelAnimationFrame(this.raf);
  },
};

const firstLook = {
  show(findings) {
    const worth = findings.filter((f) => f.severity !== "info").slice(0, 6);
    const list = $("#first-look-list");
    list.replaceChildren();
    for (const f of worth) {
      const li = document.createElement("li");
      li.dataset.severity = f.severity;
      li.textContent = f.title;
      list.append(li);
    }
    $("#first-look").hidden = worth.length === 0;
  },
  clear() {
    $("#first-look-list").replaceChildren();
    $("#first-look").hidden = true;
  },
};

function timeLeft(s) {
  if (s < 5) return "Almost done";
  if (s < 55) return `About ${Math.ceil(s / 5) * 5} seconds left`;
  if (s < 90) return "About a minute left";
  if (s < 600) {
    const halves = Math.round(s / 30);
    const whole = Math.floor(halves / 2);
    return `About ${whole}${halves % 2 ? "½" : ""} minutes left`;
  }
  if (s < 3600) return `About ${Math.round(s / 60)} minutes left`;
  const m = Math.round(s / 300) * 5;
  const h = Math.floor(m / 60);
  const rest = m % 60;
  return `About ${h} hour${h > 1 ? "s" : ""}${rest ? ` ${rest} minutes` : ""} left`;
}

function note(text) {
  const el = $("#checking-note");
  el.textContent = text;
  el.hidden = !text;
}
