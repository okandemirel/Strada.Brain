//! The functions of `test-verdict.ts`, `parse-duration.ts`, `learning-metrics.ts` and
//! `trajectory-replay-match.ts` (`rust/fixtures/sb-records/W4-REC2/record-pure.ts`).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
mod rec2_common;

use rec2_common::*;
use sb_contracts::learning::types::{TrajectoryOutcome, TrajectoryReplayContext};
use sb_contracts::tasks::test_verdict::TaskRunIntegrity;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_records::host::test_hooks::set_now;
use sb_records::learning::learning_metrics::LearningMetrics;
use sb_records::learning::trajectory_replay_match::*;
use sb_records::metrics::parse_duration::*;
use sb_records::tasks::test_verdict::*;
use sb_replay::{Case, Outcome, assert_replay, number};
use sb_values::agents::autonomy::terminal_key::TerminalKey;
use sb_values::agents::autonomy::terminal_outcome::RunStatus;

fn list(items: &[JsString]) -> Value {
    Value::Array(items.iter().cloned().map(Value::String).collect())
}

fn evidence(value: &Value) -> TestEvidence {
    let o = fields(value);
    TestEvidence {
        content: js_of(o.get("content").unwrap()),
        is_error: o.get("isError").and_then(Value::as_bool),
        tool_name: opt_str(o.get("toolName")),
    }
}

fn integrity(found: Option<TaskRunIntegrity>) -> Value {
    found.map_or_else(undefined, |i| run_integrity_value(&i))
}

fn node(value: &Value) -> SettledNode {
    let o = fields(value);
    SettledNode {
        status: match str_of(o.get("status").unwrap()).as_str() {
            "ok" => SettledNodeStatus::Ok,
            "failed" => SettledNodeStatus::Failed,
            "skipped" => SettledNodeStatus::Skipped,
            _ => SettledNodeStatus::Cancelled,
        },
        model: str_of(o.get("model").unwrap()),
        terminal_key: opt_str(o.get("terminalKey")).and_then(|k| TerminalKey::parse(&k)),
        infrastructure_fault: o.get("infrastructureFault").and_then(Value::as_bool) == Some(true),
    }
}

fn run(case: &Case) -> Value {
    let input = decode(&case.input);
    let args = input.as_array().unwrap_or_default();
    match case.op.as_str() {
        "derive" => {
            let items: Vec<TestEvidence> = args.iter().map(evidence).collect();
            test_verdict_value(&derive_test_verdict(&items).unwrap())
        }
        "lines" => list(&find_test_run_lines(&js_of(&input)).unwrap()),
        "echo" => Value::String(without_echoed_command(&js_of(&input)).unwrap()),
        "tool" => {
            let name = opt_str(Some(&input));
            Value::Array(vec![
                is_generic_runner(name.as_deref()).into(),
                is_test_capable_tool(name.as_deref()).into(),
                is_test_tool_name(name.as_deref().unwrap_or("")).into(),
            ])
        }
        "nodes" => {
            let nodes: Vec<SettledNode> = args[0].as_array().unwrap().iter().map(node).collect();
            integrity(run_integrity_of_nodes(&nodes, opt_num(args.get(1))))
        }
        "run" => {
            let o = fields(&input);
            let status = match str_of(o.get("status").unwrap()).as_str() {
                "completed" => RunStatus::Completed,
                "failed" => RunStatus::Failed,
                _ => RunStatus::Blocked,
            };
            integrity(Some(run_integrity_of_run(
                status,
                opt_str(o.get("reason")).as_deref(),
                opt_str(o.get("model")).as_deref(),
            )))
        }
        "parse" => integrity(parse_run_integrity(&input)),
        "duration" => {
            set_now(Some(num(&args[0])));
            let text = str_of(&args[1]);
            let window = parse_duration_window(&text).map_or(Value::Null, |w| {
                object(vec![
                    ("since", w.since.into()),
                    ("clampedToEpoch", w.clamped_to_epoch.into()),
                ])
            });
            Value::Array(vec![
                window,
                parse_duration_to_timestamp(&text).map_or(Value::Null, Value::from),
            ])
        }
        "learning" => learning(args),
        "normalize" => normalize_trajectory_replay_text(&str_of_js(&input)).into(),
        "similarity" => number(token_similarity(&str_of(&args[0]), &str_of(&args[1]))),
        "match" => matched(fields(&input)),
        other => panic!("no op {other}"),
    }
}

