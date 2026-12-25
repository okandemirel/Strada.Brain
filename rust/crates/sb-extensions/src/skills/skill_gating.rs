//! `skills/skill-gating.ts`: whether what a skill says it needs is there.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use sb_js::json::{Object, Value, stringify};
use sb_proc::host::Host;
use sb_proc::utils::execFileNoThrow::exec_file_no_throw_with;
use sb_rt::{start, try_all};

use crate::env::ProcessEnv;
use crate::error::SkillError;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GateResult {
    pub passed: bool,
    pub reasons: Vec<String>,
    /// Gates nothing could be measured against: neither failed nor passed.
    pub unevaluated: Option<Vec<String>>,
}

/// What the gates look at.
#[derive(Clone)]
pub struct GateWorld {
    pub env: Rc<ProcessEnv>,
    /// Runs `which`; its environment is `env`.
    pub host: Rc<dyn Host>,
}

/// JavaScript truthiness.
pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// `requires[key]` of whatever `requires` is.
fn member<'a>(requires: &'a Value, key: &str) -> Option<&'a Value> {
    match requires {
        Value::Object(o) => o.get(key).filter(|v| !matches!(v, Value::Undefined)),
        _ => None,
    }
}

const REQUIREMENT_LISTS: [&str; 4] = ["bins", "env", "config", "skills"];

/// Every `requires.<list>` that is present but not an array of strings, as a gate reason.
pub fn requirement_shape_problems(requires: &Value) -> Result<Vec<String>, SkillError> {
    let mut problems = Vec::new();
    for key in REQUIREMENT_LISTS {
        let Some(value) = member(requires, key) else {
            continue;
        };
        let got = match value {
            Value::Array(items) if items.iter().all(|i| matches!(i, Value::String(_))) => continue,
            Value::Array(_) => "a list with non-string entries".to_owned(),
            other => {
                let kind = match other {
                    Value::Bool(_) => "boolean",
                    Value::Number(_) => "number",
                    Value::String(_) => "string",
                    _ => "object",
                };
                format!("{kind} {}", stringify(other)?)
            }
        };
        problems.push(format!(
            "requires.{key} must be an array of strings (got {got})"
        ));
    }
    Ok(problems)
}

/// The strings of a list that passed the shape check.
fn list(requires: &Value, key: &str) -> Vec<String> {
    member(requires, key)
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str().map(sb_js::JsString::to_string_lossy))
        .collect()
}

/// Checks all requirement gates of a skill. `requires` is the frontmatter's value as it is.
pub async fn check_gates(
    world: &GateWorld,
    requires: Option<&Value>,
    config: Option<&Object>,
    active_skill_names: Option<&HashSet<String>>,
) -> Result<GateResult, SkillError> {
    let passed = |passed: bool, reasons: Vec<String>| GateResult {
        passed,
        reasons,
        unevaluated: None,
    };
    let Some(requires) = requires.filter(|r| truthy(r)) else {
        return Ok(passed(true, Vec::new()));
    };
    let shape_problems = requirement_shape_problems(requires)?;
    if !shape_problems.is_empty() {
        return Ok(passed(false, shape_problems));
    }

    let reasons = Rc::new(RefCell::new(Vec::new()));
    let mut unevaluated = Vec::new();

    let bins = list(requires, "bins");
    if !bins.is_empty() {
        let windows = world.host.platform() == "win32";
        let which = if windows { "where" } else { "which" };
        // Every lookup starts before the first one is heard from; reasons come in the order
        // the lookups end.
        let checks = bins
            .into_iter()
            .map(|bin| {
                let host = world.host.clone();
                let reasons = reasons.clone();
                start(async move {
                    let args = if windows {
                        vec!["/q".to_owned(), bin.clone()]
                    } else {
                        vec![bin.clone()]
                    };
                    let found =
                        exec_file_no_throw_with(host, which, &args, None, Some(&[]), None).await?;
                    if found.exit_code != 0 {
                        reasons
                            .borrow_mut()
                            .push(format!("Required binary not found: {bin}"));
                    }
                    Ok::<(), sb_proc::host::ProcError>(())
                })
            })
            .collect();
        try_all(checks).await?;
    }

    let mut reasons = reasons.take();
    for key in list(requires, "env") {
        if world.env.get(&key).is_none_or(|v| v.is_empty()) {
            reasons.push(format!("Required environment variable not set: {key}"));
        }
    }

    let paths = list(requires, "config");
    if !paths.is_empty() {
        match config {
            None => unevaluated.push(format!(
                "Config gate not evaluated (no config object supplied): {}",
                paths.join(", ")
            )),
            Some(config) => {
                for path in paths {
                    if !resolve_dot_path(config, &path) {
                        reasons.push(format!("Required config key missing: {path}"));
                    }
                }
            }
        }
    }

    let skills = list(requires, "skills");
    if !skills.is_empty() {
        match active_skill_names {
            // A dependency nobody looked at is shown, not failed.
            None => unevaluated.push(format!(
                "Skill dependency gate not evaluated (caller tracks no active skills): {}",
                skills.join(", ")
            )),
            Some(active) => {
                for name in skills {
                    if !active.contains(&name) {
                        reasons.push(format!("Required skill \"{name}\" is not active"));
                    }
                }
            }
        }
    }

    Ok(GateResult {
        passed: reasons.is_empty(),
        reasons,
        unevaluated: (!unevaluated.is_empty()).then_some(unevaluated),
    })
}

