//! Replays `pure.ts`: the exported functions that take values and return values.
#![allow(clippy::unwrap_used)]

mod common;

use common::*;
use sb_js::JsError;
use sb_js::json::Value;
use sb_replay::{Case, Outcome, to_number};
use sb_turn::agents::orchestrator_interaction_policy::*;
use sb_turn::agents::orchestrator_runtime_utils::*;
use sb_turn::agents::orchestrator_tool_execution::{
    failure_target, first_meaningful_line, summarize_tool_args,
};
use sb_turn::agents::tool_args_record::record_tool_args;

fn or_null<T>(v: Option<T>, f: impl FnOnce(T) -> Value) -> Value {
    v.map_or(Value::Null, f)
}

fn max(v: &Value) -> Option<f64> {
    v.get("max").map(to_number)
}

fn mode(v: &Value) -> InteractionReviewMode {
    if string(v, "mode") == "interactive" {
        InteractionReviewMode::Interactive
    } else {
        InteractionReviewMode::Background
    }
}

fn run(case: &Case) -> Result<Value, JsError> {
    let v = &decode(&case.input);
    let content = || js(v, "content").unwrap_or_default();
    Ok(match case.op.as_str() {
        "sanitize" => Value::String(sanitize_tool_result(
            &content(),
            max(v),
            text(v, "tool").as_deref(),
        )?),
        "append" => Value::String(append_to_sanitized_tool_result(
            &js(v, "result").unwrap(),
            &js(v, "addition").unwrap(),
            max(v),
        )?),
        "facing" => {
            let notes = v.get("notes").unwrap();
            let notes = ResultNotes {
                learned_warnings: texts(notes, "learnedWarnings"),
                archived_failure: js(notes, "archivedFailure"),
            };
            tool_result_value(&model_facing_result(
                &string(v, "id").into(),
                &string(v, "toolName"),
                &execution_result(v.get("result").unwrap()),
                &notes,
            )?)
        }
        "eventInput" => {
            sanitize_event_input(&Value::Object(object_of(v, "input"))).map_err(|e| {
                sb_js::JsError {
                    kind: sb_js::ErrorKind::SyntaxError,
                    message: e.message,
                }
            })?
        }
        "category" => or_null(
            Some(classify_step_error_category(&js(v, "summary").unwrap())?),
            |c| s(c.as_str()),
        ),
        "decision" => s(parse_reflection_decision(js(v, "reply").as_ref())?.as_str()),
        "policy" => {
            let b = |key: &str| flag(v, key).unwrap();
            let r = resolve_execution_policy(ResolveExecutionPolicyInput {
                execution_mode: match string(v, "executionMode").as_str() {
                    "interactive" => ExecutionReviewMode::Interactive,
                    "background" => ExecutionReviewMode::Background,
                    _ => ExecutionReviewMode::Delegated,
                },
                autonomous_active: b("autonomousActive"),
                is_write_operation: b("isWriteOperation"),
                require_confirmation: b("requireConfirmation"),
                read_only: b("readOnly"),
                has_plan_review_gate: b("hasPlanReviewGate"),
            });
            of(vec![
                ("mode", Some(s(r.mode.as_str()))),
                ("reason", Some(s(r.reason))),
                (
                    "hardBlockers",
                    Some(Value::Array(
                        r.hard_blockers.iter().map(|b| s(b.as_str())).collect(),
                    )),
                ),
            ])
        }
        "planReview" => {
            execution_result_value(&review_autonomous_plan(&object_of(v, "input"), mode(v))?)
        }
        "questionReview" => execution_result_value(&review_autonomous_question(
            &object_of(v, "input"),
            mode(v),
        )?),
        "requestedPlan" => or_null(
            format_requested_plan(&object_of(v, "input"))?,
            Value::String,
        ),
        "pickChoice" => Value::String(pick_autonomous_choice(
            &texts(v, "options"),
            js(v, "recommended").as_ref(),
        )?),
        "interactiveText" => Value::String(normalize_interactive_text(v.get("value"))?),
        "shellNormal" => Value::String(normalize_shell_command_for_review(v.get("value"))?),
        "shellFallback" => Value::Bool(is_safe_shell_fallback(&string(v, "command"))?),
        "shellDecision" => or_null(
            parse_shell_review_decision(&js(v, "reply").unwrap())?,
            |d| d,
        ),
        "firstLine" => Value::String(first_meaningful_line(&content())?),
        "failureTarget" => or_null(
            v.get("input").and_then(|input| match input {
                Value::Object(o) => failure_target(o),
                _ => None,
            }),
            Value::String,
        ),
        "argsSummary" => or_null(summarize_tool_args(v.get("input")), |t| s(t.as_str())),
        "argsRecord" => or_null(record_tool_args(v.get("input")), |t| s(t.as_str())),
        other => panic!("unknown op {other}"),
    })
}

#[test]
fn the_recorded_cases_replay_equal() {
    replay_named("pure", |case| match run(case) {
        Ok(value) => Outcome::Ok(value),
        Err(e) => e.into(),
    });
}
