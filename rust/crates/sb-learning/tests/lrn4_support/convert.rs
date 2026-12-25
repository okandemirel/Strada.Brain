//! Between the fixture's JSON and the types of the port.

use sb_contracts::core::event_bus::{ChainExecutionEvent, LearningEvent};
use sb_contracts::learning::chains::chain_types::{
    CandidateChain, ChainResilienceConfig, RollbackFinalState, RollbackReport, ToolChainConfig,
};
use sb_contracts::learning::types::{
    Instinct, InstinctStats, InstinctStatus, InstinctType, Trajectory, TrajectoryOutcome,
    TrajectoryStep, TrajectoryStepResult,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::{list, obj, s};

pub fn num(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(Value::as_number).unwrap_or(f64::NAN)
}

pub fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

pub fn js(v: &Value, key: &str) -> JsString {
    v.get(key)
        .and_then(Value::as_str)
        .cloned()
        .unwrap_or_default()
}

pub fn text(v: &Value, key: &str) -> String {
    js(v, key).to_string_lossy()
}

pub fn items<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).unwrap_or_default()
}

pub fn strings(v: &Value) -> Vec<JsString> {
    v.as_array()
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str().cloned())
        .collect()
}

pub fn object(v: Option<&Value>) -> Object {
    v.and_then(Value::as_object).cloned().unwrap_or_default()
}

pub fn resilience(v: &Value) -> ChainResilienceConfig {
    ChainResilienceConfig {
        rollback_enabled: flag(v, "rollbackEnabled"),
        parallel_enabled: flag(v, "parallelEnabled"),
        max_parallel_branches: num(v, "maxParallelBranches"),
        compensation_timeout_ms: num(v, "compensationTimeoutMs"),
    }
}

pub fn config(v: &Value) -> ToolChainConfig {
    ToolChainConfig {
        enabled: flag(v, "enabled"),
        min_occurrences: num(v, "minOccurrences"),
        success_rate_threshold: num(v, "successRateThreshold"),
        max_active: num(v, "maxActive"),
        max_age_days: num(v, "maxAgeDays"),
        llm_budget_per_cycle: num(v, "llmBudgetPerCycle"),
        min_chain_length: num(v, "minChainLength"),
        max_chain_length: num(v, "maxChainLength"),
        detection_interval_ms: num(v, "detectionIntervalMs"),
        resilience: resilience(v.get("resilience").unwrap()),
    }
}

fn status(name: &str) -> InstinctStatus {
    InstinctStatus::from(name)
}

pub fn instinct(v: &Value) -> Instinct {
    let stats = v.get("stats").unwrap();
    Instinct {
        id: text(v, "id"),
        name: js(v, "name"),
        r#type: InstinctType::ToolChain,
        status: status(&text(v, "status")),
        confidence: num(v, "confidence"),
        trigger_pattern: js(v, "triggerPattern"),
        action: js(v, "action"),
        context_conditions: Vec::new(),
        stats: InstinctStats {
            times_suggested: num(stats, "timesSuggested"),
            times_applied: num(stats, "timesApplied"),
            times_failed: num(stats, "timesFailed"),
            success_rate: num(stats, "successRate"),
            average_execution_ms: num(stats, "averageExecutionMs"),
            first_applied_at: None,
            last_applied_at: None,
            read_from: Object::new(),
        },
        created_at: num(v, "createdAt"),
        updated_at: num(v, "updatedAt"),
        evolved_to: None,
        source_trajectory_ids: Vec::new(),
        tags: Vec::new(),
        embedding: None,
        bayesian_alpha: None,
        bayesian_beta: None,
        cooling_started_at: None,
        cooling_failures: None,
        origin_session_id: None,
        origin_boot_count: None,
        cross_session_hit_count: None,
        migrated_at: None,
        factor_recency: None,
        factor_consistency: None,
        factor_scope_breadth: None,
        factor_user_validation: None,
        factor_cross_session: None,
        trust_level: None,
        seed: None,
        scope_type: None,
        user_id: None,
    }
}

