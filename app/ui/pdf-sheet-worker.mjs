import * as pdfjs from "./vendor/pdfjs/pdf.min.mjs";
import { WorkerMessageHandler } from "./vendor/pdfjs/pdf.worker.min.mjs";

// the whole parser lives in this worker, so terminating it stops all its work
globalThis.pdfjsWorker = { WorkerMessageHandler };
globalThis.fetch = () => Promise.reject(new Error("External resources are disabled while reading a PDF."));
const LIMIT = 256 * 1024;

self.onmessage = async ({ data }) => {
  let document;
  try {
    if (!(data instanceof Uint8Array) || data.byteLength > 10 * 1024 * 1024) throw new Error("That PDF is too big. Choose one under 10 MB, or paste the relevant rules below.");
    document = await pdfjs.getDocument({
      data,
      useSystemFonts: false,
      disableFontFace: true,
      isEvalSupported: false,
      useWasm: false,
      useWorkerFetch: false,
      stopAtErrors: true,
      maxImageSize: 0,
      enableXfa: false,
      verbosity: 0,
    }).promise;
    if (await document.getPermissions() !== null) throw new Error("That PDF is password-protected. Save an unprotected copy, or paste the rules below.");
    if (document.numPages > 100) throw new Error("That PDF has too many pages. Paste just the relevant rules below.");
    const pages = [];
    let length = 0;
    for (let i = 1; i <= document.numPages; i++) {
      const page = await document.getPage(i);
      const { items } = await page.getTextContent();
      const text = pageText(items, page.getViewport({ scale: 1 }));
      length += new TextEncoder().encode(text).length;
      if (length > LIMIT) throw new Error("That PDF has too much text. Paste just the relevant rules below.");
      pages.push(text);
      page.cleanup();
    }
    const text = pages.join("\n\n").replace(/[\u0000-\u0008\u000b-\u001f\u007f]/g, " ").trim();
    if (!/[\p{L}\p{N}]/u.test(text)) throw new Error("There’s no readable text in that PDF. It may be a scan. Copy the rules from a text version, or type or paste them below.");
    self.postMessage({ type: "preflight-sheet", text });
  } catch (error) {
    self.postMessage({ type: "preflight-sheet", error: error.name === "PasswordException"
      ? "That PDF is password-protected. Save an unprotected copy, or paste the rules below."
      : error.name === "InvalidPDFException" || error.name === "UnknownErrorException"
        ? "We couldn’t read that PDF. It may be damaged. Try another copy, or paste the rules below."
        : error.message });
  } finally {
    await document?.destroy();
  }
};

function pageText(items, viewport) {
  const spans = items.filter((item) => typeof item.str === "string" && item.str.trim()).map((item) => {
    const [x, y] = viewport.convertToViewportPoint(item.transform[4], item.transform[5]);
    return { text: item.str, x, y, width: item.width, height: Math.max(item.height, 1) };
  });
  if (spans.length > LIMIT) throw new Error("That PDF has too much text. Paste just the relevant rules below.");
  spans.sort((a, b) => a.y - b.y || a.x - b.x);
  const rows = [];
  for (const span of spans) {
    const row = rows.at(-1);
    if (row && Math.abs(row[0].y - span.y) <= Math.min(row[0].height, span.height) * 0.35) row.push(span);
    else rows.push([span]);
  }
  let previous;
  return rows.map((row) => {
    row.sort((a, b) => a.x - b.x);
    let text = previous && row[0].y - previous.y > Math.max(row[0].height, previous.height) * 1.8 ? "\n" : "";
    previous = row[0];
    let end;
    for (const span of row) {
      if (end != null && !/\s$/.test(text) && !/^\s/.test(span.text)) {
        const gap = span.x - end;
        if (gap > span.height * 2) text += "\t";
        else if (gap > span.height * 0.15) text += " ";
      }
      text += span.text;
      end = span.x + span.width;
    }
    return text;
  }).join("\n");
}
