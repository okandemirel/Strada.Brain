//! The Rust side of `rust/fixtures/sb-instance/calls.ts`.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::core::auto_updater::{LocalRuntimeInspection, RuntimeProcessInfo};
use sb_instance::core::daemon_dashboard_client::{
    DaemonDashboardClientOptions, DaemonOperatorClientOptions, DashboardClientResolution,
    DashboardConfig, DashboardReadResult, FetchError, FetchInit, FetchLike, FetchResponse,
    create_daemon_dashboard_client, create_daemon_operator_client, dashboard_base_url,
    resolve_daemon_dashboard_client,
};
use sb_instance::core::daemon_mode::should_enable_daemon_mode;
use sb_instance::core::runtime_lifecycle::{
    Signal, SignalError, StopRuntimeProcessesOptions, describe_unsignalled_lock_holder,
    get_matching_local_runtime_processes, infer_channel_from_runtime_command,
    restart_needs_web_ports, stop_runtime_processes,
};
use sb_instance::core::runtime_lock::{LockPayload, RuntimeLockHolder, UnidentifiedHolderReason};
use sb_instance::core::shutdown_exit_code::shutdown_exit_code;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Outcome, object, to_number};
use sb_rt::{Task, start};

use crate::common::{block, text};

type Calls = Rc<RefCell<Vec<Value>>>;

fn thrown(script: &Value) -> FetchError {
    if let Some(value) = script.get("value") {
        return FetchError::Other(text(value));
    }
    FetchError::Error {
        name: script.get("name").map_or_else(|| "Error".to_owned(), text),
        message: script.get("message").map(text).unwrap_or_default(),
        cause_code: script.get("cause").map(text),
    }
}

fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

pub fn fetch_from(script: Value, calls: Calls) -> FetchLike {
    Rc::new(move |url: String, init: FetchInit| {
        let headers = init
            .headers
            .iter()
            .map(|(k, v)| Value::Array(vec![(*k).into(), Value::String(v.clone())]))
            .collect();
        calls.borrow_mut().push(Value::Array(vec![
            "fetch".into(),
            url.as_str().into(),
            init.method.into(),
            Value::Array(headers),
            init.body.as_deref().map_or(Value::Null, Value::from),
        ]));
        if let Some(error) = script.get("throws") {
            return settled(Err(thrown(error)));
        }
        let (script, calls) = (script.clone(), calls.clone());
        let ok = script.get("ok").and_then(Value::as_bool).unwrap();
        let status = script.get("status").and_then(Value::as_number).unwrap();
        settled(Ok(FetchResponse {
            ok,
            status,
            text: Rc::new(move || {
                calls.borrow_mut().push(Value::Array(vec!["text".into()]));
                settled(match script.get("textThrows") {
                    Some(error) => Err(thrown(error)),
                    None => Ok(text(script.get("text").unwrap())),
                })
            }),
        }))
    })
}

pub fn read_result(result: &DashboardReadResult) -> Value {
    match result {
        DashboardReadResult::Ok { body } => object([("kind", "ok".into()), ("body", body.clone())]),
        DashboardReadResult::Unreachable { message } => object([
            ("kind", "unreachable".into()),
            ("message", message.as_str().into()),
        ]),
        DashboardReadResult::Refused {
            status,
            message,
            body,
        } => {
            let mut out = Object::new();
            out.insert("kind", "refused");
            out.insert("status", *status);
            out.insert("message", message.clone());
            if let Some(body) = body {
                out.insert("body", body.clone());
            }
            Value::Object(out)
        }
    }
}

fn optional_number(input: &Value, key: &str) -> Option<f64> {
    input.get(key).map(to_number)
}