pub fn stats_value(stats: &InstinctStats) -> Value {
    obj([
        ("timesSuggested", stats.times_suggested.into()),
        ("timesApplied", stats.times_applied.into()),
        ("timesFailed", stats.times_failed.into()),
        ("successRate", stats.success_rate.into()),
        ("averageExecutionMs", stats.average_execution_ms.into()),
    ])
}

/// An instinct the synthesizer made, as the original's object holds it.
pub fn instinct_value(i: &Instinct) -> Value {
    obj([
        ("id", s(i.id.as_str())),
        ("name", s(i.name.clone())),
        ("type", s(i.r#type.as_str())),
        ("status", s(i.status.as_str())),
        ("confidence", i.confidence.into()),
        ("triggerPattern", s(i.trigger_pattern.clone())),
        ("action", s(i.action.clone())),
        ("contextConditions", list([])),
        ("stats", stats_value(&i.stats)),
        ("createdAt", i.created_at.into()),
        ("updatedAt", i.updated_at.into()),
        (
            "sourceTrajectoryIds",
            list(i.source_trajectory_ids.iter().map(|t| s(t.as_str()))),
        ),
        ("tags", list(i.tags.iter().map(|t| s(t.clone())))),
    ])
}

pub fn trajectory(index: usize, v: &Value) -> Trajectory {
    let steps = items(v, "steps")
        .iter()
        .enumerate()
        .map(|(n, step)| TrajectoryStep {
            step_number: n as f64,
            tool_name: text(step, "tool"),
            input: object(step.get("input")),
            result: if step.get("ok").and_then(Value::as_bool) == Some(false) {
                TrajectoryStepResult::Other {
                    kind: Some("error".to_owned()),
                }
            } else {
                TrajectoryStepResult::Success {
                    output: JsString::new(),
                    data: None,
                }
            },
            timestamp: 0.0,
            duration_ms: 1.0,
            applied_instinct_id: None,
            context: None,
            read_from: Object::new(),
        })
        .collect();
    Trajectory {
        id: format!("t{index}"),
        session_id: String::new(),
        chat_id: None,
        task_run_id: None,
        user_id: None,
        project_id: None,
        task_description: JsString::new(),
        steps,
        outcome: TrajectoryOutcome {
            success: flag(v, "success"),
            final_output: None,
            total_steps: 0.0,
            had_errors: false,
            error_count: 0.0,
            duration_ms: 0.0,
            completion_rate: 0.0,
            replay_context: None,
            read_from: Object::new(),
        },
        applied_instinct_ids: Vec::new(),
        created_at: 0.0,
        processed: false,
        processing_metadata: None,
    }
}

pub fn candidate(v: &Value) -> CandidateChain {
    let names: Vec<String> = strings(v.get("toolNames").unwrap())
        .iter()
        .map(JsString::to_string_lossy)
        .collect();
    let sample_steps = items(v, "sampleSteps")
        .iter()
        .map(|sample| {
            let sample = obj([("steps", sample.clone()), ("success", Value::Bool(true))]);
            let steps = items(&sample, "steps")
                .iter()
                .map(|step| {
                    obj([
                        ("tool", step.get("toolName").unwrap().clone()),
                        ("input", step.get("input").unwrap().clone()),
                    ])
                })
                .collect::<Vec<_>>();
            trajectory(0, &obj([("steps", list(steps))])).steps
        })
        .collect();
    CandidateChain {
        tool_names: names,
        occurrences: num(v, "occurrences"),
        success_count: num(v, "successCount"),
        sample_steps,
        key: text(v, "key"),
    }
}

pub fn executed(v: &Value) -> ChainExecutionEvent {
    ChainExecutionEvent {
        chain_name: text(v, "chainName"),
        success: flag(v, "success"),
        step_results: Vec::new(),
        total_duration_ms: 0.0,
        timestamp: 0.0,
        parallel_branches: None,
        cancelled_steps: None,
        rollback_report: v.get("rollbackReport").map(|r| RollbackReport {
            steps_completed: Vec::new(),
            steps_rolled_back: Vec::new(),
            rollback_failures: Vec::new(),
            final_state: RollbackFinalState::parse(&text(r, "finalState")).unwrap(),
        }),
        forward_recovery: None,
    }
}

fn report(r: &RollbackReport) -> Value {
    let texts = |v: &[JsString]| list(v.iter().map(|t| s(t.clone())));
    obj([
        ("stepsCompleted", texts(&r.steps_completed)),
        (
            "stepsRolledBack",
            list(r.steps_rolled_back.iter().map(|r| {
                obj([
                    ("stepId", s(r.step_id.clone())),
                    ("tool", s(r.tool.clone())),
                    ("success", r.success.into()),
                    ("durationMs", r.duration_ms.into()),
                    ("state", s(r.state.as_str())),
                ])
            })),
        ),
        ("rollbackFailures", texts(&r.rollback_failures)),
        ("finalState", s(r.final_state.as_str())),
    ])
}

/// The name and payload of an event, as the original emits them.
pub fn event(e: &LearningEvent) -> (&'static str, Value) {
    match e {
        LearningEvent::ChainExecuted(e) => {
            let mut out = Object::new();
            out.insert("chainName", s(e.chain_name.as_str()));
            out.insert("success", e.success);
            out.insert(
                "stepResults",
                list(e.step_results.iter().map(|r| {
                    obj([
                        ("stepId", s(r.step_id.clone())),
                        ("tool", s(r.tool.as_str())),
                        ("success", r.success.into()),
                        ("durationMs", r.duration_ms.into()),
                    ])
                })),
            );
            out.insert("totalDurationMs", e.total_duration_ms);
            out.insert("timestamp", e.timestamp);
            if let Some(n) = e.parallel_branches {
                out.insert("parallelBranches", n);
            }
            if let Some(steps) = &e.cancelled_steps {
                out.insert("cancelledSteps", list(steps.iter().map(|t| s(t.clone()))));
            }
            if let Some(r) = &e.rollback_report {
                out.insert("rollbackReport", report(r));
            }
            if let Some(f) = e.forward_recovery {
                out.insert("forwardRecovery", f);
            }
            ("chain:executed", Value::Object(out))
        }
        LearningEvent::ChainRollback(e) => (
            "chain:rollback",
            obj([
                ("chainName", s(e.chain_name.as_str())),
                ("failedStep", s(e.failed_step.clone())),
                (
                    "compensationResults",
                    list(e.compensation_results.iter().map(|r| {
                        obj([
                            ("stepId", s(r.step_id.clone())),
                            ("tool", s(r.tool.clone())),
                            ("success", r.success.into()),
                            ("durationMs", r.duration_ms.into()),
                            ("state", s(r.state.as_str())),
                        ])
                    })),
                ),
                ("totalDurationMs", e.total_duration_ms.into()),
                ("timestamp", e.timestamp.into()),
            ]),
        ),
        LearningEvent::ChainDetected(e) => (
            "chain:detected",
            obj([
                ("chainName", s(e.chain_name.as_str())),
                (
                    "toolSequence",
                    list(e.tool_sequence.iter().map(|t| s(t.as_str()))),
                ),
                ("occurrences", e.occurrences.into()),
                ("successRate", e.success_rate.into()),
                ("instinctId", s(e.instinct_id.as_str())),
                ("timestamp", e.timestamp.into()),
            ]),
        ),
        LearningEvent::ChainInvalidated(e) => (
            "chain:invalidated",
            obj([
                ("chainName", s(e.chain_name.as_str())),
                ("reason", s(e.reason.clone())),
                ("timestamp", e.timestamp.into()),
            ]),
        ),
        LearningEvent::ChainValidated(e) => (
            "chain:validated",
            obj([
                ("chainName", s(e.chain_name.as_str())),
                ("validationCount", e.validation_count.into()),
                ("resultingConfidence", e.resulting_confidence.into()),
                ("deprecated", e.deprecated.into()),
                ("timestamp", e.timestamp.into()),
            ]),
        ),
        _ => panic!("an event no chain module emits"),
    }
}
