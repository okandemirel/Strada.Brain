//! `brace-expansion` 5 with `balanced-match`, and `minimatch.braceExpand` in front of it.

use std::collections::HashSet;

use crate::number::number_to_string;

/// The default `braceExpandMax`.
pub const EXPANSION_MAX: usize = 100_000;
const EXPANSION_MAX_LENGTH: usize = 4_000_000;
const MAX_DEPTH: usize = 1_000;
const MAX_REWRITES: usize = 1_000;

/// What the escaped characters are stood in for while braces are read, each with the escape it
/// replaces and the character it becomes. The original tells them from the text by a random
/// number; here by a character the pattern does not hold, so an expansion, which only joins
/// pieces of the pattern and ASCII, cannot spell one.
fn stand_ins(pattern: &str) -> [(&'static str, String, &'static str); 5] {
    let held: HashSet<char> = pattern.chars().filter(|c| !c.is_ascii()).collect();
    let private_use = '\u{e000}';
    let mark = (private_use..=char::MAX).find(|c| !held.contains(c));
    let mark = mark.unwrap_or(private_use);
    [
        ("\\\\", "SLASH", "\\"),
        ("\\{", "OPEN", "{"),
        ("\\}", "CLOSE", "}"),
        ("\\,", "COMMA", ","),
        ("\\.", "PERIOD", "."),
    ]
    .map(|(escape, name, plain)| (escape, format!("\0{name}{mark}\0"), plain))
}

fn length(s: &str) -> usize {
    crate::len16(s)
}

/// The text before `at`; `at` is the position of an ASCII brace.
fn before(s: &str, at: usize) -> &str {
    s.get(..at).unwrap_or_default()
}

fn after(s: &str, at: usize) -> &str {
    s.get(at..).unwrap_or_default()
}

/// `balanced('{', '}', s)`: the outermost pair that closes, as (before, between, after).
fn balanced(s: &str) -> Option<(&str, &str, &str)> {
    let find = |byte: u8, from: usize| {
        s.as_bytes()
            .iter()
            .enumerate()
            .skip(from)
            .find(|(_, b)| **b == byte)
            .map(|(i, _)| i)
    };
    let first = find(b'{', 0)?;
    let mut ai = Some(first);
    let mut bi = find(b'}', first + 1).filter(|&b| b > 0);
    let mut i = ai;
    bi?;
    let mut begs: Vec<usize> = Vec::new();
    let mut left = usize::MAX;
    let mut right = None;
    let mut result = None;
    while let Some(at) = i {
        if result.is_some() {
            break;
        }
        if Some(at) == ai {
            begs.push(at);
            ai = find(b'{', at + 1);
        } else if begs.len() == 1 {
            if let (Some(r), Some(b)) = (begs.pop(), bi) {
                result = Some((r, b));
            }
        } else {
            if let Some(beg) = begs.pop()
                && beg < left
            {
                left = beg;
                right = bi;
            }
            bi = find(b'}', at + 1);
        }
        // `ai < bi && ai >= 0 ? ai : bi`, where a brace not found is -1.
        i = match (ai, bi) {
            (Some(a), Some(b)) if a < b => Some(a),
            _ => bi,
        };
    }
    if !begs.is_empty()
        && let Some(right) = right
    {
        result = Some((left, right));
    }
    let (open, close) = result?;
    Some((
        before(s, open),
        s.get(open + 1..close).unwrap_or_default(),
        after(s, close + 1),
    ))
}

/// Splits on commas, leaving nested braces whole.
fn comma_parts(mut s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut carry = String::new();
    loop {
        let Some((pre, body, post)) = balanced(s) else {
            let mut tail = s.split(',');
            if let Some(first) = tail.next() {
                parts.push(carry + first);
            }
            parts.extend(tail.map(str::to_owned));
            return parts;
        };
        let mut p: Vec<String> = pre.split(',').map(str::to_owned).collect();
        if let Some(first) = p.first_mut() {
            *first = std::mem::take(&mut carry) + first;
        }
        if let Some(last) = p.last_mut() {
            last.push('{');
            last.push_str(body);
            last.push('}');
        }
        if post.is_empty() {
            parts.append(&mut p);
            return parts;
        }
        carry = p.pop().unwrap_or_default();
        parts.append(&mut p);
        s = post;
    }
}

