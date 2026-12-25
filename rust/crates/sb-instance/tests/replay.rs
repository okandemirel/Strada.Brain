//! What was recorded from the TypeScript original, replayed.

// Unix: the tests use its modes, signals and `sleep`.
#![cfg(unix)]

#[path = "common/calls.rs"]
mod calls;
mod common;

use std::net::TcpListener;
use std::path::Path;

use sb_contracts::core::auto_updater::RuntimeProcessInfo;
use sb_instance::core::runtime_lifecycle::{
    is_tcp_port_busy, stop_runtime_processes, wait_for_port_free,
};
use sb_js::json::Value;
use sb_replay::{Case, Outcome, assert_replay, load_here, object, to_number};
use sb_rt::start;

fn run(case: &Case) -> Outcome {
    match case.op.as_str() {
        "scenario" => Outcome::Ok(common::scenario(&case.input)),
        "exchange" => Outcome::Ok(calls::exchange(&case.input)),
        "stop" => Outcome::Ok(calls::stop(&case.input)),
        op => calls::pure(op, &case.input),
    }
}

fn replay(name: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-instance")
        .join(name);
    if cfg!(target_os = "linux") {
        assert_replay(&path, run);
        return;
    }
    // The fixtures were recorded on Linux; a `<name>.macos.json` beside one still replaces
    // its cases.
    let mut cases = load_here(&path).expect("the fixture");
    cases.retain(|case| !common::names_no_namespace(&case.input));
    for case in &mut cases {
        if let Outcome::Ok(value) = &mut case.expect {
            *value = common::without_linux_identity(value);
        }
    }
    let report = sb_replay::replay(&cases, run);
    assert!(report.failed == 0, "{name}: {report}");
}

#[test]
fn the_recorded_cases_replay_equal() {
    replay("cases.json");
}

/// The probe of a port and the real `process.kill`, recorded on the loopback.
fn run_port(case: &Case, busy: f64) -> Outcome {
    let number = |key: &str| case.input.get(key).map(to_number);
    let port = number("port").map(|p| if p == -1000.0 { busy } else { p });
    match case.op.as_str() {
        "probe" => {
            let host = case.input.get("host").map(common::text);
            let port = port.unwrap_or(f64::NAN);
            let answer = common::block(async move { start(is_tcp_port_busy(port, host)).await });
            match answer {
                Ok(busy) => Outcome::ok(busy),
                Err(error) => {
                    let name = if error.code == "ERR_SOCKET_BAD_PORT" {
                        "RangeError"
                    } else {
                        "Error"
                    };
                    Outcome::error(name, error.message)
                }
            }
        }
        "wait" => {
            let (port, timeout, poll) = (
                port.unwrap_or(f64::NAN),
                number("timeoutMs"),
                number("pollMs"),
            );
            Outcome::ok(common::block(wait_for_port_free(port, timeout, poll)))
        }
        "kill" => {
            let pid = number("pid").unwrap_or(f64::NAN);
            let counts = common::block(async move {
                let runtimes = vec![RuntimeProcessInfo {
                    pid,
                    cwd: None,
                    command: "x".to_owned(),
                }];
                let result = stop_runtime_processes(runtimes, Default::default()).await;
                [
                    result.stopped.len(),
                    result.failed.len(),
                    result.already_stopped.len(),
                ]
            });
            Outcome::ok(Value::Array(
                counts.iter().map(|n| (*n as f64).into()).collect(),
            ))
        }
        other => panic!("unknown op {other}"),
    }
}

#[test]
fn the_recorded_port_and_signal_cases_replay_equal() {
    let server = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let busy = f64::from(server.local_addr().expect("its address").port());
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-instance/ports.json");
    assert_replay(&path, |case| run_port(case, busy));
}

#[test]
fn inputs_drawn_after_the_port_match_too() {
    replay("heldout.json");
}

#[test]
fn the_independent_checks_cases_replay_equal() {
    replay("check.json");
}

#[test]
fn an_answer_recorded_on_linux_can_be_read_where_no_namespace_is() {
    let recorded = object([
        (
            "body",
            r#"{"pid":1,"pidNamespace":"$NS","processBootStart":"$BOOT","token":"t"}"#.into(),
        ),
        (
            "holder",
            object([("pid", 1.0.into()), ("pidNamespace", "$NS".into())]),
        ),
    ]);
    let read = object([
        ("body", r#"{"pid":1,"token":"t"}"#.into()),
        ("holder", object([("pid", 1.0.into())])),
    ]);
    assert_eq!(common::without_linux_identity(&recorded), read);
}

#[test]
fn a_lock_of_this_host_without_a_namespace_is_told_from_the_others() {
    let input = |lock: &str| {
        let write = Value::Array(vec!["write".into(), "primary".into(), lock.into()]);
        Value::Array(vec![object([("afterJudging", write)])])
    };
    for (lock, named) in [
        (r#"{"pid":1,"host":"$HOST"}"#, true),
        (r#"{"pid":1,"host":"$HOST","pidNamespace":1}"#, true),
        (r#"{"pid":1,"host":"$HOST","pidNamespace":"$NS"}"#, false),
        (r#"{"pid":1,"host":"other"}"#, false),
    ] {
        assert_eq!(common::names_no_namespace(&input(lock)), named, "{lock}");
    }
}
