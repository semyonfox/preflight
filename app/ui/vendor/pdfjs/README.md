# PDF.js

Mozilla PDF.js 6.5.438, Apache-2.0. Only the legacy minified API and worker
builds are included. They are read from this folder, never a CDN.

Source: https://github.com/mozilla/pdf.js
Package: https://registry.npmjs.org/pdfjs-dist/-/pdfjs-dist-6.5.438.tgz

To update, fetch that package, verify its published npm integrity, and
replace these files with `legacy/build/pdf.min.mjs`,
`legacy/build/pdf.worker.min.mjs` and `LICENSE`. Rerun the public-sheet
comparisons and the file import checks.
