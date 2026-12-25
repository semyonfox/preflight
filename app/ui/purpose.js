"use strict";

// what someone said is meant to be there, for each film
const onPurpose = {
  KEEP: 50,
  films() {
    try {
      const saved = JSON.parse(localStorage.getItem("preflight.purpose") || "[]");
      return new Map(Array.isArray(saved) ? saved : []);
    } catch {
      return new Map();
    }
  },
  // the timecodes are in the key, so a changed film brings the problem back
  key: (finding, labels) => [finding.check, finding.title, ...labels].join("|"),
  forFilm(path) {
    return new Set(this.films().get(path) || []);
  },
  set(path, key, on) {
    const films = this.films();
    const keys = this.forFilm(path);
    if (on) keys.add(key);
    else keys.delete(key);
    films.delete(path);
    if (keys.size) films.set(path, [...keys]);
    localStorage.setItem("preflight.purpose", JSON.stringify([...films].slice(-this.KEEP)));
  },
};
