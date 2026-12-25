//! `lex` of `module-templates.ts`.

use std::rc::Rc;

use sb_js::number::{parse_float, parse_int};

use super::{Failure, fail, fail_parts, units};

pub(crate) type Text = Rc<[u16]>;

#[derive(Debug)]
pub(crate) enum Part {
    Text(Text),
    Hole(Rc<[Token]>),
}

#[derive(Debug)]
pub(crate) enum Kind {
    Id(Text),
    Str(Text),
    Istr(Vec<Part>),
    Chr(Text),
    Num(f64),
    Punct(Text),
}

#[derive(Debug, Clone)]
pub(crate) struct Token(pub(crate) Rc<Kind>);

impl Token {
    fn new(kind: Kind) -> Self {
        Token(Rc::new(kind))
    }

    pub(crate) fn punct(&self) -> Option<&[u16]> {
        match &*self.0 {
            Kind::Punct(v) => Some(v),
            _ => None,
        }
    }

    pub(crate) fn id(&self) -> Option<&Text> {
        match &*self.0 {
            Kind::Id(v) => Some(v),
            _ => None,
        }
    }

    pub(crate) fn is_punct(&self, v: &str) -> bool {
        self.punct().is_some_and(|p| is(p, v))
    }

    pub(crate) fn is_id(&self, v: &str) -> bool {
        self.id().is_some_and(|p| is(p, v))
    }

    /// `k`, as a failure names a token that has no readable value.
    pub(crate) fn kind_name(&self) -> &'static str {
        match &*self.0 {
            Kind::Id(_) => "id",
            Kind::Str(_) => "str",
            Kind::Istr(_) => "istr",
            Kind::Chr(_) => "chr",
            Kind::Num(_) => "num",
            Kind::Punct(_) => "p",
        }
    }
}

/// `units === text`.
pub(crate) fn is(units: &[u16], text: &str) -> bool {
    units.iter().copied().eq(text.encode_utf16())
}

const PUNCT: [&str; 12] = [
    "=>", "==", "!=", "<=", ">=", "&&", "||", "??", "++", "--", "+=", "-=",
];

struct Source<'a>(&'a [u16]);

fn ascii(u: Option<u16>) -> u8 {
    u.and_then(|u| u8::try_from(u).ok()).unwrap_or(0)
}

fn is_space(u: u16) -> bool {
    char::from_u32(u32::from(u)).is_some_and(sb_js::is_js_space)
}

fn is_word(u: u8) -> bool {
    u.is_ascii_alphanumeric() || u == b'_'
}

impl Source<'_> {
    fn at(&self, i: usize) -> Option<u16> {
        self.0.get(i).copied()
    }

    /// The unit at `i` when it is ASCII, else 0.
    fn byte(&self, i: usize) -> u8 {
        ascii(self.at(i))
    }

    fn slice(&self, from: usize, to: usize) -> &[u16] {
        let to = to.min(self.0.len());
        self.0.get(from.min(to)..to).unwrap_or_default()
    }

    fn starts_with(&self, at: usize, text: &str) -> bool {
        text.bytes()
            .enumerate()
            .all(|(k, b)| self.at(at + k) == Some(u16::from(b)))
    }

    fn find(&self, from: usize, text: &str) -> Option<usize> {
        (from..self.0.len()).find(|&i| self.starts_with(i, text))
    }

    fn line_of(&self, at: usize) -> usize {
        1 + self
            .slice(0, at)
            .iter()
            .filter(|&&u| u == u16::from(b'\n'))
            .count()
    }

    fn fail_at<T>(&self, at: usize, what: &str) -> Result<T, Failure> {
        fail(format!("line {}: {what}", self.line_of(at)))
    }

    /// The escape at `at`: the units it stands for and where it ends.
    fn escape(&self, at: usize) -> Result<(u16, usize), Failure> {
        let c = self.at(at + 1);
        if ascii(c) == b'u' {
            let digits = String::from_utf16_lossy(self.slice(at + 2, at + 6));
            let code = parse_int(&digits, 16);
            return Ok((to_uint16(code), at + 6));
        }
        let v = match ascii(c) {
            b'n' => '\n',
            b't' => '\t',
            b'r' => '\r',
            b'0' => '\0',
            b'\\' => '\\',
            b'"' => '"',
            b'\'' => '\'',
            _ => {
                let head = units(&format!("line {}: unsupported escape \\", self.line_of(at)));
                return fail_parts(&[&head, c.as_slice()]);
            }
        };
        Ok((v as u16, at + 2))
    }
}

