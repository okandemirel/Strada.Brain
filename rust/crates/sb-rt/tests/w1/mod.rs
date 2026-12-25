//! What the replay and the ported tests share.

#![allow(clippy::unwrap_used, dead_code)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::json::Value;

pub type Trace = Rc<RefCell<Vec<String>>>;

pub fn say(out: &Trace, line: impl Into<String>) {
    out.borrow_mut().push(line.into());
}

pub fn text(value: &Value) -> String {
    value.as_str().map(sb_replay_written).unwrap_or_default()
}

fn sb_replay_written(s: &sb_js::JsString) -> String {
    s.to_string_lossy()
}

static ABSENT: Value = Value::Undefined;

pub fn get<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&ABSENT)
}

pub fn arg(step: &Value, at: usize) -> &Value {
    step.as_array().and_then(|a| a.get(at)).unwrap_or(&ABSENT)
}

pub fn items(value: &Value) -> &[Value] {
    value.as_array().unwrap_or_default()
}

/// A number, or how a case writes what JSON cannot hold.
pub fn number(value: &Value) -> f64 {
    match value.as_str().map(sb_replay_written).as_deref() {
        Some("inf") => f64::INFINITY,
        Some(_) => f64::NAN,
        None => value.as_number().unwrap_or(f64::NAN),
    }
}

pub fn whole(value: &Value) -> u32 {
    value.as_number().unwrap_or(0.0) as u32
}

pub async fn tick(n: u32) {
    for _ in 0..n {
        sb_rt::yield_now().await;
    }
}

pub async fn immediates(n: u32) {
    for _ in 0..n {
        sb_rt::set_immediate().await;
    }
}

pub async fn drain() {
    sb_rt::sleep(60.0).await;
    immediates(40).await;
}

/// A chain that says each tick it takes.
pub fn counter(out: Trace, n: u32) {
    sb_rt::start(async move {
        for i in 0..n {
            sb_rt::yield_now().await;
            say(&out, format!("tick {i}"));
        }
    });
}

pub fn busy(ms: f64) {
    let from = std::time::Instant::now();
    while from.elapsed().as_secs_f64() * 1000.0 < ms {}
}
