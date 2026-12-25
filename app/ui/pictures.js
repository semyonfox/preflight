"use strict";

// frames for the cards, one at a time so a big film doesn't start a dozen reads at once
const pictures = {
  film: null,
  seen: new Map(),
  waiting: [],
  busy: false,
  reset(film) {
    this.film = film;
    this.seen = new Map();
    this.waiting = [];
  },
  get(seconds, first) {
    const key = seconds.toFixed(3);
    if (!this.seen.has(key)) {
      const picture = new Promise((resolve, reject) => {
        const job = { film: this.film, seconds, resolve, reject };
        if (first) this.waiting.unshift(job);
        else this.waiting.push(job);
      });
      this.seen.set(key, picture);
      this.next();
    }
    return this.seen.get(key);
  },
  async next() {
    if (this.busy) return;
    this.busy = true;
    for (let job = this.waiting.shift(); job; job = this.waiting.shift()) {
      await api.frame(job.film, job.seconds).then(job.resolve, job.reject);
    }
    this.busy = false;
  },
  fill(box, seconds, alt, first = false) {
    box.textContent = "Grabbing the frame…";
    this.get(seconds, first).then(
      (url) => {
        const img = document.createElement("img");
        img.alt = alt;
        img.src = url;
        box.replaceChildren(img);
      },
      () => { box.textContent = "Couldn't grab that frame"; },
    );
  },
};

const SOUND_CHECKS = new Set([
  "audio-codec", "sample-rate", "channel-layout", "multiple-audio-streams", "clipping", "true-peak", "loudness",
  "loudness-range", "silent-channel", "channel-correlation", "channel-balance", "one-sided", "surround", "dropouts",
  "audio-bitrate", "hum", "sound-sync", "dc-offset", "test-tone",
]);

const ICONS = {
  sound: "M4 14v4M9 9v14M14 4v24M19 10v12M24 7v18M29 14v4",
  picture: "M3 6h26v20H3zM9 6v20M23 6v20M3 11h6M3 16h6M3 21h6M23 11h6M23 16h6M23 21h6",
};

function icon(finding) {
  const NS = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(NS, "svg");
  svg.setAttribute("viewBox", "0 0 32 32");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(NS, "path");
  path.setAttribute("d", SOUND_CHECKS.has(finding.check) ? ICONS.sound : ICONS.picture);
  path.setAttribute("fill", "none");
  path.setAttribute("stroke", "currentColor");
  path.setAttribute("stroke-width", "2");
  path.setAttribute("stroke-linecap", "round");
  svg.append(path);
  return svg;
}
