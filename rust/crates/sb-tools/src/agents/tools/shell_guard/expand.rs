//! Every form a word can take, as patterns. Too many forms is one unknown.

use sb_js::number::{number_to_string, to_number};
use sb_js::{ErrorKind, JsError, is_js_space};

use super::prepare::shown_as;
use super::{
    CLOSE, EXT_BAR, EXT_CLOSE, EXT_KINDS, EXT_OPENS, Lookup, MAX_VARIABLE_DEPTH, MAX_VARIANTS,
    OPEN, Part, Pattern, Scope, Wild, Word, any_pattern, exec, fixed, group, lead_text, lookup,
    lossy, merge, test, units,
};

/// Variables the shell itself sets from what the command did (a match, a `read`, a `cd`).
const SHELL_SET: [&str; 13] = [
    "BASH_REMATCH",
    "REPLY",
    "OPTARG",
    "MAPFILE",
    "OLDPWD",
    "_",
    "BASH_COMMAND",
    "BASH_ARGV",
    "FUNCNAME",
    "DIRSTACK",
    "COPROC",
    "READLINE_LINE",
    "PIPESTATUS",
];

fixed!(ANSI_QUOTE, r#"\$['"]"#, "");
fixed!(PARAM, r"^\$(?:\{([^}]*)\}|([A-Za-z_]\w*|[0-9?#$!@*-]))", "");
fixed!(PERCENT_AT, r"^%[^%\s]+%", "");

fn is(unit: u16, byte: u8) -> bool {
    unit == u16::from(byte)
}

fn text_part(text: Vec<u16>) -> Pattern {
    vec![Part::Text(text)]
}

/// The forms so far, each followed by each of `options`.
fn append(variants: &mut Vec<Pattern>, options: &[Pattern]) {
    let total = variants.len().saturating_mul(options.len());
    if total > MAX_VARIANTS {
        *variants = vec![any_pattern()];
        return;
    }
    // One form of each: the same forms, without copying every word once per character.
    if let [only] = options {
        for v in variants.iter_mut() {
            v.extend_from_slice(only);
        }
        return;
    }
    let mut next = Vec::with_capacity(total);
    for v in variants.iter() {
        for o in options {
            next.push(v.iter().chain(o).cloned().collect());
        }
    }
    *variants = next;
}

pub(crate) fn word_patterns(
    word: &Word,
    scope: &Scope<'_>,
    depth: u32,
) -> Result<Vec<Pattern>, JsError> {
    // ANSI-C and locale quoting decode escapes the lexer leaves as written.
    if test(&ANSI_QUOTE, &units(&word.raw))? {
        return Ok(vec![any_pattern()]);
    }
    let text = &word.value;
    let mut variants: Vec<Pattern> = vec![Vec::new()];
    let mut i = 0;
    while let Some(&c) = text.get(i) {
        let rest = text.get(i..).unwrap_or_default();
        let param = if word.expands.iter().any(|name| name != "%") {
            exec(&PARAM, rest)?
        } else {
            None
        };
        let percent = if scope.cmd && word.expands.iter().any(|name| name == "%") {
            exec(&PERCENT_AT, rest)?
        } else {
            None
        };
        if let Some(found) = param {
            let options = match group(&found, rest, 2) {
                Some(name) => variable(&lossy(&name), scope, depth)?,
                None => braced(
                    &group(&found, rest, 1).unwrap_or_default(),
                    word,
                    scope,
                    depth,
                )?,
            };
            append(&mut variants, &options);
            i += group(&found, rest, 0).unwrap_or_default().len();
        } else if let Some(found) = percent {
            append(&mut variants, &[any_pattern()]);
            i += group(&found, rest, 0).unwrap_or_default().len();
        } else if let Some(index) = EXT_OPENS.iter().position(|&mark| mark == c) {
            // `@(a|b)` is one of its alternatives and `?(a|b)` one or none; `!(x)`
            // ("not x"), `*(…)` and `+(…)` can be any run within the segment.
            let close = group_end(text, i, |ch| EXT_OPENS.contains(&ch), EXT_CLOSE);
            let body = text
                .get(i + 1..close.unwrap_or(text.len()))
                .unwrap_or_default();
            let kind = EXT_KINDS.get(index).copied().unwrap_or_default();
            if (kind == b'@' || kind == b'?') && !body.iter().any(|u| EXT_OPENS.contains(u)) {
                let mut alternatives = Vec::new();
                for alt in body.split(|&u| u == EXT_BAR) {
                    let inner = Word {
                        value: alt.to_vec(),
                        ..word.clone()
                    };
                    alternatives.extend(word_patterns(&inner, scope, depth)?);
                }
                if kind == b'?' {
                    alternatives.push(Vec::new());
                }
                append(&mut variants, &alternatives);
            } else {
                let group = text
                    .get(i..close.map_or(text.len(), |c| c + 1))
                    .unwrap_or_default();
                let raw = units(&shown_as(&lossy(group)));
                append(
                    &mut variants,
                    &[vec![Part::Wild {
                        wild: Wild::Star,
                        raw,
                        cls: None,
                    }]],
                );
            }
            i = close.map_or(text.len(), |c| c + 1);
        } else if word.glob && (is(c, b'*') || is(c, b'?') || is(c, b'[')) {
            let (part, length) = glob_part(rest);
            append(&mut variants, &[vec![part]]);
            i += length;
        } else if let Some(end) = (c == OPEN)
            .then(|| group_end(text, i, |ch| ch == OPEN, CLOSE))
            .flatten()
            .filter(|&end| end > 0)
        {
            let body = text.get(i + 1..end).unwrap_or_default();
            let options = brace_alternatives(body, word, scope, depth)?;
            append(&mut variants, &options);
            i = end + 1;
        } else {
            let literal = match c {
                OPEN => u16::from(b'{'),
                CLOSE => u16::from(b'}'),
                other => other,
            };
            append(&mut variants, &[text_part(vec![literal])]);
            i += 1;
        }
    }
    Ok(variants.into_iter().map(merge).collect())
}

/// The glob construct at the start of `text` (`*`, `**`, `?`, `[…]`), or a literal `[`.
pub(crate) fn glob_part(text: &[u16]) -> (Part, usize) {
    let wild = |wild, raw: &[u16], cls: Option<Vec<u16>>| Part::Wild {
        wild,
        raw: raw.to_vec(),
        cls,
    };
    match text.first() {
        Some(&c) if is(c, b'*') => {
            let run = text.iter().take_while(|&&u| is(u, b'*')).count();
            let kind = if run > 1 { Wild::Deep } else { Wild::Star };
            (wild(kind, text.get(..run).unwrap_or_default(), None), run)
        }
        Some(&c) if is(c, b'?') => (wild(Wild::One, &[u16::from(b'?')], None), 1),
        _ => {
            let end = text
                .iter()
                .enumerate()
                .skip(2)
                .find(|&(_, &u)| is(u, b']'))
                .map(|(j, _)| j);
            match end {
                None => (Part::Text(vec![u16::from(b'[')]), 1),
                Some(end) => {
                    let raw = text.get(..end + 1).unwrap_or_default();
                    let cls = text.get(1..end).unwrap_or_default().to_vec();
                    (wild(Wild::One, raw, Some(cls)), end + 1)
                }
            }
        }
    }
}

fixed!(NUMERIC_RANGE, r"^(-?\d+)\.\.(-?\d+)$", "");
fixed!(LETTER_RANGE, r"^([A-Za-z])\.\.([A-Za-z])$", "");

/// `{a,b}` lists and `{1..3}`/`{a..e}` ranges; anything else is literal text.
fn brace_alternatives(
    body: &[u16],
    word: &Word,
    scope: &Scope<'_>,
    depth: u32,
) -> Result<Vec<Pattern>, JsError> {
    if body.contains(&OPEN) {
        return Ok(vec![any_pattern()]);
    }
    let comma = u16::from(b',');
    if body.contains(&comma) {
        let mut out = Vec::new();
        for alt in body.split(|&u| u == comma) {
            let inner = Word {
                value: alt.to_vec(),
                ..word.clone()
            };
            out.extend(word_patterns(&inner, scope, depth)?);
        }
        return Ok(out);
    }
    let numeric = exec(&NUMERIC_RANGE, body)?;
    let letters = exec(&LETTER_RANGE, body)?;
    let end = |found: &sb_js::jsre::Match, i| group(found, body, i).unwrap_or_default();
    let (from, to) = match (&numeric, &letters) {
        (Some(m), _) => (to_number(&lossy(&end(m, 1))), to_number(&lossy(&end(m, 2)))),
        (None, Some(m)) => (
            end(m, 1).first().map_or(0.0, |&u| f64::from(u)),
            end(m, 2).first().map_or(0.0, |&u| f64::from(u)),
        ),
        (None, None) => (f64::NAN, f64::NAN),
    };
    let literal = || {
        let mut shown = vec![u16::from(b'{')];
        shown.extend_from_slice(body);
        shown.push(u16::from(b'}'));
        shown
    };
    if !from.is_finite() || !to.is_finite() {
        return Ok(vec![text_part(literal())]);
    }
    if (to - from).abs() >= MAX_VARIANTS as f64 {
        return Ok(vec![vec![Part::Wild {
            wild: Wild::Star,
            raw: literal(),
            cls: None,
        }]]);
    }
    let step = if from <= to { 1.0 } else { -1.0 };
    let mut out = Vec::new();
    let mut n = from;
    while n != to + step {
        out.push(text_part(if numeric.is_some() {
            units(&number_to_string(n))
        } else {
            vec![n as u16]
        }));
        n += step;
    }
    Ok(out)
}

/// Index of the close matching the opener at `start`.
fn group_end(text: &[u16], start: usize, opens: impl Fn(u16) -> bool, close: u16) -> Option<usize> {
    let mut depth: i64 = 0;
    for (j, &ch) in text.iter().enumerate().skip(start) {
        if opens(ch) {
            depth += 1;
        } else if ch == close {
            depth -= 1;
            if depth == 0 {
                return Some(j);
            }
        }
    }
    None
}

fixed!(SPECIAL_ZERO, r"^[?#$!]$", "");
fixed!(POSITIONAL, r"^[1-9@*]$", "");

/// What `$NAME` expands to: its value in the child's environment (empty when unset) together
/// with every literal value the command assigns it, each read as an unquoted expansion is
/// (globbed, split into fields). Only a name set by something not evaluated here is unknown.
fn variable(name: &str, scope: &Scope<'_>, depth: u32) -> Result<Vec<Pattern>, JsError> {
    let name_units = units(name);
    if test(&SPECIAL_ZERO, &name_units)? {
        return Ok(vec![text_part(units("0"))]);
    }
    if name == "-" {
        return Ok(vec![text_part(units("hB"))]);
    }
    if name == "0" {
        return Ok(vec![text_part(units("bash"))]);
    }
    if test(&POSITIONAL, &name_units)? {
        return Ok(if scope.vars.positional {
            vec![any_pattern()]
        } else {
            vec![Vec::new()]
        });
    }
    let vars = &scope.vars;
    if vars.everything
        || vars.opaque.contains(name)
        || SHELL_SET.contains(&name)
        || depth >= MAX_VARIABLE_DEPTH
    {
        return Ok(vec![any_pattern()]);
    }
    let found = if name == "PWD" {
        Lookup::Value(scope.cwd)
    } else {
        lookup(scope.env, name)
    };
    let mut values: Vec<Pattern> = Vec::new();
    let mut from_prototype = false;
    match found {
        Lookup::Value(value) => values.push(text_part(units(value))),
        Lookup::Undefined => values.push(Vec::new()),
        Lookup::Prototype => from_prototype = true,
    }
    for word in vars
        .assigned
        .get(name)
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        values.extend(word_patterns(word, scope, depth + 1)?);
    }
    if from_prototype {
        return Err(JsError {
            kind: ErrorKind::TypeError,
            message: "leadText(...).split is not a function".to_owned(),
        });
    }
    let mut out = Vec::new();
    for value in values {
        out.extend(unquoted_expansion(&value));
    }
    Ok(out)
}

