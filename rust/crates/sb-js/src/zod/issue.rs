//! An issue as zod holds it while parsing, and as it hands it out.

use crate::json::{Object, Value, stringify, stringify_pretty};
use crate::number::number_to_string;
use crate::template::template_string;
use crate::{DepthGuard, JsString};

/// One step of a path into a value.
#[derive(Clone, Debug, PartialEq)]
pub enum PathSegment {
    Key(JsString),
    Index(usize),
}

impl From<&str> for PathSegment {
    fn from(key: &str) -> Self {
        PathSegment::Key(JsString::from(key))
    }
}

impl From<usize> for PathSegment {
    fn from(index: usize) -> Self {
        PathSegment::Index(index)
    }
}

impl From<&PathSegment> for Value {
    fn from(segment: &PathSegment) -> Self {
        match segment {
            PathSegment::Key(key) => Value::String(key.clone()),
            PathSegment::Index(index) => Value::Number(*index as f64),
        }
    }
}

/// An issue before its message is settled. `fields` are the properties the original object has,
/// in its order, which `JSON.stringify` keeps.
#[derive(Clone)]
pub(super) struct Raw {
    pub(super) fields: Object,
    /// What was being read, which the wording may name.
    pub(super) input: Value,
    /// `continue`: only `Some(true)` lets later checks run.
    pub(super) resume: Option<bool>,
    /// The message the check or schema was declared with.
    pub(super) declared: Option<String>,
}

impl Raw {
    pub(super) fn new<const N: usize>(fields: [(&str, Value); N], input: &Value) -> Self {
        Raw {
            fields: fields.into_iter().collect(),
            input: input.clone(),
            resume: None,
            declared: None,
        }
    }

    pub(super) fn resume(mut self, resume: bool) -> Self {
        self.resume = Some(resume);
        self
    }

    pub(super) fn code(&self) -> String {
        text(self.fields.get("code"))
    }

    /// `prefixIssues`: the key goes in front of the path, which is made at the end of the
    /// object when there is none.
    pub(super) fn prefix(&mut self, segment: &PathSegment) {
        let mut path = match self.fields.get("path") {
            Some(Value::Array(path)) => path.clone(),
            _ => Vec::new(),
        };
        path.insert(0, segment.into());
        self.fields.insert("path", Value::Array(path));
    }

    /// `finalizeIssue`.
    pub(super) fn finish(mut self) -> Object {
        if !self.fields.contains_key("path") {
            self.fields.insert("path", Value::Array(Vec::new()));
        }
        let given = self
            .fields
            .get("message")
            .and_then(Value::as_str)
            .filter(|m| !m.is_empty())
            .cloned();
        let message = match given {
            Some(message) => Value::String(message),
            None => match self.declared.take() {
                Some(declared) => Value::from(declared),
                None => Value::String(self.wording()),
            },
        };
        self.fields.insert("message", message);
        self.fields
    }

