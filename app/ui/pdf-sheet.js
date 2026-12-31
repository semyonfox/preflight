"use strict";

function pdfSheet(base64) {
  return new Promise((resolve, reject) => {
    let worker;
    try {
      worker = new Worker("pdf-sheet-worker.mjs", { type: "module" });
    } catch {
      reject(new Error("The PDF reader couldn’t start. Paste the rules below instead."));
      return;
    }
    const finish = (error, text) => {
      clearTimeout(timer);
      worker.terminate();
      if (error) reject(new Error(error));
      else resolve(text);
    };
    const timer = setTimeout(() => finish("Reading that PDF took too long. Paste just the relevant rules below."), 10000);
    worker.onmessage = ({ data }) => {
      if (data.type === "preflight-sheet") finish(data.error, data.text);
    };
    worker.onerror = () => finish("We couldn’t read that PDF. Try another copy, or paste the rules below.");
    try {
      const raw = atob(base64);
      const bytes = Uint8Array.from(raw, (c) => c.charCodeAt(0));
      worker.postMessage(bytes, [bytes.buffer]);
    } catch {
      finish("We couldn’t read that PDF. Try another copy, or paste the rules below.");
    }
  });
}
