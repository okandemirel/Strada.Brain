//! C# text as UTF-16 units: literals written, literals and comments blanked, brackets, tokens.

use sb_js::{DepthGuard, JsError, JsString, number::number_to_string};

use crate::campaign::scope_types::AcceptanceCheckBody;

use super::super::AcceptanceFilesError;

/// The ASCII character a unit is, or NUL for any other.
pub(in super::super) fn ascii(unit: u16) -> char {
    u8::try_from(unit)
        .ok()
        .filter(u8::is_ascii)
        .map_or('\0', char::from)
}

pub(in super::super) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `check[key]` for each part of a body, in the order the parts are read.
pub(in super::super) fn check_parts(
    check: &AcceptanceCheckBody,
) -> [(&'static str, Option<&JsString>); 4] {
    [
        ("setup", check.setup.as_ref()),
        ("act", check.act.as_ref()),
        ("observe", check.observe.as_ref()),
        ("body", check.body.as_ref()),
    ]
}

/// `text.split(/\r\n|[\r\n\u0085\u2028\u2029]/)`: every character C# ends a line on.
pub(in super::super) fn split_cs_lines(text: &[u16]) -> Vec<&[u16]> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < text.len() {
        let width = match text[i] {
            0x0d if text.get(i + 1) == Some(&0x0a) => 2,
            0x0a | 0x0d | 0x85 | 0x2028 | 0x2029 => 1,
            _ => 0,
        };
        if width == 0 {
            i += 1;
            continue;
        }
        lines.push(&text[start..i]);
        i += width;
        start = i;
    }
    lines.push(&text[start..]);
    lines
}

pub(in super::super) fn cs_string(text: &[u16]) -> Vec<u16> {
    let mut out = units("\"");
    for &unit in text {
        match unit {
            0x5c => out.extend(units("\\\\")),
            0x22 => out.extend(units("\\\"")),
            0x0a => out.extend(units("\\n")),
            0x0d => out.extend(units("\\r")),
            0x09 => out.extend(units("\\t")),
            0..0x20 | 0x7f | 0x85 | 0x2028 | 0x2029 | 0x202a..=0x202e | 0x2066..=0x2069 => {
                out.extend(units(&format!("\\u{unit:04x}")));
            }
            _ => out.push(unit),
        }
    }
    out.push(u16::from(b'"'));
    out
}

/// Text for a `//` comment line: control and bidi-override characters cannot hide or reorder code.
pub(in super::super) fn comment_safe(text: &[u16]) -> Vec<u16> {
    let mut out: Vec<u16> = text
        .iter()
        .map(|&u| match u {
            0..=0x08 | 0x0b..=0x1f | 0x7f | 0x202a..=0x202e | 0x2066..=0x2069 => u16::from(b' '),
            _ => u,
        })
        .collect();
    out.truncate(trimmed_end(&out).len());
    out
}

pub(in super::super) fn trimmed_end(text: &[u16]) -> &[u16] {
    let space = |u: u16| char::from_u32(u32::from(u)).is_some_and(sb_js::is_js_space);
    let end = text.iter().rposition(|&u| !space(u)).map_or(0, |i| i + 1);
    &text[..end]
}

fn leading_space(text: &[u16]) -> usize {
    let space = |u: &u16| char::from_u32(u32::from(*u)).is_some_and(sb_js::is_js_space);
    text.iter().take_while(|u| space(u)).count()
}

pub(in super::super) fn cs_double(value: f64) -> Result<String, AcceptanceFilesError> {
    if !value.is_finite() {
        return Err(AcceptanceFilesError::Refused(format!(
            "a GDD bound must be a finite number, got {}",
            number_to_string(value)
        )));
    }
    // `-0` prints as `0` already.
    Ok(format!("{}d", number_to_string(value)))
}

