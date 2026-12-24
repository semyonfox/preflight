use std::sync::Mutex;

use crate::eta::{Meter, Rate};
use crate::pipeline::{Progress, Stage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Measure,
    Encode,
    Recheck,
}

/// the fix's time left: the step underway at its own pace, plus a guess for
/// each step still to come from what's been timed so far
pub(super) struct Clock<'a> {
    pub(super) meter: Meter<'a>,
    recheck: Option<f64>,
    /// a stream copy writes about as fast as a measuring pass reads, since
    /// both get through all the sound and pass the picture by
    copies_video: bool,
    now: Mutex<Current>,
}

struct Current {
    step: Step,
    rate: Rate,
    began: f64,
    rounds_after: usize,
    round: Option<f64>,
}

impl<'a> Clock<'a> {
    pub(super) fn new(
        out: &'a (dyn Fn(Progress) + Sync),
        recheck: Option<f64>,
        copies_video: bool,
    ) -> Self {
        Self {
            meter: Meter::new(out),
            recheck,
            copies_video,
            now: Mutex::new(Current {
                step: Step::Measure,
                rate: Rate::default(),
                began: 0.0,
                rounds_after: 0,
                round: None,
            }),
        }
    }

    pub(super) fn start(&self, step: Step, rounds_after: usize) {
        let now = self.meter.elapsed();
        let Ok(mut c) = self.now.lock() else { return };
        if c.step == Step::Measure && c.rate.fraction() > 0.0 {
            c.round = Some(now - c.began);
        }
        c.step = step;
        c.rate = Rate::default();
        c.began = now;
        c.rounds_after = rounds_after;
    }

    pub(super) fn measuring(&self, f: f64) {
        let now = self.meter.elapsed();
        let Ok(mut c) = self.now.lock() else { return };
        c.rate.push(now, f);
        let round = c.round.or_else(|| c.rate.total());
        let encode = round.filter(|_| self.copies_video);
        let eta = c
            .rate
            .left()
            .and_then(|left| Some(left + c.rounds_after as f64 * round? + encode? + self.recheck?));
        drop(c);
        self.meter.send(Stage::Measure, 0.1 * f, eta);
    }

    pub(super) fn trying(&self) {
        self.meter.send(Stage::Trial, 0.0, None);
    }

    pub(super) fn encoding(&self, f: f64) {
        let now = self.meter.elapsed();
        let Ok(mut c) = self.now.lock() else { return };
        c.rate.push(now, f);
        let eta = c.rate.left().zip(self.recheck).map(|(a, b)| a + b);
        drop(c);
        self.meter.send(Stage::Fix, 0.1 + 0.5 * f, eta);
    }

    pub(super) fn rechecking(&self, p: Progress) {
        let now = self.meter.elapsed();
        let began = self.now.lock().map_or(now, |c| c.began);
        let eta = p
            .eta
            .or_else(|| self.recheck.map(|r| (r - (now - began)).max(0.0)));
        self.meter.send(Stage::Recheck, 0.6 + 0.4 * p.fraction, eta);
    }
}
