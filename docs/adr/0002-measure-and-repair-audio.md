# ADR-0002. Keep audio measurements stable across chunks and repairs

The audio reader delivers interleaved samples in chunks. Detectors carry
their unfinished windows or runs across calls so the choice of chunk size
cannot create or hide a fault. Match named layouts to FFmpeg's channel order
because the decode preserves that order. A layout and channel count can
disagree. Use the actual count and preserve the warning about the tag.

Channel levels use power averages, with quiet windows excluded where a
correlation would otherwise be meaningless. Use finite floors when taking
differences or serialising measurements. A short silence needs an active
reference channel in the same windows. Long silence in the centre or
surrounds can be part of a 5.1 mix. A one-sided stretch with steady room
tone is safe to centre, while one with quieter music or dialogue may be
deliberate. The whole-film balance and the affected stretches answer
different questions. Apply centring to the original channels and timeline
before a later resample, conform or fold-down. Fade in and out to avoid clicks.

Full-scale runs and repeated flat tops represent different kinds of
clipping. Upstream clipping can survive attenuation. Require an abrupt
corner at each end of a plateau to avoid counting the top of a low tone,
and tolerate ripple in lossy audio where the encoder has softened a clip.
For a dropout, compare against signal before the fall and look for a quick
recovery. Allow partially affected edge blocks because a dropout rarely
lines up with the block grid. Silent blocks must stay out of the reference,
or a long gap can drag the reference down. The local level before digital
silence also lets the rules distinguish a fade ending from a hole.

Estimate mains hum from narrow peaks at the fundamental and its harmonics.
Mix down and low-pass before decimating so high frequencies cannot alias
into those bins. Quiet windows count towards the film's duration when
working out whether the hum persists. A test tone must dominate the
block's energy. A brief 1 kHz pop should be isolated in silence so a
bleep with sound around it does not become a countdown finding.

Measure loudness with the EBU R128 gate, and leave gated time points empty.
Split feeds at timeline sample boundaries so a sample represents the three
seconds ending at the reported time. True peak uses oversampling and
accounts for overshoots that the sample-peak limiter does not see.

Meter the shaped mix before choosing gain. Upmix, channel repair and
fold-down can change loudness or peaks before the final limiter. Keep the
first pass's shaped audio beside the output so subsequent passes can meter
it without decoding the movie again or filling a memory-backed temp directory.
Allow extra peak headroom before AAC, whose decoder can reconstruct peaks
above the measured ceiling.