/// A part of a body, dedented and indented to sit inside a test method.
pub(in super::super) fn indent_part(part: &[u16], indent: &str) -> Vec<Vec<u16>> {
    let mut lines: Vec<&[u16]> = split_cs_lines(part).into_iter().map(trimmed_end).collect();
    let first = lines
        .iter()
        .position(|l| !l.is_empty())
        .unwrap_or(lines.len());
    lines.drain(..first);
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let margin = lines
        .iter()
        .filter(|l| !l.is_empty())
        .map(|l| leading_space(l))
        .min()
        .unwrap_or(0);
    lines
        .iter()
        .map(|l| {
            if l.is_empty() {
                Vec::new()
            } else {
                let mut line = units(indent);
                line.extend_from_slice(&l[margin..]);
                line
            }
        })
        .collect()
}

pub(in super::super) struct CSharpScan {
    /// The source with comments and the text of string and char literals blanked (same length,
    /// same lines).
    pub code: Vec<u16>,
    pub error: Option<&'static str>,
}

struct Scanner<'a> {
    src: &'a [u16],
    out: Vec<u16>,
    error: Option<&'static str>,
    hole_braces: bool,
}

impl Scanner<'_> {
    fn at(&self, i: usize) -> char {
        self.src.get(i).map_or('\0', |&u| ascii(u))
    }

    fn blank(&mut self, from: usize, to: usize) {
        for k in from..to.min(self.out.len()) {
            if self.out[k] != 0x0a && self.out[k] != 0x0d {
                self.out[k] = 0x20;
            }
        }
    }

    fn fail(&mut self, what: &'static str) {
        self.error.get_or_insert(what);
    }

    fn char_literal(&mut self, mut i: usize) -> usize {
        while i < self.src.len() {
            match self.at(i) {
                '\\' => {
                    self.blank(i, i + 2);
                    i += 2;
                    continue;
                }
                '\'' => return i + 1,
                '\n' | '\r' => {
                    self.fail("an unterminated character literal");
                    return i;
                }
                _ => {}
            }
            self.blank(i, i + 1);
            i += 1;
        }
        self.fail("an unterminated character literal");
        i
    }

    fn string_literal(
        &mut self,
        mut i: usize,
        verbatim: bool,
        interpolated: bool,
        depth: &mut DepthGuard,
    ) -> Result<usize, JsError> {
        while i < self.src.len() {
            let c = self.at(i);
            if !verbatim && c == '\\' {
                self.blank(i, i + 2);
                i += 2;
                continue;
            }
            if c == '"' {
                if verbatim && self.at(i + 1) == '"' {
                    self.blank(i, i + 2);
                    i += 2;
                    continue;
                }
                return Ok(i + 1);
            }
            if !verbatim && (c == '\n' || c == '\r') {
                self.fail("an unterminated string");
                return Ok(i);
            }
            if interpolated && c == '{' {
                if self.at(i + 1) == '{' {
                    self.blank(i, i + 2);
                    i += 2;
                    continue;
                }
                if !self.hole_braces {
                    self.blank(i, i + 1);
                }
                i = depth.enter(|deeper| self.code(i + 1, true, deeper))??;
                if !self.hole_braces {
                    self.blank(i, i + 1);
                }
                i += 1;
                continue;
            }
            if interpolated && c == '}' && self.at(i + 1) == '}' {
                self.blank(i, i + 2);
                i += 2;
                continue;
            }
            self.blank(i, i + 1);
            i += 1;
        }
        self.fail("an unterminated string");
        Ok(i)
    }

    /// The length and flags of a string literal's opener at `i`: `"`, `$"`, `@"`, `$@"`, `@$"`.
    fn opener(&self, i: usize) -> Option<(usize, bool, bool)> {
        let (a, b, c) = (self.at(i), self.at(i + 1), self.at(i + 2));
        match (a, b, c) {
            ('$', '@', '"') | ('@', '$', '"') => Some((3, true, true)),
            ('$', '"', _) => Some((2, false, true)),
            ('@', '"', _) => Some((2, true, false)),
            ('"', _, _) => Some((1, false, false)),
            _ => None,
        }
    }

    /// Code until the end, or (in an interpolation hole) until the hole's closing brace, whose
    /// index it returns.
    fn code(&mut self, mut i: usize, hole: bool, depth: &mut DepthGuard) -> Result<usize, JsError> {
        let mut braces = 0_usize;
        let mut parens = 0_isize;
        while i < self.src.len() {
            let c = self.at(i);
            let next = self.at(i + 1);
            if c == '/' && next == '/' {
                let mut end = i;
                while end < self.src.len() && !matches!(self.at(end), '\n' | '\r') {
                    end += 1;
                }
                self.blank(i, end);
                i = end;
                continue;
            }
            if c == '/' && next == '*' {
                let Some(end) = self.find(i + 2, &['*', '/']) else {
                    self.fail("an unterminated /* comment");
                    self.blank(i, self.src.len());
                    return Ok(self.src.len());
                };
                self.blank(i, end + 2);
                i = end + 2;
                continue;
            }
            if let Some((len, verbatim, interpolated)) = self.opener(i) {
                i = self.string_literal(i + len, verbatim, interpolated, depth)?;
                continue;
            }
            if c == '\'' {
                i = self.char_literal(i + 1);
                continue;
            }
            if hole {
                if c == '{' {
                    braces += 1;
                } else if c == '(' {
                    parens += 1;
                } else if c == ')' {
                    parens -= 1;
                } else if c == '}' {
                    if braces == 0 {
                        return Ok(i);
                    }
                    braces -= 1;
                } else if c == ':' && next == ':' {
                    i += 2;
                    continue;
                } else if c == ':' && braces == 0 && parens <= 0 {
                    // A format specifier ("{x:F2}") is text up to the hole's end.
                    let Some(end) = self.find(i, &['}']) else {
                        break;
                    };
                    self.blank(i + 1, end);
                    return Ok(end);
                }
            }
            i += 1;
        }
        if hole {
            self.fail("an unterminated interpolation");
        }
        Ok(i)
    }

    /// `src.indexOf(needle, from)`.
    fn find(&self, from: usize, needle: &[char]) -> Option<usize> {
        (from..self.src.len()).find(|&at| {
            needle
                .iter()
                .enumerate()
                .all(|(k, &c)| self.at(at + k) == c)
        })
    }
}

