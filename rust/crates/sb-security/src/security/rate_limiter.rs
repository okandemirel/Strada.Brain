//! `src/security/rate-limiter.ts`: per-user message rates, the daily token quota and the
//! spend budgets.

use std::cell::RefCell;
use std::collections::HashMap;

use sb_js::json::{self, Value};
use sb_js::number::{number_to_string, to_fixed, to_locale_string_en_us, to_number};
use sb_js::{JsError, date, trim};
use sb_log::{Meta, MetaValue, get_logger};
use sb_rt::date_now;
use sb_values::common::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};

use crate::Error;

/// Every limit here: 0 means unlimited.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RateLimitConfig {
    pub messages_per_minute: f64,
    pub messages_per_hour: f64,
    pub tokens_per_day: f64,
    pub daily_budget_usd: f64,
    pub monthly_budget_usd: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RateLimitResult {
    pub allowed: bool,
    pub reason: Option<String>,
    pub retry_after_ms: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct QuotaSnapshot {
    pub tokens_today: f64,
    pub cost_today: f64,
    pub cost_this_month: f64,
    pub messages_today: f64,
    pub active_users: f64,
}

/// The fields a dashboard POST may change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RateLimitSettingField {
    MessagesPerMinute,
    MessagesPerHour,
    TokensPerDay,
}

pub struct RateLimitSetting {
    pub field: RateLimitSettingField,
    pub storage_key: &'static str,
    /// Above this a value is a typo, not a policy.
    pub max: f64,
}

/// The one table that validation, the live update and the startup restore follow.
pub const RATE_LIMIT_SETTINGS: [RateLimitSetting; 3] = [
    RateLimitSetting {
        field: RateLimitSettingField::MessagesPerMinute,
        storage_key: "rate_limit_messages_per_minute",
        max: 100_000.0,
    },
    RateLimitSetting {
        field: RateLimitSettingField::MessagesPerHour,
        storage_key: "rate_limit_messages_per_hour",
        max: 1_000_000.0,
    },
    RateLimitSetting {
        field: RateLimitSettingField::TokensPerDay,
        storage_key: "rate_limit_tokens_per_day",
        max: 10_000_000_000.0,
    },
];

impl RateLimitSettingField {
    pub fn name(self) -> &'static str {
        match self {
            Self::MessagesPerMinute => "messagesPerMinute",
            Self::MessagesPerHour => "messagesPerHour",
            Self::TokensPerDay => "tokensPerDay",
        }
    }

    fn max(self) -> f64 {
        match self {
            Self::MessagesPerMinute => RATE_LIMIT_SETTINGS[0].max,
            Self::MessagesPerHour => RATE_LIMIT_SETTINGS[1].max,
            Self::TokensPerDay => RATE_LIMIT_SETTINGS[2].max,
        }
    }
}

/// The number this value means, or why it is not a limit.
pub fn parse_rate_limit_value(field: RateLimitSettingField, raw: &Value) -> Result<f64, String> {
    let refuse = |why: String| Err(format!("{}: {why}", field.name()));
    let numeric = match raw {
        Value::Number(n) => Some(*n),
        Value::String(s) => {
            let text = s.to_string_lossy();
            let n = to_number(&text);
            (!trim(&text).is_empty() && n.is_finite()).then_some(n)
        }
        _ => None,
    };
    let Some(n) = numeric else {
        let got = match raw {
            Value::String(_) => json::stringify(raw).unwrap_or_else(|e| e.message),
            Value::Undefined => "undefined".to_owned(),
            Value::Bool(_) => "boolean".to_owned(),
            Value::Number(_) => "number".to_owned(),
            Value::Null | Value::Array(_) | Value::Object(_) => "object".to_owned(),
        };
        return refuse(format!("expected a number, got {got}"));
    };
    if !n.is_finite() {
        return refuse("must be a finite number".to_owned());
    }
    if n.fract() != 0.0 {
        return refuse("must be a whole number".to_owned());
    }
    if n < 0.0 {
        return refuse("must not be negative (0 means unlimited)".to_owned());
    }
    if n > field.max() {
        let max = to_locale_string_en_us(field.max());
        return refuse(format!("must not exceed {max}"));
    }
    Ok(n)
}

