//! `skills/frontmatter-parser.ts`: the restricted YAML of a SKILL.md frontmatter.
//!
//! Top-level `key: value`, `[a, "b"]` arrays and one level of two-space nesting; no multiline
//! values, anchors or flow mappings.

use sb_js::json::{Object, Value};
use sb_js::{Regex, trim};

/// `ParsedFrontmatter`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedFrontmatter {
    /// The object's own properties.
    pub data: Object,
    /// What `__proto__: …` made the object inherit from.
    pub proto: Option<Object>,
    pub content: String,
}

impl ParsedFrontmatter {
    /// `data[key]`, inherited properties included.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.data
            .get(key)
            .or_else(|| self.proto.as_ref().and_then(|p| p.get(key)))
    }
}

const FENCE: &str = "---";

/// Splits `raw` into the parsed frontmatter and what follows the closing fence.
pub fn parse_frontmatter(raw: &str) -> ParsedFrontmatter {
    let whole = || ParsedFrontmatter {
        data: Object::new(),
        proto: None,
        content: raw.to_owned(),
    };
    let lines: Vec<&str> = raw.split('\n').collect();
    if lines.first().map(|l| trim(l)) != Some(FENCE) {
        return whole();
    }
    let Some(close) = (1..lines.len()).find(|&i| lines.get(i).is_some_and(|l| trim(l) == FENCE))
    else {
        return whole();
    };
    let (data, proto) = parse_yaml_subset(lines.get(1..close).unwrap_or_default());
    let content = lines.get(close + 1..).unwrap_or_default().join("\n");
    ParsedFrontmatter {
        data,
        proto,
        content,
    }
}

struct Patterns {
    top: Regex,
    indented: Regex,
    child: Regex,
    number: Regex,
}

/// `None` only if one of the constant patterns did not compile.
fn patterns() -> Option<Patterns> {
    Some(Patterns {
        top: Regex::new(r"^(\w[\w-]*):\s*(.*)", "").ok()?,
        indented: Regex::new(r"^ {2}\w", "").ok()?,
        child: Regex::new(r"^\s+(\w[\w-]*):\s*(.*)", "").ok()?,
        number: Regex::new(r"^-?\d+(\.\d+)?$", "").ok()?,
    })
}

/// The groups 1 and 2 of a match.
fn key_value(re: &mut Regex, line: &str) -> Option<(String, String)> {
    let found = re.exec(line).ok().flatten()?;
    let group = |i: usize| found.groups.get(i).cloned().flatten().unwrap_or_default();
    Some((group(1), group(2)))
}

fn parse_yaml_subset(lines: &[&str]) -> (Object, Option<Object>) {
    let mut result = Object::new();
    let mut proto = None;
    let Some(mut re) = patterns() else {
        return (result, proto);
    };
    // Assigning `__proto__` sets the prototype where the value is an object, and does nothing
    // for any other value.
    let mut assign = |result: &mut Object, key: String, value: Value| {
        if key != "__proto__" {
            result.insert(key.as_str(), value);
        } else if let Value::Object(object) = &value {
            proto = Some(object.clone());
        } else if matches!(value, Value::Array(_)) {
            proto = None;
        }
    };
    let mut i = 0;
    while let Some(&line) = lines.get(i) {
        if trim(line).is_empty() {
            i += 1;
            continue;
        }
        let Some((key, value)) = key_value(&mut re.top, line) else {
            i += 1;
            continue;
        };
        let value = trim(&value).to_owned();
        if value.is_empty() {
            let mut nested = Object::new();
            i += 1;
            while let Some(&child) = lines.get(i) {
                if !re.indented.test(child).unwrap_or(false) {
                    break;
                }
                let Some((child_key, child_value)) = key_value(&mut re.child, child) else {
                    break;
                };
                if child_key != "__proto__" {
                    let parsed = parse_value(&mut re.number, trim(&child_value));
                    nested.insert(child_key.as_str(), parsed);
                }
                i += 1;
            }
            assign(&mut result, key, Value::Object(nested));
        } else {
            let parsed = parse_value(&mut re.number, &value);
            assign(&mut result, key, parsed);
            i += 1;
        }
    }
    (result, proto)
}

/// A value between double quotes, without them.
fn unquoted(text: &str) -> Option<&str> {
    text.strip_prefix('"')?.strip_suffix('"')
}

fn parse_value(number: &mut Regex, raw: &str) -> Value {
    let trimmed = trim(raw);
    if let Some(inner) = trimmed.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        return parse_json_array(inner);
    }
    if let Some(inner) = unquoted(trimmed) {
        return Value::from(inner);
    }
    match trimmed {
        "true" => return Value::Bool(true),
        "false" => return Value::Bool(false),
        _ => {}
    }
    if number.test(trimmed).unwrap_or(false) {
        return Value::Number(sb_js::number::to_number(trimmed));
    }
    Value::from(trimmed)
}

/// `["a", "b"]` or `[a, b]`, without the brackets.
fn parse_json_array(inner: &str) -> Value {
    let inner = trim(inner);
    if inner.is_empty() {
        return Value::Array(Vec::new());
    }
    Value::Array(
        inner
            .split(',')
            .map(|item| {
                let t = trim(item);
                Value::from(unquoted(t).unwrap_or(t))
            })
            .collect(),
    )
}
