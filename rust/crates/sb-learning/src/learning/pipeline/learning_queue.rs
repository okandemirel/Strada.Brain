//! `learning/pipeline/learning-queue.ts`: learning work run one item at a time, in order.
//!
//! Observations are droppable: the oldest goes on overflow and those still queued are discarded
//! at shutdown. Durable work is never evicted: it has a bound of its own, past which it is
//! refused and its fallback runs at once, and shutdown drains it under a deadline and an item
//! budget.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_log::{Meta, get_logger_safe};
use sb_rt::{Task, race, set_timeout, start, yield_now};

use crate::host::date_now;

const DEFAULT_MAX_QUEUE_SIZE: f64 = 1000.0;
const MAX_SHUTDOWN_DRAIN_PASSES: u32 = 32;
const DEFAULT_SHUTDOWN_DRAIN_MS: f64 = 5_000.0;
const DEFAULT_SHUTDOWN_DRAIN_ITEMS: f64 = 256.0;
const UNLABELLED: &str = "durable learning work";

/// The work of an item: called once when its turn comes, it gives the promise.
pub type Work = Box<dyn FnOnce() -> Task<Result<(), AppError>>>;
/// The last resort for durable work the queue cannot carry.
pub type Fallback = Box<dyn FnOnce() -> Result<(), AppError>>;

struct QueueItem {
    work: Work,
    durable: bool,
    label: Option<String>,
    on_abandoned: Option<Fallback>,
}