fn combine(
    acc: &[String],
    pre: &str,
    values: &[String],
    max: usize,
    drop_empties: bool,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut total = 0;
    for a in acc {
        for v in values {
            if out.len() >= max {
                return out;
            }
            let expansion = format!("{a}{pre}{v}");
            if drop_empties && expansion.is_empty() {
                continue;
            }
            total += length(&expansion);
            if total > EXPANSION_MAX_LENGTH {
                return out;
            }
            out.push(expansion);
        }
    }
    out
}

fn is_integer(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn is_letter(s: &str) -> bool {
    matches!(s.as_bytes(), [b] if b.is_ascii_alphabetic())
}

/// `x..y` or `x..y..step` of the given kind of end.
fn is_sequence(body: &str, end: fn(&str) -> bool) -> bool {
    let parts: Vec<&str> = body.split("..").collect();
    match parts.as_slice() {
        [a, b] => end(a) && end(b),
        [a, b, step] => end(a) && end(b) && is_integer(step),
        _ => false,
    }
}

fn expand_sequence(body: &str, alpha: bool, max: usize) -> Vec<String> {
    let parts: Vec<&str> = body.split("..").collect();
    let number = |s: &str| {
        if is_integer(s) {
            crate::number::parse_int(s, 10)
        } else {
            s.encode_utf16().next().map_or(f64::NAN, f64::from)
        }
    };
    let (Some(first), Some(second)) = (parts.first(), parts.get(1)) else {
        return Vec::new();
    };
    let (x, y) = (number(first), number(second));
    let width = length(first).max(length(second));
    let mut step = parts.get(2).map_or(1.0, |s| number(s).abs().max(1.0));
    let reverse = y < x;
    if reverse {
        step = -step;
    }
    let padded = |s: &&str| {
        let digits = s.strip_prefix('-').unwrap_or(s).as_bytes();
        matches!(digits, [b'0', d, ..] if d.is_ascii_digit())
    };
    let pad = parts.iter().any(padded);
    let mut out: Vec<String> = Vec::new();
    let mut total = 0;
    let mut i = x;
    while (if reverse { i >= y } else { i <= y }) && out.len() < max {
        let c = if alpha {
            // The ends are ASCII letters, so every step between them is ASCII too.
            let c = char::from_u32(i as u32).unwrap_or('\0');
            if c == '\\' {
                String::new()
            } else {
                c.to_string()
            }
        } else {
            let mut c = number_to_string(i);
            if pad && width > length(&c) {
                let zeros = "0".repeat(width - length(&c));
                c = match c.strip_prefix('-') {
                    Some(rest) if i < 0.0 => format!("-{zeros}{rest}"),
                    _ => format!("{zeros}{c}"),
                };
            }
            c
        };
        total += length(&c);
        if total > EXPANSION_MAX_LENGTH {
            break;
        }
        out.push(c);
        let next = i + step;
        if next == i {
            // Past 2^53 a step of one changes nothing; the original fills up to `max`.
            out.resize(max, out.last().cloned().unwrap_or_default());
            break;
        }
        i = next;
    }
    out
}

/// `/,(?!,).*\}/`: a comma not followed by a comma, and a `}` later on the same line.
fn has_comma_then_close(s: &str) -> bool {
    let line_end = |c: char| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}');
    s.char_indices().any(|(i, c)| {
        if c != ',' {
            return false;
        }
        let rest = after(s, i + 1);
        !rest.starts_with(',') && rest.split(line_end).next().is_some_and(|l| l.contains('}'))
    })
}

