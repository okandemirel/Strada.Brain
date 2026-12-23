//! `picomatch` 4 as the file watch trigger calls it: `picomatch(pattern)` for a file name and
//! `picomatch(pattern, { dot: true })` for its ignore list. Both patterns are a user's, so the
//! whole grammar is here, extended globs and braces included; no other option is.
//!
//! The parser is the original's, name for name: the expression it writes is what is compared
//! with the oracle, so its shape is kept.

use std::cell::RefCell;

use crate::jsre::RegExp;
use crate::{ErrorKind, JsError, JsString};

const MAX_LENGTH: usize = 65_536;

const DOT_LITERAL: &str = "\\.";
const PLUS_LITERAL: &str = "\\+";
const ONE_CHAR: &str = "(?=.)";

/// The pieces of expression that differ with `windows`.
struct Chars {
    slash: &'static str,
    qmark: &'static str,
    star: &'static str,
    dots_slash: &'static str,
    no_dot: &'static str,
    no_dots: &'static str,
    no_dot_slash: &'static str,
    no_dots_slash: &'static str,
    qmark_no_dot: &'static str,
    start_anchor: &'static str,
}

const POSIX: Chars = Chars {
    slash: "\\/",
    qmark: "[^/]",
    star: "[^/]*?",
    dots_slash: "\\.{1,2}(?:\\/|$)",
    no_dot: "(?!\\.)",
    no_dots: "(?!(?:^|\\/)\\.{1,2}(?:\\/|$))",
    no_dot_slash: "(?!\\.{0,1}(?:\\/|$))",
    no_dots_slash: "(?!\\.{1,2}(?:\\/|$))",
    qmark_no_dot: "[^.\\/]",
    start_anchor: "(?:^|\\/)",
};

const WINDOWS: Chars = Chars {
    slash: "[\\\\/]",
    qmark: "[^\\\\/]",
    star: "[^\\\\/]*?",
    dots_slash: "\\.{1,2}(?:[\\\\/]|$)",
    no_dot: "(?!\\.)",
    no_dots: "(?!(?:^|[\\\\/])\\.{1,2}(?:[\\\\/]|$))",
    no_dot_slash: "(?!\\.{0,1}(?:[\\\\/]|$))",
    no_dots_slash: "(?!\\.{1,2}(?:[\\\\/]|$))",
    qmark_no_dot: "[^.\\\\/]",
    start_anchor: "(?:^|[\\\\/])",
};

const POSIX_CLASSES: [(&str, &str); 14] = [
    ("alnum", "a-zA-Z0-9"),
    ("alpha", "a-zA-Z"),
    ("ascii", "\\x00-\\x7F"),
    ("blank", " \\t"),
    ("cntrl", "\\x00-\\x1F\\x7F"),
    ("digit", "0-9"),
    ("graph", "\\x21-\\x7E"),
    ("lower", "a-z"),
    ("print", "\\x20-\\x7E "),
    ("punct", "\\-!\"#$%&'()\\*+,./:;<=>?@[\\]^_`{|}~"),
    ("space", " \\t\\r\\n\\v\\f"),
    ("upper", "A-Z"),
    ("word", "A-Za-z0-9_"),
    ("xdigit", "A-Fa-f0-9"),
];

type Units = Vec<u16>;

fn u(s: &str) -> Units {
    s.encode_utf16().collect()
}

fn cat(parts: &[&[u16]]) -> Units {
    parts.concat()
}

fn is(unit: Option<u16>, c: char) -> bool {
    unit.map(u32::from) == Some(u32::from(c))
}

fn one_of(unit: u16, set: &str) -> bool {
    set.chars().any(|c| u32::from(c) == u32::from(unit))
}

fn same(units: &[u16], s: &str) -> bool {
    units.iter().copied().eq(s.encode_utf16())
}

fn has(units: &[u16], c: char) -> bool {
    units.iter().any(|&x| u32::from(x) == u32::from(c))
}

/// `utils.escapeRegex`: `[-*+?.^${}(|)[\]]`.
fn escape_regex(units: &[u16]) -> Units {
    let mut out = Vec::with_capacity(units.len());
    for &x in units {
        if one_of(x, "-*+?.^${}(|)[]") {
            out.push(u16::from(b'\\'));
        }
        out.push(x);
    }
    out
}

fn has_regex_chars(units: &[u16]) -> bool {
    units.iter().any(|&x| one_of(x, "-*+?.^${}(|)[]"))
}

/// `s.slice(0, -n)`: with nothing to cut, nothing is left.
fn cut(s: &mut Units, n: usize) {
    if n == 0 {
        s.clear();
    } else {
        s.truncate(s.len().saturating_sub(n));
    }
}

