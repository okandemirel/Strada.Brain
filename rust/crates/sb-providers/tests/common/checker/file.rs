//! The health registry over a file nobody wrote by the book.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{self, Value};
use sb_providers::agents::providers::provider_health::*;
use sb_rt::{date_now, sleep};

use super::values::*;

/// "@+n" is the time n after the start.
fn dated(stored: &str, begun: f64) -> String {
    let mut parts = stored.split("@+");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let digits = part.chars().take_while(char::is_ascii_digit).count();
        let (after, rest) = part.split_at(digits);
        out.push_str(&(begun + after.parse::<f64>().unwrap()).to_string());
        out.push_str(rest);
    }
    out
}

pub async fn file(input: &Value) -> Value {
    let begun = date_now();
    let dir = sb_replay::TempDir::new().unwrap();
    let path = dir.join("health.json");
    std::fs::write(&path, dated(&text(input, "stored"), begun)).unwrap();
    let held = pairs(input, "env").into_iter();
    let env = held.map(|(k, v)| (k, string(&v).unwrap())).collect();
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), env);
    health.load(&path);
    let throws: Rc<RefCell<Option<AppError>>> = Rc::default();
    let thrown = throws.clone();
    let _stop = health.on_credential_bench(Rc::new(move |_: &CredentialBenchEvent| {
        thrown.borrow().clone().map_or(Ok(()), Err)
    }));
    let names = |names: Vec<String>| Value::Array(names.iter().map(s).collect());
    let threw = |message: String| obj([("threw", s(message))]);
    let mut answers = Vec::new();
    for step in list(input, "steps") {
        let (seat, error) = (text(step, "seat"), text(step, "error"));
        let mut answer = Value::Null;
        match text(step, "op").as_str() {
            "failure" => health.record_failure(&seat, &error),
            "quota" => health.record_quota_exhausted(&seat, &error),
            "overloaded" => health.record_overloaded(&seat, &error),
            "credential" => {
                let given = step.get("throws").filter(|t| t.as_object().is_some());
                *throws.borrow_mut() = given.map(|t| AppError {
                    name: text(t, "name"),
                    ..AppError::new(text(t, "message"))
                });
                health
                    .record_credential_rejected(&seat, &error, None)
                    .unwrap();
            }
            "identities" => {
                answer = names(health.reconcile_seat_identities(&[(seat, text(step, "identity"))]));
            }
            "wait" => {
                let now = date_now();
                let wait = |names| or_null(health.suggest_recovery_wait_ms(now, names));
                answer = Value::Array(vec![wait(None), wait(Some(&[seat]))]);
            }
            "unavailable" => {
                answer = health
                    .unavailable_providers()
                    .map_or_else(|e| threw(e.message), names);
            }
            "available" => {
                let all = health.are_all_unavailable();
                answer = Value::Array(vec![health.is_available(&seat).into(), all.into()]);
            }
            "recovering" => answer = health.is_recovering(&seat).into(),
            "success" => health.record_success(&seat, SuccessKind::Real),
            "probe" => health.record_success(&seat, SuccessKind::Probe),
            _ => sleep(num(step, "ms").unwrap()).await,
        }
        answers.push(answer);
    }
    let on_disk = std::fs::read_to_string(&path).unwrap();
    let written = on_disk
        .starts_with("{\n")
        .then(|| json::parse(&on_disk).unwrap());
    let left = std::fs::exists(format!("{path}.{}.tmp", std::process::id())).unwrap();
    let mut lines = log_lines();
    if let Value::Array(lines) = &mut lines {
        for line in lines {
            if let Value::Object(line) = line
                && let Some(Value::Object(meta)) = line.get("meta")
                && meta.get("path").is_some()
            {
                let mut meta = meta.clone();
                meta.insert("path", "<file>");
                line.insert("meta", meta);
            }
        }
    }
    obj([
        ("answers", Value::Array(answers)),
        ("health", entries(&health)),
        (
            "failures",
            (ProviderHealthRegistry::failures_since(0.0) as f64).into(),
        ),
        ("written", or_null(written)),
        ("left", left.into()),
        ("logs", lines),
    ])
}