async fn exchange_async(input: Value) -> Value {
    let calls: Calls = Calls::default();
    let fetch = fetch_from(input.get("script").unwrap().clone(), calls.clone());
    let field = |key: &str| input.get(key).map(text);
    let kind = field("kind").unwrap();
    let base_url = field("baseUrl").unwrap();
    let path = field("path").unwrap();
    let token = field("token");
    let timeout_ms = optional_number(&input, "timeoutMs");
    let (base, result) = match kind.as_str() {
        "resolved" => {
            let c = input.get("config").unwrap();
            let config = DashboardConfig {
                bind_host: c.get("bindHost").map(text).unwrap(),
                enabled: c.get("enabled").and_then(Value::as_bool).unwrap(),
                port: c.get("port").and_then(Value::as_number).unwrap(),
                auth_token: c.get("authToken").map(text),
            };
            match resolve_daemon_dashboard_client(&config, timeout_ms, fetch) {
                DashboardClientResolution::Unavailable { message } => {
                    return object([("unavailable", message.as_str().into())]);
                }
                DashboardClientResolution::Ok { client } => {
                    (client.base_url.clone(), client.get_json(&path).await)
                }
            }
        }
        "reader" => {
            let client = create_daemon_dashboard_client(DaemonDashboardClientOptions {
                base_url,
                token,
                timeout_ms,
                fetch,
            });
            (client.base_url.clone(), client.get_json(&path).await)
        }
        _ => {
            let client = create_daemon_operator_client(DaemonOperatorClientOptions {
                base_url,
                operator_token: input
                    .get("operatorToken")
                    .and_then(Value::as_str)
                    .cloned()
                    .unwrap_or_default(),
                credential_path: "/c/k.operator.json".to_owned(),
                token,
                timeout_ms,
                fetch,
            });
            let result = if kind == "operator" {
                let body = input
                    .get("body")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                let post = optional_number(&input, "postTimeoutMs");
                client.post_json(&path, &body, post).unwrap().await
            } else {
                client.get_json(&path).await
            };
            (client.base_url.clone(), result)
        }
    };
    let calls = Value::Array(calls.take());
    object([
        ("base", base.as_str().into()),
        ("calls", calls),
        ("result", read_result(&result)),
    ])
}

pub fn exchange(input: &Value) -> Value {
    let input = input.clone();
    block(exchange_async(input))
}

fn signal_value(signal: Signal) -> Value {
    match signal {
        Signal::Probe => 0.0.into(),
        Signal::Term => "SIGTERM".into(),
        Signal::Kill => "SIGKILL".into(),
    }
}

fn pids(list: &[RuntimeProcessInfo]) -> Value {
    Value::Array(list.iter().map(|r| r.pid.into()).collect())
}

pub fn stop(input: &Value) -> Value {
    let calls: Calls = Calls::default();
    let runtimes: Vec<RuntimeProcessInfo> = input
        .get("runtimes")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(|pid| {
            let pid = pid.as_number().unwrap();
            RuntimeProcessInfo {
                pid,
                cwd: None,
                command: format!("start {pid}"),
            }
        })
        .collect();
    let answers: HashMap<String, Vec<Value>> = input
        .get("signals")
        .and_then(Value::as_object)
        .unwrap()
        .iter()
        .map(|(pid, list)| (pid.to_string_lossy(), list.as_array().unwrap().to_vec()))
        .collect();
    let answers = Rc::new(RefCell::new(answers));
    let number = |key: &str| input.get(key).map(to_number);
    let force = input.get("force").and_then(Value::as_bool).unwrap_or(false);
    let (timeout_ms, poll_ms) = (number("timeoutMs"), number("pollMs"));
    let recorded = calls.clone();
    block(async move {
        // The recorder's clock moves only in `delayMs`; virtual time does the same here.
        sb_rt::use_virtual_time();
        let log = recorded.clone();
        let signal = Rc::new(move |pid: f64, signal: Signal| {
            log.borrow_mut().push(Value::Array(vec![
                "kill".into(),
                pid.into(),
                signal_value(signal),
            ]));
            let mut answers = answers.borrow_mut();
            let list = answers
                .entry(sb_js::number::number_to_string(pid))
                .or_default();
            let code = if list.len() > 1 {
                Some(list.remove(0))
            } else {
                list.first().cloned()
            };
            match code {
                Some(ref code @ Value::String(_)) => Err(SignalError {
                    code: Some(text(code)).filter(|c| c != "none"),
                }),
                _ => Ok(()),
            }
        });
        let log = recorded.clone();
        let delay = Rc::new(move |ms: f64| {
            log.borrow_mut()
                .push(Value::Array(vec!["delay".into(), ms.into()]));
            start(async move { sb_rt::sleep(ms).await })
        });
        let options = StopRuntimeProcessesOptions {
            force,
            timeout_ms,
            poll_ms,
            signal_process: Some(signal),
            delay_ms: Some(delay),
        };
        let result = start(async move {
            let r = stop_runtime_processes(runtimes, options).await;
            (r.stopped, r.failed, r.already_stopped)
        })
        .await;
        object([
            ("calls", Value::Array(recorded.take())),
            ("stopped", pids(&result.0)),
            ("failed", pids(&result.1)),
            ("alreadyStopped", pids(&result.2)),
        ])
    })
}