fixed!(PLAIN_NAME, r"^(?:[A-Za-z_]\w*|[0-9?#$!@*-])$", "");
fixed!(LENGTH_OF, r"^#[A-Za-z_]\w*$", "");
fixed!(DEFAULTED, r"^([A-Za-z_]\w*):?([-=+])(.*)$", "");

/// `${NAME}` and the default-value forms; any other operation is not evaluated.
fn braced(
    inner: &[u16],
    word: &Word,
    scope: &Scope<'_>,
    depth: u32,
) -> Result<Vec<Pattern>, JsError> {
    if test(&PLAIN_NAME, inner)? {
        return variable(&lossy(inner), scope, depth);
    }
    if test(&LENGTH_OF, inner)? {
        return Ok(vec![text_part(units("0"))]);
    }
    let Some(found) = exec(&DEFAULTED, inner)?.filter(|_| depth < MAX_VARIABLE_DEPTH) else {
        return Ok(vec![any_pattern()]);
    };
    let value = Word {
        value: group(&found, inner, 3).unwrap_or_default(),
        glob: false,
        ..word.clone()
    };
    let alternative: Vec<Pattern> = word_patterns(&value, scope, depth + 1)?
        .iter()
        .flat_map(|p| unquoted_expansion(p))
        .collect();
    let mut out = if group(&found, inner, 2) == Some(units("+")) {
        vec![Vec::new()]
    } else {
        variable(
            &lossy(&group(&found, inner, 1).unwrap_or_default()),
            scope,
            depth,
        )?
    };
    out.extend(alternative);
    Ok(out)
}

/// An unquoted expansion's value is globbed and split into fields; each field is also a
/// candidate.
fn unquoted_expansion(p: &[Part]) -> Vec<Pattern> {
    let mut parts = Vec::new();
    for part in p {
        match part {
            Part::Text(text) => parts.extend(glob_parts(text)),
            other => parts.push(other.clone()),
        }
    }
    let globbed = merge(parts);
    if !p.iter().all(|part| matches!(part, Part::Text(_))) {
        return vec![globbed];
    }
    let fields: Vec<&[u16]> = lead_text(p)
        .split(|&u| char::from_u32(u32::from(u)).is_some_and(is_js_space))
        .filter(|field| !field.is_empty())
        .collect();
    let mut out = vec![globbed];
    if fields.len() > 1 {
        out.extend(fields.iter().map(|field| merge(glob_parts(field))));
    }
    out
}

fn glob_parts(text: &[u16]) -> Vec<Part> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&c) = text.get(i) {
        if is(c, b'*') || is(c, b'?') || is(c, b'[') {
            let (part, length) = glob_part(text.get(i..).unwrap_or_default());
            out.push(part);
            i += length;
        } else {
            out.push(Part::Text(vec![c]));
            i += 1;
        }
    }
    out
}
