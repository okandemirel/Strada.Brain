//! `JSON.parse`, with the message V8 gives for each mistake.

use super::{Object, Value};
use crate::JsString;
use crate::error::{JsError, syntax_error};

/// The nesting at which what recurses is refused: `JSON.stringify` with an indent, which Node
/// gives up on between 5,000 and 10,000 levels, and the conversion to serde. Node 26 parses any
/// depth, and writes plain arrays and objects of any depth without an indent.
pub const MAX_DEPTH: usize = 5_000;

/// `JSON.parse(text)`.
pub fn parse(text: &str) -> Result<Value, JsError> {
    let units: Vec<u16> = text.encode_utf16().collect();
    Parser::new(&units).document()
}

/// `JSON.parse` of text that may hold lone surrogates.
pub fn parse_js(text: &JsString) -> Result<Value, JsError> {
    Parser::new(text.units()).document()
}

/// [`parse_js`], with the message as V8's string has it: what it quotes of the text is not put
/// through UTF-8, so a lone surrogate stays one.
pub fn parse_js_worded(text: &JsString) -> Result<Value, JsString> {
    let mut parser = Parser::new(text.units());
    parser
        .document()
        .map_err(|error| match parser.worded.take() {
            Some(units) => JsString::from_units(units),
            None => JsString::from(error.message.as_str()),
        })
}

/// An array or object still being read, with the key its next value goes under.
enum Open {
    Array(Vec<Value>),
    Object(Object, JsString),
}

/// A part of a message: V8's words, or units of the text.
enum Piece<'a> {
    Words(&'a str),
    Quoted(&'a [u16]),
}

struct Parser<'a> {
    units: &'a [u16],
    at: usize,
    /// The last message that quotes the text, in the text's own units.
    worded: std::cell::Cell<Option<Vec<u16>>>,
}

const QUOTE: u16 = b'"' as u16;

fn is(unit: Option<u16>, c: u8) -> bool {
    unit == Some(u16::from(c))
}

fn is_digit(unit: Option<u16>) -> bool {
    unit.is_some_and(|u| (u16::from(b'0')..=u16::from(b'9')).contains(&u))
}

impl<'a> Parser<'a> {
    fn new(units: &'a [u16]) -> Self {
        Self {
            units,
            at: 0,
            worded: std::cell::Cell::default(),
        }
    }

