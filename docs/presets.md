# Presets

A preset is one destination's rules. **See what it asks for** on the start
screen shows the chosen one line by line. Anything the festival doesn't
publish says "Not stated" and isn't checked against a number of theirs.
Something they only recommend is marked, and missing it is a note, never a
failure.

Built in, each with the page it came from and the day it was read:

| Preset | For |
| --- | --- |
| Berlinale: selection screener | the upload for selection, 2027 |
| Berlinale: ProRes screening file | selected films sending ProRes, 2027 |
| Cannes: short film upload | short films and La Cinef, 2027 |
| Venice: selection screener | the upload for selection, 2026 rules |
| Galway Film Fleadh: shorts for screening | selected shorts, 2027 |
| Cork: file for their DCP, Cork: online screening | selected films, 2027 |
| FilmFreeway: upload | any festival that takes entries there, such as Sundance and Toronto |
| Vimeo: private link | any festival that takes a link, such as SXSW and Tribeca |

Three more are Preflight's own advice, for when a festival says little:
the online screener for a submission link, the festival master for a file
going to a DCP lab, and the cinema screening for direct projection.
Preflight doesn't check a DCP itself.

**Make your own** starts empty, and **Copy and change** starts from any
preset. Paste the lines from the festival's page and **Fill in the fields**
puts what it recognises in the right place: codecs, sizes, frame rates,
bitrates, sound. The lines it can't place are listed, and you can keep one
as a reminder that shows with every result. Each field also takes any name
for a thing, so AVC, x264 and MPEG-4 Part 10 all find H.264. It matches
words and numbers on your computer and guesses at nothing.

If the festival gives you a file, **Choose a rules file** reads a PDF,
Word (.docx) or plain text (.txt) file. You can drop it on the window too.
It fills the same fields and shows the extracted text above them. Check
that text against the sheet, especially tables and documents with separate
rules for cinema and online screenings. You can correct the text and use
**Fill in the fields** again, or change any field yourself.

Nothing is uploaded. Files must be under 10 MB, and the reader stops after
ten seconds. It reads text already in a PDF, so a scan needs a text version
or pasting instead. Password-protected and damaged files offer the same
option. Older Word .doc files need saving as .docx first.

**Save to a file** writes a preset to send to someone. They open it with
**Open a preset file** or drop it on the window. Your own presets are TOML
files in the app's settings folder (`~/.config/ie.semyon.preflight/presets`
on Linux).

