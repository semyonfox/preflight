//! time left, worked out from how fast each pass is actually going.
//!
//! contract:
//! - Rate follows one pass through the film (0..1) and says how long it has
//!   left at its pace over the whole pass so far. the whole pass, because a
//!   recent window chases every change of scene and every turbo boost: on
//!   real films it swung from half to double the time left and froze the bar
//!   while the clock caught up. the whole-pass pace makes the bar the share
//!   of the film done, which is what it should say. it says nothing until it
//!   has a second of reports to go on
//! - Meter sends Progress to the caller. the bar is time spent over time
//!   spent plus time left, so it moves with the clock rather than with
//!   whichever step reports, and it never goes backwards. until there's a
//!   time left, the caller's step-based guess stands in
//! - neither knows about ffmpeg; times are seconds from whenever the caller
//!   started counting

use std::sync::Mutex;
use std::time::Instant;

use crate::pipeline::{Progress, Stage};

/// less than this much of a pass is too little to judge its pace
const MIN_SPAN: f64 = 1.0;

#[derive(Debug, Default)]
pub(crate) struct Rate {
    /// the first report: when the pass started and where
    first: Option<(f64, f64)>,
    latest: Option<(f64, f64)>,
}

impl Rate {
    pub fn push(&mut self, t: f64, fraction: f64) {
        self.first.get_or_insert((t, fraction));
        self.latest = Some((t, fraction));
    }

    pub fn fraction(&self) -> f64 {
        self.latest.map_or(0.0, |(_, f)| f)
    }

    /// seconds until the pass reaches the end, at its pace so far
    pub fn left(&self) -> Option<f64> {
        let (t1, f1) = self.latest?;
        if f1 >= 1.0 {
            return Some(0.0);
        }
        let (t0, f0) = self.first?;
        let (dt, df) = (t1 - t0, f1 - f0);
        if dt < MIN_SPAN || df <= 0.0 {
            return None;
        }
        Some((1.0 - f1) * dt / df)
    }

    /// how long the whole pass takes at that pace, from its first report
    pub fn total(&self) -> Option<f64> {
        let (t, _) = self.latest?;
        Some(t - self.first?.0 + self.left()?)
    }
}

/// another progress line is due after this much movement of the bar
const STEP: f64 = 0.001;
/// or this many seconds, so the time left keeps up even when the bar crawls
const RESEND: f64 = 0.25;

struct Sent {
    stage: Stage,
    fraction: f64,
    at: f64,
}

pub(crate) struct Meter<'a> {
    out: &'a (dyn Fn(Progress) + Sync),
    started: Instant,
    last: Mutex<Option<Sent>>,
}

impl<'a> Meter<'a> {
    pub fn new(out: &'a (dyn Fn(Progress) + Sync)) -> Self {
        Self {
            out,
            started: Instant::now(),
            last: Mutex::new(None),
        }
    }