    fn peek(&self) -> Option<u16> {
        self.units.get(self.at).copied()
    }

    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(0x20 | 0x09 | 0x0A | 0x0D)) {
            self.at += 1;
        }
    }

    fn take(&mut self, c: u8) -> bool {
        self.skip_space();
        let found = is(self.peek(), c);
        if found {
            self.at += 1;
        }
        found
    }

    /// `<what> at position P (line L column C)`.
    fn at_position(&self, what: &str) -> JsError {
        let (mut line, mut column) = (1, 1);
        let mut before = self.units.iter().take(self.at).peekable();
        while let Some(&u) = before.next() {
            if u == u16::from(b'\r') && before.peek() == Some(&&u16::from(b'\n')) {
                continue;
            }
            if u == u16::from(b'\r') || u == u16::from(b'\n') {
                (line, column) = (line + 1, 1);
            } else {
                column += 1;
            }
        }
        syntax_error(format!(
            "{what} at position {} (line {line} column {column})",
            self.at
        ))
    }

    /// The error for a unit that cannot stand here.
    fn unexpected(&self) -> JsError {
        let Some(unit) = self.peek() else {
            return syntax_error("Unexpected end of JSON input".to_owned());
        };
        if is_digit(Some(unit)) || is(Some(unit), b'-') {
            return self.at_position("Unexpected number in JSON");
        }
        if unit == QUOTE {
            return self.at_position("Unexpected string in JSON");
        }
        let all = self.units;
        let special = ["NaN", "Infinity", "undefined", "[object Object]"];
        if special
            .iter()
            .any(|s| all.iter().copied().eq(s.encode_utf16()))
        {
            return self.quoting(&[
                Piece::Words("\""),
                Piece::Quoted(all),
                Piece::Words("\" is not valid JSON"),
            ]);
        }
        // V8 quotes the whole text when it is short, else ten units each side of the mistake.
        const CONTEXT: usize = 10;
        let (from, to, lead, tail) = if all.len() <= 2 * CONTEXT {
            (0, all.len(), "", "")
        } else if self.at < CONTEXT {
            (0, self.at + CONTEXT, "", "...")
        } else if self.at >= all.len() - CONTEXT {
            (self.at - CONTEXT, all.len(), "...", "")
        } else {
            (self.at - CONTEXT, self.at + CONTEXT, "...", "...")
        };
        self.quoting(&[
            Piece::Words("Unexpected token '"),
            Piece::Quoted(std::slice::from_ref(&unit)),
            Piece::Words(&format!("', {lead}\"")),
            Piece::Quoted(all.get(from..to).unwrap_or_default()),
            Piece::Words(&format!("\"{tail} is not valid JSON")),
        ])
    }

    /// The `SyntaxError` of a message that quotes the text.
    fn quoting(&self, pieces: &[Piece<'_>]) -> JsError {
        let units: Vec<u16> = pieces
            .iter()
            .flat_map(|piece| match piece {
                Piece::Words(words) => words.encode_utf16().collect::<Vec<_>>(),
                Piece::Quoted(units) => units.to_vec(),
            })
            .collect();
        let error = syntax_error(String::from_utf16_lossy(&units));
        self.worded.set(Some(units));
        error
    }

    fn document(&mut self) -> Result<Value, JsError> {
        let value = self.value()?;
        self.skip_space();
        if self.peek().is_some() {
            return Err(self.at_position("Unexpected non-whitespace character after JSON"));
        }
        Ok(value)
    }

    /// One value, without recursion: open arrays and objects wait on a stack.
    fn value(&mut self) -> Result<Value, JsError> {
        let mut open: Vec<Open> = Vec::new();
        loop {
            self.skip_space();
            let mut value = match self.peek().and_then(|u| u8::try_from(u).ok()) {
                Some(b'[') => {
                    self.at += 1;
                    if self.take(b']') {
                        Value::Array(Vec::new())
                    } else {
                        open.push(Open::Array(Vec::new()));
                        continue;
                    }
                }
                Some(b'{') => {
                    self.at += 1;
                    if self.take(b'}') {
                        Value::Object(Object::new())
                    } else {
                        let key = self.key("Expected property name or '}' in JSON")?;
                        open.push(Open::Object(Object::new(), key));
                        continue;
                    }
                }
                Some(b'"') => Value::String(self.string()?),
                Some(b'-' | b'0'..=b'9') => Value::Number(self.number()?),
                Some(b't') => self.literal("true", Value::Bool(true))?,
                Some(b'f') => self.literal("false", Value::Bool(false))?,
                Some(b'n') => self.literal("null", Value::Null)?,
                _ => return Err(self.unexpected()),
            };
            // Put the value into what is open, closing every level that ends after it.
            loop {
                match open.pop() {
                    None => return Ok(value),
                    Some(Open::Array(mut items)) => {
                        items.push(value);
                        if self.take(b',') {
                            open.push(Open::Array(items));
                            break;
                        }
                        if !self.take(b']') {
                            return Err(
                                self.at_position("Expected ',' or ']' after array element in JSON")
                            );
                        }
                        value = Value::Array(items);
                    }
                    Some(Open::Object(mut object, key)) => {
                        object.insert(key, value);
                        if self.take(b',') {
                            let key = self.key("Expected double-quoted property name in JSON")?;
                            open.push(Open::Object(object, key));
                            break;
                        }
                        if !self.take(b'}') {
                            return Err(self
                                .at_position("Expected ',' or '}' after property value in JSON"));
                        }
                        value = Value::Object(object);
                    }
                }
            }
        }
    }

    /// `"name":`.
    fn key(&mut self, expected: &str) -> Result<JsString, JsError> {
        self.skip_space();
        if self.peek() != Some(QUOTE) {
            return Err(self.at_position(expected));
        }
        let key = self.string()?;
        if !self.take(b':') {
            return Err(self.at_position("Expected ':' after property name in JSON"));
        }
        Ok(key)
    }

    fn literal(&mut self, word: &str, value: Value) -> Result<Value, JsError> {
        for expected in word.encode_utf16() {
            if self.peek() != Some(expected) {
                return Err(self.unexpected());
            }
            self.at += 1;
        }
        Ok(value)
    }

    fn string(&mut self) -> Result<JsString, JsError> {
        self.at += 1;
        let mut out = Vec::new();
        loop {
            let Some(unit) = self.peek() else {
                return Err(self.at_position("Unterminated string in JSON"));
            };
            match unit {
                QUOTE => {
                    self.at += 1;
                    return Ok(JsString::from_units(out));
                }
                0x5C => {
                    self.at += 1;
                    out.push(self.escape()?);
                }
                0..=0x1F => {
                    return Err(self.at_position("Bad control character in string literal in JSON"));
                }
                _ => {
                    out.push(unit);
                    self.at += 1;
                }
            }
        }
    }

    /// The unit of the escape after a backslash.
    fn escape(&mut self) -> Result<u16, JsError> {
        let Some(unit) = self.peek() else {
            return Err(syntax_error("Unexpected end of JSON input".to_owned()));
        };
        // V8 rejects a backslash before anything past Latin-1 as a stray token.
        let Ok(byte) = u8::try_from(unit) else {
            return Err(self.unexpected());
        };
        let simple = match byte {
            b'"' => b'"',
            b'\\' => b'\\',
            b'/' => b'/',
            b'b' => 8,
            b'f' => 12,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'u' => {
                let mut code = 0;
                for _ in 0..4 {
                    self.at += 1;
                    let digit = self
                        .peek()
                        .and_then(|u| char::from_u32(u32::from(u)))
                        .and_then(|c| c.to_digit(16));
                    let Some(digit) = digit else {
                        return Err(self.at_position("Bad Unicode escape in JSON"));
                    };
                    code = code * 16 + digit;
                }
                self.at += 1;
                return Ok(u16::try_from(code).unwrap_or_default());
            }
            _ => return Err(self.at_position("Bad escaped character in JSON")),
        };
        self.at += 1;
        Ok(u16::from(simple))
    }

    fn digits(&mut self) -> usize {
        let start = self.at;
        while is_digit(self.peek()) {
            self.at += 1;
        }
        self.at - start
    }

    fn number(&mut self) -> Result<f64, JsError> {
        let start = self.at;
        if is(self.peek(), b'-') {
            self.at += 1;
            if !is_digit(self.peek()) {
                return Err(self.at_position("No number after minus sign in JSON"));
            }
        }
        if is(self.peek(), b'0') {
            self.at += 1;
            if is_digit(self.peek()) {
                return Err(self.at_position("Unexpected number in JSON"));
            }
        } else {
            self.digits();
        }
        if is(self.peek(), b'.') {
            self.at += 1;
            if self.digits() == 0 {
                return Err(self.at_position("Unterminated fractional number in JSON"));
            }
        }
        if is(self.peek(), b'e') || is(self.peek(), b'E') {
            self.at += 1;
            if is(self.peek(), b'+') || is(self.peek(), b'-') {
                self.at += 1;
            }
            if self.digits() == 0 {
                return Err(self.at_position("Exponent part is missing a number in JSON"));
            }
        }
        let text = String::from_utf16_lossy(self.units.get(start..self.at).unwrap_or_default());
        Ok(text.parse().unwrap_or(f64::NAN))
    }
}