/// `close` stands for an escaped `}`.
fn expand_(input: &str, close: &str, max: usize, depth: usize, is_top: bool) -> Vec<String> {
    if depth > MAX_DEPTH {
        return vec![input.to_owned()];
    }
    let mut s = input.to_owned();
    let mut is_top = is_top;
    let mut acc = vec![String::new()];
    let mut rewrites = 0;
    let mut drop_empties = false;
    let mut first_group = true;
    let empty = [String::new()];
    loop {
        let Some((pre, body, post)) = balanced(&s) else {
            return combine(&acc, &s, &empty, max, drop_empties);
        };
        let (pre, body, post) = (pre.to_owned(), body.to_owned(), post.to_owned());
        let group = format!("{pre}{{{body}}}");
        if pre.ends_with('$') {
            acc = combine(&acc, &group, &empty, max, drop_empties && post.is_empty());
            first_group = false;
            if post.is_empty() {
                break;
            }
            s = post;
            continue;
        }
        let numeric = is_sequence(&body, is_integer);
        let alpha = is_sequence(&body, is_letter);
        let sequence = numeric || alpha;
        if !sequence && !body.contains(',') {
            if rewrites < MAX_REWRITES && has_comma_then_close(&post) {
                rewrites += 1;
                s = format!("{pre}{{{body}{close}{post}");
                is_top = true;
                continue;
            }
            return combine(&acc, &(group + &post), &empty, max, drop_empties);
        }
        if first_group {
            drop_empties = is_top && !sequence;
            first_group = false;
        }
        let values = if sequence {
            expand_sequence(&body, alpha, max)
        } else {
            let mut n = comma_parts(&body);
            if let [only] = n.as_slice() {
                n = expand_(only, close, max, depth + 1, false)
                    .into_iter()
                    .map(|v| format!("{{{v}}}"))
                    .collect();
                if let [only] = n.as_slice() {
                    let joined = format!("{pre}{only}");
                    acc = combine(&acc, &joined, &empty, max, drop_empties && post.is_empty());
                    if post.is_empty() {
                        break;
                    }
                    s = post;
                    continue;
                }
            }
            let drops = drop_empties
                && post.is_empty()
                && pre.is_empty()
                && acc.iter().all(String::is_empty);
            let mut values = Vec::new();
            let mut total = 0;
            'outer: for part in &n {
                for v in expand_(part, close, max, depth + 1, false) {
                    if drops && v.is_empty() {
                        continue;
                    }
                    total += length(&v);
                    if values.len() >= max || total > EXPANSION_MAX_LENGTH {
                        break 'outer;
                    }
                    values.push(v);
                }
            }
            values
        };
        acc = combine(&acc, &pre, &values, max, drop_empties && post.is_empty());
        if post.is_empty() {
            break;
        }
        s = post;
    }
    acc
}

/// `expand(pattern, { max })` of `brace-expansion`.
pub fn expand(pattern: &str, max: usize) -> Vec<String> {
    if pattern.is_empty() {
        return Vec::new();
    }
    // A leading `{}` is literal, as in bash.
    let pattern = match pattern.strip_prefix("{}") {
        Some(rest) => format!("\\{{\\}}{rest}"),
        None => pattern.to_owned(),
    };
    let marks = stand_ins(&pattern);
    let escaped = marks.iter().fold(pattern, |text, (escape, mark, _)| {
        text.replace(escape, mark)
    });
    let [_, _, (_, close, _), _, _] = &marks;
    expand_(&escaped, close, max, 0, true)
        .into_iter()
        .map(|value| {
            marks
                .iter()
                .fold(value, |text, (_, mark, plain)| text.replace(mark, plain))
        })
        .collect()
}

/// `/\{(?:(?!\{).)*\}/`: a `{` closed on its line before another opens.
fn has_braces(pattern: &str) -> bool {
    let line_end = |c: char| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}');
    pattern
        .split(line_end)
        .any(|line| line.split('{').skip(1).any(|segment| segment.contains('}')))
}

/// `minimatch.braceExpand(pattern, { braceExpandMax })`. A pattern with no closed pair of
/// braces comes back as it is, escapes and all.
pub fn brace_expand(pattern: &str, max: Option<usize>) -> Vec<String> {
    if !has_braces(pattern) {
        return vec![pattern.to_owned()];
    }
    expand(pattern, max.unwrap_or(EXPANSION_MAX))
}