fn str_of_js(value: &Value) -> String {
    js_of(value).to_string_lossy()
}

fn learning(steps: &[Value]) -> Value {
    set_now(Some(START));
    LearningMetrics::reset();
    let m = LearningMetrics::get_instance();
    for step in steps {
        let step = step.as_array().unwrap();
        let a = |i: usize| arg(step, i);
        match str_of(a(0)).as_str() {
            "done" => m.record_reflection_done(),
            "override" => m.record_reflection_override(),
            "consensus" => {
                m.record_consensus_result(a(1).as_bool().unwrap(), js_of(a(2)), js_of(a(3)))
            }
            "outcome" => m.record_outcome(a(1).as_bool().unwrap(), num(a(2))),
            _ => set_now(Some(num(a(1)))),
        }
    }
    let same = std::rc::Rc::ptr_eq(&m, &LearningMetrics::get_instance());
    let r = m.get_reflection_stats();
    let c = m.get_consensus_stats();
    let o = m.get_outcome_stats();
    let disagreements: Vec<Value> = c
        .disagreements
        .into_iter()
        .map(|d| {
            object(vec![
                ("timestamp", d.timestamp.into()),
                ("strategy", d.strategy.into()),
                ("reasoning", d.reasoning.into()),
            ])
        })
        .collect();
    Value::Array(vec![
        same.into(),
        object(vec![
            ("totalDone", r.total_done.into()),
            ("totalOverrides", r.total_overrides.into()),
            ("overrideRate", r.override_rate.into()),
        ]),
        object(vec![
            ("totalVerifications", c.total_verifications.into()),
            ("agreementRate", c.agreement_rate.into()),
            ("disagreements", Value::Array(disagreements)),
        ]),
        object(vec![
            ("totalTracked", o.total_tracked.into()),
            ("successRate", o.success_rate.into()),
            ("instinctsUpdated", o.instincts_updated.into()),
        ]),
    ])
}

fn matched(input: &Object) -> Value {
    set_now(Some(START));
    let context =
        input
            .get("context")
            .and_then(Value::as_object)
            .map(|c| TrajectoryReplayContext {
                project_world_fingerprint: opt_str(c.get("projectWorldFingerprint")),
                project_world_summary: None,
                branch_summary: None,
                verifier_summary: c.get("verifierSummary").and_then(Value::as_str).cloned(),
                learned_insights: None,
                phase_telemetry: None,
                read_from: Object::new(),
            });
    let outcome = TrajectoryOutcome {
        success: true,
        final_output: None,
        total_steps: 0.0,
        had_errors: false,
        error_count: 0.0,
        duration_ms: 0.0,
        completion_rate: 0.0,
        replay_context: context,
        read_from: Object::new(),
    };
    let options = input.get("options").and_then(Value::as_object);
    let option = |key: &str| options.and_then(|o| opt_num(o.get(key)));
    let found = build_trajectory_replay_match(
        &js_of(input.get("task").unwrap()),
        &outcome,
        num(input.get("createdAt").unwrap()),
        &str_of(input.get("normalized").unwrap()),
        opt_str(input.get("world")).as_deref(),
        TrajectoryReplayMatchOptions {
            minimum_task_similarity: option("minimumTaskSimilarity"),
            recency_window_days: option("recencyWindowDays"),
        },
    );
    found.map_or(Value::Null, |m| {
        object(vec![
            ("taskSimilarity", m.task_similarity.into()),
            ("sameWorld", m.same_world.into()),
            (
                "recencyScore",
                sb_js::number::number_to_string(m.recency_score).into(),
            ),
            ("verifierBoost", m.verifier_boost.into()),
        ])
    })
}

#[test]
fn pure_cases_replay() {
    let report = assert_replay(&fixtures().join("pure.json"), |case| Outcome::Ok(run(case)));
    println!("{report}");
}
