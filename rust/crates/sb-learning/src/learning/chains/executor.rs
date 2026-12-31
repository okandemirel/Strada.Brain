//! `learning/chains/composite-tool.ts`: V1 sequential, V2 sequential and V2 DAG execution, and
//! what happens when a step fails.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::core::event_bus::ChainStepOutcome;
use sb_contracts::learning::chains::chain_dag::compute_chain_waves;
use sb_contracts::learning::chains::chain_types::{ChainMetadata, ChainMetadataV2, ChainStepNode};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::secret_patterns::sanitize_secrets;
use sb_rt::{Task, all, start, yield_now};

use super::chain_rollback::execute_rollback;
use super::events::{Extra, emit_chain_event};
use super::mapping::{Resolved, StepOutputs, map_step_input, parse_step_output, property};
use super::plan::{dag_step_index, rolls_back};
use super::support::{contract_error, join, js_error, js_max, js_min, slice_range};
use super::tool::{AnyChainMetadata, Chain};
use crate::host::date_now;

type Executed = Result<ToolExecutionResult, AppError>;

fn failed(content: JsString) -> ToolExecutionResult {
    ToolExecutionResult {
        content,
        is_error: Some(true),
        metadata: None,
    }
}

fn done(outputs: &[(JsString, JsString)]) -> ToolExecutionResult {
    let lines: Vec<JsString> = outputs
        .iter()
        .enumerate()
        .map(|(i, (tool, output))| {
            let mut line = JsString::from(format!("Step {} [", i + 1));
            line.push(tool);
            line.push_str("]: ");
            line.push(output);
            line
        })
        .collect();
    ToolExecutionResult {
        content: join(&lines, "\n"),
        is_error: None,
        metadata: None,
    }
}

/// `Chain '<name>' failed<rest>`.
fn chain_failed(chain: &Chain, rest: &[&JsString]) -> ToolExecutionResult {
    let mut content = JsString::from("Chain '");
    content.push(&chain.name);
    content.push_str("' failed");
    for part in rest {
        content.push(part);
    }
    failed(content)
}

/// `await this.toolRegistry.execute(...)`.
async fn run_tool(
    chain: &Chain,
    tool: &JsString,
    input: Object,
    context: &ToolContext,
) -> Executed {
    start(chain.tool_registry.execute(tool, input, context.clone())).await
}

/// `return this.method(...)` in an async method: it takes the returned promise two ticks more
/// to settle this one.
async fn returned(method: impl Future<Output = Executed> + 'static) -> Executed {
    let promise = start(method);
    yield_now().await;
    promise.await
}

pub(super) async fn execute(chain: Rc<Chain>, input: Value, context: ToolContext) -> Executed {
    // Every tool must still exist.
    for tool in chain.metadata.tool_sequence() {
        if !chain.tool_registry.has(tool) {
            emit_chain_event(&chain, false, &[], date_now(), Extra::default());
            let mut rest = JsString::from(": tool '");
            rest.push(tool);
            rest.push_str("' no longer exists");
            return Ok(chain_failed(&chain, &[&rest]));
        }
    }

    match chain.metadata.clone() {
        AnyChainMetadata::V2(metadata) if chain.resilience.parallel_enabled => {
            returned(execute_dag(chain, metadata, input, context)).await
        }
        AnyChainMetadata::V2(metadata) => {
            returned(execute_sequential_v2(chain, metadata, input, context)).await
        }
        AnyChainMetadata::V1(metadata) => {
            returned(execute_sequential_v1(chain, metadata, input, context)).await
        }
    }
}

async fn execute_sequential_v1(
    chain: Rc<Chain>,
    metadata: Rc<ChainMetadata>,
    input: Value,
    context: ToolContext,
) -> Executed {
    let start_time = date_now();
    let mut step_results: Vec<ChainStepOutcome> = Vec::new();
    let mut previous = Object::new();
    let mut outputs = Vec::new();

    for (i, tool) in metadata.tool_sequence.iter().enumerate() {
        let mapped = map_step_input(&metadata.parameter_mappings, i as f64, &input, |key| {
            key.filter(|k| !k.is_empty())
                .and_then(|k| property(&previous, k))
                .map(Resolved::Value)
        })?;
        let step_start = date_now();

        let result = run_tool(&chain, tool, mapped.input, &context).await?;
        let duration_ms = date_now() - step_start;
        let is_error = result.is_error == Some(true);

        step_results.push(ChainStepOutcome {
            step_id: format!("step_{i}").into(),
            tool: tool.to_string_lossy(),
            success: !is_error,
            duration_ms,
        });

        if is_error {
            emit_chain_event(&chain, false, &step_results, start_time, Extra::default());
            let mut rest = JsString::from(format!(" at step {} (", i + 1));
            rest.push(tool);
            rest.push_str("): ");
            let clean = sanitize_secrets(result.content).map_err(js_error)?;
            return Ok(chain_failed(&chain, &[&rest, &clean.slice(0, Some(200))]));
        }

        previous = parse_step_output(&result.content);
        outputs.push((tool.clone(), result.content));
    }

    emit_chain_event(&chain, true, &step_results, start_time, Extra::default());
    Ok(done(&outputs))
}

