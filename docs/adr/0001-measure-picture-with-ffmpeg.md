# ADR-0001. Measure the picture in one read and benchmark hardware

One FFmpeg process reads the source for both analysers. AVI can carry raw
picture samples and raw PCM together on that pipe. RIFF and LIST sizes can be
placeholders because FFmpeg cannot seek back to fill them in. The picture
filters log their measurements on stderr, where file tags and paths may
contain non-UTF-8 bytes. Read the log lossily so a title cannot cut off the
picture analysis.

Use separate filter graphs so FFmpeg 7 and later can schedule the work
independently. Keep full-resolution lines in an even-aligned centre crop for
interlace detection. Run the other frame-by-frame detectors on downscaled
picture. A 4K check took roughly half as long at the smaller size. Keep luma
in video range for the level and bar checks, since FFmpeg's greyscale
conversion expands the range. Ignore dark frames when measuring bars, and
require a bar to persist across most of the usable samples. For flashing,
measure changes in estimated screen brightness and pair opposing swings.
Exclude those stretches when looking for stray or repeated frames.

Decoder and demuxer complaints close to the same picture time usually come
from one damaged packet. Count them together, skip duplicate parser reports,
and count audio decoder errors separately. Ignore picture complaints before
the first decoded frame because a recording can start mid-stream. Use stream
duration and display rotation when available. The overall container duration
may belong to the sound, and its stored width and height may be sideways.

A hardware decoder can be slower than the processor. Trial a representative
stretch through the real picture graph for heavy files, and cache the decision
by codec, size and pixel format. This avoids repeating a trial for a fixed copy
and keeps a card's 8-bit result from deciding a 10-bit check. A cancelled trial
has no result. If the selected decoder fails on the full read, retry on the
processor.

Trial hardware encoding for H.264 and H.265 with the same filters and samples
as the copy. Compare with the processor at 10 bits so banding from an 8-bit
conversion can affect the score. Pair frames by nearest time because
millisecond rounding in Matroska can shift exact matches to neighbouring
frames. Judge by the worst stretch, where grain and shadow detail tend to
show loss first. Give a candidate that falls short on quality one retry at
higher quality. VideoToolbox's quality scale runs in the opposite direction
to the quantiser scales.

Use the time between progress reports to estimate encode speed and exclude
start-up paid for separately by each sample. The first frame in each sample
gets half weight in the size estimate. Short encodes start with more keyframes
per second than a full encode. Counting the first frame whole put a cut-heavy
30-second x265 estimate 21% over, while leaving it out put it 19% under.
