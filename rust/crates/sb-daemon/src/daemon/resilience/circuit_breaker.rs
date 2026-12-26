//! `daemon/resilience/circuit-breaker.ts`: CLOSED, OPEN after too many failures in a row,
//! HALF_OPEN after a cooldown that doubles with each failed trial.

use std::cell::Cell;

use sb_js::number::js_min;
use sb_rt::date_now;

pub use sb_contracts::daemon::daemon_types::CircuitState;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CircuitBreakerSnapshot {
    pub state: CircuitState,
    pub consecutive_failures: f64,
    pub last_failure_time: f64,
    pub cooldown_ms: f64,
}

pub struct CircuitBreaker {
    snapshot: Cell<CircuitBreakerSnapshot>,
    failure_threshold: f64,
    base_cooldown_ms: f64,
    max_cooldown_ms: f64,
}

impl CircuitBreaker {
    pub fn new(failure_threshold: f64, base_cooldown_ms: f64, max_cooldown_ms: f64) -> Self {
        CircuitBreaker {
            snapshot: Cell::new(CircuitBreakerSnapshot {
                state: CircuitState::Closed,
                consecutive_failures: 0.0,
                last_failure_time: 0.0,
                cooldown_ms: base_cooldown_ms,
            }),
            failure_threshold,
            base_cooldown_ms,
            max_cooldown_ms,
        }
    }

    pub fn deserialize(
        data: CircuitBreakerSnapshot,
        failure_threshold: f64,
        base_cooldown_ms: f64,
        max_cooldown_ms: f64,
    ) -> Self {
        let breaker = Self::new(failure_threshold, base_cooldown_ms, max_cooldown_ms);
        breaker.snapshot.set(data);
        breaker
    }

    fn change(&self, change: impl FnOnce(&mut CircuitBreakerSnapshot)) {
        let mut snapshot = self.snapshot.get();
        change(&mut snapshot);
        self.snapshot.set(snapshot);
    }

    /// Whether the trigger is skipped. A cooldown that ran out moves OPEN to HALF_OPEN.
    pub fn is_open(&self) -> bool {
        let now = self.snapshot.get();
        if now.state != CircuitState::Open {
            return false;
        }
        if date_now() - now.last_failure_time >= now.cooldown_ms {
            self.change(|s| s.state = CircuitState::HalfOpen);
            return false;
        }
        true
    }

    /// Any success ends the streak; a successful trial also closes the circuit.
    pub fn record_success(&self) {
        self.change(|s| {
            s.consecutive_failures = 0.0;
            if s.state == CircuitState::HalfOpen {
                s.state = CircuitState::Closed;
                s.cooldown_ms = self.base_cooldown_ms;
            }
        });
    }

    pub fn record_failure(&self) {
        let at = date_now();
        self.change(|s| {
            s.consecutive_failures += 1.0;
            s.last_failure_time = at;
            if s.state == CircuitState::HalfOpen {
                s.cooldown_ms = js_min(s.cooldown_ms * 2.0, self.max_cooldown_ms);
                s.state = CircuitState::Open;
            } else if s.consecutive_failures >= self.failure_threshold {
                s.state = CircuitState::Open;
            }
        });
    }

    pub fn reset(&self) {
        self.change(|s| {
            s.state = CircuitState::Closed;
            s.consecutive_failures = 0.0;
            s.last_failure_time = 0.0;
            s.cooldown_ms = self.base_cooldown_ms;
        });
    }

    pub fn get_state(&self) -> CircuitState {
        self.snapshot.get().state
    }

    pub fn serialize(&self) -> CircuitBreakerSnapshot {
        self.snapshot.get()
    }
}