/// `utils.escapeLast`.
fn escape_last(mut input: Units, c: u8) -> Units {
    let c = u16::from(c);
    let mut end = input.len();
    loop {
        let Some(at) = input
            .get(..end)
            .and_then(|s| s.iter().rposition(|&x| x == c))
        else {
            return input;
        };
        if at > 0 && input.get(at - 1) == Some(&u16::from(b'\\')) {
            end = at;
            continue;
        }
        input.insert(at, u16::from(b'\\'));
        return input;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bos,
    Text,
    Slash,
    Dot,
    Dots,
    Qmark,
    Star,
    GlobStar,
    Paren,
    Bracket,
    Brace,
    Comma,
    Plus,
    At,
    MaybeSlash,
    Negate,
}

struct Token {
    kind: Kind,
    value: Units,
    output: Option<Units>,
    prev: usize,
    extglob: bool,
    star: bool,
    posix: bool,
    dots: bool,
    comma: bool,
}

impl Token {
    fn new(kind: Kind, value: Units, output: Option<Units>) -> Self {
        Token {
            kind,
            value,
            output,
            prev: 0,
            extglob: false,
            star: false,
            posix: false,
            dots: false,
            comma: false,
        }
    }

    /// `token.output != null ? token.output : token.value`.
    fn text(&self) -> &[u16] {
        self.output.as_deref().unwrap_or(&self.value)
    }

    fn output_or_empty(&self) -> &[u16] {
        self.output.as_deref().unwrap_or_default()
    }
}

struct Brace {
    token: usize,
    output_index: usize,
    tokens_index: usize,
}

struct ExtGlob {
    kind: Kind,
    close: Units,
    parens: i64,
    output: Units,
    start_index: isize,
    tokens_index: usize,
    inner: Units,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Count {
    Brackets,
    Braces,
    Parens,
}

struct Parser {
    chars: &'static Chars,
    dot: bool,
    input: Units,
    index: isize,
    start: isize,
    output: Units,
    backtrack: bool,
    negated: bool,
    brackets: i64,
    braces_open: i64,
    parens: i64,
    quotes: bool,
    /// Every token made; `tokens` and `prev` point into it, since one can outlive the list.
    all: Vec<Token>,
    tokens: Vec<usize>,
    prev: usize,
    extglobs: Vec<ExtGlob>,
    braces: Vec<Brace>,
    stack: Vec<Count>,
}

/// What `parse` answers: the body of the expression.
struct Parsed {
    output: Units,
    negated: bool,
}

fn too_long(length: usize) -> JsError {
    JsError {
        kind: ErrorKind::SyntaxError,
        message: format!("Input length: {length}, exceeds maximum allowed length: {MAX_LENGTH}"),
    }
}

/// The original walks past the end of such a pattern and never comes back.
fn endless() -> JsError {
    JsError {
        kind: ErrorKind::RangeError,
        message: "picomatch does not finish parsing this pattern".to_owned(),
    }
}

/// `***`, `**/**` and `**/**/**` are read as their short forms.
fn replacement(input: &str) -> &str {
    match input {
        "***" => "*",
        "**/**" | "**/**/**" => "**",
        other => other,
    }
}

fn remove_prefix(input: &str) -> &str {
    input.strip_prefix("./").unwrap_or(input)
}

impl Parser {
    fn globstar(&self) -> Units {
        let guard = if self.dot {
            self.chars.dots_slash
        } else {
            DOT_LITERAL
        };
        u(&format!(
            "(?:(?:(?!{}{guard}).)*?)",
            self.chars.start_anchor
        ))
    }

    fn get(&self, i: isize) -> Option<u16> {
        usize::try_from(i)
            .ok()
            .and_then(|i| self.input.get(i))
            .copied()
    }

    fn peek(&self, n: isize) -> Option<u16> {
        self.get(self.index + n)
    }

    fn advance(&mut self) -> Units {
        self.index += 1;
        self.get(self.index).into_iter().collect()
    }

    fn eos(&self) -> bool {
        usize::try_from(self.index + 1).is_ok_and(|n| n == self.input.len())
    }

    fn remaining(&self) -> &[u16] {
        usize::try_from(self.index + 1)
            .ok()
            .and_then(|from| self.input.get(from..))
            .unwrap_or_default()
    }

    fn token(&self, i: usize) -> &Token {
        // Every index held was handed out by `make`.
        &self.all[i]
    }

    fn token_mut(&mut self, i: usize) -> &mut Token {
        &mut self.all[i]
    }

    fn make(&mut self, token: Token) -> usize {
        self.all.push(token);
        self.all.len() - 1
    }

    fn append(&mut self, text: &[u16]) {
        self.output.extend_from_slice(text);
    }

    fn count(&mut self, which: Count) -> &mut i64 {
        match which {
            Count::Brackets => &mut self.brackets,
            Count::Braces => &mut self.braces_open,
            Count::Parens => &mut self.parens,
        }
    }

    fn increment(&mut self, which: Count) {
        *self.count(which) += 1;
        self.stack.push(which);
    }

    fn decrement(&mut self, which: Count) {
        *self.count(which) -= 1;
        self.stack.pop();
    }

    fn push(&mut self, token: Token) -> usize {
        if self.token(self.prev).kind == Kind::GlobStar {
            let is_brace = self.braces_open > 0 && matches!(token.kind, Kind::Comma | Kind::Brace);
            let is_extglob =
                token.extglob || (!self.extglobs.is_empty() && token.kind == Kind::Paren);
            if !matches!(token.kind, Kind::Slash | Kind::Paren) && !is_brace && !is_extglob {
                let star = u(self.chars.star);
                let prev = self.prev;
                let length = self.token(prev).output_or_empty().len();
                cut(&mut self.output, length);
                let t = self.token_mut(prev);
                t.kind = Kind::Star;
                t.value = u("*");
                t.output = Some(star.clone());
                self.append(&star);
            }
        }
        if token.kind != Kind::Paren
            && let Some(extglob) = self.extglobs.last_mut()
        {
            extglob.inner.extend_from_slice(&token.value);
        }
        if !token.value.is_empty() || token.output.as_ref().is_some_and(|o| !o.is_empty()) {
            let text = token.text().to_vec();
            self.append(&text);
        }
        let prev = self.prev;
        if self.token(prev).kind == Kind::Text && token.kind == Kind::Text {
            let t = self.token_mut(prev);
            let mut output = match &t.output {
                Some(o) if !o.is_empty() => o.clone(),
                _ => t.value.clone(),
            };
            output.extend_from_slice(&token.value);
            t.output = Some(output);
            t.value.extend_from_slice(&token.value);
            return prev;
        }
        let mut token = token;
        token.prev = prev;
        let index = self.make(token);
        self.tokens.push(index);
        self.prev = index;
        index
    }

    fn push_new(&mut self, kind: Kind, value: Units, output: Option<Units>) -> usize {
        self.push(Token::new(kind, value, output))
    }

    fn extglob_open(&mut self, kind: Kind, value: Units) {
        let (open, close) = match kind {
            Kind::Negate => ("(?:(?!(?:", format!(")){})", self.chars.star)),
            Kind::Qmark => ("(?:", ")?".to_owned()),
            Kind::Plus => ("(?:", ")+".to_owned()),
            Kind::Star => ("(?:", ")*".to_owned()),
            _ => ("(?:", ")".to_owned()),
        };
        let extglob = ExtGlob {
            kind,
            close: u(&close),
            parens: self.parens,
            output: self.output.clone(),
            start_index: self.index,
            tokens_index: self.tokens.len(),
            inner: Vec::new(),
        };
        self.increment(Count::Parens);
        let lead = if self.output.is_empty() {
            u(ONE_CHAR)
        } else {
            Vec::new()
        };
        self.push_new(kind, value, Some(lead));
        let paren = self.advance();
        let mut token = Token::new(Kind::Paren, paren, Some(u(open)));
        token.extglob = true;
        self.push(token);
        self.extglobs.push(extglob);
    }

    fn extglob_paren(&mut self, value: Units, output: Units) {
        let mut token = Token::new(Kind::Paren, value, Some(output));
        token.extglob = true;
        self.push(token);
        self.decrement(Count::Parens);
    }

    fn extglob_close(&mut self, extglob: ExtGlob, value: Units) -> Result<(), JsError> {
        let slice = |from: isize, to: isize| -> Units {
            let from = usize::try_from(from).unwrap_or(0);
            let to = usize::try_from(to).unwrap_or(0).min(self.input.len());
            self.input.get(from..to).unwrap_or_default().to_vec()
        };
        let literal = slice(extglob.start_index, self.index + 1);
        let body = slice(extglob.start_index + 2, self.index);
        let analysis = analyze_repeated(&body);
        if matches!(extglob.kind, Kind::Plus | Kind::Star) && analysis.risky {
            let safe = analysis.safe_output.map(|safe| {
                let lead = if extglob.output.is_empty() {
                    u(ONE_CHAR)
                } else {
                    Vec::new()
                };
                cat(&[&lead, &safe])
            });
            let output = safe
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| escape_regex(&literal));
            if let Some(&open) = self.tokens.get(extglob.tokens_index) {
                let t = self.token_mut(open);
                t.kind = Kind::Text;
                t.value = literal;
                t.output = Some(output.clone());
                let rest: Vec<usize> = self
                    .tokens
                    .get(extglob.tokens_index + 1..)
                    .unwrap_or_default()
                    .to_vec();
                for i in rest {
                    let t = self.token_mut(i);
                    t.value = Vec::new();
                    t.output = Some(Vec::new());
                }
                self.output = cat(&[&extglob.output, &output]);
                self.backtrack = true;
            }
            self.extglob_paren(value, Vec::new());
            return Ok(());
        }
        let mut output = extglob.close;
        if extglob.kind == Kind::Negate {
            let mut star = u(self.chars.star);
            let plain = star.clone();
            if extglob.inner.len() > 1 && has(&extglob.inner, '/') {
                star = self.globstar();
            }
            let only_parens = !self.remaining().is_empty()
                && self.remaining().iter().all(|&x| x == u16::from(b')'));
            if star != plain || self.eos() || only_parens {
                output = cat(&[&u(")$))"), &star]);
            }
            if has(&extglob.inner, '*') {
                let rest = self.remaining();
                let extension = matches!(rest.split_first(), Some((&first, tail))
                    if first == u16::from(b'.') && !tail.is_empty()
                        && !tail.iter().any(|&x| one_of(x, "\\/.")));
                if extension {
                    let rest = String::from_utf16_lossy(rest);
                    let expression = parse(&rest, self.dot, self.windows(), false)?.output;
                    output = cat(&[&u(")"), &expression, &u(")"), &star, &u(")")]);
                }
            }
        }
        self.extglob_paren(value, output);
        Ok(())
    }

    fn windows(&self) -> bool {
        std::ptr::eq(self.chars, &WINDOWS)
    }

    /// One turn of the loop.
    fn step(&mut self) -> Result<(), JsError> {
        let mut value = self.advance();
        let first = value.first().copied();
        if first == Some(0) {
            return Ok(());
        }
        if is(first, '\\') {
            let next = self.peek(1);
            if is(next, '/') || is(next, '.') || is(next, ';') {
                return Ok(());
            }
            if next.is_none() {
                value.push(u16::from(b'\\'));
                self.push_new(Kind::Text, value, None);
                return Ok(());
            }
            let slashes = self
                .remaining()
                .iter()
                .take_while(|&&x| x == u16::from(b'\\'))
                .count();
            if slashes > 2 {
                self.index += isize::try_from(slashes).unwrap_or(0);
                if slashes % 2 != 0 {
                    value.push(u16::from(b'\\'));
                }
            }
            value.extend(self.advance());
            if self.brackets == 0 {
                self.push_new(Kind::Text, value, None);
                return Ok(());
            }
        }

        let prev = self.prev;
        let prev_value_is_open = {
            let v = &self.token(prev).value;
            same(v, "[") || same(v, "[^")
        };
        if self.brackets > 0 && (!same(&value, "]") || prev_value_is_open) {
            self.in_bracket(value);
            return Ok(());
        }
        if self.quotes && !same(&value, "\"") {
            let value = escape_regex(&value);
            self.token_mut(prev).value.extend_from_slice(&value);
            self.append(&value);
            return Ok(());
        }
        let single = match value.as_slice() {
            [one] => char::from_u32(u32::from(*one)),
            _ => None,
        };
        match single {
            Some('"') => {
                self.quotes = !self.quotes;
                return Ok(());
            }
            Some('(') => {
                self.increment(Count::Parens);
                self.push_new(Kind::Paren, value, None);
                return Ok(());
            }
            Some(')') => {
                if self
                    .extglobs
                    .last()
                    .is_some_and(|e| self.parens == e.parens + 1)
                    && let Some(extglob) = self.extglobs.pop()
                {
                    return self.extglob_close(extglob, value);
                }
                let output = if self.parens != 0 { u(")") } else { u("\\)") };
                self.push_new(Kind::Paren, value, Some(output));
                self.decrement(Count::Parens);
                return Ok(());
            }
            Some('[') => {
                if !has(self.remaining(), ']') {
                    value.insert(0, u16::from(b'\\'));
                } else {
                    self.increment(Count::Brackets);
                }
                self.push_new(Kind::Bracket, value, None);
                return Ok(());
            }
            Some(']') => {
                self.close_bracket(value);
                return Ok(());
            }
            Some('{') => {
                self.increment(Count::Braces);
                let output_index = self.output.len();
                let tokens_index = self.tokens.len();
                let token = self.push_new(Kind::Brace, value, Some(u("(")));
                self.braces.push(Brace {
                    token,
                    output_index,
                    tokens_index,
                });
                return Ok(());
            }
            Some('}') => {
                self.close_brace(value);
                return Ok(());
            }
            Some('|') => {
                self.push_new(Kind::Text, value, None);
                return Ok(());
            }
            Some(',') => {
                let mut output = value.clone();
                if self.stack.last() == Some(&Count::Braces)
                    && let Some(brace) = self.braces.last().map(|b| b.token)
                {
                    self.token_mut(brace).comma = true;
                    output = u("|");
                }
                self.push_new(Kind::Comma, value, Some(output));
                return Ok(());
            }
            Some('/') => {
                if self.token(prev).kind == Kind::Dot && self.index == self.start + 1 {
                    self.start = self.index + 1;
                    self.output.clear();
                    self.tokens.pop();
                    self.prev = 0;
                    return Ok(());
                }
                let slash = u(self.chars.slash);
                self.push_new(Kind::Slash, value, Some(slash));
                return Ok(());
            }
            Some('.') => {
                if self.braces_open > 0 && self.token(prev).kind == Kind::Dot {
                    let brace = self.braces.last().map(|b| b.token);
                    let t = self.token_mut(prev);
                    if same(&t.value, ".") {
                        t.output = Some(u(DOT_LITERAL));
                    }
                    t.kind = Kind::Dots;
                    let mut output = t.output.take().unwrap_or_default();
                    output.extend_from_slice(&value);
                    t.output = Some(output);
                    t.value.extend_from_slice(&value);
                    if let Some(brace) = brace {
                        self.token_mut(brace).dots = true;
                    }
                    return Ok(());
                }
                let kind = self.token(prev).kind;
                let text =
                    self.braces_open + self.parens == 0 && !matches!(kind, Kind::Bos | Kind::Slash);
                let kind = if text { Kind::Text } else { Kind::Dot };
                self.push_new(kind, value, Some(u(DOT_LITERAL)));
                return Ok(());
            }
            Some('?') => {
                let group = same(&self.token(prev).value, "(");
                if !group && is(self.peek(1), '(') && !is(self.peek(2), '?') {
                    self.extglob_open(Kind::Qmark, value);
                    return Ok(());
                }
                if self.token(prev).kind == Kind::Paren {
                    let next = self.peek(1);
                    let special = next.is_some_and(|x| one_of(x, "!=<:"));
                    let mut output = value.clone();
                    if (same(&self.token(prev).value, "(") && !special)
                        || (is(next, '<') && !has_lookbehind(self.remaining()))
                    {
                        output.insert(0, u16::from(b'\\'));
                    }
                    self.push_new(Kind::Text, value, Some(output));
                    return Ok(());
                }
                let qmark = if !self.dot && matches!(self.token(prev).kind, Kind::Slash | Kind::Bos)
                {
                    self.chars.qmark_no_dot
                } else {
                    self.chars.qmark
                };
                self.push_new(Kind::Qmark, value, Some(u(qmark)));
                return Ok(());
            }
            Some('!') => {
                if is(self.peek(1), '(')
                    && (!is(self.peek(2), '?') || !self.peek(3).is_some_and(|x| one_of(x, "!=<:")))
                {
                    self.extglob_open(Kind::Negate, value);
                    return Ok(());
                }
                if self.index == 0 {
                    self.negate();
                    return Ok(());
                }
            }
            Some('+') => {
                if is(self.peek(1), '(') && !is(self.peek(2), '?') {
                    self.extglob_open(Kind::Plus, value);
                    return Ok(());
                }
                if same(&self.token(prev).value, "(") {
                    self.push_new(Kind::Plus, value, Some(u(PLUS_LITERAL)));
                } else if matches!(
                    self.token(prev).kind,
                    Kind::Bracket | Kind::Paren | Kind::Brace
                ) || self.parens > 0
                {
                    self.push_new(Kind::Plus, value, None);
                } else {
                    self.push_new(Kind::Plus, u(PLUS_LITERAL), None);
                }
                return Ok(());
            }
            Some('@') => {
                if is(self.peek(1), '(') && !is(self.peek(2), '?') {
                    let mut token = Token::new(Kind::At, value, Some(Vec::new()));
                    token.extglob = true;
                    self.push(token);
                } else {
                    self.push_new(Kind::Text, value, None);
                }
                return Ok(());
            }
            _ => {}
        }
        if !same(&value, "*") {
            if same(&value, "$") || same(&value, "^") {
                value.insert(0, u16::from(b'\\'));
            }
            // `REGEX_NON_SPECIAL_CHARS`: the plain run that follows.
            let run: Units = self
                .remaining()
                .iter()
                .copied()
                .take_while(|&x| !one_of(x, "@![].,$*+?^{}()|\\/"))
                .collect();
            self.index += isize::try_from(run.len()).unwrap_or(0);
            value.extend(run);
            self.push_new(Kind::Text, value, None);
            return Ok(());
        }
        self.star(value);
        Ok(())
    }

    fn in_bracket(&mut self, mut value: Units) {
        let prev = self.prev;
        if same(&value, ":") {
            let held = &self.token(prev).value;
            let inner = held.get(1..).unwrap_or_default();
            if has(inner, '[') {
                let has_colon = has(inner, ':');
                let at = held.iter().rposition(|&x| x == u16::from(b'['));
                let found = at.filter(|_| has_colon).and_then(|at| {
                    let name = String::from_utf16_lossy(held.get(at + 2..).unwrap_or_default());
                    let class = POSIX_CLASSES.iter().find(|(n, _)| *n == name)?.1;
                    Some(cat(&[held.get(..at).unwrap_or_default(), &u(class)]))
                });
                self.token_mut(prev).posix = true;
                if let Some(replaced) = found {
                    self.token_mut(prev).value = replaced;
                    self.backtrack = true;
                    self.advance();
                    let bos_empty = self.token(0).output_or_empty().is_empty();
                    if bos_empty && self.tokens.get(1) == Some(&prev) {
                        self.token_mut(0).output = Some(u(ONE_CHAR));
                    }
                    return;
                }
            }
        }
        let held = &self.token(prev).value;
        let open = same(held, "[") || same(held, "[^");
        if (same(&value, "[") && !is(self.peek(1), ':'))
            || (same(&value, "-") && is(self.peek(1), ']'))
        {
            value.insert(0, u16::from(b'\\'));
        }
        if same(&value, "]") && open {
            value.insert(0, u16::from(b'\\'));
        }
        self.token_mut(prev).value.extend_from_slice(&value);
        self.append(&value);
    }

    fn close_bracket(&mut self, mut value: Units) {
        let prev = self.prev;
        let lone = self.token(prev).kind == Kind::Bracket && self.token(prev).value.len() == 1;
        if lone || self.brackets == 0 {
            let output = cat(&[&u("\\"), &value]);
            self.push_new(Kind::Text, value, Some(output));
            return;
        }
        self.decrement(Count::Brackets);
        let inside = self.token(prev).value.get(1..).unwrap_or_default().to_vec();
        if !self.token(prev).posix && inside.first() == Some(&u16::from(b'^')) && !has(&inside, '/')
        {
            value.insert(0, u16::from(b'/'));
        }
        self.token_mut(prev).value.extend_from_slice(&value);
        self.append(&value);
        if has_regex_chars(&inside) {
            return;
        }
        let held = self.token(prev).value.clone();
        let escaped = escape_regex(&held);
        cut(&mut self.output, held.len());
        let both = cat(&[&u("(?:"), &escaped, &u("|"), &held, &u(")")]);
        self.append(&both);
        self.token_mut(prev).value = both;
    }

    fn close_brace(&mut self, mut value: Units) {
        let Some(brace) = self.braces.last() else {
            let output = value.clone();
            self.push_new(Kind::Text, value, Some(output));
            return;
        };
        let (token, output_index, tokens_index) =
            (brace.token, brace.output_index, brace.tokens_index);
        let mut output = u(")");
        if self.token(token).dots {
            let mut range: Vec<Units> = Vec::new();
            let held = self.tokens.clone();
            for &i in held.iter().rev() {
                self.tokens.pop();
                if self.token(i).kind == Kind::Brace {
                    break;
                }
                if self.token(i).kind != Kind::Dots {
                    range.insert(0, self.token(i).value.clone());
                }
            }
            output = expand_range(range);
            self.backtrack = true;
        }
        if !self.token(token).comma && !self.token(token).dots {
            let mut rebuilt = self
                .output
                .get(..output_index)
                .unwrap_or(&self.output)
                .to_vec();
            let t = self.token_mut(token);
            t.value = u("\\{");
            t.output = Some(u("\\{"));
            value = u("\\}");
            output = u("\\}");
            for &i in self.tokens.get(tokens_index..).unwrap_or_default() {
                let t = self.token(i);
                match &t.output {
                    Some(o) if !o.is_empty() => rebuilt.extend_from_slice(o),
                    _ => rebuilt.extend_from_slice(&t.value),
                }
            }
            self.output = rebuilt;
        }
        self.push_new(Kind::Brace, value, Some(output));
        self.decrement(Count::Braces);
        self.braces.pop();
    }

    fn negate(&mut self) {
        let mut count = 1;
        while is(self.peek(1), '!') && (!is(self.peek(2), '(') || is(self.peek(3), '?')) {
            self.advance();
            self.start += 1;
            count += 1;
        }
        if count % 2 == 0 {
            return;
        }
        self.negated = true;
        self.start += 1;
    }

    fn become_star(&mut self, value: &[u16]) {
        let star = u(self.chars.star);
        let prev = self.prev;
        let t = self.token_mut(prev);
        t.kind = Kind::Star;
        t.star = true;
        t.value.extend_from_slice(value);
        t.output = Some(star);
        self.backtrack = true;
    }

    fn become_globstar(&mut self, value: &[u16], output: Units) {
        let prev = self.prev;
        let t = self.token_mut(prev);
        t.kind = Kind::GlobStar;
        t.value.extend_from_slice(value);
        t.output = Some(output);
    }

    fn star(&mut self, value: Units) {
        let prev = self.prev;
        if self.token(prev).kind == Kind::GlobStar || self.token(prev).star {
            self.become_star(&value);
            return;
        }
        if is(self.peek(1), '(') && self.peek(2).is_some_and(|x| x != u16::from(b'?')) {
            self.extglob_open(Kind::Star, value);
            return;
        }
        if self.token(prev).kind == Kind::Star {
            self.double_star(value);
            return;
        }
        let token_output = u(self.chars.star);
        let kind = self.token(prev).kind;
        if self.index == self.start || matches!(kind, Kind::Slash | Kind::Dot) {
            let mut guard = u(if kind == Kind::Dot {
                self.chars.no_dot_slash
            } else if self.dot {
                self.chars.no_dots_slash
            } else {
                self.chars.no_dot
            });
            if !is(self.peek(1), '*') {
                guard.extend(u(ONE_CHAR));
            }
            self.append(&guard);
            let t = self.token_mut(prev);
            let mut output = t.output.take().unwrap_or_default();
            output.extend(guard);
            t.output = Some(output);
        }
        self.push_new(Kind::Star, value, Some(token_output));
    }

    /// The second `*` of a pair.
    fn double_star(&mut self, value: Units) {
        let prev = self.prev;
        let prior = self.token(prev).prev;
        let prior_kind = self.token(prior).kind;
        let before = (prior != 0).then(|| self.token(self.token(prior).prev).kind);
        let is_start = matches!(prior_kind, Kind::Slash | Kind::Bos);
        let after_star = matches!(before, Some(Kind::Star | Kind::GlobStar));
        let is_brace = self.braces_open > 0 && matches!(prior_kind, Kind::Comma | Kind::Brace);
        let is_extglob = !self.extglobs.is_empty() && prior_kind == Kind::Paren;
        if !is_start && prior_kind != Kind::Paren && !is_brace && !is_extglob {
            self.push_new(Kind::Star, value, Some(Vec::new()));
            return;
        }
        let mut rest = self.remaining().to_vec();
        while rest.starts_with(&u("/**")) {
            let after = self.get(self.index + 4);
            if after.is_some() && !is(after, '/') {
                break;
            }
            rest.drain(..3);
            self.index += 3;
        }
        let parens = usize::try_from(self.parens).unwrap_or(0);
        let is_end = self.eos()
            || (parens > 0
                && rest.len() == parens
                && rest.iter().all(|&x| x == u16::from(b')'))
                && !self.extglobs.iter().any(|e| e.kind == Kind::Negate));
        let globstar = self.globstar();
        let slash = u(self.chars.slash);
        if prior_kind == Kind::Bos && self.eos() {
            self.become_globstar(&value, globstar.clone());
            self.output = globstar;
            return;
        }
        let prior_is_inner_slash =
            prior_kind == Kind::Slash && self.token(self.token(prior).prev).kind != Kind::Bos;
        let ends_here = prior_is_inner_slash && !after_star && is_end;
        let goes_on = prior_is_inner_slash && is(rest.first().copied(), '/');
        if ends_here || goes_on {
            let length = self.token(prior).output_or_empty().len()
                + self.token(prev).output_or_empty().len();
            cut(&mut self.output, length);
            let prior_output = cat(&[&u("(?:"), self.token(prior).output_or_empty()]);
            self.token_mut(prior).output = Some(prior_output.clone());
            let output = if ends_here {
                cat(&[&globstar, &u("|$)")])
            } else {
                let end = if rest.len() > 1 { "|$" } else { "" };
                cat(&[&globstar, &slash, &u("|"), &slash, &u(end), &u(")")])
            };
            self.become_globstar(&value, output.clone());
            self.append(&prior_output);
            self.append(&output);
            if !ends_here {
                self.advance();
                self.push_new(Kind::Slash, u("/"), Some(Vec::new()));
            }
            return;
        }
        if prior_kind == Kind::Bos && is(rest.first().copied(), '/') {
            let output = cat(&[&u("(?:^|"), &slash, &u("|"), &globstar, &slash, &u(")")]);
            self.become_globstar(&value, output.clone());
            self.output = output;
            self.advance();
            self.push_new(Kind::Slash, u("/"), Some(Vec::new()));
            return;
        }
        let length = self.token(prev).output_or_empty().len();
        cut(&mut self.output, length);
        self.become_globstar(&value, globstar.clone());
        self.append(&globstar);
    }

    fn finish(mut self) -> Parsed {
        for (which, c) in [
            (Count::Brackets, b'['),
            (Count::Parens, b'('),
            (Count::Braces, b'{'),
        ] {
            while *self.count(which) > 0 {
                let output = std::mem::take(&mut self.output);
                self.output = escape_last(output, c);
                self.decrement(which);
            }
        }
        if matches!(self.token(self.prev).kind, Kind::Star | Kind::Bracket) {
            let output = cat(&[&u(self.chars.slash), &u("?")]);
            self.push_new(Kind::MaybeSlash, Vec::new(), Some(output));
        }
        if self.backtrack {
            let output: Units = self
                .tokens
                .iter()
                .flat_map(|&i| self.token(i).text().iter().copied())
                .collect();
            self.output = output;
        }
        Parsed {
            output: self.output,
            negated: self.negated,
        }
    }
}

/// `/<([!=]|\w+>)/`.
fn has_lookbehind(rest: &[u16]) -> bool {
    let word = |x: u16| u8::try_from(x).is_ok_and(|b| b.is_ascii_alphanumeric() || b == b'_');
    rest.iter().enumerate().any(|(i, &x)| {
        if x != u16::from(b'<') {
            return false;
        }
        let tail = rest.get(i + 1..).unwrap_or_default();
        if tail.first().is_some_and(|&y| one_of(y, "!=")) {
            return true;
        }
        let run = tail.iter().take_while(|&&y| word(y)).count();
        run > 0 && tail.get(run) == Some(&u16::from(b'>'))
    })
}

/// `{a..c}`: a class if the two ends make a legal one, the text itself if they do not.
fn expand_range(mut range: Vec<Units>) -> Units {
    range.sort();
    let joined = range.join(&u16::from(b'-'));
    let value = cat(&[&u("["), &joined, &u("]")]);
    if RegExp::new(&value, "").is_ok() {
        return value;
    }
    let escaped: Vec<Units> = range.iter().map(|v| escape_regex(v)).collect();
    escaped.join(u("..").as_slice())
}

// --- Repeated extended globs -------------------------------------------------------------------

struct Analysis {
    risky: bool,
    safe_output: Option<Units>,
}

/// Reads brackets, quotes and escapes as `splitTopLevel` and `parseRepeatedExtglob` do, and
/// calls `f` with each unit that stands outside them.
struct Scanner {
    bracket: usize,
    quote: bool,
    escaped: bool,
}

impl Scanner {
    fn new() -> Self {
        Scanner {
            bracket: 0,
            quote: false,
            escaped: false,
        }
    }

    /// Whether the unit is free to be a paren or a bar.
    fn free(&mut self, x: u16) -> bool {
        if self.escaped {
            self.escaped = false;
        } else if x == u16::from(b'\\') {
            self.escaped = true;
        } else if x == u16::from(b'"') {
            self.quote = !self.quote;
        } else if !self.quote {
            if x == u16::from(b'[') {
                self.bracket += 1;
            } else if x == u16::from(b']') && self.bracket > 0 {
                self.bracket -= 1;
            } else {
                return self.bracket == 0;
            }
        }
        false
    }
}

fn split_top_level(input: &[u16]) -> Vec<Units> {
    let mut parts = Vec::new();
    let mut paren = 0_usize;
    let mut value = Vec::new();
    let mut scanner = Scanner::new();
    for &x in input {
        if scanner.free(x) {
            if x == u16::from(b'(') {
                paren += 1;
            } else if x == u16::from(b')') && paren > 0 {
                paren -= 1;
            } else if x == u16::from(b'|') && paren == 0 {
                parts.push(std::mem::take(&mut value));
                continue;
            }
        }
        value.push(x);
    }
    parts.push(value);
    parts
}

fn trim(units: &[u16]) -> &[u16] {
    let space = |x: &u16| char::from_u32(u32::from(*x)).is_some_and(crate::is_js_space);
    let start = units.iter().position(|x| !space(x)).unwrap_or(units.len());
    let end = units
        .iter()
        .rposition(|x| !space(x))
        .map_or(start, |i| i + 1);
    units.get(start..end).unwrap_or_default()
}

/// The text of a branch with no operator in it, escapes removed.
fn simple_branch(branch: &[u16]) -> Option<Units> {
    let mut value = trim(branch);
    while value.len() > 3 && value.starts_with(&u("@(")) && value.last() == Some(&u16::from(b')')) {
        let inner = value.get(2..value.len() - 1).unwrap_or_default();
        if inner.iter().any(|&x| one_of(x, "\\()[]{}|")) {
            break;
        }
        value = inner;
    }
    let mut escaped = false;
    for &x in value {
        if escaped {
            escaped = false;
        } else if x == u16::from(b'\\') {
            escaped = true;
        } else if one_of(x, "?*+@!()[]{}") {
            return None;
        }
    }
    // `/\\(.)/g`
    let mut out = Vec::new();
    let mut rest = value.iter().copied().peekable();
    while let Some(x) = rest.next() {
        let line_end = |y: &u16| matches!(y, 0x0a | 0x0d | 0x2028 | 0x2029);
        if x == u16::from(b'\\')
            && let Some(y) = rest.next_if(|y| !line_end(y))
        {
            out.push(y);
        } else {
            out.push(x);
        }
    }
    Some(out)
}

/// `+(...)` or `*(...)` at the start: its type, its body and where it closes.
fn repeated(pattern: &[u16], require_end: bool) -> Option<(u16, &[u16], usize)> {
    let &kind = pattern.first()?;
    if !one_of(kind, "+*") || !is(pattern.get(1).copied(), '(') {
        return None;
    }
    let mut paren = 0_i64;
    let mut scanner = Scanner::new();
    for (i, &x) in pattern.iter().enumerate().skip(1) {
        if !scanner.free(x) {
            continue;
        }
        if x == u16::from(b'(') {
            paren += 1;
        } else if x == u16::from(b')') {
            paren -= 1;
            if paren == 0 {
                if require_end && i != pattern.len() - 1 {
                    return None;
                }
                return Some((kind, pattern.get(2..i).unwrap_or_default(), i));
            }
        }
    }
    None
}

/// The characters of a branch that is only `*(a)*(b)...`.
fn star_sequence(pattern: &[u16]) -> Option<Vec<u16>> {
    let mut index = 0;
    let mut chars = Vec::new();
    while index < pattern.len() {
        let (kind, body, end) = repeated(pattern.get(index..)?, false)?;
        if kind != u16::from(b'*') {
            return None;
        }
        let branches = split_top_level(body);
        let [only] = branches.as_slice() else {
            return None;
        };
        let branch = simple_branch(trim(only))?;
        let [c] = branch.as_slice() else {
            return None;
        };
        chars.push(*c);
        index += end + 1;
    }
    (!chars.is_empty()).then_some(chars)
}

fn recursion(pattern: &[u16]) -> usize {
    let mut depth = 0;
    let mut value = trim(pattern);
    while let Some((_, body, _)) = repeated(value, true) {
        depth += 1;
        value = trim(body);
    }
    depth
}

fn analyze_repeated(body: &[u16]) -> Analysis {
    let risky = Analysis {
        risky: true,
        safe_output: None,
    };
    let branches: Vec<Units> = split_top_level(body)
        .iter()
        .map(|b| trim(b).to_vec())
        .collect();
    if branches.len() > 1 {
        let all_wild = |b: &Units| !b.is_empty() && b.iter().all(|&x| one_of(x, "*?"));
        // Two branches that repeat one character, one of them a prefix of the other.
        let values: Vec<Units> = branches
            .iter()
            .filter_map(|b| simple_branch(b))
            .filter(|v| !v.is_empty())
            .collect();
        let repeats = |v: &Units, c: Option<&u16>| v.iter().all(|x| Some(x) == c);
        let overlap = values.iter().enumerate().any(|(i, a)| {
            values
                .iter()
                .skip(i + 1)
                .any(|b| repeats(a, a.first()) && repeats(b, a.first()))
        });
        if branches.iter().any(Vec::is_empty) || branches.iter().any(all_wild) || overlap {
            return risky;
        }
    }
    let mut safe: Vec<u16> = Vec::new();
    let mut saw_sequence = false;
    let mut combinable = true;
    for branch in &branches {
        if let Some(chars) = star_sequence(branch) {
            saw_sequence = true;
            safe.extend(chars);
            continue;
        }
        if let Some([c]) = simple_branch(branch).as_deref() {
            safe.push(*c);
            continue;
        }
        combinable = false;
        if recursion(branch) > 0 {
            return risky;
        }
    }
    if !saw_sequence {
        return Analysis {
            risky: false,
            safe_output: None,
        };
    }
    if !combinable {
        return risky;
    }
    let mut unique: Vec<u16> = Vec::new();
    for c in safe {
        if !unique.contains(&c) {
            unique.push(c);
        }
    }
    let escaped: Units = unique.iter().flat_map(|&c| escape_regex(&[c])).collect();
    let source = if unique.len() == 1 {
        cat(&[&escaped, &u("*")])
    } else {
        cat(&[&u("["), &escaped, &u("]*")])
    };
    Analysis {
        risky: true,
        safe_output: Some(source),
    }
}

// --- The whole pattern -------------------------------------------------------------------------

/// The pattern with no bracket, brace, group, quote or leading `*` or `!`: escaped in one pass.
fn simple_output(input: &[u16], dot: bool, chars: &Chars) -> Option<Units> {
    let first = input.first().copied();
    if is(first, '*') || is(first, '!') || input.iter().any(|&x| one_of(x, "/()[]{}\"")) {
        return None;
    }
    let qmarks = |n: usize| u(&chars.qmark.repeat(n));
    let word = |x: u16| u8::try_from(x).is_ok_and(|b| b.is_ascii_alphanumeric() || b == b'_');
    let backslash = u16::from(b'\\');
    let mut out: Units = Vec::new();
    let mut backslashes = false;
    let mut i = 0;
    // `/(\\?)((\W)(\3*))/g`
    while let Some(&x) = input.get(i) {
        let escaped = x == backslash && input.get(i + 1).is_some_and(|&y| !word(y));
        let at = if escaped { i + 1 } else { i };
        let Some(&first) = input.get(at).filter(|&&y| !word(y)) else {
            out.push(x);
            i += 1;
            continue;
        };
        let run = input
            .get(at..)
            .unwrap_or_default()
            .iter()
            .take_while(|&&y| y == first)
            .count();
        let rest = run - 1;
        let matched = input.get(i..at + run).unwrap_or_default();
        if first == backslash {
            backslashes = true;
            out.extend_from_slice(matched);
        } else if first == u16::from(b'?') {
            if escaped {
                out.push(backslash);
                out.push(first);
                out.extend(qmarks(rest));
            } else if i == 0 {
                out.extend(u(if dot { chars.qmark } else { chars.qmark_no_dot }));
                out.extend(qmarks(rest));
            } else {
                out.extend(qmarks(run));
            }
        } else if first == u16::from(b'.') {
            out.extend(u(&DOT_LITERAL.repeat(run)));
        } else if first == u16::from(b'*') {
            if escaped {
                out.push(backslash);
                out.push(first);
                if rest > 0 {
                    out.extend(u(chars.star));
                }
            } else {
                out.extend(u(chars.star));
            }
        } else {
            if !escaped {
                out.push(backslash);
            }
            out.extend_from_slice(matched);
        }
        i = at + run;
    }
    if backslashes {
        // `/\\+/g`: a run of an even length becomes two, of an odd length one.
        let mut folded = Vec::with_capacity(out.len());
        let mut run = 0;
        for x in out.into_iter().map(Some).chain([None]) {
            if x == Some(backslash) {
                run += 1;
                continue;
            }
            if run > 0 {
                folded.extend(std::iter::repeat_n(backslash, 2 - run % 2));
                run = 0;
            }
            folded.extend(x);
        }
        out = folded;
    }
    Some(out)
}

fn anchored(body: &[u16], negated: bool) -> Units {
    let wrapped = cat(&[&u("^(?:"), body, &u(")$")]);
    if negated {
        cat(&[&u("^(?!"), &wrapped, &u(").*$")])
    } else {
        wrapped
    }
}

fn parse(input: &str, dot: bool, windows: bool, fastpaths: bool) -> Result<Parsed, JsError> {
    let input = replacement(input);
    let length = crate::len16(input);
    if length > MAX_LENGTH {
        return Err(too_long(length));
    }
    let chars = if windows { &WINDOWS } else { &POSIX };
    let input = u(remove_prefix(input));
    if fastpaths && let Some(output) = simple_output(&input, dot, chars) {
        let wrapped = cat(&[&u("^(?:"), &output, &u(")$")]);
        return Ok(Parsed {
            output: wrapped,
            negated: false,
        });
    }
    let mut parser = Parser {
        chars,
        dot,
        input,
        index: -1,
        start: 0,
        output: Vec::new(),
        backtrack: false,
        negated: false,
        brackets: 0,
        braces_open: 0,
        parens: 0,
        quotes: false,
        all: vec![Token::new(Kind::Bos, Vec::new(), Some(Vec::new()))],
        tokens: vec![0],
        prev: 0,
        extglobs: Vec::new(),
        braces: Vec::new(),
        stack: Vec::new(),
    };
    while !parser.eos() {
        if usize::try_from(parser.index).is_ok_and(|i| i >= parser.input.len()) {
            return Err(endless());
        }
        parser.step()?;
    }
    Ok(parser.finish())
}

/// `parse.fastpaths`: the commonest patterns, written out directly.
fn common_output(input: &str, dot: bool, chars: &Chars) -> Option<String> {
    let nodot = if dot { chars.no_dots } else { chars.no_dot };
    let slash_dot = if dot {
        chars.no_dots_slash
    } else {
        chars.no_dot
    };
    let star = chars.star;
    let slash = chars.slash;
    let guard = if dot { chars.dots_slash } else { DOT_LITERAL };
    let globstar = format!("(?:(?:(?!{}{guard}).)*?)", chars.start_anchor);
    let deep = format!("(?:{nodot}{globstar}{slash})?");
    // `^(.*?)\.(\w+)$` peels extensions off until one of the shapes is left.
    let mut base = input;
    let mut extensions: Vec<&str> = Vec::new();
    loop {
        let body = match base {
            "*" => Some(format!("{nodot}{ONE_CHAR}{star}")),
            ".*" => Some(format!("{DOT_LITERAL}{ONE_CHAR}{star}")),
            "*.*" => Some(format!("{nodot}{star}{DOT_LITERAL}{ONE_CHAR}{star}")),
            "*/*" => Some(format!("{nodot}{star}{slash}{ONE_CHAR}{slash_dot}{star}")),
            "**" => Some(format!("{nodot}{globstar}")),
            "**/*" => Some(format!("{deep}{slash_dot}{ONE_CHAR}{star}")),
            "**/*.*" => Some(format!(
                "{deep}{slash_dot}{star}{DOT_LITERAL}{ONE_CHAR}{star}"
            )),
            "**/.*" => Some(format!("{deep}{DOT_LITERAL}{ONE_CHAR}{star}")),
            _ => None,
        };
        if let Some(mut source) = body {
            for extension in extensions.iter().rev() {
                source.push_str(DOT_LITERAL);
                source.push_str(extension);
            }
            return Some(source);
        }
        let (head, extension) = base.rsplit_once('.')?;
        let word = !extension.is_empty()
            && extension
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !word || head.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
            return None;
        }
        extensions.push(extension);
        base = head;
    }
}

