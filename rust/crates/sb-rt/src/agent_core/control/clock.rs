//! `agent-core/control/clock.ts`: an injectable time source for deadlines, with the real one
//! and the one a test moves by hand.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

/// Opaque timer handle. Created by a clock; only that clock can clear it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimerHandle {
    pub id: u64,
}

pub trait Clock {
    fn now(&self) -> f64;
    /// Schedule `cb` after `ms` (clamped to >= 0).
    fn set_timer(&self, ms: f64, cb: Box<dyn FnOnce()>) -> TimerHandle;
    fn clear_timer(&self, handle: TimerHandle);
}

/// `Math.max(0, ms)`: NaN stays NaN.
fn not_negative(ms: f64) -> f64 {
    if ms.is_nan() { ms } else { ms.max(0.0) }
}

/// The wall clock and the kernel's timers, which do not keep the loop open.
#[derive(Default)]
pub struct SystemClock {
    timers: Rc<RefCell<HashMap<u64, crate::TimerHandle>>>,
    last: Cell<u64>,
}

impl SystemClock {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> f64 {
        crate::date_now()
    }

    fn set_timer(&self, ms: f64, cb: Box<dyn FnOnce()>) -> TimerHandle {
        let id = self.last.get() + 1;
        self.last.set(id);
        let timers = self.timers.clone();
        let handle = crate::set_timeout(not_negative(ms), move || {
            timers.borrow_mut().remove(&id);
            cb();
        });
        handle.unref();
        self.timers.borrow_mut().insert(id, handle);
        TimerHandle { id }
    }

    fn clear_timer(&self, handle: TimerHandle) {
        let timer = self.timers.borrow_mut().remove(&handle.id);
        if let Some(timer) = timer {
            timer.clear();
        }
    }
}

struct Scheduled {
    at: f64,
    cb: Box<dyn FnOnce()>,
}

/// Time that only [`FakeClock::advance`] moves. A clone is the same clock.
#[derive(Clone, Default)]
pub struct FakeClock(Rc<Fake>);

#[derive(Default)]
struct Fake {
    current: Cell<f64>,
    last: Cell<u64>,
    /// By id, which is the order they were set in.
    scheduled: RefCell<BTreeMap<u64, Scheduled>>,
}

impl FakeClock {
    pub fn new(start: f64) -> Self {
        let clock = Self::default();
        clock.0.current.set(start);
        clock
    }

    /// Advance time by `ms`, firing every due timer in chronological order, including timers
    /// that a callback schedules inside the same window.
    pub fn advance(&self, ms: f64) {
        let target = self.0.current.get() + not_negative(ms);
        loop {
            let mut next = None;
            let mut next_at = f64::INFINITY;
            for (id, timer) in self.0.scheduled.borrow().iter() {
                if timer.at <= target && timer.at < next_at {
                    next_at = timer.at;
                    next = Some(*id);
                }
            }
            let Some(id) = next else { break };
            // Bound first: the callback may set and clear timers.
            let due = self.0.scheduled.borrow_mut().remove(&id);
            let Some(due) = due else { continue };
            self.0.current.set(due.at);
            (due.cb)();
        }
        self.0.current.set(target);
    }

    /// Number of timers still pending.
    pub fn pending_timers(&self) -> usize {
        self.0.scheduled.borrow().len()
    }
}

impl Clock for FakeClock {
    fn now(&self) -> f64 {
        self.0.current.get()
    }

    fn set_timer(&self, ms: f64, cb: Box<dyn FnOnce()>) -> TimerHandle {
        let id = self.0.last.get() + 1;
        self.0.last.set(id);
        let at = self.0.current.get() + not_negative(ms);
        self.0
            .scheduled
            .borrow_mut()
            .insert(id, Scheduled { at, cb });
        TimerHandle { id }
    }

    fn clear_timer(&self, handle: TimerHandle) {
        let cleared = self.0.scheduled.borrow_mut().remove(&handle.id);
        drop(cleared);
    }
}
