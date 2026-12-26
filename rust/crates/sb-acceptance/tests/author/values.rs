//! Recorded values and the port's types, one into the other.

use sb_acceptance::campaign::scope_types::*;
use sb_js::JsString;
use sb_js::json::{Object, Value};

pub fn text_of(v: &Value, key: &str) -> Option<JsString> {
    v.get(key).and_then(Value::as_str).cloned()
}

pub fn string(v: &Value, key: &str) -> String {
    text_of(v, key).unwrap_or_default().to_string_lossy()
}

pub fn number(v: &Value, key: &str) -> Option<f64> {
    v.get(key).map(sb_replay::to_number)
}

pub fn flag(v: &Value, key: &str) -> Option<bool> {
    v.get(key).and_then(Value::as_bool)
}

pub fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).unwrap_or(&[])
}

pub fn texts(v: &Value, key: &str) -> Vec<JsString> {
    list(v, key)
        .iter()
        .filter_map(|t| t.as_str().cloned())
        .collect()
}

pub fn strings(v: &Value, key: &str) -> Vec<String> {
    texts(v, key)
        .iter()
        .map(JsString::to_string_lossy)
        .collect()
}

pub fn s(text: impl Into<JsString>) -> Value {
    Value::String(text.into())
}

pub fn n(number: f64) -> Value {
    Value::Number(number)
}

pub fn arr(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

/// An object as `JSON.stringify` keeps it: an absent property is left out.
pub fn obj<const N: usize>(properties: [(&str, Option<Value>); N]) -> Value {
    let mut out = Object::new();
    for (key, value) in properties {
        if let Some(value) = value {
            out.insert(key, value);
        }
    }
    Value::Object(out)
}

pub fn row_of(v: &Value) -> RequirementRow {
    let kind = string(v, "kind");
    let bounds = v.get("bounds").map(|b| {
        if string(b, "kind") == "exact" {
            RequirementBounds::Exact {
                value: number(b, "value").unwrap(),
                tolerance: number(b, "tolerance").unwrap(),
                unit: text_of(b, "unit"),
            }
        } else {
            RequirementBounds::Range {
                lo: number(b, "lo"),
                hi: number(b, "hi"),
                lo_exclusive: flag(b, "loExclusive"),
                hi_exclusive: flag(b, "hiExclusive"),
                unit: text_of(b, "unit"),
                hi_first: false,
            }
        }
    });
    let span = v.get("span").unwrap();
    RequirementRow {
        rid: string(v, "rid"),
        encoded: text_of(v, "encoded").unwrap(),
        label: text_of(v, "label"),
        text: text_of(v, "text").unwrap(),
        section: text_of(v, "section").unwrap(),
        section_path: None,
        section_number: text_of(v, "sectionNumber"),
        line: number(v, "line").unwrap(),
        span: RowSpan {
            start: number(span, "start").unwrap(),
            end: number(span, "end").unwrap(),
        },
        kind: match kind.as_str() {
            "constant" => RequirementKind::Constant,
            "range" => RequirementKind::Range,
            "input" => RequirementKind::Input,
            "screen" => RequirementKind::Screen,
            "rule" => RequirementKind::Rule,
            other => panic!("unknown kind {other}"),
        },
        source: RequirementSource::Extracted,
        bounds,
        owner: None,
        ownership: Vec::new(),
        status: RequirementStatus::Open,
        excluded_because: None,
        waiver: None,
        checks: Vec::new(),
        last: None,
        gdd_sha256: string(v, "gddSha256"),
        gdd_revision: number(v, "gddRevision").unwrap(),
        stored: Default::default(),
    }
}

pub fn writer_of(v: &Value) -> AcceptanceWriter {
    AcceptanceWriter {
        provider: string(v, "provider"),
        model: string(v, "model"),
        independence: if string(v, "independence") == "same-model" {
            WriterIndependence::SameModel
        } else {
            WriterIndependence::DifferentModel
        },
    }
}

pub fn writer_value(w: &AcceptanceWriter) -> Value {
    obj([
        ("provider", Some(s(w.provider.as_str()))),
        ("model", Some(s(w.model.as_str()))),
        ("independence", Some(s(w.independence.as_str()))),
    ])
}

pub fn source_of(v: &Value) -> AcceptanceSource {
    AcceptanceSource {
        milestone_id: string(v, "milestoneId"),
        path: string(v, "path"),
        sha256: string(v, "sha256"),
        source: text_of(v, "source").unwrap(),
        writer: writer_of(v.get("writer").unwrap()),
        revisions: number(v, "revisions").unwrap(),
        tests: list(v, "tests")
            .iter()
            .map(|t| AcceptanceTestRef {
                rid: string(t, "rid"),
                test_name: string(t, "testName"),
                body_sha: string(t, "bodySha"),
                constructs: t.get("constructs").map(|_| strings(t, "constructs")),
                writer: None,
                check: t.get("check").map(check_of),
            })
            .collect(),
    }
}

pub fn check_of(v: &Value) -> AcceptanceCheckBody {
    AcceptanceCheckBody {
        rid: string(v, "rid"),
        setup: text_of(v, "setup"),
        act: text_of(v, "act"),
        observe: text_of(v, "observe"),
        body: text_of(v, "body"),
    }
}

pub fn check_value(c: &AcceptanceCheckBody) -> Value {
    let part = |p: &Option<JsString>| p.clone().map(Value::String);
    obj([
        ("rid", Some(s(c.rid.as_str()))),
        ("setup", part(&c.setup)),
        ("act", part(&c.act)),
        ("observe", part(&c.observe)),
        ("body", part(&c.body)),
    ])
}

pub fn unbound_value(u: &AcceptanceUnbound) -> Value {
    obj([
        ("rid", Some(s(u.rid.as_str()))),
        ("missingObservable", Some(s(u.missing_observable.clone()))),
    ])
}

pub fn result_value(r: &AcceptanceWriteResult) -> Value {
    obj([
        ("checks", Some(arr(r.checks.iter().map(check_value)))),
        ("unbound", Some(arr(r.unbound.iter().map(unbound_value)))),
        (
            "faulted",
            Some(arr(r.faulted.iter().map(|f| {
                obj([
                    ("rid", Some(s(f.rid.as_str()))),
                    ("cause", Some(s(f.cause.as_str()))),
                    ("problems", Some(arr(f.problems.iter().cloned().map(s)))),
                ])
            }))),
        ),
        ("writer", r.writer.as_ref().map(writer_value)),
        ("calls", Some(n(r.calls))),
        ("disclosure", r.disclosure.clone().map(Value::String)),
    ])
}

/// Every object's keys sorted, as the recording keeps a result.
pub fn sorted(value: &Value) -> Value {
    match value {
        Value::Array(items) => arr(items.iter().map(sorted)),
        Value::Object(object) => {
            let mut keys: Vec<&JsString> = object.keys().collect();
            keys.sort_by(|a, b| a.units().cmp(b.units()));
            let mut out = Object::new();
            for key in keys {
                out.insert(key.clone(), sorted(object.get(key.clone()).unwrap()));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}