/// How deep interpolation holes may nest before the walk gives up as V8's stack would.
const HOLE_DEPTH: usize = 2000;

/// Blank comments and literal text so a check reads only code. Interpolation holes stay code;
/// `hole_braces: false` also blanks the braces around them, for a reader that counts blocks.
pub(in super::super) fn scan_csharp(src: &[u16], hole_braces: bool) -> Result<CSharpScan, JsError> {
    let mut scanner = Scanner {
        src,
        out: src.to_vec(),
        error: None,
        hole_braces,
    };
    scanner.code(0, false, &mut DepthGuard::new(HOLE_DEPTH))?;
    Ok(CSharpScan {
        code: scanner.out,
        error: scanner.error,
    })
}

/// Preprocessor lines blanked; for readers of declarations, which take both branches of an `#if`.
pub(in super::super) fn without_directives(code: &[u16]) -> Result<Vec<u16>, JsError> {
    let mut out = code.to_vec();
    for m in re!(r"^[ \t]*#.*$", "gm").all_u(code)? {
        if let Some((start, end)) = m.get(0) {
            out[start..end].fill(0x20);
        }
    }
    Ok(out)
}

fn closer_of(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        _ => None,
    }
}

/// The index of the bracket that closes the one at `open`.
pub(in super::super) fn matching_close(code: &[u16], open: usize) -> Option<usize> {
    let mut stack = Vec::new();
    for (i, &unit) in code.iter().enumerate().skip(open) {
        let c = ascii(unit);
        if let Some(close) = closer_of(c) {
            stack.push(close);
        } else if matches!(c, ')' | ']' | '}') {
            if stack.pop() != Some(c) {
                return None;
            }
            if stack.is_empty() {
                return Some(i);
            }
        }
    }
    None
}

