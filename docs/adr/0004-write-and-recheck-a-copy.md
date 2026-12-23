# ADR-0004. Write a new copy and keep findings the copy cannot repair

A fix chooses a fresh output name and writes a partial alongside it, so
the input stays available and the last step can publish the complete file
on the same filesystem. Check the finished copy before publishing. Publish
with a hard link, which fails if the name is taken. FAT and exFAT have no
hard links, so there use a rename that refuses a taken name, or claim the
name with an empty file first where the system has no such rename. Retain
measurements when the picture is copied packet for packet, and re-read the
sound the fix changed. Carry forward damage a re-encode would disguise,
such as a starved original whose blocks survive a transcode to ProRes.

Use MOV when the combination includes ProRes, DNxHR or PCM and the copy
must play reliably. Use a delivery container and codec for web copies.
Preserve untouched audio streams when the container can carry them. When
an H.265 copy comes from a deep master, retain Main 10 to keep smooth
gradients. Use 8-bit H.264 for player compatibility. Keep the QuickTime
HEVC tag on either encode path.

The ProRes HQ export uses prores_aw. It took less than half the time of
prores_ks and scored slightly better in the test. The 422 and LT settings
keep prores_ks. Put a MOV or MP4 index at the start only when useful, since
FFmpeg has to read and rewrite the completed file to do it.

A leader trim cuts material that was never part of the film. Use an isolated
sync pop or a silent held slate near an end as evidence, and leave a second
of black if there is enough after a head leader or before a tail leader.
Apply a speed conform to both picture and sound and use the copy's clock
for the output cut after that change.
