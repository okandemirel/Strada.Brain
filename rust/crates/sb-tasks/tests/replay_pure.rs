//! The pure functions of the task front against the cases recorded from the original
//! (`fixtures/sb-tasks/W8-TSK1/record-pure.ts`).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use common::{arr, fixture, flag, num, obj, opt, strings, text};
use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus};
use sb_js::JsString;
use sb_js::json::Value;
use sb_providers::agents::providers::provider_health::CredentialBenchEvent;
use sb_replay::{Case, Outcome, assert_replay, number, object};
use sb_tasks::tasks::auto_resume::*;
use sb_tasks::tasks::node_outcome_summary::summarise_node_outcomes;
use sb_tasks::tasks::orchestrator_intent_parser::{IntentParseContext, parse_recovery_intent};
use sb_tasks::tasks::prior_progress::format_prior_progress;
use sb_tasks::tasks::provider_bench_notice::build_provider_bench_notice;
use sb_tasks::tasks::recovery_phrasing::{is_bare_recovery_message, reports_repair};
use sb_tasks::tasks::task_manager::is_replay_prompt;
use sb_tasks::tasks::terminal_message::{tagged_terminal_message, terminal_message};

fn run(case: &Case) -> Outcome {
    let i = &case.input;
    Outcome::Ok(match case.op.as_str() {
        "intent" => {
            let message = text(i, "message");
            let stage = opt(i, "lastCheckpointStage").map(|v| v.as_str().unwrap().to_string());
            let intent = parse_recovery_intent(IntentParseContext {
                message: &message,
                has_pending_checkpoint: flag(i, "hasPendingCheckpoint"),
                last_checkpoint_stage: stage.as_deref(),
            });
            let mut out = vec![
                ("kind", intent.kind.as_str().into()),
                ("confidence", number(intent.confidence)),
            ];
            if !intent.keywords.is_empty() {
                let words = intent
                    .keywords
                    .iter()
                    .map(|k| Value::from(*k))
                    .collect::<Vec<_>>();
                out.push(("keywords", words.into()));
            }
            if let Some(k) = intent.token_k {
                out.push(("tokenK", number(k)));
            }
            if let Some(go) = intent.and_continue {
                out.push(("andContinue", go.into()));
            }
            obj(out)
        }
        "bare" => {
            let message = text(i, "message");
            let phrases: Vec<String> = arr(i, "phrases")
                .iter()
                .map(|p| p.as_str().unwrap().to_string())
                .collect();
            let phrases: Vec<&str> = phrases.iter().map(String::as_str).collect();
            Value::from(vec![
                Value::from(is_bare_recovery_message(&message, &phrases)),
                reports_repair(&message).into(),
            ])
        }
        "auto" => {
            let state = AutoResumeState {
                attempts: num(i, "attempts"),
                replans: num(i, "replans"),
                previous_succeeded: num(i, "previousSucceeded"),
            };
            let decide = decide_auto_resume(state, num(i, "succeeded"));
            let keep = decide_mission_keep_alive(num(i, "attempts"), flag(i, "budget"));
            let mut kept = vec![
                (
                    "action",
                    match keep.action {
                        MissionAction::Retry => "retry",
                        MissionAction::Report => "report",
                    }
                    .into(),
                ),
                ("attempt", number(keep.attempt)),
                ("backoffMs", number(keep.backoff_ms)),
            ];
            if let Some(reason) = keep.report_reason {
                kept.push(("reportReason", reason.as_str().into()));
            }
            object([
                (
                    "decide",
                    object([
                        ("action", decide.action.as_str().into()),
                        ("reason", decide.reason.as_str().into()),
                    ]),
                ),
                ("keep", obj(kept)),
                (
                    "backoff",
                    number(mission_retry_backoff_ms(num(i, "succeeded"))),
                ),
            ])
        }
        "strip" => strip_retry_machinery(&text(i, "text")).into(),
        "goalResume" => {
            let next = i
                .get("next")
                .filter(|v| v.get("action").is_some())
                .map(|n| GoalResumeNext {
                    action: if text(n, "action") == JsString::from("replan") {
                        GoalResumeKind::Replan
                    } else {
                        GoalResumeKind::Resume
                    },
                    attempt: num(n, "attempt"),
                });
            with_goal_resume(&text(i, "message"), next, &text(i, "request")).into()
        }
        "terminal" => {
            let said = |key| opt(i, key).and_then(Value::as_str).cloned();
            let (reason, output) = (said("reason"), said("output"));
            let fallback = text(i, "fallback");
            Value::from(vec![
                Value::from(terminal_message(
                    reason.as_ref(),
                    output.as_ref(),
                    &fallback,
                )),
                tagged_terminal_message(reason.as_ref(), output.as_ref(), &fallback).into(),
            ])
        }
        "nodes" => {
            let nodes: Vec<NodeResult> = arr(i, "nodes")
                .iter()
                .map(|n| NodeResult {
                    node_id: text(n, "nodeId").to_string(),
                    status: match text(n, "status").to_string().as_str() {
                        "ok" => NodeStatus::Ok,
                        "failed" => NodeStatus::Failed,
                        _ => NodeStatus::Skipped,
                    },
                    output: text(n, "output"),
                    blocked_reason: opt(n, "blockedReason").and_then(Value::as_str).cloned(),
                    artifacts: Vec::new(),
                    tool_results: Vec::new(),
                    provider: text(n, "provider").to_string(),
                    model: String::new(),
                    cost: 0.0,
                    duration: 0.0,
                    terminal_key: None,
                    infrastructure_fault: None,
                })
                .collect();
            strings(&summarise_node_outcomes(&nodes))
        }
        "prior" => {
            let touched: Vec<JsString> = arr(i, "touched")
                .iter()
                .map(|t| t.as_str().unwrap().clone())
                .collect();
            format_prior_progress(&touched, &text(i, "tail")).into()
        }
        "bench" => {
            let e = i.get("event").unwrap();
            let event = CredentialBenchEvent {
                provider: text(e, "provider").to_string(),
                reason: text(e, "reason"),
                benched_for_ms: num(e, "benchedForMs"),
                continuing_on: opt(e, "continuingOn").map_or_else(
                    || matches!(e.get("continuingOn"), Some(Value::Null)).then_some(None),
                    |v| Some(v.as_str().map(ToString::to_string)),
                ),
            };
            let notice = build_provider_bench_notice(&text(i, "prompt"), &event);
            object([
                ("sentence", notice.sentence.into()),
                ("note", notice.note.into()),
            ])
        }
        "replay" => is_replay_prompt(&text(i, "prompt")).into(),
        other => panic!("unknown op {other}"),
    })
}

#[test]
fn the_pure_functions_answer_as_the_original() {
    assert_replay(&fixture("pure.json"), run);
}