/// The members every plain object inherits: each is there, and none is null.
pub(crate) const OBJECT_MEMBERS: [&str; 12] = [
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
    "__proto__",
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

/// What an array inherits before that, its own `length` included.
const ARRAY_MEMBERS: [&str; 38] = [
    "at",
    "concat",
    "copyWithin",
    "entries",
    "every",
    "fill",
    "filter",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "flat",
    "flatMap",
    "forEach",
    "includes",
    "indexOf",
    "join",
    "keys",
    "lastIndexOf",
    "length",
    "map",
    "pop",
    "push",
    "reduce",
    "reduceRight",
    "reverse",
    "shift",
    "slice",
    "some",
    "sort",
    "splice",
    "toReversed",
    "toSorted",
    "toSpliced",
    "unshift",
    "values",
    "with",
    "constructor",
];

/// What a step down the path landed on.
enum At<'a> {
    Value(&'a Value),
    Object(&'a Object),
    ObjectPrototype,
    ArrayPrototype,
    /// The array's length, an inherited member: something, with nothing below it.
    Leaf,
    Nothing,
}

/// Whether the leaf of the dot-separated `path` is there and not null.
fn resolve_dot_path(config: &Object, path: &str) -> bool {
    let mut current = At::Object(config);
    for segment in path.split('.') {
        let inherited = || match segment {
            "__proto__" => At::ObjectPrototype,
            _ if OBJECT_MEMBERS.contains(&segment) => At::Leaf,
            _ => At::Nothing,
        };
        current = match current {
            At::Object(o) | At::Value(Value::Object(o)) => {
                o.get(segment).map_or_else(inherited, At::Value)
            }
            At::Value(Value::Array(items)) => match segment.parse::<usize>() {
                Ok(i) if i.to_string() == segment => items.get(i).map_or(At::Nothing, At::Value),
                _ if segment == "__proto__" => At::ArrayPrototype,
                _ if ARRAY_MEMBERS.contains(&segment) => At::Leaf,
                _ => inherited(),
            },
            At::ArrayPrototype if ARRAY_MEMBERS.contains(&segment) => At::Leaf,
            At::ArrayPrototype => inherited(),
            // The end of the chain: its own prototype is null.
            At::ObjectPrototype if segment == "__proto__" => At::Nothing,
            At::ObjectPrototype => inherited(),
            _ => return false,
        };
    }
    !matches!(
        current,
        At::Nothing | At::Value(Value::Undefined | Value::Null)
    )
}
