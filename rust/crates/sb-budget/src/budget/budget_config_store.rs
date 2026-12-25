//! `budget/budget-config-store.ts`.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, parse_float};

use super::budget_types::{DEFAULT_BUDGET_CONFIG, NO_BUDGET_LIMIT, SubLimits, UnifiedBudgetConfig};

/// The storage the config store reads and writes.
pub trait BudgetConfigStorage {
    fn set_budget_config(&self, key: &str, value: &str) -> Result<(), AppError>;
    /// `Record<string, string>`.
    fn get_all_budget_config(&self) -> Result<Object, AppError>;
}

/// `process.env`: asked each time, as the original reads the live object.
pub type EnvLookup = Rc<dyn Fn(&str) -> Option<String>>;

/// The environment of this process.
pub fn process_env() -> EnvLookup {
    Rc::new(|name| std::env::var_os(name).map(|v| v.to_string_lossy().into_owned()))
}

/// `Partial<UnifiedBudgetConfig>` with partial sub-limits.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BudgetConfigUpdate {
    pub daily_limit_usd: Option<f64>,
    pub monthly_limit_usd: Option<f64>,
    pub warn_pct: Option<f64>,
    pub sub_limits: Option<SubLimitsUpdate>,
    pub interactive_token_budget: Option<f64>,
    pub task_reservation_usd: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SubLimitsUpdate {
    pub daemon_daily_usd: Option<f64>,
    pub agent_default_usd: Option<f64>,
    pub verification_pct: Option<f64>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("warnPct must be between 0.1 and 0.99")]
    WarnPct,
    #[error("dailyLimitUsd must be -1 (no limit) or a finite number >= 0")]
    DailyLimit,
    #[error("monthlyLimitUsd must be -1 (no limit) or a finite number >= 0")]
    MonthlyLimit,
    #[error("daemonDailyUsd must be a finite number >= 0")]
    DaemonDaily,
    #[error("agentDefaultUsd must be a finite number >= 0")]
    AgentDefault,
    #[error("verificationPct must be a finite number between 0 and 1")]
    VerificationPct,
    #[error("interactiveTokenBudget must be -1 (unlimited) or a finite number >= 0")]
    InteractiveTokenBudget,
    #[error("taskReservationUsd must be a finite number >= 0")]
    TaskReservation,
    #[error(transparent)]
    Storage(#[from] AppError),
}

fn parse_num(s: Option<&str>) -> Option<f64> {
    let n = parse_float(s?);
    (n.is_finite() && n >= -1.0).then_some(n)
}

/// A 0-100 percentage as a 0-1 fraction; out-of-range values are ignored.
fn percent_as_fraction(pct: Option<f64>) -> Option<f64> {
    pct.filter(|p| *p >= 0.0 && *p <= 100.0).map(|p| p / 100.0)
}

pub struct BudgetConfigStore {
    storage: Rc<dyn BudgetConfigStorage>,
    env: EnvLookup,
    cached: RefCell<Option<UnifiedBudgetConfig>>,
}

impl BudgetConfigStore {
    pub fn new(storage: Rc<dyn BudgetConfigStorage>, env: EnvLookup) -> Self {
        Self {
            storage,
            env,
            cached: RefCell::new(None),
        }
    }

    pub fn get_config(&self) -> Result<UnifiedBudgetConfig, AppError> {
        if let Some(cached) = self.cached.borrow().as_ref() {
            return Ok(cached.clone());
        }
        let resolved = self.resolve()?;
        *self.cached.borrow_mut() = Some(resolved.clone());
        Ok(resolved)
    }

