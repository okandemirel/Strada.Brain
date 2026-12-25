//! One semaphore per provider, and the optional floor between request starts.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use sb_log::{Meta, get_logger};
use sb_rt::{AbortReason, AbortSignal, Task, date_now, sleep, yield_now};

use crate::net::Thrown;

const DEFAULT_PROVIDER_MAX_CONCURRENT_REQUESTS: f64 = 3.0;

/// The module's state.
struct State {
    cap: f64,
    /// In the order the providers were first seen.
    semaphores: Vec<(String, Rc<Semaphore>)>,
    next_allowed: Vec<(String, f64)>,
    /// `PROVIDER_MIN_REQUEST_INTERVAL_MS`, read once.
    min_interval: Option<f64>,
}

thread_local! {
    static STATE: RefCell<State> = const {
        RefCell::new(State {
            cap: DEFAULT_PROVIDER_MAX_CONCURRENT_REQUESTS,
            semaphores: Vec::new(),
            next_allowed: Vec::new(),
            min_interval: None,
        })
    };
}

struct Waiter {
    admitted: Task<Result<(), Thrown>>,
    /// The abort listener to take off when admitted.
    listening: Option<(AbortSignal, Cell<u64>)>,
}

/// A queue-based semaphore whose permit is held across the fetch and the streamed body.
pub(super) struct Semaphore {
    running: Cell<f64>,
    limit: Cell<f64>,
    queue: RefCell<VecDeque<Rc<Waiter>>>,
    name: String,
}

/// An `Error` reason is itself; anything else reads as an `AbortError`.
fn abort_reason(signal: &AbortSignal) -> Thrown {
    match signal.reason() {
        Some(reason @ (AbortReason::Aborted | AbortReason::TimedOut)) => {
            Thrown::from_reason(&reason)
        }
        _ => Thrown::abort_error(),
    }
}

impl Semaphore {
    fn wake(&self) {
        let waiter = self.queue.borrow_mut().pop_front();
        if let Some(waiter) = waiter {
            if let Some((signal, id)) = &waiter.listening {
                signal.remove_listener(id.get());
            }
            waiter.admitted.settle(Ok(()));
        }
    }

    fn set_limit(&self, limit: f64) {
        self.limit.set(limit);
        // The waker counts each admitted waiter's slot itself.
        while self.running.get() < self.limit.get() && !self.queue.borrow().is_empty() {
            self.running.set(self.running.get() + 1.0);
            self.wake();
        }
    }

    /// Waits for a permit; an abort while queued leaves the queue.
    pub(super) async fn acquire(self: Rc<Self>, signal: Option<AbortSignal>) -> Result<(), Thrown> {
        if self.running.get() < self.limit.get() {
            self.running.set(self.running.get() + 1.0);
            return Ok(());
        }
        if let Some(signal) = signal.as_ref().filter(|s| s.aborted()) {
            return Err(abort_reason(signal));
        }
        let mut meta = Meta::new();
        meta.insert("provider", self.name.as_str());
        meta.insert("cap", self.limit.get());
        let message = format!(
            "{} HTTP call queued (per-provider concurrency cap reached)",
            self.name
        );
        get_logger()
            .map_err(|e| Thrown::error(e.to_string()))?
            .debug(message, Some(meta))
            .map_err(|e| Thrown::named("RangeError", e.message))?;
        let waiter = Rc::new(Waiter {
            admitted: Task::pending(),
            listening: signal.clone().map(|s| (s, Cell::new(0))),
        });
        self.queue.borrow_mut().push_back(waiter.clone());
        if let Some((signal, id)) = &waiter.listening {
            let (semaphore, mine, watched) = (self.clone(), Rc::downgrade(&waiter), signal.clone());
            id.set(signal.add_listener(move |_| {
                if let Some(mine) = mine.upgrade() {
                    let mut queue = semaphore.queue.borrow_mut();
                    if let Some(at) = queue.iter().position(|w| Rc::ptr_eq(w, &mine)) {
                        queue.remove(at);
                    }
                    drop(queue);
                    mine.admitted.settle(Err(abort_reason(&watched)));
                }
                Ok(())
            }));
        }
        // The slot is handed over already counted.
        (&waiter.admitted).await
    }

    pub(super) fn release(&self) {
        if !self.queue.borrow().is_empty() && self.running.get() <= self.limit.get() {
            // The slot changes owner: `running` stays put.
            self.wake();
            return;
        }
        self.running.set(self.running.get() - 1.0);
    }
}

pub(super) fn provider_semaphore(name: &str) -> Rc<Semaphore> {
    STATE.with_borrow_mut(|state| {
        if let Some((_, found)) = state.semaphores.iter().find(|(n, _)| n == name) {
            return found.clone();
        }
        let made = Rc::new(Semaphore {
            running: Cell::new(0.0),
            limit: Cell::new(state.cap),
            queue: RefCell::default(),
            name: name.to_owned(),
        });
        state.semaphores.push((name.to_owned(), made.clone()));
        made
    })
}

/// Sets the per-provider concurrent-request cap. A value under 1 is ignored.
pub fn configure_provider_concurrency(cap: f64) {
    if !cap.is_finite() || cap < 1.0 {
        return;
    }
    let (cap, semaphores) = STATE.with_borrow_mut(|state| {
        state.cap = cap.floor();
        let all: Vec<Rc<Semaphore>> = state.semaphores.iter().map(|(_, s)| s.clone()).collect();
        (state.cap, all)
    });
    for semaphore in semaphores {
        semaphore.set_limit(cap);
    }
}

fn interval_from_environment() -> f64 {
    let raw = std::env::var_os("PROVIDER_MIN_REQUEST_INTERVAL_MS")
        .map_or(0.0, |v| sb_js::number::to_number(&v.to_string_lossy()));
    if raw.is_finite() && raw > 0.0 {
        raw.floor().min(60_000.0)
    } else {
        0.0
    }
}

fn min_interval() -> f64 {
    STATE.with_borrow_mut(|state| {
        *state
            .min_interval
            .get_or_insert_with(interval_from_environment)
    })
}

/// Holds this call back until the provider's next start is due.
pub(super) async fn pace_provider_start(name: String) {
    let interval = min_interval();
    if interval <= 0.0 {
        return;
    }
    let now = date_now();
    let next = STATE.with_borrow_mut(|state| {
        let at = state.next_allowed.iter().position(|(n, _)| *n == name);
        let next = now.max(at.map_or(0.0, |at| state.next_allowed[at].1));
        match at {
            Some(at) => state.next_allowed[at].1 = next + interval,
            None => state.next_allowed.push((name, next + interval)),
        }
        next
    });
    if next > now {
        sleep(next - now).await;
    } else {
        yield_now().await;
    }
}

/// `__resetProviderConcurrency`.
#[cfg(any(test, feature = "test-hooks"))]
pub fn reset_provider_concurrency() {
    STATE.with_borrow_mut(|state| {
        state.cap = DEFAULT_PROVIDER_MAX_CONCURRENT_REQUESTS;
        state.semaphores.clear();
    });
}

/// The interval as the environment would have set it at load.
#[cfg(any(test, feature = "test-hooks"))]
pub fn set_min_request_interval(ms: f64) {
    STATE.with_borrow_mut(|state| {
        state.min_interval = Some(ms);
        state.next_allowed.clear();
    });
}
