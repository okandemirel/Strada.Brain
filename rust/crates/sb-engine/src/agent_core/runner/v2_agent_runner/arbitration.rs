//! The verdict's clock and budget half, and the single owner of every wait.

use std::rc::Rc;

use sb_contracts::agent_core::control::budget::Budget;
use sb_contracts::agent_core::events::agent_event::{EmittableEvent, HeartbeatSource};
use sb_contracts::agents::agent_state::AgentState;
use sb_kernel::agent_core::control::failure_ledger::{RunVerdict, VerdictInput};
use sb_kernel::agent_core::control::run_clock::RunClock;
use sb_kernel::agent_core::events::event_bus::AgentRunEventBus;
use sb_kernel::agent_core::events::heartbeat_guard::guarded_sleep;
use sb_rt::agent_core::control::clock::Clock;
use sb_rt::{CancelToken, ScopeLevel, TokenResource, start};

use super::helpers::is_interactive;
use crate::agent_core::runner::agent_runner::RunnerMode;
use crate::agent_core::runner::orchestrator_port::PlanPhaseYield;

/// The clock and budget half of the verdict input. The task token's reason is read here on
/// every tick; a caller with a failure puts its own on top.
pub(super) fn clock_budget_verdict(
    clock: &dyn RunClock,
    budget: &dyn Budget,
    state: &AgentState,
) -> VerdictInput {
    let tokens_out = budget.remaining_output_tokens() <= 0.0;
    let cost_out = budget.remaining_cost_usd() <= 0.0;
    VerdictInput {
        task_cancel_reason: clock.task_token().reason(),
        hard_timeout_blown: clock.hard_task_expired(),
        // A call's hard ceiling fires through the token.
        hard_timeout_scope: ScopeLevel::Task,
        resource_exhausted: if tokens_out {
            Some(TokenResource::Tokens)
        } else if cost_out {
            Some(TokenResource::Cost)
        } else {
            None
        },
        task_inactivity_exceeded: clock.silence_ceiling_exceeded(),
        last_step_failed: false,
        model_proposed_done: false,
        reflection_wants_extend: false,
        loop_detection_blocked: state.loop_detection_blocked,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Yield {
    Continue,
    Blocked,
    /// The run ends here, its text shown.
    Terminate,
}

/// What every wait needs.
#[derive(Clone)]
pub(super) struct Waits {
    pub bus: Rc<dyn AgentRunEventBus>,
    pub clock: Rc<dyn Clock>,
    pub mode: RunnerMode,
}

impl Waits {
    /// A wait that emits `beat` before the timer is armed.
    async fn sleep(&self, ms: f64, beat: EmittableEvent, cancel: Option<CancelToken>) {
        start(guarded_sleep(
            self.bus.clone(),
            self.clock.clone(),
            ms,
            beat,
            cancel,
        ))
        .await;
    }

    async fn loop_yield(&self, ms: f64, cancel: Option<CancelToken>) {
        let beat = EmittableEvent::Heartbeat {
            source: HeartbeatSource::LoopYield,
        };
        self.sleep(ms, beat, cancel).await;
    }
}

/// Every backoff and every question to the user. A background question yields "blocked".
pub(super) async fn handle_yield(
    waits: Waits,
    verdict: RunVerdict,
    backoff_ms: f64,
    cancel: CancelToken,
) -> Yield {
    match verdict {
        RunVerdict::Retry { guidance, .. } => {
            let beat = EmittableEvent::Backoff {
                ms: backoff_ms,
                reason: guidance.unwrap_or_else(|| "retry".to_owned()),
            };
            waits.sleep(backoff_ms, beat, Some(cancel)).await;
            Yield::Continue
        }
        RunVerdict::AskUser {
            backoff_ms: wait,
            reason,
        } => {
            // An empty visible text: the interactive renderer shows its own notice.
            waits.bus.emit(EmittableEvent::AskUser {
                question: reason.as_str().into(),
                visible_text: "".into(),
            });
            if is_interactive(waits.mode) {
                waits.loop_yield(wait, Some(cancel)).await;
                return Yield::Continue;
            }
            waits.bus.emit(EmittableEvent::RunEnding {
                reason: "blocked:ask_user".to_owned(),
            });
            Yield::Blocked
        }
        _ => Yield::Continue,
    }
}

/// Routes what the plan phase asks for.
pub(super) async fn handle_plan_yield(waits: Waits, asked: PlanPhaseYield) -> Yield {
    match asked {
        PlanPhaseYield::ShowPlan { visible_text } => {
            waits.bus.emit(EmittableEvent::ShowPlan { visible_text });
            waits.loop_yield(0.0, None).await;
            Yield::Continue
        }
        // The port decided to present a plan for review or to hand the goal on; the text is
        // shown once and the run ends.
        PlanPhaseYield::PlanReview { visible_text }
        | PlanPhaseYield::GoalHandoff { visible_text } => {
            waits.bus.emit(EmittableEvent::ShowPlan { visible_text });
            Yield::Terminate
        }
        PlanPhaseYield::AskUser {
            question,
            visible_text,
        } => {
            waits.bus.emit(EmittableEvent::AskUser {
                question,
                visible_text,
            });
            if is_interactive(waits.mode) {
                waits.loop_yield(0.0, None).await;
                return Yield::Continue;
            }
            waits.bus.emit(EmittableEvent::RunEnding {
                reason: "blocked:ask_user".to_owned(),
            });
            Yield::Blocked
        }
    }
}