fn holder_from(input: &Value) -> Option<RuntimeLockHolder> {
    let held = input.get("holder")?;
    let payload = held.get("holder")?;
    let string = |key: &str| payload.get(key).and_then(Value::as_str).cloned();
    let why = match held.get("unidentifiedBecause").map(text).as_deref() {
        Some("no-start-recorded") => Some(UnidentifiedHolderReason::NoStartRecorded),
        Some("start-unreadable") => Some(UnidentifiedHolderReason::StartUnreadable),
        Some("started-at-another-time") => Some(UnidentifiedHolderReason::StartedAtAnotherTime),
        _ => None,
    };
    Some(RuntimeLockHolder {
        holder: LockPayload {
            pid: payload.get("pid").and_then(Value::as_number)?,
            started_at_iso: string("startedAtIso").unwrap_or_default(),
            channel: string("channel").unwrap_or_default(),
            host: string("host"),
            pid_namespace: None,
            process_started_at_ms: None,
            process_boot_start: None,
            token: None::<JsString>,
        },
        local: held.get("local").and_then(Value::as_bool)?,
        identified: held.get("identified").and_then(Value::as_bool)?,
        unidentified_because: why,
        lock_file: held.get("lockFile").map(text)?,
    })
}

pub fn pure(op: &str, input: &Value) -> Outcome {
    let field = |key: &str| input.get(key).map(text).unwrap_or_default();
    let number = |key: &str| input.get(key).map(to_number).unwrap_or(f64::NAN);
    let flag = |key: &str| input.get(key).and_then(Value::as_bool).unwrap_or(false);
    Outcome::Ok(match op {
        "daemonMode" => {
            let env = input.get("env").cloned().unwrap();
            should_enable_daemon_mode("cli", flag("flag"), &|name| env.get(name).map(text)).into()
        }
        "exitCode" => f64::from(shutdown_exit_code(&field("signal"), flag("ok"))).into(),
        "baseUrl" => dashboard_base_url(&field("host"), number("port"))
            .as_str()
            .into(),
        "infer" => infer_channel_from_runtime_command(&field("command"), &field("fallback"))
            .as_str()
            .into(),
        "webPorts" => restart_needs_web_ports(&field("spec")).into(),
        "describe" => {
            let holder = holder_from(input);
            describe_unsignalled_lock_holder(holder.as_ref(), Some(number("currentPid")))
                .map_or(Value::Null, |lines| {
                    Value::Array(lines.iter().map(|l| l.as_str().into()).collect())
                })
        }
        "matching" => {
            let runtimes = input
                .get("runtimes")
                .and_then(Value::as_array)
                .unwrap()
                .iter()
                .map(|r| RuntimeProcessInfo {
                    pid: r.get("pid").and_then(Value::as_number).unwrap(),
                    cwd: r
                        .get("cwd")
                        .and_then(Value::as_str)
                        .map(JsString::to_string_lossy),
                    command: r.get("command").map(text).unwrap(),
                })
                .collect();
            let inspection = LocalRuntimeInspection {
                install_root: field("installRoot"),
                runtimes,
                matching_runtime: None,
            };
            let holder = holder_from(input);
            let matching = get_matching_local_runtime_processes(
                &inspection,
                Some(number("currentPid")),
                holder.as_ref(),
            );
            Value::Array(
                matching
                    .iter()
                    .map(|r| {
                        object([
                            ("pid", r.pid.into()),
                            ("cwd", r.cwd.as_deref().map_or(Value::Null, Value::from)),
                            ("command", r.command.as_str().into()),
                        ])
                    })
                    .collect(),
            )
        }
        other => panic!("unknown op {other}"),
    })
}
