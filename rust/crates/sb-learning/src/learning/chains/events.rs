//! `learning/chains/composite-tool.ts`: the `chain:executed` event.

use sb_contracts::core::event_bus::{ChainExecutionEvent, ChainStepOutcome, LearningEvent};
use sb_contracts::learning::chains::chain_types::RollbackReport;
use sb_js::JsString;

use super::tool::Chain;
use crate::host::date_now;

/// The optional V2 fields.
#[derive(Default)]
pub(super) struct Extra {
    pub parallel_branches: Option<f64>,
    pub cancelled_steps: Option<Vec<JsString>>,
    pub rollback_report: Option<RollbackReport>,
    pub forward_recovery: Option<bool>,
}

pub(super) fn emit_chain_event(
    chain: &Chain,
    success: bool,
    step_results: &[ChainStepOutcome],
    start_time: f64,
    extra: Extra,
) {
    let now = date_now();
    chain
        .event_bus
        .emit(&LearningEvent::ChainExecuted(ChainExecutionEvent {
            chain_name: chain.name.to_string_lossy(),
            success,
            step_results: step_results.to_vec(),
            total_duration_ms: now - start_time,
            timestamp: now,
            parallel_branches: extra.parallel_branches,
            cancelled_steps: extra.cancelled_steps.filter(|c| !c.is_empty()),
            rollback_report: extra.rollback_report,
            forward_recovery: extra.forward_recovery,
        }));
}
