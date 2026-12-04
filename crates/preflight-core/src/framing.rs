//! ADR-0001

use serde::Serialize;

/// video black is 16; a bar may sit a little above it after encoding
const BAR_LUMA: u8 = 26;
/// a frame this dark could be a night scene, which says nothing about bars
const JUDGE_MEAN: f64 = 40.0;
const SHARE: f64 = 0.9;
const MIN_FRAMES: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Bars {
    pub top: f64,
    pub bottom: f64,
    pub left: f64,
    pub right: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FramingStats {
    pub judged: u32,
    pub bars: Option<Bars>,
}

#[derive(Debug, Default)]
pub struct FramingAnalyser {
    seen: Vec<[u16; 4]>,
    width: usize,
    height: usize,
}

impl FramingAnalyser {
    pub fn feed(&mut self, luma: &[u8], width: usize, height: usize) {
        if width == 0 || height == 0 || luma.len() < width * height {
            return;
        }
        let luma = &luma[..width * height];
        let mean = luma.iter().map(|&y| u64::from(y)).sum::<u64>() as f64 / luma.len() as f64;
        if mean < JUDGE_MEAN {
            return;
        }
        self.width = width;
        self.height = height;
        let dark_row = |r: usize| {
            luma[r * width..(r + 1) * width]
                .iter()
                .all(|&y| y <= BAR_LUMA)
        };
        let dark_col = |c: usize| (0..height).all(|r| luma[r * width + c] <= BAR_LUMA);
        let top = (0..height).take_while(|&r| dark_row(r)).count();
        let bottom = (0..height).rev().take_while(|&r| dark_row(r)).count();
        let left = (0..width).take_while(|&c| dark_col(c)).count();
        let right = (0..width).rev().take_while(|&c| dark_col(c)).count();
        self.seen
            .push([top, bottom, left, right].map(|v| v.min(usize::from(u16::MAX)) as u16));
    }

    pub fn finish(self) -> FramingStats {
        let judged = self.seen.len() as u32;
        if self.seen.len() < MIN_FRAMES {
            return FramingStats { judged, bars: None };
        }
        // choose the largest size reached by at least the required share of samples
        let side = |k: usize| {
            let mut v: Vec<u16> = self.seen.iter().map(|s| s[k]).collect();
            v.sort_unstable();
            let need = ((SHARE * v.len() as f64) - 1e-9).ceil() as usize;
            let at = v.len().saturating_sub(need.max(1));
            f64::from(v[at])
        };
        let (w, h) = (self.width as f64, self.height as f64);
        FramingStats {
            judged,
            bars: Some(Bars {
                top: side(0) / h,
                bottom: side(1) / h,
                left: side(2) / w,
                right: side(3) / w,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 320;
    const H: usize = 180;

    fn frame(top: usize, bottom: usize, left: usize, right: usize, grey: u8) -> Vec<u8> {
        let mut f = vec![grey; W * H];
        for r in 0..H {
            for c in 0..W {
                if r < top || r >= H - bottom || c < left || c >= W - right {
                    f[r * W + c] = 16;
                }
            }
        }
        f
    }

    fn bars(frames: &[Vec<u8>]) -> Option<Bars> {
        let mut a = FramingAnalyser::default();
        for f in frames {
            a.feed(f, W, H);
        }
        a.finish().bars
    }

    #[test]
    fn windowbox_shows_on_all_four_sides() {
        let b = bars(&vec![frame(20, 20, 24, 24, 120); 20]).unwrap();
        assert!((b.top - 20.0 / 180.0).abs() < 1e-9);
        assert!((b.left - 24.0 / 320.0).abs() < 1e-9);
    }

    #[test]
    fn a_dark_sky_in_a_few_shots_is_not_a_bar() {
        let mut frames = vec![frame(0, 0, 0, 0, 120); 18];
        frames.extend(vec![frame(60, 0, 0, 0, 120); 4]);
        let b = bars(&frames).unwrap();
        assert_eq!(b.top, 0.0);
    }

    #[test]
    fn dark_scenes_are_not_judged() {
        let a = {
            let mut a = FramingAnalyser::default();
            for _ in 0..30 {
                a.feed(&frame(20, 20, 0, 0, 30), W, H);
            }
            a.finish()
        };
        assert_eq!(a.judged, 0);
        assert!(a.bars.is_none());
    }

    #[test]
    fn a_bar_on_exactly_the_share_counts() {
        let mut frames = vec![frame(20, 20, 0, 0, 120); 9];
        frames.push(frame(0, 0, 0, 0, 120));
        let b = bars(&frames).unwrap();
        assert!((b.top - 20.0 / 180.0).abs() < 1e-9, "{b:?}");
        let mut frames = vec![frame(20, 20, 0, 0, 120); 8];
        frames.extend(vec![frame(0, 0, 0, 0, 120); 2]);
        assert_eq!(bars(&frames).unwrap().top, 0.0);
    }
}
