//! `_zod.run`: reading a value through a schema, then holding it to the schema's checks.

use crate::JsString;
use crate::json::{Object, Value};

use crate::number::number_to_string;

use super::checks::{apply, coerce, length_of};
use super::issue::{Issues, PathSegment, Raw, Refinement};
use super::schema::{Absent, Catchall, Check, Checked, Node, Schema};

/// A value on its way through a schema, and what has been found wrong with it.
#[derive(Default)]
pub(super) struct Payload {
    pub(super) value: Value,
    pub(super) issues: Vec<Raw>,
    aborted: bool,
}

impl Payload {
    fn new(value: Value) -> Self {
        Payload {
            value,
            ..Payload::default()
        }
    }

    fn aborted_from(&self, start: usize) -> bool {
        self.aborted
            || self
                .issues
                .iter()
                .skip(start)
                .any(|i| i.resume != Some(true))
    }

    fn explicitly_aborted(&self) -> bool {
        self.aborted || self.issues.iter().any(|i| i.resume == Some(false))
    }
}

fn text(value: &str) -> Value {
    Value::from(value)
}

impl Schema {
    /// `schema.safeParse(value)`: the value it gives, or the error's issues.
    pub fn safe_parse(&self, value: Value) -> Result<Value, Issues> {
        let mut payload = Payload::new(value);
        self.run(&mut payload);
        if payload.issues.is_empty() {
            Ok(payload.value)
        } else {
            Err(Issues(
                payload.issues.into_iter().map(Raw::finish).collect(),
            ))
        }
    }

    fn run(&self, payload: &mut Payload) {
        self.read(payload);
        if self.checks.is_empty() {
            return;
        }
        let mut aborted = payload.aborted_from(0);
        for checked in &self.checks {
            // A length check looks at anything with a length, even after another issue.
            let measures = matches!(
                checked.check,
                Check::MinLength(_) | Check::MaxLength(_) | Check::ExactLength(_)
            );
            if measures {
                if payload.explicitly_aborted() || length_of(&payload.value).is_none() {
                    continue;
                }
            } else if aborted {
                continue;
            }
            let found = payload.issues.len();
            apply(checked, payload);
            if payload.issues.len() > found && !aborted {
                aborted = payload.aborted_from(found);
            }
        }
    }

    /// `capSize`: the length check that stops an array of `length` items before they are read.
    /// Only the checks of length that come first count, since another may change the value.
    fn over_the_cap(&self, length: usize) -> Option<&Checked> {
        let length = length as f64;
        self.checks
            .iter()
            .map_while(|checked| match checked.check {
                Check::MaxLength(cap) | Check::ExactLength(cap) => Some(Some((cap, checked))),
                Check::MinLength(_) => Some(None),
                _ => None,
            })
            .flatten()
            .find(|&(cap, _)| cap >= 0.0 && length > cap)
            .map(|(_, checked)| checked)
    }

