//! The gates: whether work may start and go on.

use sb_rt::date_now;

use super::budget_types::{BudgetSource, DEFAULT_BUDGET_CONFIG, has_budget_limit};
use super::reservations::OutstandingFilter;
use super::unified_budget_manager::{
    BudgetError, MONTHLY_WINDOW_MS, ROLLING_WINDOW_MS, UnifiedBudgetManager,
};

/// Let a caller's own reservation stand aside from a gate it asks on its own behalf.
#[derive(Clone, Copy, Debug, Default)]
pub struct BudgetGateOptions<'a> {
    pub ignore_reservation_id: Option<&'a str>,
}

/// Ignore floating point addition noise without rounding the recorded dollars.
fn exceeds_limit(total: f64, limit: f64) -> bool {
    // A NaN on either side makes the comparison false, as it does in the original.
    let roundoff = (f64::EPSILON * total.abs().max(limit.abs()).max(1.0) * 4.0).min(1e-9);
    total - limit > roundoff
}

impl UnifiedBudgetManager {
    /// Recorded spend plus in-flight reservations against the global limits.
    pub fn is_global_exceeded(&self, opts: BudgetGateOptions<'_>) -> Result<bool, BudgetError> {
        let config = self.config_store.get_config()?;
        let now = date_now();
        // Each window counts its own liability.
        for (limit, window) in [
            (config.daily_limit_usd, ROLLING_WINDOW_MS),
            (config.monthly_limit_usd, MONTHLY_WINDOW_MS),
        ] {
            if has_budget_limit(limit) {
                let start = now - window;
                let used = self.storage.sum_budget_since(start)?;
                let outstanding = self.outstanding_usd(OutstandingFilter {
                    ignore_reservation_id: opts.ignore_reservation_id,
                    since: Some(start),
                    ..Default::default()
                })?;
                if used + outstanding >= limit {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub fn is_source_exceeded(
        &self,
        source: BudgetSource,
        source_id: Option<&str>,
        opts: BudgetGateOptions<'_>,
    ) -> Result<bool, BudgetError> {
        let config = self.config_store.get_config()?;
        let daily_start = date_now() - ROLLING_WINDOW_MS;
        let filter = OutstandingFilter {
            source: Some(source),
            ignore_reservation_id: opts.ignore_reservation_id,
            since: Some(daily_start),
            source_id: None,
        };
        // Sub-limits are daily, so their liability is scoped to the daily window.
        if source == BudgetSource::Daemon {
            let limit = config.sub_limits.daemon_daily_usd;
            if limit <= 0.0 {
                return Ok(false);
            }
            let outstanding = self.outstanding_usd(filter)?;
            return Ok(
                self.storage.sum_budget_for_source("daemon", daily_start)? + outstanding >= limit,
            );
        }
        if source == BudgetSource::Agent
            && let Some(id) = source_id.filter(|s| !s.is_empty())
        {
            let limit = config.sub_limits.agent_default_usd;
            if limit <= 0.0 {
                return Ok(false);
            }
            let outstanding = self.outstanding_usd(OutstandingFilter {
                source_id: Some(id),
                ..filter
            })?;
            return Ok(
                self.storage.sum_budget_since_for_agent(daily_start, id)? + outstanding >= limit,
            );
        }
        Ok(false) // chat and verification have no sub-limits
    }

    /// Would `estimated_cost` more fit?
    pub fn can_spend(
        &self,
        estimated_cost: f64,
        source: BudgetSource,
        source_id: Option<&str>,
        opts: BudgetGateOptions<'_>,
    ) -> Result<bool, BudgetError> {
        let config = self.config_store.get_config()?;
        let now = date_now();
        let daily_start = now - ROLLING_WINDOW_MS;
        for (limit, start) in [
            (config.daily_limit_usd, daily_start),
            (config.monthly_limit_usd, now - MONTHLY_WINDOW_MS),
        ] {
            if has_budget_limit(limit) {
                let used = self.storage.sum_budget_since(start)?;
                let outstanding = self.outstanding_usd(OutstandingFilter {
                    ignore_reservation_id: opts.ignore_reservation_id,
                    since: Some(start),
                    ..Default::default()
                })?;
                if limit == 0.0 || exceeds_limit(used + outstanding + estimated_cost, limit) {
                    return Ok(false);
                }
            }
        }
        let pending = self.outstanding_usd(OutstandingFilter {
            source: Some(source),
            source_id,
            ignore_reservation_id: opts.ignore_reservation_id,
            since: Some(daily_start),
        })?;
        let daemon = config.sub_limits.daemon_daily_usd;
        if source == BudgetSource::Daemon && daemon > 0.0 {
            let used = self
                .storage
                .sum_budget_for_source(source.as_str(), daily_start)?;
            return Ok(!exceeds_limit(used + pending + estimated_cost, daemon));
        }
        let agent = config.sub_limits.agent_default_usd;
        if source == BudgetSource::Agent
            && let Some(id) = source_id.filter(|s| !s.is_empty())
            && agent > 0.0
        {
            let used = self.storage.sum_budget_since_for_agent(daily_start, id)?;
            return Ok(!exceeds_limit(used + pending + estimated_cost, agent));
        }
        Ok(true)
    }

    /// Headroom a task run reserves at start when it carries no estimate of its own.
    pub fn get_task_reservation_usd(&self) -> Result<f64, BudgetError> {
        let from_config = self.config_store.get_config()?.task_reservation_usd;
        if let Some(n) = from_config.filter(|n| n.is_finite() && *n >= 0.0) {
            return Ok(n);
        }
        let from_env =
            (self.env)("STRADA_BUDGET_TASK_RESERVATION_USD").map(|v| sb_js::number::to_number(&v));
        if let Some(n) = from_env.filter(|n| n.is_finite() && *n >= 0.0) {
            return Ok(n);
        }
        Ok(DEFAULT_BUDGET_CONFIG.task_reservation_usd.unwrap_or(0.0))
    }
}