    /// The English locale.
    fn wording(&self) -> JsString {
        let field = |key: &str| text(self.fields.get(key));
        let list = |key: &str| {
            self.fields
                .get(key)
                .and_then(Value::as_array)
                .unwrap_or_default()
        };
        // What quotes a value keeps its units: a message may hold a lone surrogate.
        let plain = match self.code().as_str() {
            "invalid_type" => format!(
                "Invalid input: expected {}, received {}",
                field("expected"),
                received(&self.input)
            ),
            "invalid_value" => {
                return match list("values") {
                    [only] => joined("Invalid input: expected ", [primitive(only)], ""),
                    values => joined(
                        "Invalid option: expected one of ",
                        values.iter().map(primitive),
                        "|",
                    ),
                };
            }
            code @ ("too_big" | "too_small") => self.size_wording(code == "too_big"),
            "invalid_format" => match field("format").as_str() {
                "starts_with" => format!("Invalid string: must start with \"{}\"", field("prefix")),
                "regex" => format!("Invalid string: must match pattern {}", field("pattern")),
                "url" => "Invalid URL".to_owned(),
                "ipv4" => "Invalid IPv4 address".to_owned(),
                "ipv6" => "Invalid IPv6 address".to_owned(),
                "datetime" => "Invalid ISO datetime".to_owned(),
                format => format!("Invalid {format}"),
            },
            "unrecognized_keys" => {
                let keys = list("keys");
                let plural = if keys.len() > 1 { "s" } else { "" };
                let head = format!("Unrecognized key{plural}: ");
                return joined(&head, keys.iter().map(primitive), ", ");
            }
            "invalid_key" => format!("Invalid key in {}", field("origin")),
            "invalid_union" if !list("options").is_empty() => {
                return joined(
                    "Invalid discriminator value. Expected ",
                    list("options").iter().map(|option| quoted("'", option)),
                    " | ",
                );
            }
            _ => "Invalid input".to_owned(),
        };
        JsString::from(plain)
    }

    fn size_wording(&self, too_big: bool) -> String {
        let field = |key: &str| text(self.fields.get(key));
        let origin = field("origin");
        let bound = field(if too_big { "maximum" } else { "minimum" });
        let inclusive = self.fields.get("inclusive").and_then(Value::as_bool) == Some(true);
        let exact = self.fields.get("exact").and_then(Value::as_bool) == Some(true);
        let sign = match (exact, inclusive, too_big) {
            (true, ..) => "exactly ",
            (false, true, true) => "<=",
            (false, false, true) => "<",
            (false, true, false) => ">=",
            (false, false, false) => ">",
        };
        let size = if too_big { "big" } else { "small" };
        let unit = match origin.as_str() {
            "string" => Some("characters"),
            "array" => Some("items"),
            _ => None,
        };
        match unit {
            Some(unit) => format!("Too {size}: expected {origin} to have {sign}{bound} {unit}"),
            None => format!("Too {size}: expected {origin} to be {sign}{bound}"),
        }
    }
}

/// The nesting of an array that still has a text.
const MAX_NESTING: usize = 1000;

/// A string or number field as a template literal writes it.
fn text(value: Option<&Value>) -> String {
    value.and_then(template).unwrap_or_default()
}

/// `` `${value}` ``. `None` is the `TypeError` or `RangeError` it would throw.
pub(super) fn template(value: &Value) -> Option<String> {
    template_string(value, &mut DepthGuard::new(MAX_NESTING)).ok()
}

/// `head`, then the parts with `between` between them.
fn joined(head: &str, parts: impl IntoIterator<Item = JsString>, between: &str) -> JsString {
    let mut out = JsString::from(head);
    for (i, part) in parts.into_iter().enumerate() {
        if i > 0 {
            out.push_str(between);
        }
        out.push(&part);
    }
    out
}

/// `${value}` between two marks.
fn quoted(mark: &str, value: &Value) -> JsString {
    let mut out = JsString::from(mark);
    match value {
        Value::String(s) => out.push(s),
        other => out.push_str(&text(Some(other))),
    }
    out.push_str(mark);
    out
}

/// `stringifyPrimitive`: a string in quotes, nothing escaped.
fn primitive(value: &Value) -> JsString {
    match value {
        Value::String(_) => quoted("\"", value),
        other => JsString::from(text(Some(other))),
    }
}