/// The input of a V2 step: its mappings resolve `stepId.field` in the completed outputs.
fn dag_input(
    metadata: &ChainMetadataV2,
    step: &ChainStepNode,
    user_input: &Value,
    outputs: &StepOutputs,
) -> Result<Object, AppError> {
    let index = dag_step_index(metadata, step);
    let mapped = map_step_input(&metadata.parameter_mappings, index, user_input, |key| {
        resolve_source_key(key, outputs).map(Resolved::Value)
    })?;
    Ok(mapped.input)
}

/// `stepId.field` first, else the key in the completed outputs, earliest first.
fn resolve_source_key(
    source_key: Option<&JsString>,
    outputs: &StepOutputs,
) -> Option<sb_js::json::Value> {
    let key = source_key.filter(|k| !k.is_empty())?;
    let dot = key.units().iter().position(|&u| u == u16::from(b'.'));
    if let Some(dot) = dot.filter(|&d| d > 0) {
        let step_id = key.slice(0, Some(dot as i64));
        let field = key.slice(dot as i64 + 1, None);
        if let Some(found) = outputs.get(&step_id).and_then(|o| property(o, &field)) {
            return Some(found);
        }
    }
    outputs.iter().find_map(|output| property(output, key))
}

async fn execute_sequential_v2(
    chain: Rc<Chain>,
    metadata: Rc<ChainMetadataV2>,
    input: Value,
    context: ToolContext,
) -> Executed {
    let start_time = date_now();
    let mut step_results: Vec<ChainStepOutcome> = Vec::new();
    let mut step_outputs = StepOutputs::default();
    let mut completed: Vec<JsString> = Vec::new();
    let mut outputs = Vec::new();

    let waves = compute_chain_waves(&metadata.steps).map_err(contract_error)?;
    for step in waves.into_iter().flatten() {
        let step_input = dag_input(&metadata, &step, &input, &step_outputs)?;
        let step_start = date_now();

        let result = run_tool(&chain, &step.tool_name, step_input, &context).await?;
        let duration_ms = date_now() - step_start;
        let is_error = result.is_error == Some(true);

        step_results.push(ChainStepOutcome {
            step_id: step.step_id.clone(),
            tool: step.tool_name.to_string_lossy(),
            success: !is_error,
            duration_ms,
        });

        if is_error {
            return returned(handle_failure(Failure {
                chain,
                completed,
                step_outputs,
                metadata,
                context,
                step_results,
                start_time,
                failed_step: step.step_id,
                parallel_branches: None,
                cancelled: None,
            }))
            .await;
        }

        step_outputs.set(step.step_id.clone(), parse_step_output(&result.content));
        completed.push(step.step_id);
        outputs.push((step.tool_name, result.content));
    }

    emit_chain_event(&chain, true, &step_results, start_time, Extra::default());
    Ok(done(&outputs))
}

/// What one branch of a batch settles with.
type Branch = Result<(ToolExecutionResult, ChainStepOutcome), AppError>;

