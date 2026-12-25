//! The delayed save: the first change arms a timer of five seconds, later ones ride on it.

use std::cell::{Cell, RefCell};

use sb_rt::{TimerHandle, set_timeout};

const FLUSH_DEBOUNCE_MS: f64 = 5_000.0;

#[derive(Default)]
pub(super) struct FlushScheduler {
    pub dirty: Cell<bool>,
    timer: RefCell<Option<TimerHandle>>,
    /// Set until the timer has run; clearing the timer leaves it set.
    pending: Cell<bool>,
}

impl FlushScheduler {
    /// `markDirty` with `scheduleFlush`.
    pub fn mark_dirty(&self, flush: impl FnOnce() + 'static) {
        self.dirty.set(true);
        if self.pending.replace(true) {
            return;
        }
        if let Some(timer) = self.timer.take() {
            timer.clear();
        }
        let timer = set_timeout(FLUSH_DEBOUNCE_MS, flush);
        self.timer.replace(Some(timer));
    }

    /// What the timer does before it saves.
    pub fn fired(&self) {
        self.timer.take();
        self.pending.set(false);
    }

    /// `shutdown`'s part: the armed timer is cleared.
    pub fn cancel(&self) {
        if let Some(timer) = self.timer.take() {
            timer.clear();
        }
    }
}