/// Brackets that never close what they did not open and all close.
pub(in super::super) fn balanced(code: &[u16]) -> bool {
    let mut stack = Vec::new();
    for &unit in code {
        let c = ascii(unit);
        if let Some(close) = closer_of(c) {
            stack.push(close);
        } else if matches!(c, ')' | ']' | '}') && stack.pop() != Some(c) {
            return false;
        }
    }
    stack.is_empty()
}

/// Where a `<` that opens a type-argument list closes; `None` for a less-than.
fn type_arguments_end(code: &[u16], open: usize) -> Result<Option<usize>, JsError> {
    let allowed = re!(r"[\w\s.,[\]?]", "");
    let mut depth = 0_isize;
    let mut i = open;
    while i < code.len() {
        match ascii(code[i]) {
            '<' => depth += 1,
            '>' => {
                depth -= 1;
                if depth == 0 {
                    let rest = &code[i + 1..];
                    let after = rest.get(leading_space(rest));
                    let ends = after.is_none_or(|&u| "().,];?>".contains(ascii(u)));
                    return Ok(ends.then_some(i));
                }
            }
            ':' if code.get(i + 1).is_some_and(|&u| ascii(u) == ':') => i += 1,
            _ => {
                if !allowed.test_u(&code[i..=i])? {
                    return Ok(None);
                }
            }
        }
        i += 1;
    }
    Ok(None)
}

