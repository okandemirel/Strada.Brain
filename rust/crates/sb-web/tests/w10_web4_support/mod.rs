//! The port's side of `fixtures/sb-web/W10-WEB4/record.ts`, step for step.

#![allow(dead_code)] // Each test file uses a part of it.

pub mod client;
pub mod exporter;
pub mod log;
pub mod metrics_text;
pub mod websocket;

use serde_json::Value;

/// The recording's clock.
pub const CLOCK: f64 = 1_800_000_000_000.0;

pub fn fixture() -> Value {
    recording("cases.json")
}

pub fn recording(name: &str) -> Value {
    let root = env!("CARGO_MANIFEST_DIR");
    let text = sb_replay::read_to_string(format!("{root}/../../fixtures/sb-web/W10-WEB4/{name}"));
    serde_json::from_str(&text.unwrap()).unwrap()
}

/// The text of a JSON value as `sb_js` reads it.
pub fn js(value: &Value) -> sb_js::json::Value {
    sb_js::json::parse(&value.to_string()).unwrap()
}

/// What is thrown where nobody catches it, among the logger's lines.
fn hooks() -> sb_rt::Hooks {
    sb_rt::Hooks {
        rejection: Box::new(|_, thrown| {
            log::note(&serde_json::json!([
                "unhandledRejection",
                thrown.0.to_string()
            ]));
        }),
        ..Default::default()
    }
}

pub fn replay(name: &str) {
    let fixture = recording(name);
    let log = log::Log::new();
    let mut failures = Vec::new();
    // `SB_ONLY`: one run by its name.
    let only = std::env::var("SB_ONLY").ok();
    let wanted = |run: &Value| only.as_deref().is_none_or(|o| run["name"] == o);
    for run in fixture["webSocket"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| wanted(r))
    {
        let (run, log) = (run.clone(), log.clone());
        sb_rt::run_with(hooks(), async move { websocket::run(&run, &log).await })
            .unwrap()
            .into_iter()
            .for_each(|f| failures.push(f));
    }
    for run in fixture["exporters"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| wanted(r))
    {
        let (run, log) = (run.clone(), log.clone());
        sb_rt::run_with(hooks(), async move { exporter::run(&run, &log).await })
            .unwrap()
            .into_iter()
            .for_each(|f| failures.push(f));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Where two results differ, the short way.
pub fn differs(at: &str, expected: &Value, actual: &Value) -> Option<String> {
    if expected == actual {
        return None;
    }
    let (e, a) = (expected.to_string(), actual.to_string());
    let same = e.bytes().zip(a.bytes()).take_while(|(x, y)| x == y).count();
    let part = |s: &str| {
        let from = same.saturating_sub(80);
        String::from_utf8_lossy(&s.as_bytes()[from..s.len().min(same + 160)]).into_owned()
    };
    Some(format!(
        "{at}:\n  original: {}\n  port:     {}",
        part(&e),
        part(&a)
    ))
}