/// A compiled `picomatch(glob, options)`.
#[derive(Debug)]
pub struct Picomatch {
    glob: Units,
    regex: RefCell<RegExp>,
    windows: bool,
}

impl Picomatch {
    /// `picomatch(glob, { dot: true })` is `dot` with `windows` set on Windows;
    /// `picomatch(glob)` is neither.
    pub fn new(glob: &str, dot: bool, windows: bool) -> Result<Self, JsError> {
        if glob.is_empty() {
            return Err(JsError {
                kind: ErrorKind::TypeError,
                message: "Expected pattern to be a non-empty string".to_owned(),
            });
        }
        let chars = if windows { &WINDOWS } else { &POSIX };
        let mut parsed = None;
        if glob.starts_with(['.', '*']) {
            let length = crate::len16(glob);
            if length > MAX_LENGTH {
                return Err(too_long(length));
            }
            let input = remove_prefix(replacement(glob));
            if let Some(mut output) = common_output(input, dot, chars) {
                output.push_str(chars.slash);
                output.push('?');
                parsed = Some(Parsed {
                    output: u(&output),
                    negated: false,
                });
            }
        }
        let parsed = match parsed {
            Some(parsed) => parsed,
            None => parse(glob, dot, windows, true)?,
        };
        let source = anchored(&parsed.output, parsed.negated);
        // An expression the engine refuses matches nothing, as the original's `/$^/`.
        let regex = match RegExp::new(&source, "") {
            Ok(regex) => regex,
            Err(_) => RegExp::new(&u("$^"), "")?,
        };
        Ok(Self {
            glob: u(glob),
            regex: RefCell::new(regex),
            windows,
        })
    }

    /// `picomatch.makeRe(...).source`, which can split a surrogate pair with a backslash.
    pub fn source(&self) -> JsString {
        JsString::from_units(self.regex.borrow().source())
    }

    /// The matcher: true for the pattern itself, otherwise what its expression says.
    pub fn matches(&self, input: &str) -> Result<bool, JsError> {
        if input.is_empty() {
            return Ok(false);
        }
        let units = u(input);
        if units == self.glob {
            return Ok(true);
        }
        let units = if self.windows {
            to_posix_slashes(&units)
        } else {
            units
        };
        if units == self.glob {
            return Ok(true);
        }
        Ok(self.regex.borrow_mut().try_exec(&units)?.is_some())
    }
}

/// Backslashes that escape nothing become slashes.
fn to_posix_slashes(input: &[u16]) -> Units {
    input
        .iter()
        .enumerate()
        .map(|(i, &x)| {
            let escapes = input.get(i + 1).is_some_and(|&y| one_of(y, "*+?^${}(|)[]"));
            if x == u16::from(b'\\') && !escapes {
                u16::from(b'/')
            } else {
                x
            }
        })
        .collect()
}