    pub fn elapsed(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    /// `guess` is the step-based share of the job, used until `eta` is known
    pub fn send(&self, stage: Stage, guess: f64, eta: Option<f64>) {
        let now = self.elapsed();
        self.send_at(now, stage, guess, eta);
    }

    pub fn done(&self, stage: Stage) {
        let now = self.elapsed();
        let Ok(mut last) = self.last.lock() else {
            return;
        };
        *last = Some(Sent {
            stage,
            fraction: 1.0,
            at: now,
        });
        (self.out)(Progress {
            stage,
            fraction: 1.0,
            eta: Some(0.0),
        });
    }

    fn send_at(&self, now: f64, stage: Stage, guess: f64, eta: Option<f64>) {
        let eta = eta.filter(|e| e.is_finite()).map(|e| e.max(0.0));
        let timed = eta
            .filter(|e| now + e > 0.0)
            .map(|e| now / (now + e))
            .unwrap_or(guess);
        let Ok(mut last) = self.last.lock() else {
            return;
        };
        let floor = last.as_ref().map_or(0.0, |l| l.fraction);
        // 1.0 is for done(); a pass at its last frame still has rules to run
        let fraction = timed.clamp(0.0, 0.999).max(floor);
        let due = match last.as_ref() {
            None => true,
            Some(l) => l.stage != stage || fraction - l.fraction >= STEP || now - l.at >= RESEND,
        };
        if !due {
            return;
        }
        *last = Some(Sent {
            stage,
            fraction,
            at: now,
        });
        // still holding the lock, so two threads can't send out of order
        (self.out)(Progress {
            stage,
            fraction,
            eta,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steady(seconds: f64, per_second: f64) -> Rate {
        let mut r = Rate::default();
        let mut t = 0.0;
        while t <= seconds {
            r.push(t, (t * per_second).min(1.0));
            t += 0.05;
        }
        r
    }

    #[test]
    fn says_nothing_until_it_has_a_second_to_go_on() {
        let r = steady(0.6, 0.1);
        assert_eq!(r.left(), None);
        let r = steady(1.5, 0.1);
        let left = r.left().unwrap();
        assert!((left - 8.5).abs() < 0.1, "{left}");
    }

    #[test]
    fn a_change_of_pace_moves_the_estimate_gradually() {
        // 0.02 a second for 20 s, then a burst at 0.1 a second for 2 s: the
        // estimate follows the whole pass, so one fast scene doesn't halve it
        let mut r = Rate::default();
        let mut t = 0.0;
        let mut f = 0.0;
        while t < 22.0 {
            r.push(t, f);
            f += if t < 20.0 { 0.02 } else { 0.1 } * 0.05;
            t += 0.05;
        }
        let left = r.left().unwrap();
        let whole = (1.0 - f) * t / f;
        assert!((left - whole).abs() < 0.5, "{left} vs {whole}");
        assert!(left > 2.0 * (1.0 - f) / 0.1, "{left}");
    }

    #[test]
    fn a_finished_pass_has_nothing_left() {
        let mut r = steady(3.0, 0.5);
        r.push(3.1, 1.0);
        assert_eq!(r.left(), Some(0.0));
        assert!((r.total().unwrap() - 3.1).abs() < 1e-9);
    }

    #[test]
    fn a_stalled_pass_gives_no_estimate() {
        let mut r = Rate::default();
        for i in 0..40 {
            r.push(f64::from(i) * 0.1, 0.3);
        }
        assert_eq!(r.left(), None);
    }

    fn fractions(seen: &Mutex<Vec<Progress>>) -> Vec<f64> {
        seen.lock().unwrap().iter().map(|p| p.fraction).collect()
    }

    #[test]
    fn the_bar_follows_the_clock_and_never_goes_back() {
        let seen = Mutex::new(Vec::new());
        let out = |p: Progress| seen.lock().unwrap().push(p);
        let meter = Meter::new(&out);
        meter.send_at(1.0, Stage::Fix, 0.05, None);
        // 3 s in with 9 s to go is a quarter of the way
        meter.send_at(3.0, Stage::Fix, 0.5, Some(9.0));
        // the estimate grows; the bar holds rather than sliding back
        meter.send_at(4.0, Stage::Fix, 0.5, Some(30.0));
        meter.done(Stage::Recheck);
        let f = fractions(&seen);
        assert_eq!(f.len(), 4);
        assert!((f[0] - 0.05).abs() < 1e-9);
        assert!((f[1] - 0.25).abs() < 1e-9);
        assert!((f[2] - 0.25).abs() < 1e-9);
        assert_eq!(f[3], 1.0);
    }

    #[test]
    fn floods_are_thinned_but_stage_changes_always_go_out() {
        let seen = Mutex::new(Vec::new());
        let out = |p: Progress| seen.lock().unwrap().push(p);
        let meter = Meter::new(&out);
        for i in 0..100 {
            meter.send_at(f64::from(i) * 0.001, Stage::Audio, 0.1, None);
        }
        meter.send_at(0.1, Stage::Picture, 0.1, None);
        meter.send_at(0.5, Stage::Picture, 0.1, None);
        assert_eq!(fractions(&seen).len(), 3);
    }
}