/// The text with every balanced bracket's contents blanked, keeping the brackets.
pub(in super::super) fn blank_groups(code: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(code.len());
    let mut i = 0;
    while i < code.len() {
        if closer_of(ascii(code[i])).is_some() {
            let Some(close) = matching_close(code, i) else {
                out.extend_from_slice(&code[i..]);
                return out;
            };
            out.push(code[i]);
            out.resize(out.len() + close - i - 1, 0x20);
            out.push(code[close]);
            i = close + 1;
            continue;
        }
        out.push(code[i]);
        i += 1;
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum SplitOn {
    Commas,
    Operators,
}

/// Split at depth 0: on commas, or on binary operators.
pub(in super::super) fn split_top_level(code: &[u16], on: SplitOn) -> Result<Vec<&[u16]>, JsError> {
    let exponent = re!(r"(?:^|[^\w.])[\d.][\d_.]*[eE]$", "");
    let mut parts = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < code.len() {
        let c = ascii(code[i]);
        if closer_of(c).is_some() {
            i = matching_close(code, i).map_or(code.len(), |close| close + 1);
            continue;
        }
        if c == '<'
            && let Some(end) = type_arguments_end(code, i)?
            && end > 0
        {
            i = end + 1;
            continue;
        }
        if on == SplitOn::Commas {
            if c == ',' {
                parts.push(&code[start..i]);
                start = i + 1;
            }
            i += 1;
            continue;
        }
        let two = [c, code.get(i + 1).map_or('\0', |&u| ascii(u))];
        // `global::Game.X` is one name, not a conditional's colon.
        if matches!(two, ['=', '>'] | ['?', '.'] | ['?', '['] | [':', ':']) {
            i += 2;
            continue;
        }
        if matches!(
            two,
            ['=', '=']
                | ['!', '=']
                | ['<', '=']
                | ['>', '=']
                | ['&', '&']
                | ['|', '|']
                | ['?', '?']
                | ['<', '<']
                | ['>', '>']
        ) {
            parts.push(&code[start..i]);
            i += 2;
            start = i;
            continue;
        }
        // The sign of a literal's exponent (1e-5) is not an operator.
        if matches!(c, '+' | '-') && exponent.test_u(&code[start..i])? {
            i += 1;
            continue;
        }
        if "+-*/%<>&|^?:".contains(c) {
            parts.push(&code[start..i]);
            i += 1;
            start = i;
            continue;
        }
        i += 1;
    }
    parts.push(&code[start..]);
    Ok(parts)
}

/// Identifiers' spelling as the compiler reads it: `\uXXXX` escapes decoded, formatting
/// characters dropped.
pub(in super::super) fn decoded(code: &[u16]) -> Result<Vec<u16>, JsError> {
    let mut out = Vec::with_capacity(code.len());
    let mut i = 0;
    while i < code.len() {
        if let Some((cp, len)) = escape_at(&code[i..]) {
            match cp {
                0..=0xffff => out.push(u16::try_from(cp).unwrap_or_default()),
                0x1_0000..=0x10_ffff => {
                    let v = cp - 0x1_0000;
                    out.push(u16::try_from(0xd800 + (v >> 10)).unwrap_or_default());
                    out.push(u16::try_from(0xdc00 + (v & 0x3ff)).unwrap_or_default());
                }
                _ => out.extend_from_slice(&code[i..i + len]),
            }
            i += len;
            continue;
        }
        out.push(code[i]);
        i += 1;
    }
    re!(r"\p{Cf}", "gu").replace_u(&out, "")
}

/// The code point and length of a `\uXXXX` or `\UXXXXXXXX` escape at the start of `code`.
fn escape_at(code: &[u16]) -> Option<(u32, usize)> {
    if code.first().map(|&u| ascii(u)) != Some('\\') {
        return None;
    }
    let digits = match code.get(1).map(|&u| ascii(u)) {
        Some('u') => 4,
        Some('U') => 8,
        _ => return None,
    };
    let mut cp = 0_u32;
    for &unit in code.get(2..2 + digits)? {
        cp = cp * 16 + ascii(unit).to_digit(16)?;
    }
    Some((cp, 2 + digits))
}

pub(in super::super) struct Token {
    /// The token's text; half a surrogate pair standing alone reads as U+FFFD, which no
    /// comparison here tells apart.
    pub text: String,
    /// An identifier (`@` dropped); a verbatim one (`@class`) is never a keyword.
    pub id: bool,
    pub verbatim: bool,
    /// Whitespace before it: `int?` is a nullable type, `a ? b : c` a conditional.
    pub spaced: bool,
}

/// Code (comments, literal text and directives already blanked) as C# reads its tokens.
pub(in super::super) fn cs_tokens(code: &[u16]) -> Result<Vec<Token>, JsError> {
    let text = decoded(code)?;
    let pattern = re!(
        r"@?[\p{L}\p{Nl}_][\p{L}\p{Nl}\p{Mn}\p{Mc}\p{Nd}\p{Pc}]*|\d[\p{L}\p{Nd}_]*(?:\.\d[\p{L}\p{Nd}_]*)?|::|\?\.|=>|==|!=|<=|>=|&&|\|\||\?\?=?|->|\+\+|--|[-+*/%&|^]=|\S",
        "gu"
    );
    let identifier = re!(r"^@?[\p{L}\p{Nl}_]", "u");
    let mut tokens = Vec::new();
    let mut last = 0;
    for m in pattern.all_u(&text)? {
        let Some((start, end)) = m.get(0) else {
            continue;
        };
        let raw = String::from_utf16_lossy(&text[start..end]);
        let id = identifier.test_u(&text[start..end])?;
        let verbatim = id && raw.starts_with('@');
        tokens.push(Token {
            text: match raw.strip_prefix('@') {
                Some(name) if id => name.to_owned(),
                _ => raw,
            },
            id,
            verbatim,
            spaced: start > last,
        });
        last = end;
    }
    Ok(tokens)
}

/// What a plain object's lookup answers for a name that is not one of its own keys: the
/// inherited members of `Object.prototype`.
pub(in super::super) fn is_prototype_key(name: &str) -> bool {
    matches!(
        name,
        "constructor"
            | "toString"
            | "valueOf"
            | "toLocaleString"
            | "hasOwnProperty"
            | "isPrototypeOf"
            | "propertyIsEnumerable"
            | "__proto__"
            | "__defineGetter__"
            | "__defineSetter__"
            | "__lookupGetter__"
            | "__lookupSetter__"
    )
}
