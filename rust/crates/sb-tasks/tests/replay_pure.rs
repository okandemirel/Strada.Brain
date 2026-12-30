//! The pure functions of the task front against the cases recorded from the original
//! (`fixtures/sb-tasks/W8-TSK1/record-pure.ts`).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::{arr, fixture, flag, num, obj, opt, strings, text};
use sb_contracts::AppError;
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus};
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::jsre::RegExp;
use sb_providers::agents::providers::provider_health::CredentialBenchEvent;
use sb_replay::{Case, Outcome, assert_replay, number, object};
use sb_tasks::Error;
use sb_tasks::tasks::auto_resume::*;
use sb_tasks::tasks::block_announcement::{AnnouncementKind, BlockAnnouncementHold};
use sb_tasks::tasks::lineage_state::{Row, RowReader, lineage_cancelled};
use sb_tasks::tasks::mission_wake::stale_wake_reason;
use sb_tasks::tasks::node_outcome_summary::summarise_node_outcomes;
use sb_tasks::tasks::orchestrator_intent_parser::{IntentParseContext, parse_recovery_intent};
use sb_tasks::tasks::pending_question::{
    QUESTION_CODE_RE, awaits_answer, question_notice_for, stopped_on_question, unattended_note,
};
use sb_tasks::tasks::prior_progress::format_prior_progress;
use sb_tasks::tasks::provider_bench_notice::build_provider_bench_notice;
use sb_tasks::tasks::recovery_phrasing::{is_bare_recovery_message, reports_repair};
use sb_tasks::tasks::replan_context::completed_work_lines;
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
                    action: if text(n, "action") == "replan" {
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
        "question" => {
            let said = |key: &str| opt(i, key).and_then(Value::as_str).cloned();
            let (campaign, reason) = (
                said("campaignId").map(|v| v.to_string()),
                said("reason").map(|v| v.to_string()),
            );
            let result = said("result");
            let mut code = RegExp::from_str(QUESTION_CODE_RE, "i").unwrap();
            Value::from(vec![
                Value::from(question_notice_for(campaign.as_deref(), flag(i, "gate"))),
                awaits_answer(reason.as_deref()).into(),
                stopped_on_question(result.as_ref()).into(),
                unattended_note(result.as_ref()).into(),
                code.test(text(i, "line").units()).into(),
            ])
        }
        "completed" => {
            let tree = opt(i, "nodes").map(|_| goal_tree(i));
            strings(&completed_work_lines(tree.as_ref()))
        }
        "hold" => hold(i),
        "lineage" => lineage(i),
        "promised" => promised(i),
        other => panic!("unknown op {other}"),
    })
}

fn goal_tree(i: &Value) -> GoalTree {
    let mut nodes = GoalNodes::default();
    for n in arr(i, "nodes") {
        let id = text(n, "id").to_string();
        nodes.set(
            id.as_str().into(),
            GoalNode {
                id: id.as_str().into(),
                parent_id: None,
                task: text(n, "task"),
                depends_on: Vec::new(),
                depth: 0.0,
                status: GoalStatus::parse(&text(n, "status").to_string()).unwrap(),
                result: opt(n, "result").and_then(Value::as_str).cloned(),
                error: None,
                created_at: 0.0,
                updated_at: 0.0,
                started_at: None,
                completed_at: None,
                retry_count: None,
                redecomposition_count: None,
                review_status: None,
                review_iterations: None,
            },
        );
    }
    GoalTree {
        root_id: text(i, "root").to_string().as_str().into(),
        session_id: String::new(),
        task_description: JsString::new(),
        nodes,
        created_at: 0.0,
        plan_summary: None,
    }
}

fn hold(i: &Value) -> Value {
    type Said = Rc<RefCell<Vec<String>>>;
    fn play(hold: &BlockAnnouncementHold, steps: &[Value], mut at: usize, said: &Said) -> usize {
        while at < steps.len() {
            let step = &steps[at];
            let (id, line) = (text(step, "id").to_string(), text(step, "text"));
            let kind = text(step, "do").to_string();
            let done = match kind.as_str() {
                "close" => return at,
                "open" | "openThrows" => hold.once(&id, || {
                    at = play(hold, steps, at + 1, said);
                    if kind == "openThrows" {
                        return Err(Error::Thrown(AppError::new(format!("inside {line}"))));
                    }
                    Ok(())
                }),
                "notice" => hold.announce(&id, &line, AnnouncementKind::Notice),
                _ => hold.announce(&id, &line, AnnouncementKind::Block),
            };
            if let Err(error) = done {
                said.borrow_mut().push(format!("threw {}", error.message()));
            }
            at += 1;
        }
        at
    }
    let said = Said::default();
    let heard = said.clone();
    let sent = Cell::new(0.0);
    let fail_at = num(i, "failAt");
    let announcements = BlockAnnouncementHold::new(move |id, line| {
        heard.borrow_mut().push(format!("{id} {line}"));
        if sent.replace(sent.get() + 1.0) == fail_at {
            return Err(Error::Thrown(AppError::new(format!("emit {line}"))));
        }
        Ok(())
    });
    play(&announcements, arr(i, "steps"), 0, &said);
    let said: Vec<Value> = said.borrow().iter().map(|s| s.as_str().into()).collect();
    said.into()
}

struct Rows(Vec<Row>);

impl RowReader for Rows {
    fn row(&self, task_id: &str) -> Result<Option<Row>, AppError> {
        if task_id == "bad" {
            return Err(AppError::new("unreadable"));
        }
        Ok(self.0.iter().find(|row| row.id == task_id).cloned())
    }
}

fn row(value: &Value) -> Row {
    let said = |key: &str| opt(value, key).and_then(Value::as_str).cloned();
    let plain = |key: &str| said(key).map(|v| v.to_string());
    Row {
        id: text(value, "id").to_string(),
        status: plain("status"),
        parent_id: plain("parentId"),
        cancel_reason: plain("cancelReason"),
        result: said("result"),
        error: said("error"),
    }
}

fn lineage(i: &Value) -> Value {
    let rows = Rows(arr(i, "rows").iter().map(row).collect());
    let manager = flag(i, "manager").then_some(&rows as &dyn RowReader);
    let task = row(opt(i, "task").unwrap());
    let tip = opt(i, "tip").map(row);
    let cancelled = lineage_cancelled(manager, &task, || {
        if flag(i, "tipThrows") {
            return Err(AppError::new("no tip"));
        }
        Ok(tip.clone())
    });
    let stale = stale_wake_reason(manager, &task.id, tip.as_ref());
    Value::from(vec![
        Value::from(cancelled),
        stale.map_or(Value::Null, |s| s.as_str().into()),
    ])
}

fn promised(i: &Value) -> Value {
    let said: RefCell<Vec<Value>> = RefCell::default();
    let failing = text(i, "failing").to_string();
    let failed = |name: &str| {
        if failing == name {
            Err(AppError::new("x"))
        } else {
            Ok(())
        }
    };
    let started = submit_promised_resume(
        || match text(i, "submit").to_string().as_str() {
            "task" => Ok(Some(())),
            "null" => Ok(None),
            _ => Err(AppError::new("no slot")),
        },
        |notice| {
            said.borrow_mut().push(notice.into());
            failed("explain")
        },
        |error| {
            let line = format!("report {}", error.message);
            said.borrow_mut().push(line.as_str().into());
            failed("report")
        },
    );
    let mut out = vec![Value::from(started)];
    out.extend(said.into_inner());
    out.into()
}

#[test]
fn the_pure_functions_answer_as_the_original() {
    assert_replay(&fixture("pure.json"), run);
}
