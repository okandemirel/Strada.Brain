//! `channels/slack/rate-limiter.ts`: Slack's tiers, and the limiter of streaming updates.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use sb_rt::{Task, date_now, set_timeout, sleep, start};

use super::returned;

const HISTORY_WINDOW_MS: f64 = 60.0 * 60.0 * 1000.0;

/// `RateLimitConfig`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RateLimitConfig {
    pub requests_per_minute: f64,
    pub requests_per_hour: Option<f64>,
    pub burst_allowance: Option<f64>,
}

/// What `customTiers.tierN` overrides.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TierOverride {
    pub requests_per_minute: Option<f64>,
    pub requests_per_hour: Option<f64>,
    pub burst_allowance: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CustomTiers {
    pub tier1: Option<TierOverride>,
    pub tier2: Option<TierOverride>,
    pub tier3: Option<TierOverride>,
    pub tier4: Option<TierOverride>,
}

/// The acquisition of one request waited 30 seconds.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("Rate limit acquisition timeout for {method}")]
pub struct AcquireTimeout {
    pub method: String,
}

pub type Acquired = Result<(), AcquireTimeout>;

struct Record {
    timestamp: f64,
    tier: u8,
}

type Waiter = Box<dyn FnOnce(&Inner)>;

struct State {
    history: Vec<Record>,
    queues: [VecDeque<Waiter>; 4],
    processing: [bool; 4],
}

struct Inner {
    tiers: [RateLimitConfig; 4],
    state: RefCell<State>,
    random: Rc<dyn Fn() -> f64>,
}

/// `SlackRateLimiter`. Clones are the same limiter.
#[derive(Clone)]
pub struct SlackRateLimiter(Rc<Inner>);

/// A tier's number as an index.
fn slot(tier: u8) -> usize {
    usize::from(tier.clamp(1, 4) - 1)
}

impl SlackRateLimiter {
    /// `random` is `Math.random`, for the jitter of a queued request.
    pub fn new(custom: CustomTiers, random: Rc<dyn Fn() -> f64>) -> Self {
        let tier = |rpm: f64, rph: f64, burst: f64, over: Option<TierOverride>| {
            let over = over.unwrap_or_default();
            RateLimitConfig {
                requests_per_minute: over.requests_per_minute.unwrap_or(rpm),
                requests_per_hour: Some(over.requests_per_hour.unwrap_or(rph)),
                burst_allowance: Some(over.burst_allowance.unwrap_or(burst)),
            }
        };
        Self(Rc::new(Inner {
            tiers: [
                tier(60.0, 3000.0, 5.0, custom.tier1),
                tier(20.0, 1000.0, 3.0, custom.tier2),
                tier(50.0, 2000.0, 5.0, custom.tier3),
                tier(100.0, 5000.0, 10.0, custom.tier4),
            ],
            state: RefCell::new(State {
                history: Vec::new(),
                queues: Default::default(),
                processing: [false; 4],
            }),
            random,
        }))
    }

    /// `acquire(method, tier)`: the slot is taken at the call where one is free; the returned
    /// promise is the `async` function's.
    pub fn acquire(&self, method: &str, tier: u8) -> Task<Acquired> {
        let promise: Task<Acquired> = Task::pending();
        let cancelled = Rc::new(Cell::new(false));
        let timeout = {
            let (promise, cancelled) = (promise.clone(), cancelled.clone());
            let method = method.to_owned();
            set_timeout(30000.0, move || {
                // A queued request that timed out takes no slot later.
                cancelled.set(true);
                promise.settle(Err(AcquireTimeout { method }));
            })
        };

        if self.0.can_proceed(tier) {
            timeout.clear();
            self.0.record(tier);
            promise.settle(Ok(()));
        } else {
            let settled = promise.clone();
            let waiter: Waiter = Box::new(move |inner: &Inner| {
                if cancelled.get() {
                    return;
                }
                timeout.clear();
                inner.record(tier);
                settled.settle(Ok(()));
            });
            if let Some(queue) = self.0.state.borrow_mut().queues.get_mut(slot(tier)) {
                queue.push_back(waiter);
            }
            Inner::schedule(&self.0, tier);
        }
        start(returned(promise))
    }
}