    /// Validates and persists field by field: a refused field leaves the earlier ones written.
    pub fn update_config(&self, partial: &BudgetConfigUpdate) -> Result<(), ConfigError> {
        let set = |key: &str, value: f64| {
            self.storage
                .set_budget_config(key, &number_to_string(value))
        };
        if partial.warn_pct.is_some_and(|w| w < 0.1 || w > 0.99) {
            return Err(ConfigError::WarnPct);
        }
        if let Some(v) = partial.daily_limit_usd {
            if !v.is_finite() || v < NO_BUDGET_LIMIT {
                return Err(ConfigError::DailyLimit);
            }
            set("dailyLimitUsd", v)?;
        }
        if let Some(v) = partial.monthly_limit_usd {
            if !v.is_finite() || v < NO_BUDGET_LIMIT {
                return Err(ConfigError::MonthlyLimit);
            }
            set("monthlyLimitUsd", v)?;
        }
        if let Some(v) = partial.warn_pct {
            set("warnPct", v)?;
        }
        if let Some(sl) = &partial.sub_limits {
            if let Some(v) = sl.daemon_daily_usd {
                if !v.is_finite() || v < 0.0 {
                    return Err(ConfigError::DaemonDaily);
                }
                set("subLimits.daemonDailyUsd", v)?;
            }
            if let Some(v) = sl.agent_default_usd {
                if !v.is_finite() || v < 0.0 {
                    return Err(ConfigError::AgentDefault);
                }
                set("subLimits.agentDefaultUsd", v)?;
            }
            if let Some(v) = sl.verification_pct {
                if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                    return Err(ConfigError::VerificationPct);
                }
                set("subLimits.verificationPct", v)?;
            }
        }
        if let Some(v) = partial.interactive_token_budget {
            if !v.is_finite() || v < -1.0 {
                return Err(ConfigError::InteractiveTokenBudget);
            }
            set("interactiveTokenBudget", v)?;
        }
        if let Some(v) = partial.task_reservation_usd {
            if !v.is_finite() || v < 0.0 {
                return Err(ConfigError::TaskReservation);
            }
            set("taskReservationUsd", v)?;
        }
        *self.cached.borrow_mut() = None;
        Ok(())
    }

    fn resolve(&self) -> Result<UnifiedBudgetConfig, AppError> {
        let overrides = self.storage.get_all_budget_config()?;
        let stored = |key: &str| match overrides.get(key) {
            Some(Value::String(s)) => parse_num(Some(&s.to_string_lossy())),
            _ => None,
        };
        let env = |key: &str| parse_num((self.env)(key).as_deref());
        let val = |key: &str, env_key: &str, fallback: f64| {
            stored(key).or_else(|| env(env_key)).unwrap_or(fallback)
        };
        let interactive =
            stored("interactiveTokenBudget").or_else(|| env("STRADA_INTERACTIVE_TOKEN_BUDGET"));
        let d = DEFAULT_BUDGET_CONFIG;
        Ok(UnifiedBudgetConfig {
            daily_limit_usd: val(
                "dailyLimitUsd",
                "STRADA_BUDGET_DAILY_USD",
                d.daily_limit_usd,
            ),
            monthly_limit_usd: val(
                "monthlyLimitUsd",
                "STRADA_BUDGET_MONTHLY_USD",
                d.monthly_limit_usd,
            ),
            warn_pct: val("warnPct", "STRADA_BUDGET_WARN_PCT", d.warn_pct),
            sub_limits: SubLimits {
                daemon_daily_usd: val(
                    "subLimits.daemonDailyUsd",
                    "STRADA_DAEMON_DAILY_BUDGET",
                    d.sub_limits.daemon_daily_usd,
                ),
                agent_default_usd: val(
                    "subLimits.agentDefaultUsd",
                    "AGENT_DEFAULT_BUDGET_USD",
                    d.sub_limits.agent_default_usd,
                ),
                // Stored as a fraction; the env variable is a percentage.
                verification_pct: stored("subLimits.verificationPct")
                    .or_else(|| percent_as_fraction(env("SUPERVISOR_VERIFICATION_BUDGET_PCT")))
                    .unwrap_or(d.sub_limits.verification_pct),
            },
            interactive_token_budget: interactive.filter(|v| *v >= -1.0),
            task_reservation_usd: Some(val(
                "taskReservationUsd",
                "STRADA_BUDGET_TASK_RESERVATION_USD",
                d.task_reservation_usd.unwrap_or(0.0),
            )),
        })
    }
}