/// `String.fromCharCode` of a number.
fn to_uint16(n: f64) -> u16 {
    if n.is_finite() {
        n.trunc().rem_euclid(65536.0) as u16
    } else {
        0
    }
}

fn is_directive_allowed(line: &[u16]) -> bool {
    // `^#\s*(region|endregion|pragma|nullable)\b`
    let rest = line.get(1..).unwrap_or_default();
    let skip = rest.iter().take_while(|&&u| is_space(u)).count();
    let rest = rest.get(skip..).unwrap_or_default();
    ["region", "endregion", "pragma", "nullable"]
        .iter()
        .any(|word| {
            let n = <[u8]>::len(word.as_bytes());
            rest.get(..n).is_some_and(|head| is(head, word))
                && !rest.get(n).is_some_and(|&u| is_word(ascii(Some(u))))
        })
}

fn run_of(source: &Source, from: usize, keep: impl Fn(u8) -> bool) -> usize {
    let mut end = from;
    while source.at(end).is_some() && keep(source.byte(end)) {
        end += 1;
    }
    end
}

pub(crate) fn lex(source: &[u16]) -> Result<Vec<Token>, Failure> {
    let s = Source(source);
    let mut tokens = Vec::new();
    let mut i = 0;
    let quote = u16::from(b'"');
    while let Some(c) = s.at(i) {
        let byte = ascii(Some(c));
        let next = s.byte(i + 1);
        if is_space(c) {
            i += 1;
            continue;
        }
        if s.starts_with(i, "//") {
            while s.at(i).is_some_and(|u| u != u16::from(b'\n')) {
                i += 1;
            }
            continue;
        }
        if s.starts_with(i, "/*") {
            i = s.find(i + 2, "*/").map_or(source.len(), |end| end + 2);
            continue;
        }
        if byte == b'#' {
            let end = s.find(i, "\n").unwrap_or(source.len());
            let line = s.slice(i, end);
            if !is_directive_allowed(line) {
                let head = units(&format!("line {}: preprocessor directive ", s.line_of(i)));
                return fail_parts(&[&head, sb_js::trim_units(line)]);
            }
            i = end;
            continue;
        }
        if byte == b'$' && next == b'"' {
            let at = i;
            i += 2;
            let mut parts = Vec::new();
            let mut text: Vec<u16> = Vec::new();
            loop {
                let Some(d) = s.at(i) else {
                    return s.fail_at(at, "unterminated string");
                };
                let db = ascii(Some(d));
                if db == b'"' {
                    i += 1;
                    break;
                }
                if db == b'\\' {
                    let (v, end) = s.escape(i)?;
                    text.push(v);
                    i = end;
                    continue;
                }
                if (db == b'{' && s.byte(i + 1) == b'{') || (db == b'}' && s.byte(i + 1) == b'}') {
                    text.push(d);
                    i += 2;
                    continue;
                }
                if db == b'{' {
                    let mut depth = 1;
                    let mut j = i + 1;
                    while j < source.len() && depth > 0 {
                        let e = s.byte(j);
                        if e == b'"' || e == b'\'' {
                            return s.fail_at(i, "a string inside an interpolation hole");
                        }
                        if e == b'{' || e == b'(' {
                            depth += 1;
                        } else if e == b'}' || e == b')' {
                            depth -= 1;
                        }
                        if depth == 1 && (e == b':' || e == b',') {
                            return s.fail_at(i, "a format or alignment in an interpolation hole");
                        }
                        j += 1;
                    }
                    if !text.is_empty() {
                        parts.push(Part::Text(text.as_slice().into()));
                    }
                    text.clear();
                    let hole = lex(s.slice(i + 1, j - 1))?;
                    parts.push(Part::Hole(hole.into()));
                    i = j;
                    continue;
                }
                if db == b'\n' {
                    return s.fail_at(at, "unterminated string");
                }
                text.push(d);
                i += 1;
            }
            if !text.is_empty() {
                parts.push(Part::Text(text.into()));
            }
            tokens.push(Token::new(Kind::Istr(parts)));
            continue;
        }
        if (byte == b'$' || byte == b'@') && (next == b'@' || next == b'$') {
            return s.fail_at(i, "verbatim interpolated string");
        }
        if byte == b'@' && next == b'"' {
            let at = i;
            i += 2;
            let mut text = Vec::new();
            loop {
                let Some(d) = s.at(i) else {
                    return s.fail_at(at, "unterminated string");
                };
                if d == quote && s.at(i + 1) == Some(quote) {
                    text.push(quote);
                    i += 2;
                    continue;
                }
                if d == quote {
                    i += 1;
                    break;
                }
                text.push(d);
                i += 1;
            }
            tokens.push(Token::new(Kind::Str(text.into())));
            continue;
        }
        if byte == b'"' {
            let at = i;
            i += 1;
            let mut text = Vec::new();
            loop {
                let Some(d) = s.at(i).filter(|&d| d != u16::from(b'\n')) else {
                    return s.fail_at(at, "unterminated string");
                };
                if d == quote {
                    i += 1;
                    break;
                }
                if ascii(Some(d)) == b'\\' {
                    let (v, end) = s.escape(i)?;
                    text.push(v);
                    i = end;
                    continue;
                }
                text.push(d);
                i += 1;
            }
            tokens.push(Token::new(Kind::Str(text.into())));
            continue;
        }
        if byte == b'\'' {
            let at = i;
            let v: Vec<u16>;
            if next == b'\\' {
                let (escaped, end) = s.escape(i + 1)?;
                v = vec![escaped];
                i = end;
            } else {
                v = s.at(i + 1).into_iter().collect();
                i += 2;
            }
            if s.byte(i) != b'\'' {
                return s.fail_at(at, "malformed character literal");
            }
            i += 1;
            tokens.push(Token::new(Kind::Chr(v.into())));
            continue;
        }
        if byte.is_ascii_digit() {
            // `^[0-9]+(?:\.[0-9]+)?[fFdDmMlLuU]?`
            let mut end = run_of(&s, i, |b| b.is_ascii_digit());
            if s.byte(end) == b'.' && s.byte(end + 1).is_ascii_digit() {
                end = run_of(&s, end + 1, |b| b.is_ascii_digit());
            }
            if matches!(
                s.byte(end),
                b'f' | b'F' | b'd' | b'D' | b'm' | b'M' | b'l' | b'L' | b'u' | b'U'
            ) {
                end += 1;
            }
            let v = parse_float(&String::from_utf16_lossy(s.slice(i, end)));
            tokens.push(Token::new(Kind::Num(v)));
            i = end;
            continue;
        }
        if byte.is_ascii_alphabetic() || byte == b'_' {
            let end = run_of(&s, i, is_word);
            tokens.push(Token::new(Kind::Id(s.slice(i, end).into())));
            i = end;
            continue;
        }
        let p: Text = match PUNCT.iter().find(|p| s.starts_with(i, p)) {
            Some(p) => units(p).into(),
            None => [c].into(),
        };
        i += p.len();
        tokens.push(Token::new(Kind::Punct(p)));
    }
    Ok(tokens)
}
