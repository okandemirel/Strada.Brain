//! `channels/single-flight-cache.ts`: run an expensive producer at most once at a time, and
//! reuse its last result for a short while. A failed run is not kept.

use std::cell::RefCell;
use std::rc::Rc;

use crate::Task;

struct State<T, E> {
    inflight: Option<Task<Result<T, E>>>,
    last: Option<(T, f64)>,
}

pub struct SingleFlightCache<T, E> {
    ttl_ms: f64,
    now: Rc<dyn Fn() -> f64>,
    state: Rc<RefCell<State<T, E>>>,
}

impl<T: Clone + 'static, E: Clone + 'static> SingleFlightCache<T, E> {
    pub fn new(ttl_ms: f64) -> Self {
        Self::with_clock(ttl_ms, crate::date_now)
    }

    pub fn with_clock(ttl_ms: f64, now: impl Fn() -> f64 + 'static) -> Self {
        SingleFlightCache {
            ttl_ms,
            now: Rc::new(now),
            state: Rc::new(RefCell::new(State {
                inflight: None,
                last: None,
            })),
        }
    }

    /// The promise `run(produce)` returns. An `Err` from `produce` itself is what the original
    /// throws at the call; an `Err` in the task is a rejection.
    pub fn run(
        &self,
        produce: impl FnOnce() -> Result<Task<Result<T, E>>, E>,
    ) -> Result<Task<Result<T, E>>, E> {
        // Bound first: the clock is the caller's code.
        let last = self.state.borrow().last.clone();
        if let Some((value, at)) = last
            && (self.now)() - at < self.ttl_ms
        {
            let kept = Task::pending();
            kept.settle(Ok(value));
            return Ok(kept);
        }
        let inflight = self.state.borrow().inflight.clone();
        if let Some(inflight) = inflight {
            return Ok(inflight);
        }
        let produced = produce()?;
        // `.then(keep).finally(clear)`: what follows settles as late as that chain does.
        let kept: Task<Result<T, E>> = Task::pending();
        let (state, now, then) = (self.state.clone(), self.now.clone(), kept.clone());
        produced.then(move |result| {
            if let Ok(value) = result {
                let at = now();
                state.borrow_mut().last = Some((value.clone(), at));
            }
            then.settle(result.clone());
        });
        let run: Task<Result<T, E>> = Task::pending();
        let (state, finally) = (self.state.clone(), run.clone());
        kept.then(move |result| {
            state.borrow_mut().inflight = None;
            after_finally(finally, result.clone());
        });
        self.state.borrow_mut().inflight = Some(run.clone());
        Ok(run)
    }

    /// Forget the cached result.
    pub fn clear(&self) {
        self.state.borrow_mut().last = None;
    }
}

/// `finally` waits for what its callback returned before it passes the result on: the promise it
/// returns settles three microtasks after the callback ran.
fn after_finally<T: Clone + 'static>(run: Task<T>, value: T) {
    let resolved: Task<()> = Task::pending();
    resolved.settle(());
    // One microtask for the `then` inside `finally`, queued first; then the job that adopts the
    // promise it made, which queues the one that passes the value on.
    resolved.then(|()| {});
    let again = resolved.clone();
    resolved.then(move |()| again.then(move |()| run.settle(value)));
}
