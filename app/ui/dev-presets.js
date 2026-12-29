"use strict";

// browser preview only: a few presets in memory and a plain name search in
// place of the core's matching
(function () {
  if (!window.PreflightDev) return;
  const { api } = window.PreflightDev;
  const choice = (id, name, ...also) => ({ id, name, also });
  const codecs = [
    choice("h264", "H.264", "AVC", "x264", "MPEG-4 Part 10"),
    choice("prores-422-hq", "ProRes 422 HQ", "Apple ProRes HQ", "ProRes HQ"),
    choice("prores", "ProRes (any kind)", "ProRes", "Apple ProRes"),
  ];
  const sizes = [choice("1920x1080", "1920 x 1080", "Full HD", "1080p"), choice("3840x2160", "3840 x 2160", "4K UHD", "2160p")];
  const row = (field, label, also, choices = []) => ({ field, label, also, choices });
  const vocabulary = [
    row("file-type", "File type", ["container", "wrapper"], [choice("mp4", "MP4", ".mp4"), choice("mov", "QuickTime", ".mov", "MOV")]),
    row("video-codec", "Video codec", ["video format", "compression"], codecs),
    row("also-accepted", "Other video codecs they take", ["also accepted"], codecs),
    row("resolution", "Resolution", ["frame size", "picture size"], sizes),
    row("smallest-resolution", "Smallest resolution", ["minimum", "at least"], sizes),
    row("largest-resolution", "Largest resolution", ["maximum", "up to"], sizes),
    row("frame-rate", "Frame rate", ["fps", "frames per second"], [choice("24", "24 fps", "24p"), choice("25", "25 fps", "25p", "PAL")]),
    row("scan", "Scan", ["scanning method", "field order"], [choice("progressive", "Progressive")]),
    row("bitrate", "Video bitrate", ["data rate", "Mbps"]),
    row("file-size", "Largest file size", ["maximum size", "GB"]),
    row("audio-codec", "Audio codec", ["sound format", "audio format"], [choice("aac", "AAC", "AAC-LC"), choice("pcm", "Uncompressed (PCM)", "Linear PCM", "WAV")]),
    row("channels", "Audio channels", ["layout", "sound mix"], [choice("stereo", "Stereo", "2.0"), choice("5.1", "5.1", "surround")]),
    row("sample-rate", "Sample rate", ["sampling rate", "kHz"], [choice("48000", "48 kHz", "48k")]),
    row("loudness", "Loudness", ["LUFS", "LKFS"]),
    row("true-peak", "Highest true peak", ["dBTP", "maximum peak"]),
  ];
  const blank = { source: "", screen: null, reminders: [], recommended: [], picks: {}, numbers: {}, allow_hdr: false, cinema_container: false };
  const forms = new Map();
  const infos = new Map();
  let made = 0;

  function put(id, form, info) {
    forms.set(id, { ...structuredClone(blank), ...structuredClone(form) });
    const numbers = { "file-size": ["max_gb", "GB"], bitrate: ["max_mbps", "Mb/s"], loudness: ["target_lufs", "LUFS"], "true-peak": ["max_true_peak_dbtp", "dBTP"] };
    const asks = vocabulary.map(({ field, label, choices }) => {
      const [key, unit] = numbers[field] || [];
      const n = form.numbers?.[key];
      return {
        field,
        label,
        names: (form.picks?.[field] || []).map((p) => choices.find((c) => c.id === p) || { name: p, also: [] }),
        text: n == null ? null : `${n} ${unit}`,
        recommended: !!form.recommended?.includes(field),
      };
    });
    infos.set(id, { id, name: form.name, source: form.source || null, reminders: form.reminders || [], asks, kind: "own", ...info });
  }

  put(
    "berlinale-screener",
    {
      name: "Berlinale: selection screener",
      source: "https://www.berlinale.de/en/",
      reminders: ["English subtitles burned into the picture"],
      recommended: ["resolution"],
      picks: { "file-type": ["mp4"], "video-codec": ["h264"], resolution: ["1920x1080"], "frame-rate": ["24", "25"], channels: ["stereo"] },
      numbers: { max_gb: 10 },
    },
    { kind: "festival", summary: "The file you upload to be considered", edition: "2027", covers: "All films", read_on: "2026-12-29" },
  );
  put("filmfreeway", { name: "FilmFreeway: upload", picks: { "video-codec": ["h264"] }, numbers: { max_gb: 20 } }, { kind: "upload", summary: "The upload route for thousands of festivals" });
  put("festival-master", { name: "Festival master (for DCP)", picks: { "video-codec": ["prores"] }, numbers: { target_lufs: -23 } }, { kind: "guide", summary: "The file a lab turns into a DCP" });

  const search = (field, text) => {
    const plain = (s) => s.toLowerCase().replace(/[^a-z0-9]/g, "");
    const typed = plain(text);
    const choices = vocabulary.find((f) => f.field === field).choices;
    const suggestions = choices.filter((c) => [c.name, ...c.also].some((n) => plain(n).includes(typed))).map((c) => c.id);
    const exact = choices.find((c) => [c.name, ...c.also].some((n) => plain(n) === typed));
    return { ids: exact ? [exact.id] : [], suggestions };
  };

  Object.assign(api, {
    presets: async () => [...infos.values()],
    vocabulary: async () => vocabulary,
    presetForm: async (id) => structuredClone(forms.get(id)),
    savePreset: async (form, id) => {
      const key = id || `my-${(made += 1)}`;
      put(key, form);
      return key;
    },
    deletePreset: async (id) => infos.delete(id),
    exportPreset: async () => {},
    importPreset: async () => "berlinale-screener",
    matchChoice: async (field, text) => search(field, text),
    readSheet: async (text) => ({
      picks: /264/.test(text) ? { "video-codec": ["h264"] } : {},
      numbers: {},
      recommended: [],
      leftovers: [{ text, why: "partly-read", rule: true }],
    }),
    openSource: async () => {},
    pickPreset: async () => "/home/you/shared.toml",
    pickSheet: async () => {
      throw new Error("Open the desktop app to read a rules file. You can paste text below in this preview.");
    },
    pickPresetTarget: async (name) => `/home/you/${name}.toml`,
  });
})();