    fn read(&self, payload: &mut Payload) {
        let wrong = |payload: &mut Payload, expected: &str| {
            let fields = [("expected", text(expected)), ("code", text("invalid_type"))];
            let issue = Raw::new(fields, &payload.value);
            payload.issues.push(issue);
        };
        match &self.node {
            Node::String => {
                if !matches!(payload.value, Value::String(_)) {
                    wrong(payload, "string");
                }
            }
            Node::Number { coerce: coerced } => {
                if *coerced && let Some(n) = coerce(&payload.value) {
                    payload.value = Value::Number(n);
                }
                match payload.value {
                    Value::Number(n) if n.is_finite() => {}
                    Value::Number(n) => {
                        let received = if n.is_nan() {
                            "NaN".to_owned()
                        } else {
                            number_to_string(n)
                        };
                        let fields = [
                            ("expected", text("number")),
                            ("code", text("invalid_type")),
                            ("received", Value::from(received)),
                        ];
                        let issue = Raw::new(fields, &payload.value);
                        payload.issues.push(issue);
                    }
                    _ => wrong(payload, "number"),
                }
            }
            Node::Boolean => {
                if !matches!(payload.value, Value::Bool(_)) {
                    wrong(payload, "boolean");
                }
            }
            Node::Unknown => {}
            Node::OneOf(values) => {
                if !values.contains(&payload.value) {
                    let fields = [
                        ("code", text("invalid_value")),
                        ("values", Value::Array(values.clone())),
                    ];
                    let issue = Raw::new(fields, &payload.value);
                    payload.issues.push(issue);
                }
            }
            Node::Object { shape, catchall } => {
                let held = std::mem::take(&mut payload.value);
                match &held {
                    Value::Object(input) => read_object(payload, input, shape, *catchall),
                    _ => {
                        payload.value = held;
                        wrong(payload, "object");
                    }
                }
            }
            Node::Array(element) => {
                let held = std::mem::take(&mut payload.value);
                if let Value::Array(items) = &held {
                    let over = self.over_the_cap(items.len());
                    if let Some(checked) = over {
                        // The elements of a list that is too long are not read.
                        payload.value = held;
                        let found = payload.issues.len();
                        apply(checked, payload);
                        if let Some(issue) = payload.issues.get_mut(found) {
                            issue.resume = Some(false);
                        }
                        return;
                    }
                    let mut out = Vec::with_capacity(items.len());
                    for (i, item) in items.iter().enumerate() {
                        let mut read = Payload::new(item.clone());
                        element.run(&mut read);
                        prefix(payload, read.issues, &PathSegment::Index(i));
                        out.push(read.value);
                    }
                    payload.value = Value::Array(out);
                } else {
                    payload.value = held;
                    wrong(payload, "array");
                }
            }
            Node::Record(key, value) => {
                let held = std::mem::take(&mut payload.value);
                match &held {
                    Value::Object(input) => read_record(payload, input, key, value),
                    _ => {
                        payload.value = held;
                        wrong(payload, "record");
                    }
                }
            }
            Node::Union(options) => read_union(payload, options),
            Node::Discriminated { key, options } => read_discriminated(payload, key, options),
            Node::Optional(inner) => {
                if payload.value != Value::Undefined {
                    inner.run(payload);
                } else if inner.absent_in() == Some(Absent::Defaulted) {
                    let mut read = Payload::new(Value::Undefined);
                    inner.run(&mut read);
                    payload.value = if read.issues.is_empty() {
                        read.value
                    } else {
                        Value::Undefined
                    };
                }
            }
            Node::Nullable(inner) => {
                if payload.value != Value::Null {
                    inner.run(payload);
                }
            }
            Node::Default(inner, default) => {
                if payload.value == Value::Undefined {
                    payload.value = default.clone();
                } else {
                    inner.run(payload);
                    if payload.value == Value::Undefined {
                        payload.value = default.clone();
                    }
                }
            }
            Node::Prefault(inner, default) => {
                if payload.value == Value::Undefined {
                    payload.value = default.clone();
                }
                inner.run(payload);
            }
            Node::Pipe(first, next) => {
                first.run(payload);
                // Any issue but an unknown key stops the pipe.
                if payload
                    .issues
                    .iter()
                    .any(|i| i.code() != "unrecognized_keys")
                {
                    payload.aborted = true;
                } else {
                    payload.aborted = false;
                    next.run(payload);
                }
            }
            Node::Transform(change) => {
                let mut context = Refinement {
                    added: Vec::new(),
                    input: payload.value.clone(),
                };
                payload.value = change(std::mem::take(&mut payload.value), &mut context);
                payload.issues.append(&mut context.added);
            }
        }
    }
}

fn prefix(into: &mut Payload, issues: Vec<Raw>, segment: &PathSegment) {
    into.issues.extend(issues.into_iter().map(|mut issue| {
        issue.prefix(segment);
        issue
    }));
}

/// `handlePropertyResult`.
fn property(
    payload: &mut Payload,
    out: &mut Object,
    key: &JsString,
    schema: &Schema,
    present: Option<&Value>,
) {
    let absent_in = schema.absent_in();
    let may_be_absent = schema.may_be_absent();
    let mut read = Payload::new(present.cloned().unwrap_or(Value::Undefined));
    schema.run(&mut read);
    if present.is_none() && may_be_absent && absent_in == Some(Absent::Optional) {
        return;
    }
    let segment = PathSegment::Key(key.clone());
    let failed = !read.issues.is_empty();
    if failed {
        if absent_in.is_some() && may_be_absent && present.is_none() {
            return;
        }
        prefix(payload, read.issues, &segment);
    }
    if present.is_none() && absent_in.is_none() {
        if !failed {
            let fields = [
                ("code", text("invalid_type")),
                ("expected", text("nonoptional")),
                ("path", Value::Array(vec![Value::from(&segment)])),
            ];
            payload.issues.push(Raw::new(fields, &Value::Undefined));
        }
        return;
    }
    if read.value != Value::Undefined
        || present.is_some()
        || (absent_in == Some(Absent::Defaulted) && !may_be_absent)
    {
        out.insert(key.clone(), read.value);
    }
}

