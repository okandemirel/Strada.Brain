//! `agents/iteration-health-tracker.ts`: per-task provider health, with the failure rate over a
//! sliding window, exponential backoff and the advice to retry, ask or abort.

use std::cell::{Cell, RefCell};

use sb_js::number::{number_to_string, to_fixed};

pub const BACKOFF_SCHEDULE_MS: [f64; 5] = [0.0, 10_000.0, 30_000.0, 60_000.0, 120_000.0];
pub const ABORT_FAILURE_RATE: f64 = 0.8;
pub const ASK_USER_CONSECUTIVE: f64 = 3.0;
pub const ABORT_CONSECUTIVE: f64 = 5.0;
pub const SLIDING_WINDOW_SIZE: usize = 10;
/// Failure rate at which asking the user is suggested.
pub const ASK_USER_FAILURE_RATE: f64 = 0.4;
/// Results the window needs before its rate means anything.
pub const MIN_WINDOW_FOR_RATE: usize = 5;

#[derive(Clone, Debug, PartialEq)]
pub enum FailureAction {
    Retry { backoff_ms: f64 },
    AskUser { backoff_ms: f64 },
    Abort { reason: String },
}

impl FailureAction {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Retry { .. } => "retry",
            Self::AskUser { .. } => "ask_user",
            Self::Abort { .. } => "abort",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HealthResult {
    pub success: bool,
    pub timestamp: f64,
    pub provider: Option<String>,
}

#[cfg(any(test, feature = "test-hooks"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusLevel {
    Ok,
    Degraded,
    Critical,
}

#[derive(Debug, Default)]
pub struct IterationHealthTracker {
    results: RefCell<Vec<HealthResult>>,
    consecutive_failures: Cell<f64>,
    total_failures: Cell<f64>,
    backoff_index: Cell<usize>,
}

impl IterationHealthTracker {
    pub fn new() -> Self {
        Self::default()
    }

    fn scheduled(&self) -> f64 {
        BACKOFF_SCHEDULE_MS
            .get(self.backoff_index.get().min(BACKOFF_SCHEDULE_MS.len() - 1))
            .copied()
            .unwrap_or(0.0)
    }

    pub fn record_failure(&self, provider: &str) -> FailureAction {
        self.consecutive_failures
            .set(self.consecutive_failures.get() + 1.0);
        self.total_failures.set(self.total_failures.get() + 1.0);
        self.results.borrow_mut().push(HealthResult {
            success: false,
            timestamp: sb_rt::date_now(),
            provider: Some(provider.to_owned()),
        });

        let backoff_ms = self.scheduled();
        self.backoff_index.set(self.backoff_index.get() + 1);

        if self.should_abort() {
            // The rate is a share of at most ten results: two digits, never refused.
            let percent = to_fixed(self.get_failure_rate() * 100.0, 0).unwrap_or_default();
            return FailureAction::Abort {
                reason: format!(
                    "Failure rate {percent}% with {} consecutive failures",
                    number_to_string(self.consecutive_failures.get())
                ),
            };
        }

        let rate_triggered = self.results.borrow().len() >= MIN_WINDOW_FOR_RATE
            && self.get_failure_rate() >= ASK_USER_FAILURE_RATE;
        if self.consecutive_failures.get() >= ASK_USER_CONSECUTIVE || rate_triggered {
            return FailureAction::AskUser { backoff_ms };
        }
        FailureAction::Retry { backoff_ms }
    }

    pub fn record_success(&self) {
        self.consecutive_failures.set(0.0);
        self.backoff_index.set(0);
        self.results.borrow_mut().push(HealthResult {
            success: true,
            timestamp: sb_rt::date_now(),
            provider: None,
        });
    }

    pub fn get_failure_rate(&self) -> f64 {
        let results = self.results.borrow();
        let window = results
            .iter()
            .skip(results.len().saturating_sub(SLIDING_WINDOW_SIZE));
        let (mut size, mut failures) = (0.0, 0.0);
        for result in window {
            size += 1.0;
            if !result.success {
                failures += 1.0;
            }
        }
        if size == 0.0 { 0.0 } else { failures / size }
    }

    pub fn should_abort(&self) -> bool {
        self.results.borrow().len() >= MIN_WINDOW_FOR_RATE
            && self.get_failure_rate() >= ABORT_FAILURE_RATE
            && self.consecutive_failures.get() >= ABORT_CONSECUTIVE
    }

    pub fn get_consecutive_failures(&self) -> f64 {
        self.consecutive_failures.get()
    }

    pub fn get_total_failures(&self) -> f64 {
        self.total_failures.get()
    }

    /// Recorded results, successes and failures.
    pub fn get_total_results(&self) -> usize {
        self.results.borrow().len()
    }

    /// A short summary for the prompt; `None` when nothing has failed.
    pub fn build_health_summary(&self) -> Option<String> {
        if self.total_failures.get() == 0.0 {
            return None;
        }
        let percent = to_fixed(self.get_failure_rate() * 100.0, 0).unwrap_or_default();
        Some(format!(
            "{} failure(s), {percent}% failure rate, {} consecutive",
            number_to_string(self.total_failures.get()),
            number_to_string(self.consecutive_failures.get())
        ))
    }

    /// Only tests read it.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn get_backoff_ms(&self) -> f64 {
        if self.consecutive_failures.get() == 0.0 {
            return 0.0;
        }
        self.scheduled()
    }

    /// Only tests read it.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn get_status_level(&self) -> StatusLevel {
        match self.consecutive_failures.get() {
            0.0 => StatusLevel::Ok,
            n if n <= 2.0 => StatusLevel::Degraded,
            _ => StatusLevel::Critical,
        }
    }
}
