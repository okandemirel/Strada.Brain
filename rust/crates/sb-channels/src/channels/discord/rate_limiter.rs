//! `channels/discord/rate-limiter.ts`: a token bucket for the global limit of the Discord API.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::Future;
use std::rc::Rc;

use sb_log::Level;
use sb_rt::{Task, TimerHandle, date_now, set_timeout, start, yield_now};

use super::bot::log;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RateLimitConfig {
    pub requests_per_second: f64,
    pub min_delay_ms: f64,
    pub burst_size: f64,
    pub cooldown_ms: f64,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            requests_per_second: 50.0,
            min_delay_ms: 20.0,
            burst_size: 5.0,
            cooldown_ms: 1000.0,
        }
    }
}

/// `Math.min` and `Math.max`, which keep a NaN.
fn min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

fn max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

struct State {
    tokens: f64,
    last_token_refill: f64,
    queue: VecDeque<Task<()>>,
    processing: bool,
    consecutive_errors: f64,
    cooldown_timer: Option<TimerHandle>,
    disposed: bool,
}

/// A handle: clones are the same limiter.
#[derive(Clone)]
pub struct DiscordRateLimiter {
    config: RateLimitConfig,
    state: Rc<RefCell<State>>,
}

/// `new Promise((resolve) => setTimeout(resolve, ms))`.
fn delay(ms: f64) -> Task<()> {
    let elapsed: Task<()> = Task::pending();
    let resolve = elapsed.clone();
    set_timeout(ms, move || resolve.settle(()));
    elapsed
}

impl DiscordRateLimiter {
    pub fn new(config: RateLimitConfig) -> Self {
        Self {
            config,
            state: Rc::new(RefCell::new(State {
                tokens: config.burst_size,
                last_token_refill: date_now(),
                queue: VecDeque::new(),
                processing: false,
                consecutive_errors: 0.0,
                cooldown_timer: None,
                disposed: false,
            })),
        }
    }

    /// Waits until a request may be made. The place in the queue is taken at the call.
    pub fn acquire(&self) -> impl Future<Output = ()> + use<> {
        let permit: Task<()> = Task::pending();
        self.state.borrow_mut().queue.push_back(permit.clone());
        self.run_queue();
        // An `async` function returning a promise looks at it a tick after the call, and one
        // that is settled by then takes a tick more than one that settles later.
        async move {
            yield_now().await;
            if permit.is_settled() {
                yield_now().await;
            }
            permit.await;
        }
    }

    /// A rate-limit error from Discord: a cooldown with no tokens.
    pub fn report_rate_limit_error(
        &self,
        retry_after_ms: Option<f64>,
    ) -> Result<(), sb_contracts::AppError> {
        let (errors, cooldown) = {
            let mut state = self.state.borrow_mut();
            state.consecutive_errors += 1.0;
            let errors = state.consecutive_errors;
            (
                errors,
                retry_after_ms.unwrap_or(self.config.cooldown_ms * errors),
            )
        };
        log(
            Level::Warn,
            "Discord rate limit hit",
            [
                ("cooldownMs", cooldown.into()),
                ("consecutiveErrors", errors.into()),
            ],
        )?;

        let previous = {
            let mut state = self.state.borrow_mut();
            state.tokens = 0.0;
            state.cooldown_timer.take()
        };
        if let Some(timer) = previous {
            timer.clear();
        }
        let this = self.clone();
        let timer = set_timeout(cooldown, move || {
            {
                let mut state = this.state.borrow_mut();
                state.cooldown_timer = None;
                if state.disposed {
                    return;
                }
                state.tokens = this.config.burst_size;
                state.consecutive_errors = max(0.0, state.consecutive_errors - 1.0);
            }
            this.run_queue();
        });
        self.state.borrow_mut().cooldown_timer = Some(timer);
        Ok(())
    }

    /// Clears the cooldown and lets every waiter go.
    pub fn dispose(&self) {
        let (timer, waiters) = {
            let mut state = self.state.borrow_mut();
            state.disposed = true;
            (
                state.cooldown_timer.take(),
                std::mem::take(&mut state.queue),
            )
        };
        if let Some(timer) = timer {
            timer.clear();
        }
        for waiter in waiters {
            waiter.settle(());
        }
    }

    /// `void this.processQueue()`.
    fn run_queue(&self) {
        let _ = start(self.clone().process_queue());
    }

    async fn process_queue(self) {
        {
            let mut state = self.state.borrow_mut();
            if state.processing {
                return;
            }
            state.processing = true;
        }
        let ms_per_token = 1000.0 / self.config.requests_per_second;
        loop {
            if self.state.borrow().queue.is_empty() {
                break;
            }
            self.refill_tokens();
            let tokens = self.state.borrow().tokens;
            if tokens >= 1.0 {
                let waiter = {
                    let mut state = self.state.borrow_mut();
                    let waiter = state.queue.pop_front();
                    if waiter.is_some() {
                        state.tokens -= 1.0;
                    }
                    waiter
                };
                if let Some(waiter) = waiter {
                    waiter.settle(());
                }
            } else {
                delay(((1.0 - tokens) * ms_per_token).ceil()).await;
            }
            if !self.state.borrow().queue.is_empty() {
                delay(self.config.min_delay_ms).await;
            }
        }
        self.state.borrow_mut().processing = false;
    }

    fn refill_tokens(&self) {
        let now = date_now();
        let mut state = self.state.borrow_mut();
        let passed = now - state.last_token_refill;
        let to_add = (passed / (1000.0 / self.config.requests_per_second)).floor();
        if to_add > 0.0 {
            state.tokens = min(self.config.burst_size, state.tokens + to_add);
            state.last_token_refill = now;
        }
    }
}