fn read_object(
    payload: &mut Payload,
    input: &Object,
    shape: &[(String, Schema)],
    catchall: Catchall,
) {
    let mut out = Object::new();
    for (key, schema) in shape {
        let key = JsString::from(key.as_str());
        property(payload, &mut out, &key, schema, input.get(key.clone()));
    }
    if catchall != Catchall::Strip {
        let unknown = super::schema::unknown();
        let mut unrecognized = Vec::new();
        for (key, value) in input.iter() {
            if shape.iter().any(|(k, _)| *key == *k.as_str()) {
                continue;
            }
            if catchall == Catchall::Strict {
                unrecognized.push(Value::String(key.clone()));
            } else if *key != *"__proto__" {
                property(payload, &mut out, key, &unknown, Some(value));
            }
        }
        if !unrecognized.is_empty() {
            let fields = [
                ("code", text("unrecognized_keys")),
                ("keys", Value::Array(unrecognized)),
            ];
            let input = Value::Object(input.clone());
            payload.issues.push(Raw::new(fields, &input).resume(true));
        }
    }
    payload.value = Value::Object(out);
}

fn invalid_key(key: &JsString, issues: Vec<Raw>) -> Raw {
    let finished = issues
        .into_iter()
        .map(|i| Value::Object(i.finish()))
        .collect();
    let fields = [
        ("code", text("invalid_key")),
        ("origin", text("record")),
        ("issues", Value::Array(finished)),
        ("path", Value::Array(vec![Value::String(key.clone())])),
    ];
    Raw::new(fields, &Value::String(key.clone()))
}

fn read_record(payload: &mut Payload, input: &Object, key_schema: &Schema, value_schema: &Schema) {
    let mut out = Object::new();
    for (key, value) in input.iter() {
        if *key == *"__proto__" {
            continue;
        }
        let mut read_key = Payload::new(Value::String(key.clone()));
        key_schema.run(&mut read_key);
        if !read_key.issues.is_empty() {
            payload.issues.push(invalid_key(key, read_key.issues));
            continue;
        }
        let out_key = read_key.value.as_str().unwrap_or(key).clone();
        let mut read = Payload::new(value.clone());
        value_schema.run(&mut read);
        prefix(payload, read.issues, &PathSegment::Key(key.clone()));
        out.insert(out_key, read.value);
    }
    payload.value = Value::Object(out);
}

fn read_union(payload: &mut Payload, options: &[Schema]) {
    // A union of one is its option, run on what the union was handed.
    if let [only] = options {
        only.run(payload);
        return;
    }
    let mut failed: Vec<Payload> = Vec::new();
    for option in options {
        let mut read = Payload::new(payload.value.clone());
        option.run(&mut read);
        if read.issues.is_empty() {
            // The option's own result is the union's: issues it was handed are gone with it.
            *payload = read;
            return;
        }
        failed.push(read);
    }
    let mut live = failed
        .iter()
        .enumerate()
        .filter(|(_, r)| !r.aborted_from(0));
    if let (Some((only, _)), None) = (live.next(), live.next()) {
        *payload = failed.swap_remove(only);
        return;
    }
    let errors = failed
        .into_iter()
        .map(|read| {
            Value::Array(
                read.issues
                    .into_iter()
                    .map(|i| Value::Object(i.finish()))
                    .collect(),
            )
        })
        .collect();
    let fields = [
        ("code", text("invalid_union")),
        ("errors", Value::Array(errors)),
    ];
    let issue = Raw::new(fields, &payload.value);
    payload.issues.push(issue);
}

fn read_discriminated(payload: &mut Payload, key: &str, options: &[Schema]) {
    let Value::Object(input) = &payload.value else {
        let fields = [("code", text("invalid_type")), ("expected", text("object"))];
        let issue = Raw::new(fields, &payload.value);
        payload.issues.push(issue);
        return;
    };
    let tag = input.get(key).cloned().unwrap_or(Value::Undefined);
    let chosen = options
        .iter()
        .find(|option| option.discriminator(key).contains(&tag));
    if let Some(option) = chosen {
        option.run(payload);
        return;
    }
    let known = options
        .iter()
        .flat_map(|option| option.discriminator(key))
        .collect();
    let fields = [
        ("code", text("invalid_union")),
        ("errors", Value::Array(Vec::new())),
        ("note", text("No matching discriminator")),
        ("discriminator", text(key)),
        ("options", Value::Array(known)),
        ("path", Value::Array(vec![text(key)])),
    ];
    let issue = Raw::new(fields, &payload.value);
    payload.issues.push(issue);
}
