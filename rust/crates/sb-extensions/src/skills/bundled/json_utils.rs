//! `skills/bundled/json-utils`: format, query and diff JSON.

use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{self, Object, Value};
use sb_js::number::{number_to_string, parse_int};
use sb_js::{DepthGuard, JsString, template_string};

use super::common::{concat, fail, join_with, ok, string_input, thrown, tool_declaration};
use crate::skills::skill_gating::OBJECT_MEMBERS;

const MAX_DIFF_DEPTH: usize = 50;
const MAX_DIFF_COUNT: usize = 1000;
const MAX_NAMED_DEEP_PATHS: usize = 5;

const UNDEFINED: &Value = &Value::Undefined;
const NULL: &Value = &Value::Null;

/// What reading a parsed document can give: a value of it, or what every object inherits.
#[derive(Clone, Copy)]
enum Js<'a> {
    Data(&'a Value),
    /// `Object.prototype`.
    Prototype,
    /// A function `Object.prototype` holds, by its name.
    Function(&'static str),
}

/// `Object.prototype`'s member `key`.
fn inherited(key: &str) -> Option<Js<'static>> {
    let &name = OBJECT_MEMBERS.iter().find(|&&member| member == key)?;
    Some(match name {
        "__proto__" => Js::Prototype,
        "constructor" => Js::Function("Object"),
        _ => Js::Function(name),
    })
}

/// `object[key]`, of a plain object or of `Object.prototype`.
fn member<'a>(object: Js<'a>, key: &JsString) -> Js<'a> {
    let name = key.to_utf8().unwrap_or_default();
    match object {
        Js::Data(Value::Object(o)) => o
            .get(key.clone())
            .map(Js::Data)
            .or_else(|| inherited(&name))
            .unwrap_or(Js::Data(UNDEFINED)),
        // Its own `__proto__` is that of no prototype.
        Js::Prototype if name == "__proto__" => Js::Data(NULL),
        Js::Prototype => inherited(&name).unwrap_or(Js::Data(UNDEFINED)),
        _ => Js::Data(UNDEFINED),
    }
}

/// `key in object`.
fn has(object: Js<'_>, key: &JsString) -> bool {
    let inherited = || inherited(&key.to_utf8().unwrap_or_default()).is_some();
    match object {
        Js::Data(Value::Object(o)) => o.contains_key(key.clone()) || inherited(),
        _ => inherited(),
    }
}