/// What the limiter is told to enforce, in the order the fields were given.
pub type RateLimitPatch = Vec<(RateLimitSettingField, f64)>;

/// The durable spend ledger the cost counters are seeded from.
pub trait SpendLedgerReader {
    /// Recorded USD spend at or after `window_start` (epoch ms); an error is its message.
    fn recorded_spend_since(&self, window_start: f64) -> Result<f64, String>;
}

/// The least a store of overrides has to offer.
pub trait RateLimitOverrideSource {
    fn get_settings_override(&self, key: &str) -> Result<Option<String>, String>;
}

/// The logger `applyStoredRateLimitOverrides` is handed.
pub trait OverrideLogger {
    fn info(&self, message: &str, meta: Meta);
    fn warn(&self, message: &str, meta: Meta);
}

/// Put the stored overrides in force on a limiter just built from config. A corrupt or
/// out-of-range stored value is ignored and logged, never enforced.
pub fn apply_stored_rate_limit_overrides(
    limiter: &RateLimiter,
    storage: &dyn RateLimitOverrideSource,
    logger: Option<&dyn OverrideLogger>,
) -> Result<RateLimitPatch, Error> {
    let mut patch = RateLimitPatch::new();
    for setting in &RATE_LIMIT_SETTINGS {
        // An unreadable store is not a limit change.
        let Ok(Some(raw)) = storage.get_settings_override(setting.storage_key) else {
            continue;
        };
        match parse_rate_limit_value(setting.field, &Value::String(raw.as_str().into())) {
            Ok(value) => patch.push((setting.field, value)),
            Err(reason) => {
                if let Some(logger) = logger {
                    let meta = [
                        ("key", MetaValue::from(setting.storage_key)),
                        ("value", MetaValue::from(raw)),
                        ("reason", MetaValue::from(reason)),
                    ];
                    logger.warn(
                        "Stored rate-limit override ignored",
                        meta.into_iter().collect(),
                    );
                }
            }
        }
    }
    if !patch.is_empty() {
        let values: Vec<(RateLimitSettingField, Value)> = patch
            .iter()
            .map(|&(field, n)| (field, Value::Number(n)))
            .collect();
        limiter.update_config(&values)?;
        if let Some(logger) = logger {
            let meta = patch
                .iter()
                .map(|&(field, n)| (field.name(), MetaValue::from(n)));
            logger.info("Stored rate-limit overrides applied", meta.collect());
        }
    }
    Ok(patch)
}

#[derive(Debug, Default)]
struct UserBucket {
    minute: Vec<f64>,
    hour: Vec<f64>,
}

impl UserBucket {
    fn prune(&mut self, now: f64) {
        self.minute.retain(|&t| t > now - 60_000.0);
        self.hour.retain(|&t| t > now - 3_600_000.0);
    }

    fn is_empty(&self) -> bool {
        self.minute.is_empty() && self.hour.is_empty()
    }
}

#[derive(Debug, Default)]
struct State {
    config: RateLimitConfig,
    user_buckets: HashMap<String, UserBucket>,
    daily_tokens: f64,
    daily_cost: f64,
    monthly_cost: f64,
    day_start: f64,
    month_start: f64,
    messages_today: f64,
}

/// `Math.max` of a counter and a finite amount: a counter that is NaN stays NaN.
fn math_max(counted: f64, seeded: f64) -> f64 {
    if counted.is_nan() || counted > seeded {
        counted
    } else {
        seeded
    }
}

const DAY_MS: f64 = 86_400_000.0;

fn start_of_day_utc(now: f64) -> f64 {
    (now / DAY_MS).floor() * DAY_MS
}

/// `Date.UTC(year, month, 1)` of the moment `now`.
fn start_of_month_utc(now: f64) -> f64 {
    // The civil date of a day number, counted from 1 March of year 0.
    let day = (now / DAY_MS).floor() as i64 + 719_468;
    let era = day.div_euclid(146_097);
    let of_era = day.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * of_year + 2) / 153;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    date::utc_ms(year as f64, (month - 1) as f64, 1.0, 0.0, 0.0, 0.0, 0.0)
}

