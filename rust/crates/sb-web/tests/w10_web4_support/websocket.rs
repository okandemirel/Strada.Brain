//! `webSocketRun` of the recorder.

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_js::JsString;
use sb_js::json::{self, Object};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_web::dashboard::plugins_stats::{GetPluginsStats, PluginsStats};
use sb_web::dashboard::websocket_server::{
    CommandHandler, WebSocketDashboardServer, WebSocketDashboardServerOptions,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::client::{Client, exchange, frame, frames, talk, text_of, unhex, until};
use super::log::Log;
use super::{CLOCK, differs, js};

/// A handler of one of the recorder's kinds. Its calls are logged with the logger's lines.
fn handler(kind: &str) -> CommandHandler {
    let kind = kind.to_owned();
    Rc::new(move |command: &str, data: Option<sb_js::json::Value>| {
        let shown: Value = match &data {
            Some(data) => serde_json::from_str(&json::stringify(data).unwrap()).unwrap(),
            None => json!("undefined"),
        };
        let mut meta = sb_log::Meta::new();
        meta.insert(
            "call",
            json!(["handler", command, shown]).to_string().as_str(),
        );
        let _ = sb_log::get_logger_safe().info("handler", Some(meta));
        let result = match kind.as_str() {
            "echo" => Ok(data),
            "async" => {
                let mut out = Object::new();
                out.insert("result", "success");
                out.insert("of", data.unwrap_or(sb_js::json::Value::Null));
                Ok(Some(sb_js::json::Value::Object(out)))
            }
            "undefined" => Ok(None),
            "throw" => return Err("boom \u{1F600}".to_owned()),
            "reject" => Err(String::new()),
            _ => return Err("a bare string".to_owned()),
        };
        let task = sb_rt::Task::pending();
        task.settle(result);
        Ok(task)
    })
}

fn number(value: &Value) -> f64 {
    match value.as_str() {
        Some("Infinity") => f64::INFINITY,
        Some("-Infinity") => f64::NEG_INFINITY,
        Some("NaN") => f64::NAN,
        _ => value.as_f64().unwrap(),
    }
}

/// `metrics[name](...args)`.
pub fn collect(metrics: &MetricsCollector, call: &[Value]) {
    let args = &call[1..];
    match call[0].as_str().unwrap() {
        "recordMessage" => metrics.record_message(),
        "recordTokenUsage" => metrics.record_token_usage(
            number(&args[0]),
            number(&args[1]),
            args[2].as_str().unwrap(),
        ),
        "recordToolCall" => {
            let error = args.get(3).and_then(Value::as_str).map(JsString::from);
            metrics
                .record_tool_call(
                    args[0].as_str().unwrap(),
                    number(&args[1]),
                    args[2].as_bool().unwrap(),
                    error.as_ref(),
                )
                .unwrap();
        }
        "setActiveSessions" => metrics.set_active_sessions(number(&args[0])),
        other => panic!("{other}"),
    }
}

pub fn plugins(value: &Value) -> Option<PluginsStats> {
    Some(PluginsStats {
        loaded: value.get("loaded")?.as_f64().unwrap(),
        // The exporter reads the count alone.
        directories: value["directories"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|d| d.as_str().unwrap().to_owned())
            .collect(),
    })
}

fn object(value: &Value) -> Object {
    match js(value) {
        sb_js::json::Value::Object(ref object) => object.clone(),
        _ => panic!("{value}"),
    }
}

fn strings(value: &Value) -> Vec<String> {
    let list = value.as_array().unwrap();
    list.iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect()
}

pub async fn run(run: &Value, log: &Log) -> Vec<String> {
    let name = run["name"].as_str().unwrap();
    log.take();
    WebSocketDashboardServer::test_pin_clock(CLOCK);
    let clock = Rc::new(std::cell::Cell::new(CLOCK));
    let seen = clock.clone();
    sb_security::security::entropy::hooks::set_clock(Some(Box::new(move || seen.get())));
    WebSocketDashboardServer::test_manual_intervals();

    let memory = Rc::new(RefCell::new(run.get("memory").map(js)));
    let plugin_stats = Rc::new(RefCell::new(run.get("plugins").and_then(plugins)));
    let get_plugins_stats = run.get("plugins").map(|_| {
        let stats = plugin_stats.clone();
        Rc::new(move || stats.borrow().clone()) as GetPluginsStats
    });
    let options = &run["options"];
    let metrics = Rc::new(MetricsCollector::new());
    let shown = memory.clone();
    let server = WebSocketDashboardServer::new(
        WebSocketDashboardServerOptions {
            port: 0.0,
            bind_host: Some("127.0.0.1".into()),
            auth_token: options["authToken"].as_str().map(str::to_owned),
            metrics: metrics.clone(),
            get_memory_stats: Rc::new(move || Ok(shown.borrow().clone())),
            get_plugins_stats,
            allowed_origins: options.get("allowedOrigins").map(strings),
            allowed_hosts: Some(options.get("allowedHosts").map(strings).unwrap_or_default()),
            max_auth_attempts: options["maxAuthAttempts"].as_f64(),
            auth_lockout_ms: options["authLockoutMs"].as_f64(),
        },
        &Default::default(),
    )
    .unwrap();
    for command in run["commands"].as_array().into_iter().flatten() {
        server.register_command_handler(
            command[0].as_str().unwrap(),
            handler(command[1].as_str().unwrap()),
        );
    }
    server.start().await.unwrap();
    let mut port = server.test_port();
    let fill = |text: &str, port: u16| {
        text.replace("{port}", &port.to_string())
            .replace("{port+1}", &(u32::from(port) + 1).to_string())
    };

    let mut failures = Vec::new();
    let results = run["results"].as_array().unwrap();
    let mut check = |index: usize, actual: Value| {
        let at = format!(
            "{name}, result {index}: {}",
            run["steps"][index.saturating_sub(1)]
        );
        if let Some(diff) = differs(&at, &masked(&results[index]), &masked(&actual)) {
            failures.push(diff);
        }
    };
    check(0, json!({ "logs": log.take() }));

    let mut clients: LinkedHashMap<String, Client> = LinkedHashMap::new();
    let mut marks: std::collections::HashMap<String, usize> = Default::default();
    for (index, step) in run["steps"].as_array().unwrap().iter().enumerate() {
        let mut result = Map::new();
        let text = |key: &str| step[key].as_str().unwrap();
        if step.get("connect").is_some() {
            let client = Client::connect(port);
            client.state.borrow_mut().mute = step["mute"] == true;
            clients.insert(text("connect").to_owned(), client.clone());
            let host = step["host"].as_str().unwrap_or("127.0.0.1:{port}");
            let mut headers = vec![
                ("Host".to_owned(), host.to_owned()),
                ("Upgrade".into(), "websocket".into()),
                ("Connection".into(), "Upgrade".into()),
                (
                    "Sec-WebSocket-Key".into(),
                    "dGhlIHNhbXBsZSBub25jZQ==".into(),
                ),
                ("Sec-WebSocket-Version".into(), "13".into()),
            ];
            for header in step["headers"].as_array().into_iter().flatten() {
                let header = strings(header);
                headers.push((header[0].clone(), header[1].clone()));
            }
            let omit = step.get("omit").map(strings).unwrap_or_default();
            // An omitted name takes every header of it, the ones the step adds too.
            headers.retain(|(name, _)| !omit.contains(name));
            let method = step["method"].as_str().unwrap_or("GET");
            let path = step["path"].as_str().unwrap_or("/ws");
            let lines: String = headers
                .iter()
                .map(|(k, v)| format!("{k}: {}\r\n", fill(v, port)))
                .collect();
            let mut bytes = format!("{method} {path} HTTP/1.1\r\n{lines}\r\n").into_bytes();
            bytes.extend(frames(&step["early"]));
            client.write(&bytes).await;
            let expect = step["expect"].as_u64().unwrap_or(2) as usize;
            until("the handshake", || {
                let s = client.state.borrow();
                s.ended || s.got.len() >= if s.upgraded { expect } else { 1 }
            })
            .await;
            if !client.state.borrow().upgraded {
                until("the refusal", || client.state.borrow().ended).await;
            }
        } else if ["send", "hex", "raw"]
            .iter()
            .any(|k| step.get(*k).is_some())
        {
            let client = clients[text("c")].clone();
            let from = client.state.borrow().got.len();
            let bytes = if let Some(send) = step.get("send") {
                frame(0x81, text_of(send).as_bytes())
            } else if let Some(hex) = step["hex"].as_str() {
                let first = step["first"].as_u64().unwrap_or(0x82) as u8;
                frame(first, &unhex(hex))
            } else {
                unhex(text("raw"))
            };
            client.write(&bytes).await;
            let expect = step["expect"].as_u64().unwrap_or(1) as usize;
            until(&format!("{expect} frames for {step}"), || {
                client.state.borrow().got.len() >= from + expect
            })
            .await;
            barrier(&client).await;
        } else if let Some(list) = step.get("frames") {
            let client = clients[text("c")].clone();
            let expect =
                client.state.borrow().got.len() + step["expect"].as_u64().unwrap() as usize;
            client.write(&frames(list)).await;
            until(&format!("the frames of step {index}"), || {
                client.state.borrow().got.len() >= expect
            })
            .await;
            sb_rt::sleep(step["wait"].as_f64().unwrap_or(0.0)).await;
            barrier(&client).await;
        } else if let Some(parts) = step.get("talk") {
            result.insert("talk".into(), talk(port, parts).await);
        } else if step.get("stopping").is_some() {
            let stopped = server.clone();
            let stopping = sb_rt::start(async move { stopped.stop().await });
            sb_rt::sleep(400.0).await;
            result.insert("settled".into(), json!(stopping.is_settled()));
            for client in clients.values() {
                client.destroy();
            }
            stopping.await;
        } else if step.get("restart").is_some() {
            server.stop().await;
            until("every client to end", || {
                clients.values().all(|c| c.state.borrow().ended)
            })
            .await;
            server.start().await.unwrap();
            port = server.test_port();
        } else if step.get("http").is_some() {
            let response = exchange(port, text("http")).await;
            let body = &response[response.find("\r\n\r\n").map_or(0, |i| i + 4)..];
            if body.contains("<!DOCTYPE html>") {
                let sha: String = Sha256::digest(body.as_bytes())
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                let lines: Vec<&str> = body
                    .split('\n')
                    .filter(|line| line.starts_with("const BOOTSTRAP_"))
                    .collect();
                result.insert("sha".into(), json!(sha));
                result.insert("bootstrap".into(), json!(lines));
            } else {
                result.insert("response".into(), json!(response));
            }
        } else if step.get("push").is_some() || step.get("beat").is_some() {
            if step.get("push").is_some() {
                server.test_push_metrics();
            } else {
                server.test_heartbeat();
            }
            for client in clients.values() {
                barrier(client).await;
            }
            if step.get("beat").is_some() {
                // As the recorder: a closed client that answers is seen to its end in this step.
                until("the closed clients to end", || {
                    clients.values().all(|c| {
                        let mute = c.state.borrow().mute;
                        mute || c.state.borrow().ended || !c.has_close()
                    })
                })
                .await;
            }
        } else if let Some(ms) = step["advance"].as_f64() {
            clock.set(clock.get() + ms);
            WebSocketDashboardServer::test_pin_clock(clock.get());
        } else if let Some(message) = step.get("broadcast") {
            if step["authenticated"] == true {
                server.broadcast_authenticated(object(message));
            } else {
                server.broadcast(object(message));
            }
            for client in clients.values() {
                barrier(client).await;
            }
        } else if let Some(register) = step.get("register") {
            let register = strings(register);
            server.register_command_handler(&register[0], handler(&register[1]));
        } else if step.get("unregister").is_some() {
            server.unregister_command_handler(text("unregister"));
        } else if let Some(budget) = step.get("budget") {
            let budget = (budget != "undefined").then(|| js(budget));
            server.set_get_budget_snapshot(Rc::new(move || budget.clone()));
        } else if let Some(call) = step["call"].as_array() {
            collect(&metrics, call);
        } else if let Some(stats) = step.get("memory") {
            *memory.borrow_mut() = Some(js(stats));
        } else if let Some(stats) = step.get("plugins") {
            *plugin_stats.borrow_mut() = plugins(stats);
        } else if step.get("close").is_some() {
            let client = clients[text("close")].clone();
            client.write(&frame(0x88, &[0x03, 0xe8])).await;
            until("the close", || client.state.borrow().ended).await;
        } else if step.get("drop").is_some() {
            clients[text("drop")].destroy();
        } else if step.get("stop").is_some() {
            server.stop().await;
            until("every client to end", || {
                clients.values().all(|c| c.state.borrow().ended)
            })
            .await;
        }
        if ["drop", "close", "settle"]
            .iter()
            .any(|k| step.get(*k).is_some())
            && let Some(left) = step["left"].as_u64()
        {
            until("the server to see it", || {
                server.get_client_count() as u64 == left
            })
            .await;
        }
        sb_rt::sleep(if step.get("drop").is_some() {
            30.0
        } else {
            0.0
        })
        .await;
        // The server sees a socket end a round trip after the client does: wait for what that
        // logs, then compare whatever is there.
        let mut logs = log.take();
        let wanted = results[index + 1]["logs"].as_array().map_or(0, Vec::len);
        let started = std::time::Instant::now();
        while logs.len() < wanted && started.elapsed() < std::time::Duration::from_secs(60) {
            sb_rt::sleep(1.0).await;
            logs.extend(log.take());
        }
        let mut fresh = Map::new();
        for (name, client) in &clients {
            let got = &client.state.borrow().got;
            let from = marks.get(name).copied().unwrap_or(0);
            if got.len() > from {
                fresh.insert(name.clone(), json!(got[from..]));
            }
            marks.insert(name.clone(), got.len());
        }
        result.insert("got".into(), Value::Object(fresh));
        result.insert(
            "counts".into(),
            json!([
                server.get_client_count(),
                server.get_authenticated_client_count()
            ]),
        );
        result.insert("logs".into(), json!(logs));
        check(index + 1, Value::Object(result));
    }
    server.stop().await;
    for client in clients.values() {
        client.destroy();
    }
    sb_rt::sleep(20.0).await;
    sb_security::security::entropy::hooks::set_clock(None);
    failures
}

/// The times inside a frame's payload, which are the collector's own and not the script's.
fn without_dates(text: &str) -> String {
    let key = "\"timestamp\":";
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(key) {
        out.push_str(&rest[..at + key.len()]);
        rest = &rest[at + key.len()..];
        if rest.starts_with("\"T\"") {
            continue;
        }
        // An ISO date and a number keep their kinds.
        let (end, mask) = match rest.strip_prefix('"') {
            Some(quoted) => (quoted.find('"').map_or(rest.len(), |i| i + 2), "\"D\""),
            None => (rest.bytes().take_while(u8::is_ascii_digit).count(), "0"),
        };
        out.push_str(if end == 0 { "" } else { mask });
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// The result with its client ids and dates masked, on either side.
fn masked(result: &Value) -> Value {
    let mut result = result.clone();
    for frames in result["got"]
        .as_object_mut()
        .into_iter()
        .flat_map(Map::values_mut)
    {
        for frame in frames.as_array_mut().into_iter().flatten() {
            *frame = json!(without_dates(frame.as_str().unwrap()));
        }
    }
    for entry in result["logs"].as_array_mut().into_iter().flatten() {
        if let Some(id) = entry.get_mut(2).and_then(|meta| meta.get_mut("clientId")) {
            *id = json!("ID");
        }
    }
    result
}

async fn barrier(client: &Client) {
    let before = {
        let state = client.state.borrow();
        if state.ended || !state.upgraded {
            return;
        }
        state.pongs
    };
    client.write(&frame(0x89, &[])).await;
    until("a pong", || {
        let state = client.state.borrow();
        state.pongs > before || state.ended || client.has_close()
    })
    .await;
}
