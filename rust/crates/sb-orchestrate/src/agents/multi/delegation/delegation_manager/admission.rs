//! What a delegation passes before it starts: its history, the providers' health, the run's and
//! the agent's budget, and a concurrency slot.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::control::budget::Budget;
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationRequest, DelegationTypeConfig, ModelTier,
};
use sb_js::number::{number_to_string, to_fixed};
use sb_kernel::agent_core::control::budget::create_budget;
use sb_log::logger::{Meta, get_logger_safe};
use sb_providers::agents::providers::provider_outage::is_current_chain_member_name;
use sb_rt::date_now;

use super::supervisor::DelegationManager;
use crate::agents::multi::delegation::delegation_budget::{
    DelegationOutcomeLike, resolve_delegation_budget,
};

/// What admission hands the run: the slot it holds and the reservation the caller releases.
pub(super) struct Permit {
    pub type_config: DelegationTypeConfig,
    pub effective_tier: ModelTier,
    pub reservation_id: Option<String>,
    /// This delegation's share of the calling run's budget, over its escalation attempts.
    pub run_budget: Option<Rc<dyn Budget>>,
}

fn dollars(value: f64) -> String {
    to_fixed(value, 2).unwrap_or_default()
}

impl DelegationManager {
    pub(super) fn prepare_request(&self, request: &DelegationRequest) -> Result<Permit, AppError> {
        let configured = self.resolve_type_config(&request.r#type)?;
        // A cancelled run starts no more sub-agents.
        if request
            .tool_context
            .signal
            .as_ref()
            .is_some_and(sb_rt::AbortSignal::aborted)
        {
            return Err(AppError::new(format!(
                "Delegation {} not started: the calling run was cancelled",
                request.r#type
            )));
        }
        let recent: Vec<DelegationOutcomeLike> = self
            .opts
            .delegation_log
            .get_recent_by_type(&request.r#type, Some(10.0))?
            .into_iter()
            .map(|entry| DelegationOutcomeLike {
                status: entry.status,
                duration_ms: entry.duration_ms,
                started_at: Some(entry.started_at),
            })
            .collect();
        let budget =
            resolve_delegation_budget(&request.r#type, configured.timeout_ms, &recent, None);
        if let Some(refusal) = budget.refusal {
            let mut meta = Meta::new();
            meta.insert("type", request.r#type.clone());
            meta.insert("consecutiveTimeouts", budget.consecutive_timeouts as f64);
            let _ = get_logger_safe().warn("Delegation refused by its own history", Some(meta));
            return Err(AppError::new(refusal));
        }
        if budget.timeout_ms != configured.timeout_ms {
            let mut meta = Meta::new();
            meta.insert("type", request.r#type.clone());
            meta.insert("configuredMs", configured.timeout_ms);
            meta.insert("timeoutMs", budget.timeout_ms);
            meta.insert("consecutiveTimeouts", budget.consecutive_timeouts as f64);
            let _ = get_logger_safe().info("Delegation budget raised from its history", Some(meta));
        }
        let type_config = DelegationTypeConfig {
            timeout_ms: budget.timeout_ms,
            ..configured
        };
        let effective_tier = self
            .opts
            .tier_router
            .get_type_effective_tier(&request.r#type, type_config.tier);

        self.health_gate()?;

        // The sub-agent spends inside the calling run's budget.
        let mut run_budget = None;
        if let Some(parent_run) = &request.tool_context.parent_run {
            let slice = request
                .budget_slice
                .unwrap_or_else(|| parent_run.budget().carve_child(1.0, 1.0));
            // `!(x > 0)`: a NaN is refused too.
            #[allow(clippy::neg_cmp_op_on_partial_ord)]
            let exhausted = !(slice.cost_usd > 0.0) || !(slice.output_tokens > 0.0);
            if exhausted {
                return Err(AppError::new(format!(
                    "Delegation {} not started: the calling run's budget is exhausted",
                    request.r#type
                )));
            }
            run_budget = Some(create_budget(
                slice.output_tokens,
                slice.cost_usd,
                Some(parent_run.budget()),
            ));
        }

        // The parent's per-agent cap, before a slot is taken.
        let parent = &request.parent_agent_id;
        let cap = self
            .opts
            .get_agent_budget_cap
            .as_ref()
            .and_then(|cap| cap(parent));
        let tracker = &self.opts.budget_tracker;
        let mut reservation_id = None;
        if let Some(cap) = cap {
            if tracker.is_agent_exceeded(parent, cap)? {
                let usage = tracker.get_agent_usage(parent, Some(cap))?;
                return Err(AppError::new(format!(
                    "Parent agent budget exceeded (${} / ${}) — delegation rejected before spawn.",
                    dollars(usage.used_usd),
                    dollars(cap)
                )));
            }
            // Refused on what is already committed, so that the siblings of a fan-out see
            // each other's reservations.
            let commitment = tracker.get_agent_commitment(parent, Some(cap))?;
            if commitment.reserved_usd > 0.0 && commitment.committed_usd >= cap {
                return Err(AppError::new(format!(
                    "Parent agent budget committed (${} spent + ${} reserved by delegations already in flight / ${} cap) — delegation rejected before spawn.",
                    dollars(commitment.used_usd),
                    dollars(commitment.reserved_usd),
                    dollars(cap)
                )));
            }
            reservation_id = Some(tracker.reserve(
                parent,
                estimate_delegation_cost(effective_tier, type_config.timeout_ms),
            ));
        }

        if let Err(error) = self.acquire_concurrency_slot(parent) {
            // A delegation refused a slot never runs.
            if let Some(id) = &reservation_id {
                tracker.release(id);
            }
            return Err(error);
        }

        Ok(Permit {
            type_config,
            effective_tier,
            reservation_id,
            run_budget,
        })
    }

    /// Refuses when every live chain member is down and none is about to come back.
    fn health_gate(&self) -> Result<(), AppError> {
        let registry = &self.opts.provider_health;
        let members: Vec<_> = registry
            .get_all_entries()
            .into_iter()
            .filter(|(name, _)| is_current_chain_member_name(name))
            .collect();
        if members.is_empty() {
            return Ok(());
        }
        let now = date_now();
        let all_down = members
            .iter()
            .all(|(_, e)| e.status() == "down" && now < e.cooldown_until());
        if !all_down {
            return Ok(());
        }
        let names: Vec<String> = members.into_iter().map(|(name, _)| name).collect();
        if registry
            .suggest_recovery_wait_ms(now, Some(&names))
            .is_none()
        {
            return Err(AppError::new(
                "All providers are in cooldown — delegation skipped to prevent thundering herd",
            ));
        }
        Ok(())
    }

    /// Checks the limit and takes a slot in one step.
    pub(super) fn acquire_concurrency_slot(&self, parent_agent_id: &str) -> Result<(), AppError> {
        let mut counts = self.parent_concurrency.borrow_mut();
        let current = counts.get(parent_agent_id).copied().unwrap_or(0.0);
        let limit = self.opts.config.max_concurrent_per_parent;
        if current >= limit {
            return Err(AppError::new(format!(
                "Max concurrent delegations ({}) exceeded for parent {parent_agent_id}",
                number_to_string(limit)
            )));
        }
        counts.insert(parent_agent_id.to_owned(), current + 1.0);
        Ok(())
    }

    pub(super) fn decrement_concurrency(&self, parent_agent_id: &str) {
        let mut counts = self.parent_concurrency.borrow_mut();
        let current = counts.get(parent_agent_id).copied().unwrap_or(0.0);
        counts.insert(parent_agent_id.to_owned(), (current - 1.0).max(0.0));
    }
}

/// By tier and time, for a run that reported no usage.
pub(super) fn estimate_delegation_cost(tier: ModelTier, duration_ms: f64) -> f64 {
    let per_second = match tier {
        ModelTier::Local => 0.0,
        ModelTier::Cheap => 0.0001,
        ModelTier::Standard => 0.0005,
        ModelTier::Premium => 0.002,
    };
    (duration_ms / 1000.0) * per_second
}
