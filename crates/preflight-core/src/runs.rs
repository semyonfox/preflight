//! one cancel flag per check or fix.
//!
//! the desktop shell used to keep a single flag and clear it every time a
//! check or fix started. a cancel that had already arrived, or a cancel of
//! the run still going, was forgotten, and the run kept writing. each
//! attempt now has its own flag. starting an attempt never stores false.
//! a newer attempt cancels the older one. closing cancels the run in
//! progress and any run that starts afterwards.
//!
//! it lives in the core so the transition test does not need the window
//! toolkit. the shell is the only caller.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Default)]
pub struct Runs {
    flags: HashMap<u64, Arc<AtomicBool>>,
    current: Option<u64>,
    /// the window is going away. every begin after this starts cancelled.
    closing: bool,
}

impl Runs {
    pub fn new() -> Self {
        Self::default()
    }

    /// the flag for `attempt`. a cancel that arrived first is still set.
    /// any other attempt still running is cancelled, and its flag stays set.
    pub fn begin(&mut self, attempt: u64) -> Arc<AtomicBool> {
        if let Some(id) = self.current.filter(|&id| id != attempt) {
            self.mark(id);
        }
        let flag = self
            .flags
            .entry(attempt)
            .or_insert_with(|| Arc::new(AtomicBool::new(false)))
            .clone();
        if self.closing {
            flag.store(true, Ordering::SeqCst);
        }
        self.current = Some(attempt);
        flag
    }

    /// marks `attempt` cancelled. if it has not started, it starts cancelled.
    pub fn cancel(&mut self, attempt: u64) {
        self.mark(attempt);
    }

    /// the window is closing. the run in progress is cancelled, and so is
    /// any run that starts while the window is still shutting down.
    pub fn close(&mut self) {
        self.closing = true;
        for flag in self.flags.values() {
            flag.store(true, Ordering::SeqCst);
        }
    }

    fn mark(&mut self, attempt: u64) {
        self.flags
            .entry(attempt)
            .or_insert_with(|| Arc::new(AtomicBool::new(true)))
            .store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starting_a_run_does_not_clear_a_cancel() {
        let mut runs = Runs::new();

        // the old shared flag was stored false at the start of the command,
        // which forgot a cancel that had already arrived.
        runs.cancel(1);
        let early = runs.begin(1);
        assert!(
            early.load(Ordering::SeqCst),
            "a cancel that arrives before the run starts has to stick"
        );

        // and a later check or fix must not un-cancel the one still going.
        let newer = runs.begin(2);
        assert!(
            early.load(Ordering::SeqCst),
            "attempt 1 was cancelled, and starting attempt 2 used to clear that"
        );
        assert!(!newer.load(Ordering::SeqCst));
    }

    #[test]
    fn closing_cancels_a_run_that_starts_late() {
        let mut runs = Runs::new();
        let running = runs.begin(1);
        runs.close();
        // the old flag was stored false here, so the late run ignored the close.
        let late = runs.begin(2);
        assert!(running.load(Ordering::SeqCst));
        assert!(
            late.load(Ordering::SeqCst),
            "a run that starts while the window is closing has to stay cancelled"
        );
    }
}
