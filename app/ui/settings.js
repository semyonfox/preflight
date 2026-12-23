"use strict";

const VIDEO_HINTS = {
  auto: "ProRes 422 HQ for a festival master, H.264 for a screener link.",
  "prores-hq": "What labs ask for. About 1 GB a minute at 1080p.",
  prores: "Most festivals accept it. About two thirds the size of HQ.",
  "prores-lt": "Still edit-quality, under half the size of HQ. Check the festival takes LT.",
  "dnxhr-hq": "Avid's master format. Some festivals only list ProRes, so check first.",
  h264: "Small and plays anywhere. A master copy loses a little detail.",
  hevc: "About half the size of H.264 for the same quality, but older computers and some festival portals can't play it.",
};

const settings = {
  open() {
    const o = state.output;
    $("#set-video").value = o.video;
    $("#set-sound").value = o.sound;
    $("#set-file-type").value = o.file_type;
    for (const r of document.querySelectorAll("#settings input[name=quality]")) r.checked = r.value === o.quality;
    this.folder = o.folder;
    $("#set-gpu").checked = state.gpu;
    this.sync();
    // a dialog keeps its last returnValue, and Escape doesn't reset it
    $("#settings").returnValue = "";
    $("#settings").showModal();
  },
  sync() {
    const video = $("#set-video").value;
    $("#set-video-hint").textContent = VIDEO_HINTS[video] || "";
    const crf = video === "h264" || video === "hevc" || video === "auto";
    $("#set-quality-field").disabled = !crf;
    const mp4Blocked = !["auto", "h264", "hevc"].includes(video) || $("#set-sound").value === "pcm";
    $("#set-file-hint").textContent =
      $("#set-file-type").value === "mp4" && mp4Blocked
        ? "MP4 can't hold ProRes, DNxHR or uncompressed sound, so those still come out as .mov."
        : $("#set-file-type").value === "auto"
          ? "MP4 for a web screener made from an MP4, .mov for everything else."
          : "";
    const folder = this.folder;
    $("#set-folder").textContent = folder || "none chosen";
    for (const r of document.querySelectorAll("#settings input[name=where]")) {
      r.checked = r.value === (folder ? "folder" : "beside");
    }
  },
  read() {
    const quality = document.querySelector("#settings input[name=quality]:checked");
    const where = document.querySelector("#settings input[name=where]:checked");
    return {
      video: $("#set-video").value,
      quality: quality ? quality.value : "high",
      sound: $("#set-sound").value,
      file_type: $("#set-file-type").value,
      folder: where && where.value === "folder" ? this.folder : null,
    };
  },
  async save() {
    state.output = this.read();
    localStorage.setItem("preflight.output", JSON.stringify(state.output));
    state.gpu = $("#set-gpu").checked;
    localStorage.setItem("preflight.gpu", state.gpu ? "auto" : "off");
    if (state.outcome && $("#screen-result").hasAttribute("data-active")) {
      try {
        await replan();
        renderResult();
      } catch (err) {
        alertBanner(friendlyError(err, "fix"));
      }
    }
  },
  wire() {
    $("#settings-open").addEventListener("click", () => this.open());
    $("#fix-settings").addEventListener("click", () => {
      $("#fix-sheet").close("cancel");
      this.reopenFix = true;
      this.open();
    });
    for (const id of ["#set-video", "#set-sound", "#set-file-type"]) {
      $(id).addEventListener("change", () => this.sync());
    }
    for (const r of document.querySelectorAll("#settings input[name=where]")) {
      r.addEventListener("change", () => {
        if (r.value === "beside" && r.checked) this.folder = null;
        if (r.value === "folder" && r.checked && !this.folder) this.pick();
        this.sync();
      });
    }
    $("#set-folder-pick").addEventListener("click", () => this.pick());
    $("#settings-reset").addEventListener("click", () => {
      $("#set-video").value = "auto";
      $("#set-sound").value = "auto";
      $("#set-file-type").value = "auto";
      for (const r of document.querySelectorAll("#settings input[name=quality]")) r.checked = r.value === "high";
      $("#set-gpu").checked = true;
      this.folder = null;
      this.sync();
    });
    $("#settings").addEventListener("close", async () => {
      if ($("#settings").returnValue === "done") await this.save();
      if (this.reopenFix) {
        this.reopenFix = false;
        if (state.outcome) openFixSheet();
      }
    });
  },
  async pick() {
    try {
      const picked = await api.pickFolder();
      if (picked) this.folder = Array.isArray(picked) ? picked[0] : picked;
    } catch {
      // closing the picker isn't an error
    }
    this.sync();
  },
  folder: null,
  reopenFix: false,
};
