//! `daemon/budget/budget-tracker.ts`: LLM costs of daemon calls in a rolling 24 hours.

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::config::subsystem_config_types::{DaemonBudgetConfig, DaemonBudgetScope};
use sb_js::number::{number_to_string, to_number};
use sb_rt::date_now;

const ROLLING_WINDOW_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

/// daemon_state key: when `strada daemon budget reset` last ran (epoch ms).
pub const DAEMON_BUDGET_RESET_KEY: &str = "daemon_budget_reset_at";

/// The entry the tracker writes.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackerEntry {
    pub cost_usd: f64,
    pub model: Option<String>,
    pub tokens_in: Option<f64>,
    pub tokens_out: Option<f64>,
    pub trigger_name: Option<String>,
    pub timestamp: f64,
}

/// What the tracker takes from `DaemonStorage`.
pub trait TrackerStorage {
    fn insert_budget_entry(&self, entry: TrackerEntry) -> Result<(), AppError>;
    fn sum_budget_since(&self, since_ms: f64) -> Result<f64, AppError>;
    fn sum_budget_for_source(&self, source: &str, window_start: f64) -> Result<f64, AppError>;
    fn set_daemon_state(&self, key: &str, value: &str) -> Result<(), AppError>;
    fn get_daemon_state(&self, key: &str) -> Result<Option<String>, AppError>;
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CostOptions {
    pub model: Option<String>,
    pub tokens_in: Option<f64>,
    pub tokens_out: Option<f64>,
    pub trigger_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BudgetUsage {
    pub used_usd: f64,
    pub limit_usd: Option<f64>,
    pub pct: f64,
    /// Which spend `used_usd` sums.
    pub scope: DaemonBudgetScope,
}

pub struct BudgetTracker {
    storage: Rc<dyn TrackerStorage>,
    config: DaemonBudgetConfig,
    reset_at_ms: Cell<Option<f64>>,
}

impl BudgetTracker {
    pub fn new(storage: Rc<dyn TrackerStorage>, config: DaemonBudgetConfig) -> Self {
        Self {
            storage,
            config,
            reset_at_ms: Cell::new(None),
        }
    }

    pub fn record_cost(&self, cost_usd: f64, opts: Option<CostOptions>) -> Result<(), AppError> {
        let opts = opts.unwrap_or_default();
        self.storage.insert_budget_entry(TrackerEntry {
            cost_usd,
            model: opts.model,
            tokens_in: opts.tokens_in,
            tokens_out: opts.tokens_out,
            trigger_name: opts.trigger_name,
            timestamp: date_now(),
        })
    }

    pub fn get_usage(&self) -> Result<BudgetUsage, AppError> {
        // A manual reset moves the start of the window; the ledger is left intact.
        let now = date_now();
        let window_start = (now - ROLLING_WINDOW_MS).max(self.reset_floor()?);
        let scope = self.config.limit_scope.unwrap_or(DaemonBudgetScope::System);
        let used_usd = if scope == DaemonBudgetScope::Daemon {
            self.storage.sum_budget_for_source("daemon", window_start)?
        } else {
            self.storage.sum_budget_since(window_start)?
        };
        let limit_usd = self.config.daily_budget_usd;
        let pct = match limit_usd {
            Some(limit) if limit > 0.0 => used_usd / limit,
            _ => 0.0,
        };
        Ok(BudgetUsage {
            used_usd,
            limit_usd,
            pct,
            scope,
        })
    }

    /// A marker: this tracker counts only spend recorded after it.
    pub fn reset_budget(&self) -> Result<(), AppError> {
        let now = date_now();
        self.storage
            .set_daemon_state(DAEMON_BUDGET_RESET_KEY, &number_to_string(now))?;
        self.reset_at_ms.set(Some(now));
        Ok(())
    }

    /// First timestamp the window may count (0 when never reset).
    fn reset_floor(&self) -> Result<f64, AppError> {
        let at = match self.reset_at_ms.get() {
            Some(at) => at,
            None => {
                let stored = self
                    .storage
                    .get_daemon_state(DAEMON_BUDGET_RESET_KEY)?
                    .map_or(f64::NAN, |v| to_number(&v));
                let at = if stored.is_finite() { stored } else { 0.0 };
                self.reset_at_ms.set(Some(at));
                at
            }
        };
        // Spend recorded in the reset's own millisecond belongs to before it.
        Ok(if at > 0.0 { at + 1.0 } else { 0.0 })
    }
}
