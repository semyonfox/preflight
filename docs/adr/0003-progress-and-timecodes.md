# ADR-0003. Use a shared job clock and the editor's frame count

Estimate time remaining from the pace of the running pass, once it has
reported enough work to measure. Keep the opening estimate until then.
Concurrent picture and audio finish when the slower side does, so use that
side's remaining time. For a fix, add estimates of the passes still to come.
Emit progress again when the time estimate changes even if the fraction
barely moves. Serialise sends to preserve their order. Reserve completion
for the finished result, and keep the fraction monotonic when the estimate
grows. The desktop animates the meter between updates and leaves the timing
of the work to Rust.

Move analyser ranges from their stream clock to the file clock before
creating findings. The video format's exact frame rate turns seconds into
frame numbers. Display those frames at the nominal rate. At 29.97 or
59.94, skip frame labels at the start of most minutes so the labels do not
drift away from elapsed time. Use milliseconds where the frame rate is too
far from a whole number for a frame-based clock to read sensibly. Keep the
desktop and saved report aligned because an editor uses the timecode to find
the same frame in either. Rust makes every label and the desktop shows it as
it comes, so there is one copy of the arithmetic.