fn keys(object: Js<'_>) -> Vec<JsString> {
    match object {
        Js::Data(Value::Object(o)) => o.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

fn array(value: Js<'_>) -> Option<&[Value]> {
    match value {
        Js::Data(Value::Array(items)) => Some(items),
        _ => None,
    }
}

fn type_of(value: Js<'_>) -> &'static str {
    match value {
        Js::Data(Value::Undefined) => "undefined",
        Js::Data(Value::Bool(_)) => "boolean",
        Js::Data(Value::Number(_)) => "number",
        Js::Data(Value::String(_)) => "string",
        Js::Data(_) | Js::Prototype => "object",
        Js::Function(_) => "function",
    }
}

/// `a === b`, of values read from two separate documents.
fn same(a: Js<'_>, b: Js<'_>) -> bool {
    match (a, b) {
        (Js::Prototype, Js::Prototype) => true,
        (Js::Function(a), Js::Function(b)) => a == b,
        (Js::Data(a), Js::Data(b)) => !matches!(a, Value::Array(_) | Value::Object(_)) && a == b,
        _ => false,
    }
}

/// `JSON.stringify(value)` as a template writes it.
fn compact(value: Js<'_>) -> Result<JsString, AppError> {
    Ok(match value {
        Js::Data(Value::Undefined) | Js::Function(_) => "undefined".into(),
        Js::Data(value) => json::stringify(value).map_err(thrown)?.as_str().into(),
        Js::Prototype => "{}".into(),
    })
}

/// Parses, or gives the message of the refusal.
fn safe_parse(raw: &JsString) -> Result<Value, JsString> {
    json::parse_js_worded(raw).map_err(|message| concat(&[&"Invalid JSON: ".into(), &message]))
}

enum Segment {
    Index(f64),
    Key(JsString),
}

impl Segment {
    /// `String(segment)`.
    fn text(&self) -> JsString {
        match self {
            Segment::Index(n) => number_to_string(*n).as_str().into(),
            Segment::Key(key) => key.clone(),
        }
    }
}

/// `part.match(/^([^[]*)\[(\d+)\]$/)`: the key and the digits.
fn bracket(part: &[u16]) -> Option<(&[u16], String)> {
    let open = part.iter().position(|&u| u == u16::from(b'['))?;
    let inside = part.get(open + 1..)?.strip_suffix(&[u16::from(b']')])?;
    let digits: String = inside
        .iter()
        .map(|&u| {
            u8::try_from(u)
                .ok()
                .filter(u8::is_ascii_digit)
                .map(char::from)
        })
        .collect::<Option<_>>()?;
    (!digits.is_empty()).then(|| (part.get(..open).unwrap_or_default(), digits))
}

/// A dot-path with bracket notation (`data.users[0].name`) as its segments.
fn parse_path(path: &JsString) -> Vec<Segment> {
    let mut segments = Vec::new();
    for part in path.units().split(|&u| u == u16::from(b'.')) {
        if part.is_empty() {
            continue;
        }
        match bracket(part) {
            Some((key, digits)) => {
                if !key.is_empty() {
                    segments.push(Segment::Key(JsString::from_units(key.to_vec())));
                }
                segments.push(Segment::Index(parse_int(&digits, 10)));
            }
            None => segments.push(Segment::Key(JsString::from_units(part.to_vec()))),
        }
    }
    segments
}

fn traverse_path<'a>(document: &'a Value, segments: &[Segment]) -> Result<Js<'a>, JsString> {
    let mut current = Js::Data(document);
    for segment in segments {
        if matches!(current, Js::Data(Value::Null | Value::Undefined)) {
            return Err(concat(&[
                &"Cannot access \"".into(),
                &segment.text(),
                &"\" on null/undefined".into(),
            ]));
        }
        match segment {
            Segment::Index(index) => {
                let Some(items) = array(current) else {
                    return Err(format!(
                        "Cannot index non-array with [{}]",
                        number_to_string(*index)
                    )
                    .as_str()
                    .into());
                };
                // The index comes from digits: it is never negative.
                let Some(item) = items
                    .get(*index as usize)
                    .filter(|_| *index < items.len() as f64)
                else {
                    return Err(format!(
                        "Array index [{}] out of bounds (length: {})",
                        number_to_string(*index),
                        items.len()
                    )
                    .as_str()
                    .into());
                };
                current = Js::Data(item);
            }
            Segment::Key(key) => {
                if type_of(current) != "object" || array(current).is_some() {
                    return Err(concat(&[
                        &"Cannot access property \"".into(),
                        key,
                        &"\" on non-object".into(),
                    ]));
                }
                current = member(current, key);
            }
        }
    }
    Ok(current)
}

/// The differences a walk collected, as their lines, and what its limits kept it from comparing.
#[derive(Default)]
struct DiffWalk {
    diffs: Vec<JsString>,
    /// Pairs of unequal values past the depth limit that were not compared.
    deep_skipped: usize,
    deep_paths: Vec<JsString>,
    /// The walk reached the count limit with input still left to compare.
    count_capped: bool,
}

enum Difference<'a> {
    Added(Js<'a>),
    Removed(Js<'a>),
    Changed(Js<'a>, Js<'a>),
}

impl DiffWalk {
    fn record(&mut self, path: &JsString, difference: Difference<'_>) -> Result<(), AppError> {
        if self.diffs.len() >= MAX_DIFF_COUNT {
            self.count_capped = true;
            return Ok(());
        }
        let line = match difference {
            Difference::Added(new) => concat(&[&"+ ".into(), path, &": ".into(), &compact(new)?]),
            Difference::Removed(old) => concat(&[&"- ".into(), path, &": ".into(), &compact(old)?]),
            Difference::Changed(old, new) => concat(&[
                &"~ ".into(),
                path,
                &": ".into(),
                &compact(old)?,
                &" -> ".into(),
                &compact(new)?,
            ]),
        };
        self.diffs.push(line);
        Ok(())
    }

    fn compare(
        &mut self,
        a: Js<'_>,
        b: Js<'_>,
        path: &JsString,
        depth: usize,
    ) -> Result<(), AppError> {
        // Same value (handles primitives and null)
        if same(a, b) {
            return Ok(());
        }
        // Guard against pathological input
        if self.diffs.len() >= MAX_DIFF_COUNT {
            self.count_capped = true;
            return Ok(());
        }
        let named = || {
            if path.is_empty() {
                JsString::from("(root)")
            } else {
                path.clone()
            }
        };
        if depth > MAX_DIFF_DEPTH {
            self.deep_skipped += 1;
            if self.deep_paths.len() < MAX_NAMED_DEEP_PATHS {
                self.deep_paths.push(named());
            }
            return Ok(());
        }

        // Type mismatch or one is null
        let null = |v| matches!(v, Js::Data(Value::Null));
        if type_of(a) != type_of(b) || null(a) || null(b) {
            return self.record(&named(), Difference::Changed(a, b));
        }

        match (array(a), array(b)) {
            (Some(a), Some(b)) => {
                for i in 0..a.len().max(b.len()) {
                    let item_path = concat(&[path, &format!("[{i}]").as_str().into()]);
                    match (a.get(i), b.get(i)) {
                        (None, Some(new)) => {
                            self.record(&item_path, Difference::Added(Js::Data(new)))?;
                        }
                        (Some(old), None) => {
                            self.record(&item_path, Difference::Removed(Js::Data(old)))?;
                        }
                        (Some(a), Some(b)) => {
                            self.compare(Js::Data(a), Js::Data(b), &item_path, depth + 1)?;
                        }
                        (None, None) => {}
                    }
                    if self.count_capped {
                        return Ok(());
                    }
                }
                Ok(())
            }
            (None, None) if type_of(a) == "object" => {
                let mut seen = HashSet::new();
                let all_keys: Vec<JsString> = keys(a)
                    .into_iter()
                    .chain(keys(b))
                    .filter(|key| seen.insert(key.clone()))
                    .collect();
                for key in all_keys {
                    let child = if path.is_empty() {
                        key.clone()
                    } else {
                        concat(&[path, &".".into(), &key])
                    };
                    if !has(a, &key) {
                        self.record(&child, Difference::Added(member(b, &key)))?;
                    } else if !has(b, &key) {
                        self.record(&child, Difference::Removed(member(a, &key)))?;
                    } else {
                        self.compare(member(a, &key), member(b, &key), &child, depth + 1)?;
                    }
                    if self.count_capped {
                        return Ok(());
                    }
                }
                Ok(())
            }
            // One is an array and the other not, or two values that differ.
            _ => self.record(&named(), Difference::Changed(a, b)),
        }
    }
}

struct Format;

#[async_trait::async_trait(?Send)]
impl IToolBase for Format {
    tool_declaration!(
        "json_format",
        "Pretty-print or minify a JSON string.",
        r#"{"type":"object","properties":{"json":{"type":"string","description":"The JSON string to format"},"minify":{"type":"boolean","description":"If true, minify instead of pretty-print (default: false)"}},"required":["json"]}"#
    );

    async fn execute(
        &self,
        input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let raw = string_input(&input, "json");
        if raw.is_empty() {
            return Ok(fail("Error: json parameter is required."));
        }
        let parsed = match safe_parse(&raw) {
            Ok(value) => value,
            Err(error) => return Ok(fail(concat(&[&"Error: ".into(), &error]))),
        };
        let formatted = if matches!(input.get("minify"), Some(Value::Bool(true))) {
            json::stringify(&parsed)
        } else {
            json::stringify_pretty(&parsed, "  ")
        };
        Ok(ok(formatted.map_err(thrown)?.as_str()))
    }
}

struct Query;

#[async_trait::async_trait(?Send)]
impl IToolBase for Query {
    tool_declaration!(
        "json_query",
        "Extract a value from JSON at a dot-path (supports bracket notation for arrays, e.g. 'data.users[0].name').",
        r#"{"type":"object","properties":{"json":{"type":"string","description":"The JSON string to query"},"path":{"type":"string","description":"Dot-path to the value (e.g. 'data.users[0].name')"}},"required":["json","path"]}"#
    );

    async fn execute(
        &self,
        input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let raw = string_input(&input, "json");
        if raw.is_empty() {
            return Ok(fail("Error: json parameter is required."));
        }
        let path = string_input(&input, "path");
        if path.is_empty() {
            return Ok(fail("Error: path parameter is required."));
        }
        let parsed = match safe_parse(&raw) {
            Ok(value) => value,
            Err(error) => return Ok(fail(concat(&[&"Error: ".into(), &error]))),
        };
        let value = match traverse_path(&parsed, &parse_path(&path)) {
            Ok(value) => value,
            Err(error) => return Ok(fail(concat(&[&"Error: ".into(), &error]))),
        };
        Ok(ok(match value {
            Js::Data(value @ (Value::Array(_) | Value::Object(_))) => {
                json::stringify_pretty(value, "  ")
                    .map_err(thrown)?
                    .as_str()
                    .into()
            }
            Js::Data(Value::String(text)) => text.clone(),
            Js::Data(value) => template_string(value, &mut DepthGuard::new(1))
                .map_err(thrown)?
                .as_str()
                .into(),
            Js::Prototype => JsString::from("{}"),
            Js::Function(name) => format!("function {name}() {{ [native code] }}")
                .as_str()
                .into(),
        }))
    }
}

struct Diff;

#[async_trait::async_trait(?Send)]
impl IToolBase for Diff {
    tool_declaration!(
        "json_diff",
        "Compare two JSON objects and return a list of differences (added, removed, changed) with paths. Lists at most 1000 differences and compares 50 levels deep; the result says when a limit was reached.",
        r#"{"type":"object","properties":{"a":{"type":"string","description":"First JSON string"},"b":{"type":"string","description":"Second JSON string"}},"required":["a","b"]}"#
    );

    async fn execute(
        &self,
        input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let raw_a = string_input(&input, "a");
        if raw_a.is_empty() {
            return Ok(fail("Error: a parameter is required."));
        }
        let raw_b = string_input(&input, "b");
        if raw_b.is_empty() {
            return Ok(fail("Error: b parameter is required."));
        }
        let a = match safe_parse(&raw_a) {
            Ok(value) => value,
            Err(error) => return Ok(fail(concat(&[&"Error in a: ".into(), &error]))),
        };
        let b = match safe_parse(&raw_b) {
            Ok(value) => value,
            Err(error) => return Ok(fail(concat(&[&"Error in b: ".into(), &error]))),
        };

        let mut walk = DiffWalk::default();
        walk.compare(Js::Data(&a), Js::Data(&b), &JsString::new(), 0)?;

        let mut notes = Vec::new();
        if walk.count_capped {
            notes.push(JsString::from(
                format!("Listing stopped at {MAX_DIFF_COUNT} differences; the rest of the input was not compared.").as_str(),
            ));
        }
        if walk.deep_skipped > 0 {
            let more = if walk.deep_skipped > walk.deep_paths.len() {
                ", ..."
            } else {
                ""
            };
            notes.push(concat(&[
                &format!(
                    "{} value pair(s) nested deeper than {MAX_DIFF_DEPTH} levels were not compared, under: ",
                    walk.deep_skipped
                )
                .as_str()
                .into(),
                &join_with(&walk.deep_paths, ", "),
                &format!("{more}.").as_str().into(),
            ]));
        }
        let mut note_text = JsString::new();
        for note in &notes {
            note_text.push_str("\n\n[");
            note_text.push(note);
            note_text.push_str("]");
        }

        if walk.diffs.is_empty() {
            return Ok(ok(if notes.is_empty() {
                JsString::from("No differences found.")
            } else {
                concat(&[
                    &"Comparison incomplete: no differences in the part compared.".into(),
                    &note_text,
                ])
            }));
        }

        let count = if walk.count_capped {
            format!("at least {}", walk.diffs.len())
        } else {
            walk.diffs.len().to_string()
        };
        Ok(ok(concat(&[
            &format!("Found {count} difference(s):\n").as_str().into(),
            &join_with(&walk.diffs, "\n"),
            &note_text,
        ])))
    }
}

impl ITool for Format {}
impl ITool for Query {}
impl ITool for Diff {}

pub fn tools() -> Vec<Rc<dyn ITool>> {
    vec![Rc::new(Format), Rc::new(Query), Rc::new(Diff)]
}
