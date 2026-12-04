//! ownership of the desktop shell's check or fix

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{Error, Result};

#[derive(Debug, Default)]
pub struct Runs {
    state: State,
    cancelled_early: BTreeSet<u64>,
}

#[derive(Debug, Default)]
enum State {
    #[default]
    Idle,
    Running {
        attempt: u64,
        cancel: Arc<AtomicBool>,
    },
    Finished(u64),
    Closing,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Completion {
    Current,
    Cancelled,
    Superseded,
}

impl Runs {
    pub fn new() -> Self {
        Self::default()
    }

    /// attempts are assigned in order by the window, but commands may arrive out of order
    pub fn begin(&mut self, attempt: u64) -> Result<Arc<AtomicBool>> {
        if matches!(self.state, State::Closing) || self.latest().is_some_and(|id| attempt <= id) {
            return Err(Error::Cancelled);
        }
        self.stop_current();
        let cancelled = self.cancelled_early.remove(&attempt);
        self.cancelled_early.retain(|&id| id > attempt);
        if cancelled {
            self.state = State::Finished(attempt);
            return Err(Error::Cancelled);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.state = State::Running {
            attempt,
            cancel: cancel.clone(),
        };
        Ok(cancel)
    }

    pub fn cancel(&mut self, attempt: u64) {
        if let State::Running {
            attempt: current,
            cancel,
        } = &self.state
            && attempt == *current
        {
            cancel.store(true, Ordering::SeqCst);
        } else if !matches!(self.state, State::Closing)
            && self.latest().is_none_or(|id| attempt > id)
        {
            self.cancelled_early.insert(attempt);
        }
    }

    /// the caller must keep its lock until it has installed any result
    pub fn finish(&mut self, attempt: u64) -> Completion {
        let State::Running {
            attempt: current,
            cancel,
        } = &self.state
        else {
            return Completion::Superseded;
        };
        if attempt != *current {
            return Completion::Superseded;
        }
        let cancelled = cancel.load(Ordering::SeqCst);
        self.state = State::Finished(attempt);
        if cancelled {
            Completion::Cancelled
        } else {
            Completion::Current
        }
    }

    pub fn close(&mut self) {
        self.stop_current();
        self.state = State::Closing;
        self.cancelled_early.clear();
    }

    fn latest(&self) -> Option<u64> {
        match self.state {
            State::Running { attempt, .. } | State::Finished(attempt) => Some(attempt),
            State::Idle | State::Closing => None,
        }
    }

    fn stop_current(&self) {
        if let State::Running { cancel, .. } = &self.state {
            cancel.store(true, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starting_a_run_does_not_clear_a_cancel() {
        let mut runs = Runs::new();
        runs.cancel(1);
        assert!(matches!(runs.begin(1), Err(Error::Cancelled)));

        let running = runs.begin(2).unwrap();
        runs.cancel(2);
        let newer = runs.begin(3).unwrap();
        assert!(running.load(Ordering::SeqCst));
        assert!(!newer.load(Ordering::SeqCst));
    }

    #[test]
    fn closing_cancels_a_run_that_starts_late() {
        let mut runs = Runs::new();
        let running = runs.begin(1).unwrap();
        runs.close();
        assert!(running.load(Ordering::SeqCst));
        assert!(matches!(runs.begin(2), Err(Error::Cancelled)));
        assert_eq!(runs.finish(1), Completion::Superseded);
    }

    #[test]
    fn delayed_commands_cannot_take_over_or_publish() {
        let mut runs = Runs::new();
        let first = runs.begin(1).unwrap();
        let current = runs.begin(3).unwrap();
        assert!(first.load(Ordering::SeqCst));
        assert!(matches!(runs.begin(2), Err(Error::Cancelled)));
        assert!(matches!(runs.begin(3), Err(Error::Cancelled)));
        runs.cancel(2);
        assert!(!current.load(Ordering::SeqCst));
        assert_eq!(runs.finish(1), Completion::Superseded);
        assert_eq!(runs.finish(3), Completion::Current);
        assert!(matches!(runs.begin(3), Err(Error::Cancelled)));
    }

    #[test]
    fn a_cancelled_run_can_finish_once() {
        let mut runs = Runs::new();
        runs.begin(1).unwrap();
        runs.cancel(1);
        assert_eq!(runs.finish(1), Completion::Cancelled);
        assert_eq!(runs.finish(1), Completion::Superseded);
    }
}
