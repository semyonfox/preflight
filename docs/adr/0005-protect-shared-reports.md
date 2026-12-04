# ADR-0005. Keep shared reports self-contained

A report should open from a local file or an attachment and print without
access to Preflight. Use embedded CSS, inline SVG for the timeline and
system fonts. Include findings, editor instructions and measured values so
an editor or colourist has the information without opening the film.

Use the same labels, stream numbering and timecodes as the desktop and
CLI. Share the base filename so the recipient can identify the export.
Keep its folder private and escape film and user text as HTML. Escape
control characters in the terminal output too, since an export name may
contain sequences that the terminal interprets. JSON represents non-finite
measurements as null.
