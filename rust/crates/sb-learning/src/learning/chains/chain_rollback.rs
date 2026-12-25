//! `learning/chains/chain-rollback.ts`: compensating actions, run in reverse completion order.
//! A compensation that fails or does not settle in time is marked and the next one runs.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::core::event_bus::{ChainCompensationResult, ChainRollbackEvent, LearningEvent};
use sb_contracts::learning::chains::chain_types::{
    ChainMetadataV2, ChainStepNode, RollbackFinalState, RollbackReport, RollbackStepResult,
    RollbackStepState,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::{Emit, Task, race, set_timeout, start};

use super::mapping::{StepOutputs, property};
use super::tool::ToolRegistry;
use crate::host::date_now;

#[allow(clippy::too_many_arguments)]
pub async fn execute_rollback(
    chain_name: String,
    completed_step_ids: Vec<JsString>,
    step_outputs: StepOutputs,
    metadata: Rc<ChainMetadataV2>,
    tool_registry: Rc<dyn ToolRegistry>,
    context: ToolContext,
    timeout_ms: f64,
    event_bus: Rc<dyn Emit<LearningEvent>>,
) -> RollbackReport {
    let start_time = date_now();

    if completed_step_ids.is_empty() {
        let report = RollbackReport {
            steps_completed: Vec::new(),
            steps_rolled_back: Vec::new(),
            rollback_failures: Vec::new(),
            final_state: RollbackFinalState::FullyRolledBack,
        };
        event_bus.emit(&LearningEvent::ChainRollback(ChainRollbackEvent {
            chain_name,
            failed_step: JsString::new(),
            compensation_results: Vec::new(),
            total_duration_ms: 0.0,
            timestamp: date_now(),
        }));
        return report;
    }

    let mut results: Vec<RollbackStepResult> = Vec::new();
    let mut failures: Vec<JsString> = Vec::new();

    for step_id in completed_step_ids.iter().rev() {
        let Some(action) = step_of(&metadata, step_id).and_then(|s| s.compensating_action.as_ref())
        else {
            continue;
        };
        let step_start = date_now();

        let mut input = Object::new();
        let step_output = step_outputs.get(step_id).cloned().unwrap_or_default();
        for (param, source_key) in action.input_mappings.iter() {
            let found = source_key.as_str().and_then(|k| property(&step_output, k));
            // `input["__proto__"] = ...` sets no property.
            if param != "__proto__" {
                input.insert(param.clone(), found.unwrap_or(Value::Undefined));
            }
        }

        let outcome: Result<ToolExecutionResult, AppError> =
            match tool_registry.get(&action.tool_name) {
                None => Err(AppError::new(format!(
                    "Compensation tool '{}' not found",
                    action.tool_name
                ))),
                Some(tool) => {
                    let timed: Task<Result<ToolExecutionResult, AppError>> = Task::pending();
                    let timer = set_timeout(timeout_ms, {
                        let timed = timed.clone();
                        move || {
                            timed.settle(Err(AppError::new(format!(
                                "Compensation timed out after {}ms",
                                sb_js::number::number_to_string(timeout_ms)
                            ))));
                        }
                    });
                    let context = context.clone();
                    let running = start(async move { tool.execute(input, context).await });
                    let won = race(vec![running, timed]).await;
                    timer.clear();
                    won.value
                }
            };
        // A tool reports failure as a result too: that compensation undid nothing.
        let success = outcome.is_ok_and(|r| r.is_error != Some(true));

        results.push(RollbackStepResult {
            step_id: step_id.clone(),
            tool: action.tool_name.clone(),
            success,
            duration_ms: date_now() - step_start,
            state: if success {
                RollbackStepState::RolledBack
            } else {
                RollbackStepState::RollbackFailed
            },
        });
        if !success {
            failures.push(step_id.clone());
        }
    }

    let with_compensation = completed_step_ids
        .iter()
        .filter(|id| step_of(&metadata, id).is_some_and(|s| s.compensating_action.is_some()))
        .count();
    let final_state = if failures.is_empty() {
        RollbackFinalState::FullyRolledBack
    } else if failures.len() == with_compensation {
        RollbackFinalState::RollbackFailed
    } else {
        RollbackFinalState::PartiallyRolledBack
    };

    let failed_step = completed_step_ids.last().cloned().unwrap_or_default();
    let report = RollbackReport {
        steps_completed: completed_step_ids,
        steps_rolled_back: results,
        rollback_failures: failures,
        final_state,
    };

    let compensation_results = report
        .steps_rolled_back
        .iter()
        .map(|r| ChainCompensationResult {
            step_id: r.step_id.clone(),
            tool: r.tool.clone(),
            success: r.success,
            duration_ms: r.duration_ms,
            state: r.state,
        })
        .collect();
    let total_duration_ms = date_now() - start_time;
    event_bus.emit(&LearningEvent::ChainRollback(ChainRollbackEvent {
        chain_name,
        failed_step,
        compensation_results,
        total_duration_ms,
        timestamp: date_now(),
    }));

    report
}

/// The last step of an id wins, as in the original's map.
fn step_of<'a>(metadata: &'a ChainMetadataV2, id: &JsString) -> Option<&'a ChainStepNode> {
    metadata.steps.iter().rev().find(|s| &s.step_id == id)
}
