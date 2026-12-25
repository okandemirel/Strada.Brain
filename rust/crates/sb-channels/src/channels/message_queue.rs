//! `channels/message-queue.ts`: the outbound queue with retries, backoff and rate limits.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::number::number_to_string;
use sb_rt::{Task, TimerHandle, date_now, set_timeout, start};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueOrdering {
    Fifo,
    Priority,
}

/// What a queued send settles with.
pub type Settled<V> = Result<V, AppError>;

type ProcessItem<T, V> = Rc<dyn Fn(T) -> LocalFuture<'static, Settled<V>>>;
/// The wait a rate-limit error asks for, in milliseconds.
type RetryAfter = Rc<dyn Fn(&AppError) -> Option<f64>>;

pub struct MessageQueueOptions<T, V> {
    pub max_retries: f64,
    pub base_delay_ms: f64,
    pub max_delay_ms: Option<f64>,
    pub batch_size: f64,
    pub timeout_ms: Option<f64>,
    pub ordering: QueueOrdering,
    /// Adds up to 10 % to a retry delay.
    pub jitter: bool,
    /// Passes over backed-off entries (priority ordering only).
    pub skip_backed_off: bool,
    pub rate_limit_backoff_ms: f64,
    pub process_item: ProcessItem<T, V>,
    pub is_rate_limit_error: Rc<dyn Fn(&AppError) -> bool>,
    pub extract_retry_after: RetryAfter,
    /// Asked by a retry timer.
    pub is_connected: Option<Rc<dyn Fn() -> bool>>,
    /// `Math.random`.
    pub random: Rc<dyn Fn() -> f64>,
}

/// `Math.random()` of the system.
pub fn math_random() -> f64 {
    let mut bytes = [0_u8; 8];
    // Without the system's randomness Node would not have started either.
    if let Err(error) = getrandom::fill(&mut bytes) {
        panic!("no random bytes: {error}");
    }
    (u64::from_le_bytes(bytes) >> 11) as f64 / (1_u64 << 53) as f64
}

pub struct QueueEntry<T, V> {
    pub id: u64,
    pub item: T,
    pub priority: f64,
    pub retries: Cell<f64>,
    pub enqueued_at: Cell<f64>,
    pub retry_after: Cell<Option<f64>>,
    /// The promise `enqueue` returned.
    pub promise: Task<Settled<V>>,
}

type Entry<T, V> = Rc<QueueEntry<T, V>>;

struct State<T, V> {
    entries: Vec<Entry<T, V>>,
    processing: bool,
    rate_limited: bool,
    rate_limit_reset_time: f64,
    /// The retry timers in the order they were armed, each with the entry it belongs to.
    timers: Vec<(u64, TimerHandle, Entry<T, V>)>,
    next_id: u64,
}

struct Inner<T, V> {
    opts: MessageQueueOptions<T, V>,
    state: RefCell<State<T, V>>,
}

/// A handle: clones are the same queue.
pub struct MessageQueue<T, V>(Rc<Inner<T, V>>);

impl<T, V> Clone for MessageQueue<T, V> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: Clone + 'static, V: Clone + 'static> MessageQueue<T, V> {
    pub fn new(opts: MessageQueueOptions<T, V>) -> Self {
        Self(Rc::new(Inner {
            opts,
            state: RefCell::new(State {
                entries: Vec::new(),
                processing: false,
                rate_limited: false,
                rate_limit_reset_time: 0.0,
                timers: Vec::new(),
                next_id: 0,
            }),
        }))
    }

    pub fn size(&self) -> usize {
        self.0.state.borrow().entries.len()
    }

    /// The `entries` array as it is now.
    pub fn entries(&self) -> Vec<Entry<T, V>> {
        self.0.state.borrow().entries.clone()
    }

    /// `timerMap.size`.
    pub fn retry_timer_count(&self) -> usize {
        self.0.state.borrow().timers.len()
    }

