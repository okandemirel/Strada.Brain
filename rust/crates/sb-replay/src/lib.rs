//! Replays the cases recorded from the TypeScript original (`node/record.mjs`) against Rust and
//! says where the first one differs.
//!
//! A fixture is `{"unit": ..., "cases": [{"name", "op", "in", "ok"} or {..., "err": {"name",
//! "message"}}]}`. What JSON cannot hold is `{"$js": "undefined" | "NaN" | "Infinity" |
//! "-Infinity" | "-0"}`.

pub mod crash;
mod diff;
mod root_mask;
pub mod schema;
pub mod shadow;
pub mod sink;
mod stand_in;
mod stored;
mod temp;

use std::collections::BTreeMap;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

pub use diff::{Difference, first_difference};
pub use root_mask::mask_root;
use sb_js::json::{self, Object, Value};
use sb_js::{JsError, JsString};
pub use stand_in::stand_in;
pub use stored::{PACK_OVER, exists, leaked, list, read, read_to_string};
pub use temp::TempDir;

#[derive(Debug)]
pub struct Case {
    pub name: String,
    pub op: String,
    pub input: Value,
    pub expect: Outcome,
}

/// What a call did: returned a value, or threw.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Ok(Value),
    Err { name: String, message: String },
}

impl Outcome {
    pub fn ok(value: impl Into<Value>) -> Self {
        Outcome::Ok(value.into())
    }

    pub fn error(name: impl Into<String>, message: impl Into<String>) -> Self {
        Outcome::Err {
            name: name.into(),
            message: message.into(),
        }
    }

    fn as_value(&self) -> Value {
        match self {
            Outcome::Ok(v) => object([("ok", v.clone())]),
            Outcome::Err { name, message } => object([(
                "err",
                object([
                    ("name", name.as_str().into()),
                    ("message", message.as_str().into()),
                ]),
            )]),
        }
    }
}

impl From<JsError> for Outcome {
    fn from(e: JsError) -> Self {
        Outcome::error(format!("{:?}", e.kind), e.message)
    }
}

/// An object value from its properties, in order.
pub fn object<const N: usize>(properties: [(&str, Value); N]) -> Value {
    Value::Object(properties.into_iter().collect::<Object>())
}

/// A number as a fixture writes it.
pub fn number(n: f64) -> Value {
    let special = if n.is_nan() {
        "NaN"
    } else if n == f64::INFINITY {
        "Infinity"
    } else if n == f64::NEG_INFINITY {
        "-Infinity"
    } else if n == 0.0 && n.is_sign_negative() {
        "-0"
    } else {
        return Value::Number(n);
    };
    object([("$js", special.into())])
}

/// The number a fixture value stands for; `undefined` and anything else is NaN.
pub fn to_number(value: &Value) -> f64 {
    if let Value::Number(n) = value {
        return *n;
    }
    match value.get("$js").and_then(Value::as_str) {
        Some(s) if *s == "Infinity" => f64::INFINITY,
        Some(s) if *s == "-Infinity" => f64::NEG_INFINITY,
        Some(s) if *s == "-0" => -0.0,
        _ => f64::NAN,
    }
}

#[derive(Debug)]
pub enum LoadError {
    Read(std::io::Error),
    Json(JsError),
    Shape(String),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Read(e) => write!(f, "cannot read the fixture: {e}"),
            LoadError::Json(e) => write!(f, "the fixture is not JSON: {}", e.message),
            LoadError::Shape(e) => write!(f, "not a fixture: {e}"),
        }
    }
}

impl std::error::Error for LoadError {}

pub fn load(path: &Path) -> Result<Vec<Case>, LoadError> {
    parse_fixture(&read_to_string(path).map_err(LoadError::Read)?)
}

pub fn parse_fixture(text: &str) -> Result<Vec<Case>, LoadError> {
    let root = json::parse(text).map_err(LoadError::Json)?;
    let cases = root
        .get("cases")
        .and_then(Value::as_array)
        .ok_or_else(|| LoadError::Shape("no \"cases\" array".to_owned()))?;
    cases.iter().enumerate().map(case).collect()
}

fn case((i, value): (usize, &Value)) -> Result<Case, LoadError> {
    let bad = |what: &str| LoadError::Shape(format!("case {i}: {what}"));
    let text = |value: Option<&Value>| value.and_then(Value::as_str).map(written_out);
    let expect = match (value.get("ok"), value.get("err")) {
        (Some(ok), None) => Outcome::Ok(ok.clone()),
        (None, Some(err)) => Outcome::Err {
            name: text(err.get("name")).ok_or_else(|| bad("err without a name"))?,
            message: text(err.get("message")).ok_or_else(|| bad("err without a message"))?,
        },
        _ => return Err(bad("wants one of \"ok\" and \"err\"")),
    };
    Ok(Case {
        name: text(value.get("name")).ok_or_else(|| bad("no name"))?,
        op: text(value.get("op")).ok_or_else(|| bad("no op"))?,
        input: value.get("in").cloned().unwrap_or(Value::Undefined),
        expect,
    })
}

/// A lone surrogate written out as `<lone D800>`: a message is a `String` here, and U+FFFD in
/// its place would equal a port that lost it.
fn written_out(text: &JsString) -> String {
    char::decode_utf16(text.units().iter().copied())
        .map(|c| match c {
            Ok(c) => c.to_string(),
            Err(e) => format!("<lone {:04X}>", e.unpaired_surrogate()),
        })
        .collect()
}

