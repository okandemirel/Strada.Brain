//! What a sub-agent's run costs its parent.

use std::cell::Cell;
use std::rc::Rc;

use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_contracts::AppError;
use sb_contracts::agents::multi::delegation::delegation_types::ModelTier;
use sb_log::logger::{Meta, get_logger_safe};
use sb_values::common::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};

use super::admission::estimate_delegation_cost;
use super::supervisor::DelegationManager;
use crate::agents::multi::agent_budget_tracker::{AgentBudgetTracker, CostOptions};

impl DelegationManager {
    /// The run's USD cap is seeded from this manager's headroom.
    pub fn set_unified_budget_manager(&self, manager: Rc<UnifiedBudgetManager>) {
        *self.unified_budget_manager.borrow_mut() = Some(manager);
    }
}

/// The usage sink of one sub-agent and its settlement. Every provider turn is billed as it
/// lands; the tier estimate is only for a run that reported none.
pub(super) struct Billing {
    pub tracker: Rc<AgentBudgetTracker>,
    pub parent_agent_id: String,
    pub reservation_id: Option<String>,
    pub sub_agent_id: String,
    pub tier: ModelTier,
    pub model: String,
    pub usage_events: Cell<u64>,
    pub measured_cost_usd: Cell<f64>,
}

impl Billing {
    pub(super) fn on_usage(&self, provider: &str, usage: CacheableTokenUsage) {
        self.usage_events.set(self.usage_events.get() + 1);
        let cost_usd = estimate_cost_with_cache(&usage, provider);
        self.measured_cost_usd
            .set(self.measured_cost_usd.get() + cost_usd);
        if cost_usd <= 0.0 {
            return; // flat-fee or local provider: nothing to charge
        }
        let recorded = self.tracker.record_cost(
            &self.parent_agent_id,
            cost_usd,
            Some(&CostOptions {
                model: Some(usage.model.unwrap_or_else(|| provider.to_owned())),
                tokens_in: Some(usage.input_tokens),
                tokens_out: Some(usage.output_tokens),
                trigger_name: None,
                reservation_id: self.reservation_id.clone(),
            }),
        );
        if let Err(error) = recorded {
            let mut meta = Meta::new();
            meta.insert("subAgentId", self.sub_agent_id.clone());
            meta.insert("error", error.message);
            let _ = get_logger_safe().error("Delegated sub-agent usage not recorded", Some(meta));
        }
    }

    /// The cost to report: measured when any usage arrived, else the tier estimate, recorded
    /// and logged as an estimate.
    pub(super) fn settle_cost(&self, duration_ms: f64, outcome: &str) -> Result<f64, AppError> {
        let reservation = self.reservation_id.as_deref().filter(|id| !id.is_empty());
        if self.usage_events.get() > 0 {
            if let Some(id) = reservation {
                self.tracker.settle(
                    id,
                    &self.parent_agent_id,
                    self.measured_cost_usd.get(),
                    None,
                )?;
            }
            return Ok(self.measured_cost_usd.get());
        }
        let estimated = estimate_delegation_cost(self.tier, duration_ms);
        let record = CostOptions {
            model: Some(self.model.clone()),
            tokens_in: Some(0.0),
            tokens_out: Some(0.0),
            ..CostOptions::default()
        };
        match reservation {
            Some(id) => {
                self.tracker
                    .settle(id, &self.parent_agent_id, estimated, Some(&record))?;
            }
            None => self
                .tracker
                .record_cost(&self.parent_agent_id, estimated, Some(&record))?,
        }
        let mut meta = Meta::new();
        meta.insert("subAgentId", self.sub_agent_id.clone());
        meta.insert("tier", self.tier.as_str());
        meta.insert("outcome", outcome);
        meta.insert("durationMs", duration_ms);
        meta.insert("estimatedCostUsd", estimated);
        let _ = get_logger_safe().warn(
            "Delegated sub-agent reported no token usage — billing the tier estimate",
            Some(meta),
        );
        Ok(estimated)
    }
}