impl State {
    fn rotate_periods(&mut self, now: f64) {
        let day = start_of_day_utc(now);
        if day > self.day_start {
            self.daily_tokens = 0.0;
            self.daily_cost = 0.0;
            self.messages_today = 0.0;
            self.day_start = day;
            self.user_buckets.retain(|_, bucket| {
                bucket.prune(now);
                !bucket.is_empty()
            });
        }
        let month = start_of_month_utc(now);
        if month > self.month_start {
            self.monthly_cost = 0.0;
            self.month_start = month;
        }
    }

    /// Why the message is refused, if it is.
    fn refusal(&self, bucket: &UserBucket, now: f64) -> Result<Option<RateLimitResult>, JsError> {
        let config = &self.config;
        let refused = |reason: String, retry_after_ms: Option<f64>| {
            Ok(Some(RateLimitResult {
                allowed: false,
                reason: Some(reason),
                retry_after_ms,
            }))
        };
        for (limit, times, window, unit) in [
            (
                config.messages_per_minute,
                &bucket.minute,
                60_000.0,
                "minute",
            ),
            (config.messages_per_hour, &bucket.hour, 3_600_000.0, "hour"),
        ] {
            if limit > 0.0 && times.len() as f64 >= limit {
                let oldest = times.first().copied().unwrap_or(f64::NAN);
                return refused(
                    format!(
                        "Rate limit: max {} messages/{unit}",
                        number_to_string(limit)
                    ),
                    Some((oldest + window - now).max(1000.0)),
                );
            }
        }
        if config.tokens_per_day > 0.0 && self.daily_tokens >= config.tokens_per_day {
            return refused(
                format!(
                    "Daily token quota exceeded ({}/{})",
                    to_locale_string_en_us(self.daily_tokens),
                    to_locale_string_en_us(config.tokens_per_day)
                ),
                None,
            );
        }
        for (budget, cost, period) in [
            (config.daily_budget_usd, self.daily_cost, "Daily"),
            (config.monthly_budget_usd, self.monthly_cost, "Monthly"),
        ] {
            if budget > 0.0 && cost >= budget {
                let (cost, budget) = (to_fixed(cost, 2)?, to_fixed(budget, 2)?);
                return refused(
                    format!("{period} budget exceeded (${cost}/${budget})"),
                    None,
                );
            }
        }
        Ok(None)
    }
}

/// The config a limiter is built from; an absent field is 0.
#[derive(Clone, Copy, Debug, Default)]
pub struct RateLimitOptions {
    pub messages_per_minute: Option<f64>,
    pub messages_per_hour: Option<f64>,
    pub tokens_per_day: Option<f64>,
    pub daily_budget_usd: Option<f64>,
    pub monthly_budget_usd: Option<f64>,
}

#[derive(Debug)]
pub struct RateLimiter {
    state: RefCell<State>,
}

impl RateLimiter {
    pub fn new(
        config: RateLimitOptions,
        spend_ledger: Option<&dyn SpendLedgerReader>,
    ) -> Result<Self, Error> {
        let now = date_now();
        let limiter = Self {
            state: RefCell::new(State {
                config: RateLimitConfig {
                    messages_per_minute: config.messages_per_minute.unwrap_or(0.0),
                    messages_per_hour: config.messages_per_hour.unwrap_or(0.0),
                    tokens_per_day: config.tokens_per_day.unwrap_or(0.0),
                    daily_budget_usd: config.daily_budget_usd.unwrap_or(0.0),
                    monthly_budget_usd: config.monthly_budget_usd.unwrap_or(0.0),
                },
                day_start: start_of_day_utc(now),
                month_start: start_of_month_utc(now),
                ..State::default()
            }),
        };
        if let Some(ledger) = spend_ledger {
            limiter.seed_spend(ledger)?;
        }
        Ok(limiter)
    }