#[derive(Debug)]
pub struct Report {
    pub total: usize,
    pub failed: usize,
    /// The first failing case and where its outcome differs.
    pub first: Option<String>,
    /// How many cases of each operation fail.
    pub failed_by_op: BTreeMap<String, usize>,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} of {} cases equal",
            self.total - self.failed,
            self.total
        )?;
        let Some(first) = &self.first else {
            return Ok(());
        };
        write!(f, "\nfirst difference: {first}\nfailing:")?;
        for (op, count) in &self.failed_by_op {
            write!(f, " {op}={count}")?;
        }
        Ok(())
    }
}

/// What a port returned, written as a fixture writes it: `-0`, `NaN`, the infinities and
/// `undefined` as `$js` objects, wherever they stand.
fn as_recorded(value: Value) -> Value {
    match &value {
        Value::Number(n) => number(*n),
        Value::Undefined => object([("$js", "undefined".into())]),
        Value::Array(items) => Value::Array(items.iter().cloned().map(as_recorded).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), as_recorded(v.clone())))
                .collect::<Object>(),
        ),
        _ => value,
    }
}

/// Runs every case through `run`. A panic counts as a failed case.
pub fn replay(cases: &[Case], mut run: impl FnMut(&Case) -> Outcome) -> Report {
    let mut report = Report {
        total: cases.len(),
        failed: 0,
        first: None,
        failed_by_op: BTreeMap::new(),
    };
    for (i, case) in cases.iter().enumerate() {
        let got = match catch_unwind(AssertUnwindSafe(|| run(case))) {
            Ok(Outcome::Ok(value)) => Outcome::Ok(as_recorded(value)),
            Ok(thrown) => thrown,
            Err(panic) => {
                let why = panic
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("no message");
                Outcome::error("panic", format!("the Rust side panicked: {why}"))
            }
        };
        let (expected, actual) = (case.expect.as_value(), got.as_value());
        // A value against a thrown error: show both whole.
        let difference = if std::mem::discriminant(&case.expect) == std::mem::discriminant(&got) {
            first_difference(&expected, &actual)
        } else {
            Some(Difference::whole(&expected, &actual))
        };
        if let Some(difference) = difference {
            report.failed += 1;
            *report.failed_by_op.entry(case.op.clone()).or_default() += 1;
            report.first.get_or_insert_with(|| {
                let input = json::stringify(&case.input).unwrap_or_default();
                format!(
                    "case {i} \"{}\" ({}) in {}\n  {difference}",
                    case.name,
                    case.op,
                    sb_js::slice16(&input, 0, Some(400)),
                )
            });
        }
    }
    report
}

/// The cases of a fixture file as this platform's original has them: on macOS those of
/// `<name>.macos.json`, on Windows those of `<name>.windows.json` beside it take the place of
/// the cases of the same names. Those files hold what the system decides (letter case of names,
/// its own tools' words, its paths), recorded there.
///
/// # Errors
/// As [`load`], and for a case of the other file that the fixture does not have.
pub fn load_here(path: &Path) -> Result<Vec<Case>, LoadError> {
    let mut cases = load(path)?;
    if let Some(own) = own_recording(path) {
        for own in load(&own)? {
            match cases.iter_mut().find(|case| case.name == own.name) {
                Some(case) => *case = own,
                None => {
                    return Err(LoadError::Shape(format!(
                        "no case {:?} to replace",
                        own.name
                    )));
                }
            }
        }
    }
    Ok(cases)
}

/// This system's own recording beside `path`, where there is one.
fn own_recording(path: &Path) -> Option<std::path::PathBuf> {
    let end = if cfg!(target_os = "macos") {
        "macos.json"
    } else if cfg!(windows) {
        "windows.json"
    } else {
        return None;
    };
    Some(path.with_extension(end)).filter(|own| exists(own))
}

/// The names of the cases that [`load_here`] takes from this system's own recording. Those are
/// the original's answers here, to be compared as they are.
///
/// # Errors
///
/// Those of [`load`].
pub fn recorded_here(path: &Path) -> Result<std::collections::HashSet<String>, LoadError> {
    own_recording(path).map_or_else(
        || Ok(Default::default()),
        |own| Ok(load(&own)?.into_iter().map(|case| case.name).collect()),
    )
}

/// `value` with every `\\` of its strings, doubled ones too, read as `/`: a test's own world spells
/// its folders with `/` on Windows, where the recording has the system's.
pub fn slashed(value: &Value) -> Value {
    match value {
        // By units: a lone surrogate stays as it is.
        Value::String(text) => {
            let mut units = text.units().iter().copied().peekable();
            let mut out = Vec::new();
            while let Some(unit) = units.next() {
                if unit == u16::from(b'\\') {
                    units.next_if_eq(&unit);
                    out.push(u16::from(b'/'));
                } else {
                    out.push(unit);
                }
            }
            Value::String(sb_js::JsString::from_units(out))
        }
        Value::Array(items) => Value::Array(items.iter().map(slashed).collect()),
        Value::Object(members) => Value::Object(
            members
                .iter()
                .map(|(k, v)| (k.clone(), slashed(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// [`slashed`] of what a case gave.
pub fn slashed_outcome(outcome: &Outcome) -> Outcome {
    match outcome {
        Outcome::Ok(value) => Outcome::Ok(slashed(value)),
        Outcome::Err { name, message } => Outcome::error(name.clone(), message.replace('\\', "/")),
    }
}

/// For tests: replays a fixture file and panics with the first difference. An empty fixture
/// fails too.
pub fn assert_replay(path: &Path, run: impl FnMut(&Case) -> Outcome) -> Report {
    let cases = match load_here(path) {
        Ok(cases) => cases,
        Err(e) => panic!("{}: {e}", path.display()),
    };
    assert!(!cases.is_empty(), "{}: no cases", path.display());
    let report = replay(&cases, run);
    assert!(report.failed == 0, "{}: {report}", path.display());
    report
}
