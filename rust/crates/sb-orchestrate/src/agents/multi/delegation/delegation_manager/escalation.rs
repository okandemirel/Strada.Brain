//! The retry of a failed delegation on the next tier.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationRequest, DelegationResult,
};
use sb_rt::start;

use super::admission::Permit;
use super::delegation_run::Attempt;
use super::supervisor::DelegationManager;
use crate::agents::multi::delegation::delegation_tool::GivenText;

impl DelegationManager {
    pub(super) async fn execute_with_escalation(
        self: Rc<Self>,
        request: DelegationRequest,
        given: GivenText,
        permit: Permit,
    ) -> Result<DelegationResult, AppError> {
        let reservation_id = permit.reservation_id.clone();
        let result = start(self.clone().run_escalation(request, given, permit)).await;
        // A reservation that outlives its delegation is a silent cap.
        if let Some(id) = &reservation_id {
            self.opts.budget_tracker.release(id);
        }
        result
    }

    async fn run_escalation(
        self: Rc<Self>,
        request: DelegationRequest,
        given: GivenText,
        permit: Permit,
    ) -> Result<DelegationResult, AppError> {
        let tier = permit.effective_tier;
        let attempt = Attempt {
            type_config: permit.type_config,
            tier,
            escalated_from: None,
            reservation_id: permit.reservation_id,
            run_budget: permit.run_budget,
            given: Rc::new(given),
        };
        // Attempt 1, on the slot admission took.
        let first = start(
            self.clone()
                .execute_single_delegation(request.clone(), attempt.clone()),
        )
        .await;
        self.decrement_concurrency(&request.parent_agent_id);
        let error = match first {
            Ok(result) => return Ok(result),
            Err(error) => error,
        };

        // A cancelled or timed-out run is not retried, nor one whose work could not be
        // published.
        if error.message.contains("aborted")
            || error.message.contains("timed out")
            || error
                .message
                .starts_with("Delegated workspace commit failed")
        {
            return Err(error);
        }
        let cancelled = request
            .tool_context
            .signal
            .as_ref()
            .is_some_and(sb_rt::AbortSignal::aborted);
        let spent = attempt.run_budget.as_ref().is_some_and(|budget| {
            !(budget.remaining_cost_usd() > 0.0 && budget.remaining_output_tokens() > 0.0)
        });
        if cancelled || spent {
            return Err(error);
        }
        let Some(next) = self.opts.tier_router.get_escalation_tier(tier) else {
            return Err(error);
        };

        self.acquire_concurrency_slot(&request.parent_agent_id)?;
        let parent = request.parent_agent_id.clone();
        let second = start(self.clone().execute_single_delegation(
            request,
            Attempt {
                tier: next,
                escalated_from: Some(tier),
                ..attempt
            },
        ))
        .await;
        self.decrement_concurrency(&parent);
        second
    }
}