#[derive(Default)]
pub struct EnqueueOptions {
    /// Lifecycle work: never dropped on overflow, drained at shutdown.
    pub durable: bool,
    /// What this work is, in words.
    pub label: Option<String>,
    /// Called synchronously, at most once, when the queue cannot carry the item.
    pub on_abandoned: Option<Fallback>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LearningQueueOptions {
    pub max_queue_size: Option<f64>,
    /// The bound on the durable backlog; `max_queue_size` when not given.
    pub max_durable_queue_size: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShutdownOptions {
    pub deadline_ms: Option<f64>,
    pub max_items: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QueueStats {
    pub queued: f64,
    pub durable_queued: f64,
    pub durable_refused: f64,
    pub durable_refused_without_fallback: f64,
}

/// What a shutdown drain could not do.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShutdownReport {
    pub durable_abandoned: f64,
    pub abandoned: Vec<String>,
    pub abandoned_without_fallback: f64,
}

#[derive(Clone, Copy)]
struct Budget {
    deadline_at: f64,
    items_left: f64,
}

struct State {
    queue: RefCell<VecDeque<QueueItem>>,
    processing: Cell<bool>,
    stopped: Cell<bool>,
    /// Shutdown has finished its drain: nothing more will ever run.
    drained: Cell<bool>,
    max_queue_size: f64,
    max_durable_queue_size: f64,
    inflight: RefCell<Option<Task<()>>>,
    durable_refused: Cell<f64>,
    durable_refused_without_fallback: Cell<f64>,
    drain_budget: Cell<Option<Budget>>,
}

/// `LearningQueue`.
#[derive(Clone)]
pub struct LearningQueue {
    state: Rc<State>,
}

impl Default for LearningQueue {
    fn default() -> Self {
        Self::new(LearningQueueOptions::default())
    }
}

impl LearningQueue {
    pub fn new(options: LearningQueueOptions) -> Self {
        let max_queue_size = options.max_queue_size.unwrap_or(DEFAULT_MAX_QUEUE_SIZE);
        LearningQueue {
            state: Rc::new(State {
                queue: RefCell::default(),
                processing: Cell::new(false),
                stopped: Cell::new(false),
                drained: Cell::new(false),
                max_queue_size,
                max_durable_queue_size: options.max_durable_queue_size.unwrap_or(max_queue_size),
                inflight: RefCell::new(None),
                durable_refused: Cell::new(0.0),
                durable_refused_without_fallback: Cell::new(0.0),
                drain_budget: Cell::new(None),
            }),
        }
    }

    /// What the queue holds now, and what it has refused.
    pub fn stats(&self) -> QueueStats {
        QueueStats {
            queued: self.state.queue.borrow().len() as f64,
            durable_queued: self.count_durable(),
            durable_refused: self.state.durable_refused.get(),
            durable_refused_without_fallback: self.state.durable_refused_without_fallback.get(),
        }
    }

    fn count_durable(&self) -> f64 {
        self.state
            .queue
            .borrow()
            .iter()
            .filter(|i| i.durable)
            .count() as f64
    }

    /// Queues work for serial execution. Returns whether the queue took it.
    pub fn enqueue(&self, work: Work, options: EnqueueOptions) -> bool {
        let state = &self.state;
        let durable = options.durable;
        if state.drained.get() {
            return self.refuse(options, "Learning queue is shut down");
        }
        if state.stopped.get() && !durable {
            return false;
        }

        if durable {
            if self.count_durable() >= state.max_durable_queue_size {
                return self.refuse(options, "Learning queue durable backlog is full");
            }
        } else if state.queue.borrow().len() as f64 >= state.max_queue_size {
            let oldest = state.queue.borrow().iter().position(|i| !i.durable);
            let message = if oldest.is_some() {
                "Learning queue overflow: dropping oldest droppable item"
            } else {
                "Learning queue overflow: every queued item is non-droppable, dropping this observation instead of growing"
            };
            let mut meta = Meta::new();
            meta.insert("queueSize", state.queue.borrow().len() as f64);
            meta.insert("maxQueueSize", state.max_queue_size);
            let _ = get_logger_safe().warn(message, Some(meta));
            let Some(oldest) = oldest else {
                return false;
            };
            let evicted = state.queue.borrow_mut().remove(oldest);
            drop(evicted);
        }

        state.queue.borrow_mut().push_back(QueueItem {
            work,
            durable,
            label: options.label,
            on_abandoned: options.on_abandoned,
        });

        if !state.processing.get() {
            let pass = start(self.clone().process_next());
            state.inflight.replace(Some(pass));
        }
        true
    }

    /// Refuses one item: its fallback runs, or it is counted. Always false.
    fn refuse(&self, options: EnqueueOptions, why: &str) -> bool {
        if !options.durable {
            return false;
        }
        let state = &self.state;
        state.durable_refused.set(state.durable_refused.get() + 1.0);
        let label = options.label.unwrap_or_else(|| UNLABELLED.to_owned());
        let handled = options.on_abandoned.is_some();
        match options.on_abandoned {
            Some(fallback) => run_fallback(fallback, &label),
            None => state
                .durable_refused_without_fallback
                .set(state.durable_refused_without_fallback.get() + 1.0),
        }
        let mut meta = Meta::new();
        meta.insert("work", label.as_str());
        meta.insert("handledByFallback", handled);
        meta.insert("durableQueued", self.count_durable());
        meta.insert("maxDurableQueueSize", state.max_durable_queue_size);
        let _ = get_logger_safe().warn(format!("{why}: refusing durable work"), Some(meta));
        false
    }

    /// Runs queued items one at a time. Once stopped, the queue is cut after its last durable
    /// item on every pass, and the drain's budget is obeyed.
    async fn process_next(self) {
        let state = self.state.clone();
        state.processing.set(true);

        while !state.queue.borrow().is_empty() {
            if state.stopped.get() {
                let last_durable = state.queue.borrow().iter().rposition(|i| i.durable);
                let Some(last) = last_durable else {
                    let dropped = std::mem::take(&mut *state.queue.borrow_mut());
                    drop(dropped);
                    break;
                };
                let dropped = state.queue.borrow_mut().split_off(last + 1);
                drop(dropped);

                // Checked before taking the next item, so what is left stays for shutdown.
                if let Some(mut budget) = state.drain_budget.get() {
                    if budget.items_left <= 0.0 || date_now() >= budget.deadline_at {
                        break;
                    }
                    budget.items_left -= 1.0;
                    state.drain_budget.set(Some(budget));
                }
            }

            let Some(item) = state.queue.borrow_mut().pop_front() else {
                break;
            };
            if let Err(error) = (item.work)().await {
                // The catch block's `await import()` of the logger: the original goes on seven
                // turns after the item failed, one of them the await of the item itself.
                for _ in 0..6 {
                    yield_now().await;
                }
                let mut meta = Meta::new();
                meta.insert("error", error.message.as_str());
                let _ =
                    get_logger_safe().debug("LearningQueue: event processing failed", Some(meta));
            }
        }

        state.processing.set(false);
        state.inflight.replace(None);
    }

    /// Stops accepting observations, drains the durable work still queued and names what it
    /// could not run. The future is `async`: start it.
    pub fn shutdown(
        &self,
        options: ShutdownOptions,
    ) -> impl Future<Output = ShutdownReport> + 'static {
        self.clone().drain(options)
    }

    async fn drain(self, options: ShutdownOptions) -> ShutdownReport {
        let state = self.state.clone();
        if state.drained.get() {
            return ShutdownReport::default();
        }
        state.stopped.set(true);
        let deadline_at =
            date_now() + at_least_zero(options.deadline_ms.unwrap_or(DEFAULT_SHUTDOWN_DRAIN_MS));
        state.drain_budget.set(Some(Budget {
            deadline_at,
            items_left: at_least_zero(options.max_items.unwrap_or(DEFAULT_SHUTDOWN_DRAIN_ITEMS)),
        }));

        let mut passes: u32 = 0;
        let mut gave_up = false;
        loop {
            let inflight = state.inflight.borrow().clone();
            if inflight.is_none() && !state.queue.borrow().iter().any(|i| i.durable) {
                break;
            }
            let seen = passes;
            passes += 1;
            if seen >= MAX_SHUTDOWN_DRAIN_PASSES
                || date_now() >= deadline_at
                || (state
                    .drain_budget
                    .get()
                    .is_some_and(|b| b.items_left <= 0.0)
                    && inflight.is_none())
            {
                gave_up = true;
                break;
            }
            if let Some(inflight) = inflight {
                // The item in flight cannot be cancelled: waiting on it ends with the deadline.
                if !start(race_deadline(inflight, deadline_at)).await {
                    gave_up = true;
                    break;
                }
                continue;
            }
            let pass = start(self.clone().process_next());
            state.inflight.replace(Some(pass));
        }

        state.drain_budget.set(None);
        let left = std::mem::take(&mut *state.queue.borrow_mut());
        let remaining: Vec<QueueItem> = left.into_iter().filter(|i| i.durable).collect();
        state.drained.set(true);

        let abandoned: Vec<String> = remaining
            .iter()
            .map(|i| i.label.clone().unwrap_or_else(|| UNLABELLED.to_owned()))
            .collect();
        let mut without_fallback = 0.0;
        for item in remaining {
            match item.on_abandoned {
                Some(fallback) => {
                    run_fallback(fallback, item.label.as_deref().unwrap_or(UNLABELLED));
                }
                None => without_fallback += 1.0,
            }
        }

        if gave_up || !abandoned.is_empty() {
            let mut meta = Meta::new();
            meta.insert(
                "abandoned",
                sb_js::json::Value::Array(abandoned.iter().map(|l| l.as_str().into()).collect()),
            );
            meta.insert("abandonedWithoutFallback", without_fallback);
            meta.insert("passes", f64::from(passes));
            let _ = get_logger_safe().warn(
                "Learning queue shutdown: non-droppable work did not run in the drain",
                Some(meta),
            );
        }

        ShutdownReport {
            durable_abandoned: abandoned.len() as f64,
            abandoned,
            abandoned_without_fallback: without_fallback,
        }
    }
}

/// `Math.max(0, value)`, which keeps `NaN`.
fn at_least_zero(value: f64) -> f64 {
    if value.is_nan() {
        value
    } else {
        value.max(0.0)
    }
}

/// A fallback never takes its caller down with it.
fn run_fallback(fallback: Fallback, label: &str) {
    if let Err(error) = fallback() {
        let mut meta = Meta::new();
        meta.insert("work", label);
        meta.insert("error", error.message.as_str());
        let _ = get_logger_safe().warn(
            "Learning queue: fallback for abandoned durable work failed",
            Some(meta),
        );
    }
}

/// Awaits `pass`, but never past `deadline_at`. Answers whether it finished.
async fn race_deadline(pass: Task<()>, deadline_at: f64) -> bool {
    let remaining = deadline_at - date_now();
    if remaining <= 0.0 {
        return false;
    }
    let expired: Task<bool> = Task::pending();
    let expire = expired.clone();
    let timer = set_timeout(remaining, move || expire.settle(false));
    let finished = start(async move {
        pass.await;
        true
    });
    let won = race(vec![finished, expired]).await;
    timer.clear();
    won.value
}
