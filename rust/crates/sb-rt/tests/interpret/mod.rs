//! The Rust half of the step interpreters in `record.ts`, step for step.

mod cancel;
mod events;
mod program;

pub use cancel::{cancel, reason};
pub use events::{bus, emitter, window};
pub use program::{Clock, program};

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::json::Value;

pub type Trace = Rc<RefCell<Vec<String>>>;

pub fn say(trace: &Trace, line: impl Into<String>) {
    trace.borrow_mut().push(line.into());
}

pub fn text(value: &Value) -> String {
    value
        .as_str()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

pub fn items(value: &Value) -> &[Value] {
    value.as_array().unwrap_or_default()
}

/// The argument of a step; `Null` where the step has none.
pub fn arg(step: &Value, at: usize) -> &Value {
    const NONE: &Value = &Value::Null;
    items(step).get(at).unwrap_or(NONE)
}

pub fn number(value: &Value) -> f64 {
    value.as_number().unwrap_or_default()
}

/// What `String(number)` gives for the small integers the programs use.
pub fn whole(value: &Value) -> String {
    sb_js::number::number_to_string(number(value))
}

/// Lets everything a program started run out, timers included.
pub async fn drain() {
    sb_rt::sleep(40.0).await;
    for _ in 0..20 {
        sb_rt::set_immediate().await;
    }
}