/// `parsedType`, as the message names it.
fn received(input: &Value) -> String {
    match input {
        Value::Undefined => "undefined",
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_nan() => "NaN",
        Value::Number(n) if !n.is_finite() => return number_to_string(*n),
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
    .to_owned()
}

/// What `superRefine` and `transform` add their issues to.
#[derive(Default)]
pub struct Refinement {
    pub(super) added: Vec<Raw>,
    pub(super) input: Value,
}

impl Refinement {
    /// `ctx.addIssue({ code: "custom", message })`.
    pub fn add(&mut self, message: impl Into<JsString>) {
        let fields = [
            ("code", Value::from("custom")),
            ("message", Value::String(message.into())),
        ];
        self.added.push(Raw::new(fields, &self.input));
    }

    /// `ctx.addIssue({ code: "custom", message, path })`.
    pub fn add_at(
        &mut self,
        message: impl Into<JsString>,
        path: impl IntoIterator<Item = PathSegment>,
    ) {
        let path = path.into_iter().map(|s| Value::from(&s)).collect();
        let fields = [
            ("code", Value::from("custom")),
            ("message", Value::String(message.into())),
            ("path", Value::Array(path)),
        ];
        self.added.push(Raw::new(fields, &self.input));
    }
}

/// The `issues` of a `ZodError`, finished.
#[derive(Debug)]
pub struct Issues(pub(super) Vec<Object>);

impl Issues {
    /// The issues as the objects `error.issues` holds.
    pub fn issues(&self) -> &[Object] {
        &self.0
    }

    /// The `message` of issue `at`.
    pub fn message_of(&self, at: usize) -> Option<&JsString> {
        self.0
            .get(at)
            .and_then(|issue| issue.get("message"))
            .and_then(Value::as_str)
    }

    /// The `code` of issue `at`.
    pub fn code_of(&self, at: usize) -> String {
        text(self.0.get(at).and_then(|issue| issue.get("code")))
    }

    /// `issue.path.join(".")`.
    pub fn path_of(&self, at: usize) -> JsString {
        let mut out = JsString::new();
        for (i, segment) in path(self.0.get(at)).iter().enumerate() {
            if i > 0 {
                out.push_str(".");
            }
            push_segment(&mut out, segment);
        }
        out
    }

    /// `error.message`: the issues as indented JSON.
    pub fn message(&self) -> String {
        let list = self.0.iter().cloned().map(Value::Object).collect();
        // Issues are trees of bounded depth: there is nothing `JSON.stringify` would refuse.
        stringify_pretty(&Value::Array(list), "  ").unwrap_or_default()
    }

    /// `z.prettifyError(error)`.
    pub fn prettify(&self) -> JsString {
        let mut sorted: Vec<&Object> = self.0.iter().collect();
        sorted.sort_by_key(|issue| path(Some(issue)).len());
        let mut out = JsString::new();
        for issue in sorted {
            if !out.is_empty() {
                out.push_str("\n");
            }
            out.push_str("\u{2716} ");
            if let Some(message) = issue.get("message").and_then(Value::as_str) {
                out.push(message);
            }
            let path = path(Some(issue));
            if !path.is_empty() {
                out.push_str("\n  \u{2192} at ");
                push_dot_path(&mut out, path);
            }
        }
        out
    }
}

fn path(issue: Option<&Object>) -> &[Value] {
    issue
        .and_then(|issue| issue.get("path"))
        .and_then(Value::as_array)
        .unwrap_or_default()
}

fn push_segment(out: &mut JsString, segment: &Value) {
    match segment {
        Value::String(name) => out.push(name),
        other => out.push_str(&text(Some(other))),
    }
}

/// `toDotPath`.
fn push_dot_path(out: &mut JsString, path: &[Value]) {
    // Whether something was written before, even the empty name, which a dot then follows.
    let mut written = false;
    for segment in path {
        match segment {
            Value::Number(n) => out.push_str(&format!("[{}]", number_to_string(*n))),
            Value::String(name) if name.units().iter().all(|&u| is_word(u)) => {
                if written {
                    out.push_str(".");
                }
                out.push(name);
            }
            other => {
                let quoted = stringify(other).unwrap_or_default();
                out.push_str(&format!("[{quoted}]"));
            }
        }
        written = true;
    }
}

/// `[\w$]`.
fn is_word(unit: u16) -> bool {
    u8::try_from(unit).is_ok_and(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$')
}
