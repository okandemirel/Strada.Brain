//! Rate limits and the unified budget.

/// `None` means the operator left the limit unset; 0 means unlimited.
#[derive(Clone, Debug, PartialEq)]
pub struct RateLimitConfig {
    pub enabled: bool,
    pub messages_per_minute: Option<f64>,
    pub messages_per_hour: Option<f64>,
    pub tokens_per_day: Option<f64>,
    pub daily_budget_usd: Option<f64>,
    pub monthly_budget_usd: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BudgetConfig {
    pub daily_limit_usd: f64,
    pub monthly_limit_usd: f64,
    pub warn_pct: f64,
}
