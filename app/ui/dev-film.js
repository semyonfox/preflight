"use strict";

// the made-up film behind the sample results: its pictures, and the faults you can see in them
window.PreflightDevFilm = (() => {
  const GAP = [250.28, 250.52];
  const STRAY = [409.88, 409.92];
  const SCENES = [
    "<rect width='176' height='99' fill='#1d3048'/><path d='M0 70h176v29H0z' fill='#0a1320'/><path d='M52 70l8-14h60l10 14z' fill='#070c14'/><path d='M72 56V44h26v12z' fill='#070c14'/><circle cx='80' cy='50' r='1.8' fill='#ffd88a'/><circle cx='90' cy='50' r='1.8' fill='#ffd88a'/><circle cx='140' cy='20' r='7' fill='#dfe8f2'/>",
    "<rect width='176' height='99' fill='#6b5a50'/><path d='M0 74h176v25H0z' fill='#1c1a1a'/><path d='M0 58h176v2H0zM20 58v18M60 58v18M100 58v18M140 58v18' stroke='#1c1a1a' stroke-width='2.4'/><circle cx='112' cy='38' r='8' fill='#141212'/><path d='M98 76c0-20 4-28 14-28s14 8 14 28z' fill='#141212'/>",
    "<rect width='176' height='99' fill='#7b8199'/><circle cx='122' cy='62' r='13' fill='#ffd9a6'/><path d='M0 66h176v33H0z' fill='#35425c'/><path d='M20 66l5-8h26l6 8z' fill='#1d2536'/>",
  ];
  const within = (t, [start, end]) => t >= start - 0.001 && t < end - 0.001;

  return {
    frame(seconds) {
      const black = within(seconds, GAP) || within(seconds, STRAY);
      const scene = SCENES[[GAP[0], STRAY[0]].filter((cut) => seconds > cut).length];
      const art = black ? "<rect width='176' height='99'/>" : scene;
      return "data:image/svg+xml;utf8," + encodeURIComponent(`<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 176 99'>${art}</svg>`);
    },
    findings: [
      {
        check: "black-frames",
        severity: "warn",
        title: "Gap in the timeline",
        detail: "Picture and sound both drop out together, 1 time: 00:04:10:07–00:04:10:13.",
        why: "Black with total silence mid-film is almost always an empty gap between clips, and a cinema audience notices it.",
        fix: "Close the gap or put the missing clip back at those timecodes.",
        ranges: [{ start: GAP[0], end: GAP[1] }],
      },
      {
        check: "stray-frames",
        severity: "warn",
        title: "Single stray frame",
        detail: "A frame that doesn't match the shots either side: 00:06:49:22–00:06:49:23.",
        why: "One leftover frame from a trim shows up as a flash. Audiences notice it even when they can't say what it was. If it's a deliberate flash, ignore this.",
        fix: "Click the timecode to see it, then delete that frame in your timeline.",
        ranges: [{ start: STRAY[0], end: STRAY[1] }],
      },
    ],
    timecodes: { [GAP[0]]: "00:04:10:07", [STRAY[0]]: "00:06:49:22" },
    guides: {
      "black-frames": {
        resolve: ["Jump to the timecode on the Edit page. A gap between clips renders as black.", "Right-click the gap > Ripple Delete, or put the missing clip back."],
      },
      "stray-frames": {
        resolve: ["On the Edit page, put the playhead there and step with the Left and Right arrow keys.", "Zoom into the timeline until you can see the one-frame clip, select it and press Shift+Backspace (Ripple Delete)."],
      },
    },
  };
})();
