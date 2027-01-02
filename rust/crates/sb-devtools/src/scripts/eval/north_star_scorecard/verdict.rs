//! The verdict algebra: every rung is a list of checks, each true, false or not measured. Any
//! false check fails it; otherwise any open one leaves it not measured.

use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::js::{join, js};

/// `VERDICT`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail,
    NotMeasured,
}

impl Verdict {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Pass => "pass",
            Verdict::Fail => "fail",
            Verdict::NotMeasured => "not-measured",
        }
    }
}

/// One check: `ok` is `None` when it could not be measured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub ok: Option<bool>,
    pub text: JsString,
}

impl Check {
    #[must_use]
    pub fn value(&self) -> Value {
        let mut out = Object::new();
        out.insert("ok", self.ok.map_or(Value::Null, Value::Bool));
        out.insert("text", self.text.clone());
        Value::Object(out)
    }
}

#[must_use]
pub fn pass(text: impl Into<JsString>) -> Check {
    Check {
        ok: Some(true),
        text: text.into(),
    }
}

#[must_use]
pub fn fail(text: impl Into<JsString>) -> Check {
    Check {
        ok: Some(false),
        text: text.into(),
    }
}

#[must_use]
pub fn unmeasured(text: impl Into<JsString>) -> Check {
    Check {
        ok: None,
        text: text.into(),
    }
}

/// `ok ? pass(text) : fail(text)`.
#[must_use]
pub fn holds(ok: bool, text: impl Into<JsString>) -> Check {
    Check {
        ok: Some(ok),
        text: text.into(),
    }
}

/// `verdictOf`: the verdict, and the cause when it is not measured.
#[must_use]
pub fn verdict_of(checks: &[Check]) -> (Verdict, Option<JsString>) {
    if checks.is_empty() {
        return (Verdict::NotMeasured, Some(js!["nothing was measured"]));
    }
    if checks.iter().any(|c| c.ok == Some(false)) {
        return (Verdict::Fail, None);
    }
    let open: Vec<JsString> = checks
        .iter()
        .filter(|c| c.ok.is_none())
        .map(|c| c.text.clone())
        .collect();
    if !open.is_empty() {
        return (Verdict::NotMeasured, Some(join(&open, "; ")));
    }
    (Verdict::Pass, None)
}

/// A rung's number or a criterion's letter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Id {
    Rung(usize),
    Criterion(&'static str),
}

/// A rung or a criterion as the card holds it.
#[derive(Clone, Debug)]
pub struct Item {
    pub id: Id,
    pub title: &'static str,
    pub verdict: Verdict,
    pub cause: Option<JsString>,
    pub checks: Vec<Check>,
    pub notes: Vec<JsString>,
    pub measured: Object,
}

impl Item {
    #[must_use]
    pub fn new(id: Id, title: &'static str, checks: Vec<Check>) -> Item {
        let (verdict, cause) = verdict_of(&checks);
        Item {
            id,
            title,
            verdict,
            cause,
            checks,
            notes: Vec::new(),
            measured: Object::new(),
        }
    }

    #[must_use]
    pub fn with(mut self, notes: Vec<JsString>, measured: Object) -> Item {
        self.notes = notes;
        self.measured = measured;
        self
    }

    #[must_use]
    pub fn value(&self) -> Value {
        let mut out = Object::new();
        match self.id {
            Id::Rung(n) => out.insert("id", n as f64),
            Id::Criterion(letter) => out.insert("id", letter),
        };
        out.insert("title", self.title);
        out.insert("verdict", self.verdict.as_str());
        out.insert(
            "cause",
            self.cause.clone().map_or(Value::Null, Value::String),
        );
        out.insert(
            "checks",
            Value::Array(self.checks.iter().map(Check::value).collect()),
        );
        out.insert(
            "notes",
            Value::Array(self.notes.iter().cloned().map(Value::String).collect()),
        );
        out.insert("measured", Value::Object(self.measured.clone()));
        Value::Object(out)
    }
}

/// One check that stands for a whole item when its source could not be read.
#[must_use]
pub fn blocked(id: Id, title: &'static str, cause: impl Into<JsString>) -> Item {
    Item::new(id, title, vec![unmeasured(cause)])
}
