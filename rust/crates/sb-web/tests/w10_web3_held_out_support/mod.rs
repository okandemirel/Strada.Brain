//! Stand-ins that answer from a recorded table, `service.method` to `{returns}` or `{throws}`,
//! and note each call as the recorder does.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

pub mod daemon;
pub mod dashboard;
pub mod replay;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_daemon::daemon::resilience::circuit_breaker::CircuitBreaker;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};

pub fn get<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    value.as_object().and_then(|o| o.get(name))
}

/// A member's text, absent when it is not a string.
pub fn text(value: &Value, name: &str) -> Option<String> {
    let member = get(value, name).and_then(Value::as_str);
    member.map(JsString::to_string_lossy)
}

pub fn number(value: &Value, name: &str) -> Option<f64> {
    get(value, name).and_then(Value::as_number)
}

pub fn list<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    get(value, name)
        .and_then(Value::as_array)
        .unwrap_or_default()
}

pub fn flag(value: &Value, name: &str) -> bool {
    get(value, name) == Some(&Value::Bool(true))
}

fn js(value: &Value, name: &str) -> Option<JsString> {
    get(value, name).and_then(Value::as_str).cloned()
}

fn texts(value: &Value, name: &str) -> Vec<String> {
    let items = list(value, name).iter();
    items
        .map(|v| v.as_str().unwrap().to_string_lossy())
        .collect()
}

fn future<T: 'static>(value: T) -> LocalFuture<'static, T> {
    Box::pin(std::future::ready(value))
}

#[derive(Default)]
pub struct Table {
    pub answers: RefCell<HashMap<String, Value>>,
    pub calls: RefCell<Vec<String>>,
    pub breakers: HashMap<String, Rc<CircuitBreaker>>,
    /// What the channel is called.
    pub channel: String,
}

impl Table {
    pub fn update(&self, changes: Option<&Value>) {
        let changes = changes.and_then(Value::as_object);
        for (key, how) in changes.into_iter().flat_map(Object::iter) {
            let key = key.to_string_lossy();
            let mut answers = self.answers.borrow_mut();
            if matches!(how, Value::Null) {
                answers.remove(&key);
            } else {
                answers.insert(key, how.clone());
            }
        }
    }

    /// Notes a call; trailing arguments that are absent are left out.
    pub fn note(&self, name: &str, mut args: Vec<Value>) {
        while matches!(args.last(), Some(Value::Null)) {
            args.pop();
        }
        let args = json::stringify(&Value::Array(args)).unwrap();
        self.calls.borrow_mut().push(format!("{name} {args}"));
    }

    fn has(&self, name: &str) -> bool {
        self.answers.borrow().contains_key(name)
    }

    /// The call's answer; `Undefined` when the method returns nothing.
    fn ask(&self, name: &str, args: Vec<Value>) -> Result<Value, AppError> {
        self.note(name, args);
        let answers = self.answers.borrow();
        let how = answers.get(name);
        let how = how.unwrap_or_else(|| panic!("{name} is called and does not exist"));
        match text(how, "throws") {
            Some(message) => Err(AppError::new(message)),
            None => Ok(get(how, "returns").cloned().unwrap_or(Value::Undefined)),
        }
    }

    /// `ask` for a method the object may not have.
    fn ask_if(&self, name: &str, args: Vec<Value>) -> Option<Result<Value, AppError>> {
        self.has(name).then(|| self.ask(name, args))
    }

    fn later<T: 'static>(
        &self,
        name: &str,
        args: Vec<Value>,
        read: impl Fn(&Value) -> T,
    ) -> LocalFuture<'static, Result<T, AppError>> {
        let hangs = self
            .answers
            .borrow()
            .get(name)
            .is_some_and(|how| flag(how, "hangs"));
        let answer = self.ask(name, args);
        if hangs {
            return Box::pin(std::future::pending());
        }
        future(answer.map(|v| read(&v)))
    }
}

fn items(value: Value) -> Vec<Value> {
    value.as_array().map(<[Value]>::to_vec).unwrap_or_default()
}

fn some(value: Value) -> Option<Value> {
    (!matches!(value, Value::Null | Value::Undefined)).then_some(value)
}

fn or_null<V: Into<Value>>(value: Option<V>) -> Value {
    value.map_or(Value::Null, Into::into)
}

/// The budget's rows in memory; its writes and history reads are noted.
pub struct Ledger {
    pub table: Rc<Table>,
    pub rows: RefCell<Object>,
}