    pub fn enqueue(&self, item: T, priority: f64) -> Task<Settled<V>> {
        let promise: Task<Settled<V>> = Task::pending();
        let mut state = self.0.state.borrow_mut();
        state.next_id += 1;
        let entry = Rc::new(QueueEntry {
            id: state.next_id,
            item,
            priority,
            retries: Cell::new(0.0),
            enqueued_at: Cell::new(date_now()),
            retry_after: Cell::new(None),
            promise: promise.clone(),
        });
        let at = match self.0.opts.ordering {
            QueueOrdering::Priority => state.entries.iter().position(|e| e.priority > priority),
            QueueOrdering::Fifo => None,
        };
        match at {
            Some(at) => state.entries.insert(at, entry),
            None => state.entries.push(entry),
        }
        promise
    }

    /// `entries.unshift(entry)`: puts an entry at the head, as a test of the original does to
    /// stand for a queue that changed during a send. Returns its id.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn unshift(&self, item: T, retries: f64) -> u64 {
        let mut state = self.0.state.borrow_mut();
        state.next_id += 1;
        let id = state.next_id;
        let entry = Rc::new(QueueEntry {
            id,
            item,
            priority: 0.0,
            retries: Cell::new(retries),
            enqueued_at: Cell::new(date_now()),
            retry_after: Cell::new(None),
            promise: Task::pending(),
        });
        state.entries.insert(0, entry);
        id
    }

    pub fn process_queue(&self) -> impl Future<Output = ()> + use<T, V> {
        let this = self.clone();
        async move {
            {
                let mut state = this.0.state.borrow_mut();
                if state.processing || state.entries.is_empty() {
                    return;
                }
                if state.rate_limited && date_now() < state.rate_limit_reset_time {
                    return;
                }
                state.processing = true;
                state.rate_limited = false;
            }
            this.evict_timed_out();
            let opts = &this.0.opts;
            if opts.ordering == QueueOrdering::Priority && opts.skip_backed_off {
                this.pass_skipping_backed_off().await;
            } else {
                this.pass_in_order().await;
            }
            this.0.state.borrow_mut().processing = false;
        }
    }

    fn evict_timed_out(&self) {
        let Some(timeout_ms) = self.0.opts.timeout_ms else {
            return;
        };
        let now = date_now();
        let expired: Vec<Entry<T, V>> = {
            let mut state = self.0.state.borrow_mut();
            let (expired, surviving) = std::mem::take(&mut state.entries)
                .into_iter()
                .partition(|e| now - e.enqueued_at.get() > timeout_ms);
            state.entries = surviving;
            expired
        };
        for entry in expired {
            entry.promise.settle(Err(AppError::new(format!(
                "Message timed out after {}ms",
                number_to_string(timeout_ms)
            ))));
        }
    }

    /// A rate limit stops the pass and holds the queue until it has passed.
    fn rate_limit(&self, error: &AppError) -> bool {
        let opts = &self.0.opts;
        if !(opts.is_rate_limit_error)(error) {
            return false;
        }
        let retry_after = (opts.extract_retry_after)(error).unwrap_or(opts.rate_limit_backoff_ms);
        let mut state = self.0.state.borrow_mut();
        state.rate_limited = true;
        state.rate_limit_reset_time = date_now() + retry_after;
        true
    }

    async fn pass_skipping_backed_off(&self) {
        let snapshot = self.entries();
        let mut processed: Vec<u64> = Vec::new();
        let mut count = 0.0;
        let now = date_now();

        for entry in snapshot {
            if count >= self.0.opts.batch_size {
                break;
            }
            if entry.retry_after.get().is_some_and(|after| now < after) {
                continue;
            }
            count += 1.0;
            match start((self.0.opts.process_item)(entry.item.clone())).await {
                Ok(value) => {
                    processed.push(entry.id);
                    entry.promise.settle(Ok(value));
                }
                Err(error) => {
                    if self.rate_limit(&error) {
                        break;
                    }
                    entry.retries.set(entry.retries.get() + 1.0);
                    if entry.retries.get() >= self.0.opts.max_retries {
                        entry.promise.settle(Err(error));
                        processed.push(entry.id);
                    } else {
                        let delay = self.compute_retry_delay(entry.retries.get());
                        entry.retry_after.set(Some(date_now() + delay));
                    }
                }
            }
        }

        let mut state = self.0.state.borrow_mut();
        state.entries.retain(|e| !processed.contains(&e.id));
    }

    async fn pass_in_order(&self) {
        let batch = self.0.opts.batch_size.min(self.size() as f64);
        let batch = if self.0.opts.batch_size.is_nan() {
            0.0
        } else {
            batch
        };
        let mut i = 0.0;
        while i < batch {
            i += 1.0;
            let head = self.0.state.borrow().entries.first().cloned();
            let Some(entry) = head else { break };
            // A head parked for its backoff pauses the whole queue.
            if let Some(after) = entry.retry_after.get() {
                if date_now() < after {
                    break;
                }
                self.clear_timers_for(entry.id);
            }

            match start((self.0.opts.process_item)(entry.item.clone())).await {
                Ok(value) => {
                    self.remove_entry(entry.id);
                    entry.promise.settle(Ok(value));
                }
                Err(error) => {
                    if self.rate_limit(&error) {
                        break;
                    }
                    entry.retries.set(entry.retries.get() + 1.0);
                    if entry.retries.get() >= self.0.opts.max_retries {
                        entry.promise.settle(Err(error));
                        self.remove_entry(entry.id);
                    } else {
                        self.park(&entry);
                        break;
                    }
                }
            }
        }
    }

    /// The head stays the head; its timer resumes the queue.
    fn park(&self, entry: &Entry<T, V>) {
        let delay = self.compute_retry_delay(entry.retries.get());
        entry.retry_after.set(Some(date_now() + delay));
        let timer_id = {
            let mut state = self.0.state.borrow_mut();
            state.next_id += 1;
            state.next_id
        };
        let (this, parked) = (self.clone(), entry.clone());
        let timer = set_timeout(delay, move || {
            this.0.state.borrow_mut().timers.retain(|t| t.0 != timer_id);
            if this.0.opts.is_connected.as_ref().is_some_and(|c| !c()) {
                parked
                    .promise
                    .settle(Err(AppError::new("Discord channel disconnected")));
                this.remove_entry(parked.id);
                return;
            }
            parked.retry_after.set(None);
            let _ = start(this.process_queue());
        });
        self.0
            .state
            .borrow_mut()
            .timers
            .push((timer_id, timer, entry.clone()));
    }

    /// Removes by identity: the queue may have shifted during the send.
    fn remove_entry(&self, id: u64) {
        {
            let mut state = self.0.state.borrow_mut();
            if let Some(at) = state.entries.iter().position(|e| e.id == id) {
                state.entries.remove(at);
            }
        }
        self.clear_timers_for(id);
    }

    fn clear_timers_for(&self, id: u64) {
        self.0
            .state
            .borrow_mut()
            .timers
            .retain(|(_, timer, owner)| {
                let owned = owner.id == id;
                if owned {
                    timer.clear();
                }
                !owned
            });
    }

    fn compute_retry_delay(&self, retries: f64) -> f64 {
        let opts = &self.0.opts;
        let grown = opts.base_delay_ms * 2_f64.powf(retries - 1.0);
        let cap = opts.max_delay_ms.unwrap_or(f64::INFINITY);
        // `Math.min` keeps a NaN.
        let delay = if grown.is_nan() || cap.is_nan() {
            f64::NAN
        } else {
            grown.min(cap)
        };
        let jitter = if opts.jitter {
            (opts.random)() * delay * 0.1
        } else {
            0.0
        };
        delay + jitter
    }

    /// Rejects every queued entry.
    pub fn reject_all(&self, reason: &str) {
        let entries = std::mem::take(&mut self.0.state.borrow_mut().entries);
        for entry in entries {
            entry.promise.settle(Err(AppError::new(reason)));
        }
    }

    /// Cancels the retry timers and rejects their entries.
    pub fn reject_retry_timers(&self, reason: &str) {
        loop {
            let first = self
                .0
                .state
                .borrow()
                .timers
                .first()
                .map(|(_, timer, entry)| {
                    timer.clear();
                    entry.clone()
                });
            let Some(entry) = first else { break };
            entry.promise.settle(Err(AppError::new(reason)));
            // A parked head leaves with its timer.
            self.remove_entry(entry.id);
        }
    }
}
