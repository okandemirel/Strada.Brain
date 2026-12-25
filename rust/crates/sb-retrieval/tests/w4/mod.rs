//! What the W4-RET4 replays and tests share.

#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_net::net::{Body, BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_rt::Task;
use sb_security::security::browser_security::FetchBody;

pub fn object<const N: usize>(properties: [(&str, Value); N]) -> Value {
    let mut out = Object::new();
    for (key, value) in properties {
        out.insert(key, value);
    }
    Value::Object(out)
}

pub fn text(value: &str) -> Value {
    Value::String(JsString::from(value))
}

/// The member as a string; `None` where it is not one.
pub fn str_of(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

pub fn js_of(value: &Value, key: &str) -> Option<JsString> {
    value.get(key).and_then(Value::as_str).cloned()
}

pub fn num_of(value: &Value, key: &str) -> Option<f64> {
    match value.get(key) {
        Some(Value::Number(n)) => Some(*n),
        _ => None,
    }
}

pub fn flag(value: &Value, key: &str) -> bool {
    matches!(value.get(key), Some(Value::Bool(true)))
}

pub fn items(value: Option<&Value>) -> Vec<Value> {
    value
        .and_then(Value::as_array)
        .map(|a| a.to_vec())
        .unwrap_or_default()
}

struct Bytes(RefCell<Option<Vec<u8>>>);

fn done<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

impl BodyStream for Bytes {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        done(Ok(self.0.borrow_mut().take()))
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        done(Ok(()))
    }
}

/// `fetch` that records each request and answers from a queue; an empty queue answers 204.
#[derive(Default)]
pub struct ScriptedFetch {
    pub answers: RefCell<VecDeque<Value>>,
    pub seen: RefCell<Vec<Value>>,
}

impl Fetch for ScriptedFetch {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let headers = init
            .headers
            .iter()
            .map(|(k, v)| Value::Array(vec![text(k), text(v)]))
            .collect();
        let body = match &init.body {
            Some(FetchBody::Text(body)) => text(body),
            Some(FetchBody::Bytes(body)) => text(&String::from_utf8_lossy(body)),
            None => Value::Null,
        };
        self.seen.borrow_mut().push(object([
            ("url", text(url)),
            ("method", text(init.method.as_deref().unwrap_or("GET"))),
            ("headers", Value::Array(headers)),
            ("body", body),
        ]));
        let answer = self.answers.borrow_mut().pop_front();
        let Some(answer) = answer else {
            return done(Ok(Response::new(204.0, Headers::new(), None)));
        };
        if let Some(message) = str_of(&answer, "throws") {
            return done(Err(Thrown::type_error(message)));
        }
        let status = num_of(&answer, "status").unwrap_or(200.0);
        let stream: Option<Rc<dyn BodyStream>> = (status != 204.0).then(|| {
            let bytes = str_of(&answer, "body").unwrap_or_default().into_bytes();
            Rc::new(Bytes(RefCell::new(
                (!bytes.is_empty()).then_some(bytes),
            ))) as Rc<dyn BodyStream>
        });
        let mut response = Response::new(status, Headers::new(), None);
        response.body = stream.map(Body::new);
        response.status_text = str_of(&answer, "statusText").unwrap_or_default();
        done(Ok(response))
    }
}
