# Reading festival rules from a file

The desktop app extracts text locally and passes it to `sheet::read`, the
same reader used for pasted rules. The person sees the text, can edit it,
and checks the resulting fields and unrecognised lines before saving.
No model, OCR, document converter, remote font or network service is used.

## Limits

PDF.js reads PDFs inside a web worker. All its code and licence text ship
inside the app. It receives bytes, never a URL, runs no document scripts,
and has both eval and fetch disabled. After ten seconds the app terminates
the worker, including its parser. Worker messages have a separate type so
PDF.js's own startup messages cannot be mistaken for extracted text.

For Word and plain text the app starts a second copy of its executable with
an internal reader argument. That process never opens a window. The parent
stops and reaps it after ten seconds, including when a library gets stuck
or panics. Only one import runs at once. The original file is never written to.

- 10 MiB input, checked before reading and again while reading
- 100 PDF pages and 256 KiB extracted text
- 2,048 ZIP entries, and at most 8 MiB of expanded Word document XML
- 128 XML elements deep, with document type declarations rejected
- bounded JSON reply to the app
- a 512 MiB data allocation limit for the Word/text process on Linux

PDF text spans are sorted by page, line and horizontal position. Large gaps
separate table cells. Word table cells stay together on the same row, and
split formatting runs stay together inside a word. Word reads the main
document body and tables, including text boxes in that body. It does not
read headers, footnotes, comments or embedded files. Deleted tracked text
is skipped. Plain text accepts UTF-8 and UTF-16 with a byte order mark.

A PDF without text offers pasting, as do protected, damaged, oversized and
slow files. A PDF with both text and scanned pages can still be incomplete.
Reading order is an approximation for complex layouts, and the text remains
visible for that reason. Nothing chooses between different delivery routes
in one sheet. Remove the irrelevant sections before refilling, or correct
the fields directly. Refilling adds choices to the existing fields, just
as pasting does, so remove any choices that no longer apply yourself.

## Libraries

The extraction libraries are desktop dependencies only. The core library
and CLI do not gain them.

| Library | Used for | Licence |
| --- | --- | --- |
| [PDF.js 6.5.438](https://github.com/mozilla/pdf.js) | PDF text and span positions | Apache-2.0 |
| [zip 9.10.1](https://crates.io/crates/zip/9.10.1) | the Word document archive | MIT |
| [quick-xml 0.43.0](https://crates.io/crates/quick-xml/0.43.0) | Word paragraphs, text runs and tables | MIT |

ZIP uses only deflate support, without its default compression formats or
AES feature. These add eight packages to the existing desktop lockfile,
without upgrading any existing package. Their licences allow inclusion in
the MIT app. PDF.js adds 1,876,038 bytes of vendored assets, including its
Apache licence text and update instructions. The API and parser are loaded
only when someone reads a PDF. Release licence collection must use the new
lockfile for the Rust dependencies too.

On Ubuntu 24.04, matching stripped release executables were 13,451,456
bytes before and 14,267,736 bytes after: an increase of 816,280 bytes
(0.78 MiB). These executables embed the frontend assets, so that comparison
includes PDF.js. Both used `CARGO_PROFILE_RELEASE_STRIP=symbols` and two
Cargo jobs. AppImage and installer size changes have not been measured.

## Public sheets used for verification

These are extraction samples, not current festival presets. Read on
29 December 2026. The original files and extracted text are kept outside
the repository. Only these addresses and short invented regression samples
are committed.

| Festival and sheet | Layout | Comparison to the sheet |
| --- | --- | --- |
| [Berlinale / EFM 2018](https://www.efm-berlinale.de/media/pdf_word/efm/68_efm/screenings/2018_tech_specs_festival_formats.pdf), page 7 | two-column specification table in a 16-page guide | rows retain the 1920 x 1080 size, progressive scan, four frame rates and 5.1 PCM together with their labels. The full guide also contains other delivery routes, so importing all of it combines those choices |
| [Sundance 2023](https://www.sundance.org/wp-content/uploads/2022/10/Technical-Specifications-For-Festival-Presentation.pdf), page 2 | table, wrapped labels and three-column channel mappings | the online table specifies ProRes LT, MOV, 1920 x 1080, 82 to 102 Mbps and 24-bit PCM at 48 kHz. Channel maps and separate DCP rules need review |
| [Queens World, Kaufman Astoria](https://queensworldfilmfestival.org/wp-content/uploads/2025/09/QWFF-Zukor-Specifications-1.pdf) | labelled paragraphs | reads ProRes 422, MOV, 1920 x 1080, progressive 23.98/24/25/29.97/30 fps, 24-bit PCM, 48 kHz and stereo. Refused formats are left for review |
| [Hof 2025, Digital Screen](https://www.hofer-filmtage.com/files/files/festivals/2025/IHF59_TechSpecs_Digital-Screen_2025_English.pdf) | table spanning two pages, with wrapped labels | keeps preferred ProRes HQ and fallback H.264 distinct. Reads the frame rates, PCM and stereo. Different bitrate targets remain conflicting lines for review, rather than one rule for every codec and size |
| [Venice 2026, selection screeners](https://static.labiennale.org/files/cinema/2026/Documenti/specs-screeners-2026a.pdf) | bullets followed by a separate DCP section | reads MP4/MOV, H.264, 1080p, AAC and 3 Mbps. ProRes remains refused, and subtitle and DCP instructions stay visible for review |

The Sundance comparison caught missing glyph widths in the first Rust PDF
extractor. They split codec names and shifted subsequent text positions.
PDF.js reads that sheet's ProRes LT label correctly without font-repair
heuristics. The tests use made-up Word tables, formatted runs, text
encodings, protected and broken files, and size and time limits. No test
reproduces a festival document.
