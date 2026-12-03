//! interleaved f32 PCM for the audio analysers, from chunks handed over by
//! the one read of the film (read.rs)

use std::sync::mpsc::Receiver;

use crate::Result;

/// where the audio analysers get their samples
pub trait FrameSource {
    fn channels(&self) -> usize;
    fn sample_rate(&self) -> u32;
    /// fills `buf` (a multiple of channels long) with whole frames and
    /// returns how many; 0 at the end
    fn read_frames(&mut self, buf: &mut [f32]) -> Result<usize>;
    /// a source that failed part way says so here, so a cut-short decode
    /// never looks like a short film
    fn finish(self) -> Result<()>;
}

/// little-endian f32 bytes arriving in chunks of any size; a frame split
/// across two chunks is put back together. the sender hanging up is the end
pub struct Chunks {
    rx: Receiver<Vec<u8>>,
    channels: usize,
    sample_rate: u32,
    pending: Vec<u8>,
    at: usize,
}

impl Chunks {
    pub fn new(rx: Receiver<Vec<u8>>, channels: usize, sample_rate: u32) -> Self {
        Self {
            rx,
            channels: channels.max(1),
            sample_rate,
            pending: Vec::new(),
            at: 0,
        }
    }
}

impl FrameSource for Chunks {
    fn channels(&self) -> usize {
        self.channels
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn read_frames(&mut self, buf: &mut [f32]) -> Result<usize> {
        let frame_bytes = self.channels * 4;
        let want = buf.len() / self.channels;
        let mut frames = 0;
        while frames < want {
            if self.pending.len() - self.at < frame_bytes {
                let Ok(next) = self.rx.recv() else { break };
                // keep the unread tail and add the new chunk after it
                self.pending.drain(..self.at);
                self.at = 0;
                self.pending.extend_from_slice(&next);
                continue;
            }
            let take = ((self.pending.len() - self.at) / frame_bytes).min(want - frames);
            let bytes = &self.pending[self.at..self.at + take * frame_bytes];
            let out = &mut buf[frames * self.channels..(frames + take) * self.channels];
            for (dst, src) in out.iter_mut().zip(bytes.as_chunks::<4>().0) {
                *dst = f32::from_le_bytes(*src);
            }
            self.at += take * frame_bytes;
            frames += take;
        }
        Ok(frames)
    }

    fn finish(self) -> Result<()> {
        // the pass that fed us checks ffmpeg's exit itself
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_rejoin_frames_split_across_sends() {
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        let samples: Vec<f32> = (0..10).map(|i| i as f32).collect();
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        // 40 bytes of stereo in uneven pieces, one cutting a sample in half
        for piece in [&bytes[..6], &bytes[6..19], &bytes[19..]] {
            tx.send(piece.to_vec()).unwrap();
        }
        drop(tx);
        let mut c = Chunks::new(rx, 2, 48_000);
        let mut buf = [0f32; 4];
        let mut got = Vec::new();
        loop {
            let n = c.read_frames(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n * 2]);
        }
        assert_eq!(got, samples);
    }
}
