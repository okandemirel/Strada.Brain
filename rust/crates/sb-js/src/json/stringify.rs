//! `JSON.stringify`, without recursion: open arrays and objects wait on a stack.

use super::{MAX_DEPTH, Value};
use crate::JsString;
use crate::error::{JsError, range_error};
use crate::number::number_to_string;

/// `JSON.stringify(value)`. A top-level `Undefined` gives the text `undefined`, as a template
/// literal would show JavaScript's result.
pub fn stringify(value: &Value) -> Result<String, JsError> {
    stringify_pretty(value, "")
}

/// `JSON.stringify(value, null, indent)`; only the first ten units of `indent` count. For
/// `JSON.stringify(v, null, 2)` pass two spaces.
pub fn stringify_pretty(value: &Value, indent: &str) -> Result<String, JsError> {
    let mut writer = Writer {
        out: String::new(),
        gap: crate::slice16(indent, 0, Some(10)).into_owned(),
        open: Vec::new(),
    };
    writer.value(value)?;
    while writer.step()? {}
    Ok(writer.out)
}

/// What is left to write of an array or object, and whether anything was.
struct Open<'a> {
    rest: Rest<'a>,
    any: bool,
}

enum Rest<'a> {
    Items(std::slice::Iter<'a, Value>),
    Entries(Box<dyn Iterator<Item = (&'a JsString, &'a Value)> + 'a>),
}

struct Writer<'a> {
    out: String,
    gap: String,
    open: Vec<Open<'a>>,
}

impl<'a> Writer<'a> {
    /// Writes a scalar, or the opening of an array or object.
    fn value(&mut self, value: &'a Value) -> Result<(), JsError> {
        match value {
            Value::Undefined => self.out.push_str("undefined"),
            Value::Null => self.out.push_str("null"),
            Value::Bool(b) => self.out.push_str(if *b { "true" } else { "false" }),
            Value::Number(n) if n.is_finite() => self.out.push_str(&number_to_string(*n)),
            Value::Number(_) => self.out.push_str("null"),
            Value::String(s) => self.string(s),
            Value::Array(items) => self.begin('[', Rest::Items(items.iter()))?,
            Value::Object(object) => {
                self.begin('{', Rest::Entries(Box::new(object.iter())))?;
            }
        }
        Ok(())
    }

    fn begin(&mut self, bracket: char, rest: Rest<'a>) -> Result<(), JsError> {
        // Without an indent Node writes plain arrays and objects from a list, at any depth.
        if !self.gap.is_empty() && self.open.len() >= MAX_DEPTH {
            return Err(range_error("Maximum call stack size exceeded"));
        }
        self.out.push(bracket);
        self.open.push(Open { rest, any: false });
        Ok(())
    }

    /// Writes the next item of the innermost array or object, or closes it.
    fn step(&mut self) -> Result<bool, JsError> {
        let level = self.open.len();
        let Some(top) = self.open.last_mut() else {
            return Ok(false);
        };
        let (next, close) = match &mut top.rest {
            Rest::Items(items) => (items.next().map(|v| (None, v)), ']'),
            Rest::Entries(entries) => (
                entries
                    .find(|(_, v)| **v != Value::Undefined)
                    .map(|(k, v)| (Some(k), v)),
                '}',
            ),
        };
        let Some((key, item)) = next else {
            if top.any {
                self.new_line(level - 1);
            }
            self.out.push(close);
            self.open.pop();
            return Ok(true);
        };
        if std::mem::replace(&mut top.any, true) {
            self.out.push(',');
        }
        self.new_line(level);
        if let Some(key) = key {
            self.string(key);
            self.out.push(':');
            if !self.gap.is_empty() {
                self.out.push(' ');
            }
        }
        match item {
            Value::Undefined => self.out.push_str("null"),
            item => self.value(item)?,
        }
        Ok(true)
    }

    fn new_line(&mut self, level: usize) {
        if !self.gap.is_empty() {
            self.out.push('\n');
            for _ in 0..level {
                self.out.push_str(&self.gap);
            }
        }
    }

    /// `QuoteJSONString`: a lone surrogate is written `\udxxx`.
    fn string(&mut self, s: &JsString) {
        self.out.push('"');
        for c in char::decode_utf16(s.units().iter().copied()) {
            match c {
                Ok('"') => self.out.push_str("\\\""),
                Ok('\\') => self.out.push_str("\\\\"),
                Ok('\u{8}') => self.out.push_str("\\b"),
                Ok('\t') => self.out.push_str("\\t"),
                Ok('\n') => self.out.push_str("\\n"),
                Ok('\u{C}') => self.out.push_str("\\f"),
                Ok('\r') => self.out.push_str("\\r"),
                Ok(c) if c < ' ' => self.escape(u32::from(c)),
                Ok(c) => self.out.push(c),
                Err(lone) => self.escape(u32::from(lone.unpaired_surrogate())),
            }
        }
        self.out.push('"');
    }

    fn escape(&mut self, unit: u32) {
        use std::fmt::Write;
        // Writing to a String cannot fail.
        let _ = write!(self.out, "\\u{unit:04x}");
    }
}