/// A failure aborts its wave. Only a failed step with the id `""`, no failure to the loops, leaves
/// a later batch of the wave to see that: its steps are cancelled instead of run. No branch can
/// be under way when the wave is aborted, since its batch has settled.
async fn execute_dag(
    chain: Rc<Chain>,
    metadata: Rc<ChainMetadataV2>,
    input: Value,
    context: ToolContext,
) -> Executed {
    let start_time = date_now();
    let mut step_results: Vec<ChainStepOutcome> = Vec::new();
    let mut step_outputs = StepOutputs::default();
    let mut completed: Vec<JsString> = Vec::new();
    let mut cancelled: Vec<JsString> = Vec::new();
    let mut outputs = Vec::new();
    let mut max_parallel = 0.0;

    let waves = compute_chain_waves(&metadata.steps).map_err(contract_error)?;
    // `""` is a step id too, and no failure to the original.
    let mut failed_step: Option<JsString> = None;
    let has_failed = |failed: &Option<JsString>| failed.as_ref().is_some_and(|f| !f.is_empty());

    for wave in &waves {
        if has_failed(&failed_step) {
            break;
        }
        let size = wave.len() as f64;
        let branch_count = js_min(size, chain.resilience.max_parallel_branches);
        max_parallel = js_max(max_parallel, size);

        let mut aborted = false;
        let mut batch_start = 0.0;
        while batch_start < size {
            if has_failed(&failed_step) {
                break;
            }
            let range = slice_range(batch_start, batch_start + branch_count, wave.len());
            let batch = wave.get(range).unwrap_or_default();
            batch_start += branch_count;

            if aborted {
                // Each branch returns at once.
                let settled: Vec<Task<()>> = batch.iter().map(|_| start(async {})).collect();
                all(settled).await;
                cancelled.extend(batch.iter().map(|step| step.step_id.clone()));
                continue;
            }

            let branches: Vec<_> = batch
                .iter()
                .map(|step| {
                    // A mapping that throws rejects this branch alone.
                    let mapped = dag_input(&metadata, step, &input, &step_outputs);
                    let step_start = date_now();
                    let step_id = step.step_id.clone();
                    let tool = step.tool_name.clone();
                    // The tool is called here, in the order of the batch.
                    let call = mapped.map(|step_input| {
                        let context = context.clone();
                        start(chain.tool_registry.execute(&tool, step_input, context))
                    });
                    start(async move {
                        let result = call?.await?;
                        let record = ChainStepOutcome {
                            step_id,
                            tool: tool.to_string_lossy(),
                            success: result.is_error != Some(true),
                            duration_ms: date_now() - step_start,
                        };
                        Branch::Ok((result, record))
                    })
                })
                .collect();

            let settled = all(branches).await;

            for (step, outcome) in batch.iter().zip(settled) {
                let Ok((result, record)) = outcome else {
                    failed_step = Some("unknown".into());
                    break;
                };
                step_results.push(record);

                if result.is_error == Some(true) {
                    aborted = true;
                    failed_step = Some(step.step_id.clone());
                    // The rest of this batch counts as cancelled.
                    for other in batch {
                        let id = &other.step_id;
                        if *id != step.step_id
                            && !completed.contains(id)
                            && !cancelled.contains(id)
                            && !step_results.iter().any(|r| r.step_id == *id)
                        {
                            cancelled.push(id.clone());
                        }
                    }
                    break;
                }

                completed.push(step.step_id.clone());
                step_outputs.set(step.step_id.clone(), parse_step_output(&result.content));
                outputs.push((step.tool_name.clone(), result.content));
            }
        }
    }

    if let Some(failed_step) = failed_step.filter(|f| !f.is_empty()) {
        // The steps of the waves that never ran.
        for step in waves.iter().flatten() {
            let id = &step.step_id;
            if !completed.contains(id)
                && *id != failed_step
                && !cancelled.contains(id)
                && !step_results.iter().any(|r| r.step_id == *id && !r.success)
            {
                cancelled.push(id.clone());
            }
        }

        return returned(handle_failure(Failure {
            chain,
            completed,
            step_outputs,
            metadata,
            context,
            step_results,
            start_time,
            failed_step,
            parallel_branches: Some(max_parallel),
            cancelled: Some(cancelled),
        }))
        .await;
    }

    let extra = Extra {
        parallel_branches: Some(max_parallel),
        ..Extra::default()
    };
    emit_chain_event(&chain, true, &step_results, start_time, extra);
    Ok(done(&outputs))
}

/// The arguments of `handleFailure`.
struct Failure {
    chain: Rc<Chain>,
    completed: Vec<JsString>,
    step_outputs: StepOutputs,
    metadata: Rc<ChainMetadataV2>,
    context: ToolContext,
    step_results: Vec<ChainStepOutcome>,
    start_time: f64,
    failed_step: JsString,
    parallel_branches: Option<f64>,
    cancelled: Option<Vec<JsString>>,
}

/// Saga rollback, or forward recovery for a chain that is not reversible.
async fn handle_failure(failure: Failure) -> Executed {
    let Failure {
        chain,
        completed,
        step_outputs,
        metadata,
        context,
        step_results,
        start_time,
        failed_step,
        parallel_branches,
        cancelled,
    } = failure;
    let mut rest = JsString::from(" at step '");
    rest.push(&failed_step);

    if rolls_back(&chain, &metadata) {
        let report = start(execute_rollback(
            chain.name.to_string_lossy(),
            completed,
            step_outputs,
            metadata,
            chain.tool_registry.clone(),
            context,
            chain.resilience.compensation_timeout_ms,
            chain.event_bus.clone(),
        ))
        .await;

        rest.push_str(&format!(
            "'. Rollback: {}. Steps rolled back: {}",
            report.final_state.as_str(),
            report.steps_rolled_back.len()
        ));
        let extra = Extra {
            parallel_branches,
            cancelled_steps: cancelled,
            rollback_report: Some(report),
            forward_recovery: None,
        };
        emit_chain_event(&chain, false, &step_results, start_time, extra);
        return Ok(chain_failed(&chain, &[&rest]));
    }

    let extra = Extra {
        parallel_branches,
        cancelled_steps: cancelled,
        rollback_report: None,
        forward_recovery: Some(true),
    };
    emit_chain_event(&chain, false, &step_results, start_time, extra);
    rest.push_str(
        "'. Forward-recovery required: chain is not fully reversible or rollback is disabled.",
    );
    Ok(chain_failed(&chain, &[&rest]))
}