    /// Seed the cost counters from the ledger: the larger of what was counted and what the
    /// ledger holds, so that seeding never lowers a counter or counts a cost twice.
    pub fn seed_spend(&self, ledger: &dyn SpendLedgerReader) -> Result<(), Error> {
        let (day_start, month_start) = {
            let mut state = self.state.borrow_mut();
            state.rotate_periods(date_now());
            (state.day_start, state.month_start)
        };
        // The ledger is the caller's: nothing is borrowed while it reads.
        let read = ledger
            .recorded_spend_since(day_start)
            .and_then(|daily| Ok((daily, ledger.recorded_spend_since(month_start)?)));
        let (daily, monthly) = match read {
            Ok(spent) => spent,
            Err(error) => {
                let meta = [("error", MetaValue::from(error))].into_iter().collect();
                let message =
                    "Rate limiter could not read the spend ledger; cost counters not seeded";
                let _ = get_logger()?.warn(message, Some(meta));
                return Ok(());
            }
        };
        let mut state = self.state.borrow_mut();
        if daily.is_finite() && daily > 0.0 {
            state.daily_cost = math_max(state.daily_cost, daily);
        }
        if monthly.is_finite() && monthly > 0.0 {
            state.monthly_cost = math_max(state.monthly_cost, monthly);
        }
        Ok(())
    }

    pub fn get_config(&self) -> RateLimitConfig {
        self.state.borrow().config
    }

    /// Change what the running limiter enforces. Every value is validated before any is
    /// assigned; in-flight counters are kept.
    pub fn update_config(&self, patch: &[(RateLimitSettingField, Value)]) -> Result<(), Error> {
        let mut validated = RateLimitPatch::new();
        for (field, raw) in patch {
            if matches!(raw, Value::Undefined) {
                continue;
            }
            let value = parse_rate_limit_value(*field, raw).map_err(Error::InvalidRateLimit)?;
            validated.push((*field, value));
        }
        let mut state = self.state.borrow_mut();
        for (field, value) in validated {
            let slot = match field {
                RateLimitSettingField::MessagesPerMinute => &mut state.config.messages_per_minute,
                RateLimitSettingField::MessagesPerHour => &mut state.config.messages_per_hour,
                RateLimitSettingField::TokensPerDay => &mut state.config.tokens_per_day,
            };
            *slot = value;
        }
        Ok(())
    }

    pub fn check_message_rate(&self, user_id: &str) -> Result<RateLimitResult, JsError> {
        let now = date_now();
        let mut state = self.state.borrow_mut();
        state.rotate_periods(now);

        // A drained bucket is dropped here, and put back only if the message is allowed.
        let mut bucket = state.user_buckets.remove(user_id).unwrap_or_default();
        bucket.prune(now);
        let refusal = state.refusal(&bucket, now);
        if matches!(refusal, Ok(None)) {
            bucket.minute.push(now);
            bucket.hour.push(now);
            state.messages_today += 1.0;
        }
        if !bucket.is_empty() {
            state.user_buckets.insert(user_id.to_owned(), bucket);
        }
        Ok(refusal?.unwrap_or(RateLimitResult {
            allowed: true,
            reason: None,
            retry_after_ms: None,
        }))
    }

    /// Record the usage of one API call. The cached share of the prompt is priced as the
    /// ledger prices it.
    pub fn record_token_usage(
        &self,
        usage: CacheableTokenUsage,
        provider: &str,
    ) -> Result<(), Error> {
        let now = date_now();
        let mut state = self.state.borrow_mut();
        state.rotate_periods(now);

        let cost = estimate_cost_with_cache(&usage, provider);
        state.daily_tokens += usage.input_tokens + usage.output_tokens;
        state.daily_cost += cost;
        state.monthly_cost += cost;
        drop(state);

        let logger = get_logger()?;
        let meta = [
            ("inputTokens", MetaValue::from(usage.input_tokens)),
            ("outputTokens", MetaValue::from(usage.output_tokens)),
            ("provider", MetaValue::from(provider)),
            // Named so a $0 line reads as a free model rather than a lost cost.
            (
                "model",
                usage
                    .model
                    .map_or(MetaValue::from(Value::Null), MetaValue::from),
            ),
            ("estimatedCostUsd", MetaValue::from(to_fixed(cost, 4)?)),
        ];
        let _ = logger.debug("Token usage recorded", Some(meta.into_iter().collect()));
        Ok(())
    }

    pub fn get_snapshot(&self) -> QuotaSnapshot {
        let mut state = self.state.borrow_mut();
        state.rotate_periods(date_now());
        QuotaSnapshot {
            tokens_today: state.daily_tokens,
            cost_today: state.daily_cost,
            cost_this_month: state.monthly_cost,
            messages_today: state.messages_today,
            active_users: state.user_buckets.len() as f64,
        }
    }
}
