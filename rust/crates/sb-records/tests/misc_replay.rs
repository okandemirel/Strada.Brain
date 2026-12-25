//! Cases recorded from `src/identity/crash-recovery.ts` and `src/dashboard/metrics.ts`
//! (`rust/fixtures/sb-records/W4-REC1/record-misc.ts`).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
mod rec1_common;

use std::cell::RefCell;
use std::rc::Rc;

use rec1_common::*;
use sb_js::json::{self, Value};
use sb_records::dashboard::metrics::{DashboardSnapshot, MemoryStats, MetricsCollector};
use sb_records::host::test_hooks::set_now;
use sb_records::identity::crash_recovery::{build_crash_recovery_context, format_downtime};
use sb_records::identity::identity_state::IdentityState;
use sb_replay::{Case, Outcome, assert_replay};

fn memory(value: &Value) -> Option<MemoryStats> {
    value.as_object().map(|m| MemoryStats {
        total_entries: num(m.get("totalEntries").unwrap()),
        has_analysis_cache: m.get("hasAnalysisCache").and_then(Value::as_bool).unwrap(),
    })
}

fn text(snapshot: &DashboardSnapshot) -> Value {
    json::stringify(&snapshot.to_value()).unwrap().into()
}

fn context(case: &Case) -> Value {
    set_now(Some(START));
    let input = decode(&case.input);
    let state = input.get("state").unwrap();
    let identity = IdentityState {
        agent_uuid: String::new(),
        agent_name: String::new(),
        first_boot_ts: 0.0,
        boot_count: num(state.get("bootCount").unwrap()),
        cumulative_uptime_ms: 0.0,
        last_activity_ts: num(state.get("lastActivityTs").unwrap()),
        total_messages: 0.0,
        total_tasks: 0.0,
        project_context: Default::default(),
        clean_shutdown: false,
        previous_session_activity_ts: opt_num(state.get("previousSessionActivityTs")),
    };
    let trees = opt_num(input.get("interrupted")).map(|n| {
        (0..n as usize)
            .map(|_| sb_contracts::goals::types::GoalTree {
                root_id: "g".into(),
                session_id: "s".into(),
                task_description: "t".into(),
                nodes: Default::default(),
                created_at: 1.0,
                plan_summary: None,
            })
            .collect()
    });
    let was_crash = input.get("wasCrash").and_then(Value::as_bool).unwrap();
    build_crash_recovery_context(was_crash, &identity, trees).map_or(Value::Null, |c| {
        object(vec![
            ("wasCrash", c.was_crash.into()),
            ("downtimeMs", c.downtime_ms.into()),
            ("lastActivityTs", c.last_activity_ts.into()),
            ("bootCount", c.boot_count.into()),
            (
                "interruptedTrees",
                (c.interrupted_trees.len() as f64).into(),
            ),
            (
                "interruptedTreesMeasured",
                c.interrupted_trees_measured.into(),
            ),
        ])
    })
}

fn metrics_session(case: &Case) -> Value {
    let (steps, _) = session(case);
    set_now(Some(START));
    let metrics = MetricsCollector::new();
    let mut kept: Vec<DashboardSnapshot> = Vec::new();
    let seen: Rc<RefCell<Vec<Value>>> = Rc::default();
    let mut out = Vec::new();
    for step in &steps {
        let op = str_of(&step[0]);
        let a = &step[1..];
        let value = match op.as_str() {
            "now" => {
                set_now(Some(num(&a[0])));
                Value::Undefined
            }
            "observe" => {
                let mode = str_of(&a[0]);
                let seen = Rc::clone(&seen);
                metrics.set_tool_call_observer((mode != "off").then(|| {
                    Rc::new(move |name: &str, ms: f64, success: bool| {
                        seen.borrow_mut().push(Value::Array(vec![
                            name.into(),
                            ms.into(),
                            success.into(),
                        ]));
                        if mode == "throws" {
                            return Err("boom".to_owned());
                        }
                        Ok(())
                    }) as _
                }));
                Value::Undefined
            }
            "seen" => Value::Array(seen.borrow().clone()),
            "keep" => {
                kept.push(metrics.get_snapshot(memory(arg(a, 0))));
                Value::Undefined
            }
            "kept" => text(&kept[num(&a[0]) as usize]),
            "snapshot" => text(&metrics.get_snapshot(memory(arg(a, 0)))),
            "errors" => {
                let mut snapshot = metrics.get_snapshot(None);
                snapshot.recent_tool_errors = metrics.get_recent_tool_errors();
                let errors = snapshot
                    .to_value()
                    .get("recentToolErrors")
                    .cloned()
                    .unwrap();
                json::stringify(&errors).unwrap().into()
            }
            "getStartTime" => metrics.get_start_time().into(),
            "getActiveSessions" => metrics.get_active_sessions().into(),
            "recordMessage" => {
                metrics.record_message();
                Value::Undefined
            }
            "recordTokenUsage" => {
                metrics.record_token_usage(num(&a[0]), num(&a[1]), str_of(&a[2]));
                Value::Undefined
            }
            "setActiveSessions" => {
                metrics.set_active_sessions(num(&a[0]));
                Value::Undefined
            }
            "setReadOnlyMode" => {
                metrics.set_read_only_mode(a[0].as_bool().unwrap());
                Value::Undefined
            }
            "recordSecretSanitized" => {
                metrics.record_secret_sanitized(arg(a, 0).as_number());
                Value::Undefined
            }
            "recordToolBlocked" => {
                metrics.record_tool_blocked();
                Value::Undefined
            }
            "recordToolCall" => {
                metrics
                    .record_tool_call(
                        &str_of(&a[0]),
                        num(&a[1]),
                        a[2].as_bool().unwrap(),
                        arg(a, 3).as_str(),
                    )
                    .unwrap();
                Value::Undefined
            }
            other => panic!("unknown call {other}"),
        };
        out.push(encode(&gave(value)));
    }
    Value::Array(out)
}

#[test]
fn crash_recovery_and_metrics() {
    let report = assert_replay(&fixtures().join("misc.json"), |case| {
        Outcome::ok(encode(&match case.op.as_str() {
            "formatDowntime" => format_downtime(num(&decode(&case.input))).into(),
            "context" => context(case),
            "session" => return Outcome::ok(metrics_session(case)),
            other => panic!("unknown case {other}"),
        }))
    });
    assert!(report.total > 0);
}