impl Inner {
    fn config(&self, tier: u8) -> RateLimitConfig {
        let [one, two, three, four] = self.tiers;
        match tier {
            2 => two,
            3 => three,
            4 => four,
            _ => one,
        }
    }

    fn can_proceed(&self, tier: u8) -> bool {
        let config = self.config(tier);
        let now = date_now();
        let mut state = self.state.borrow_mut();

        // `cleanHistory`.
        let cutoff = date_now() - HISTORY_WINDOW_MS;
        if let Some(index) = state.history.iter().position(|r| r.timestamp > cutoff) {
            state.history.drain(..index);
        }

        let within = |window: f64| {
            state
                .history
                .iter()
                .filter(|r| r.tier == tier && now - r.timestamp < window)
                .count() as f64
        };
        if within(60000.0) >= config.requests_per_minute {
            return false;
        }
        if config
            .requests_per_hour
            .is_some_and(|limit| limit != 0.0 && within(3600000.0) >= limit)
        {
            return false;
        }
        let burst = config.burst_allowance.filter(|b| *b != 0.0).unwrap_or(1.0);
        within(1000.0) < burst
    }

    fn record(&self, tier: u8) {
        self.state.borrow_mut().history.push(Record {
            timestamp: date_now(),
            tier,
        });
    }

    fn schedule(this: &Rc<Self>, tier: u8) {
        {
            let mut state = this.state.borrow_mut();
            match state.processing.get_mut(slot(tier)) {
                Some(busy) if !*busy => *busy = true,
                _ => return,
            }
        }
        // `calculateDelay`, with jitter against a thundering herd.
        let interval = 60000.0 / this.config(tier).requests_per_minute;
        let delay = interval.max(100.0) + (this.random)() * 100.0;
        let inner = this.clone();
        set_timeout(delay, move || Self::process(&inner, tier));
    }

    fn process(this: &Rc<Self>, tier: u8) {
        loop {
            let waiting = this
                .state
                .borrow()
                .queues
                .get(slot(tier))
                .is_some_and(|q| !q.is_empty());
            if !waiting || !this.can_proceed(tier) {
                break;
            }
            let next = this
                .state
                .borrow_mut()
                .queues
                .get_mut(slot(tier))
                .and_then(VecDeque::pop_front);
            if let Some(next) = next {
                next(this);
            }
        }
        let more = {
            let mut state = this.state.borrow_mut();
            if let Some(busy) = state.processing.get_mut(slot(tier)) {
                *busy = false;
            }
            state.queues.get(slot(tier)).is_some_and(|q| !q.is_empty())
        };
        if more {
            Self::schedule(this, tier);
        }
    }
}

/// `StreamingRateLimiter`.
pub struct StreamingRateLimiter {
    last_update_time: Cell<f64>,
    min_interval_ms: f64,
}

impl StreamingRateLimiter {
    pub fn new(updates_per_second: f64) -> Self {
        Self {
            last_update_time: Cell::new(0.0),
            min_interval_ms: 1000.0 / updates_per_second,
        }
    }

    /// `acquire`: the wait, where the last update is too near.
    pub fn acquire(self: &Rc<Self>) -> Task<()> {
        let this = self.clone();
        start(async move {
            let since = date_now() - this.last_update_time.get();
            if since < this.min_interval_ms {
                sleep(this.min_interval_ms - since).await;
            }
            this.last_update_time.set(date_now());
        })
    }

    pub fn should_update(&self) -> bool {
        date_now() - self.last_update_time.get() >= self.min_interval_ms
    }
}
