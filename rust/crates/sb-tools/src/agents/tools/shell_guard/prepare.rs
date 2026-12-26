//! The command as the lexer is given it, and its words as they were written.

use sb_js::JsError;
use sb_js::Regex;
use sb_security::security::shell_lexer::{ShellLex, ShellWord};

use super::{
    CLOSE, EXT_BAR, EXT_CLOSE, EXT_KINDS, EXT_OPENS, OPEN, TARGET, Word, fixed, test, units,
};

fn ch(unit: u16) -> char {
    char::from_u32(u32::from(unit)).unwrap_or('\u{FFFD}')
}

/// A word as it was written, placeholders back to their characters.
pub(crate) fn shown_as(raw: &str) -> String {
    let mut out = raw
        .replace(ch(OPEN), "{")
        .replace(ch(CLOSE), "}")
        .replace(ch(EXT_CLOSE), ")")
        .replace(ch(EXT_BAR), "|");
    for (mark, kind) in EXT_OPENS.iter().zip(EXT_KINDS) {
        out = out.replace(ch(*mark), &format!("{}(", char::from(kind)));
    }
    out
}

/// With extglob on (a line after `shopt -s extglob`), `!(…)` and friends are one pattern.
pub(crate) fn mark_extglob(command: &str) -> String {
    let chars: Vec<char> = command.chars().collect();
    let mut open: Vec<bool> = Vec::new();
    let mut out = String::new();
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        let kind = EXT_KINDS.iter().position(|&k| char::from(k) == c);
        if let (Some(kind), Some('(')) = (kind, chars.get(i + 1)) {
            open.push(true);
            out.push(ch(EXT_OPENS.get(kind).copied().unwrap_or(EXT_OPENS[0])));
            i += 1;
        } else if c == '(' {
            open.push(false);
            out.push(c);
        } else if c == ')' {
            out.push(if open.pop() == Some(true) {
                ch(EXT_CLOSE)
            } else {
                c
            });
        } else if c == '|' && open.last() == Some(&true) {
            out.push(ch(EXT_BAR));
        } else {
            out.push(c);
        }
        i += 1;
    }
    out
}

fixed!(EXTGLOB, r"\bextglob\b", "");

/// Braces and `${…}` carried through the lexer; each redirection a command break with its
/// target marked.
pub(crate) fn prepare(command: &str) -> Result<String, JsError> {
    let text = if test(&EXTGLOB, &units(command))? {
        mark_extglob(command)
    } else {
        command.to_owned()
    };
    let mut marks = Regex::new(r"\$\{[^}]*\}|[{}]|[<>]+[&|]?\s*", "g")?;
    marks.replace_with(&text, |found| {
        let m = found.groups.first().cloned().flatten().unwrap_or_default();
        if m == "{" {
            ch(OPEN).to_string()
        } else if m == "}" {
            ch(CLOSE).to_string()
        } else if m.starts_with(['<', '>']) {
            format!(" ; {}", ch(TARGET))
        } else {
            m
        }
    })
}

pub(crate) fn word(word: &ShellWord) -> Word {
    Word {
        value: units(&word.value),
        raw: word.raw.clone(),
        expands: word.expands.clone(),
        glob: word.glob,
    }
}

/// Every command's words, then those of the commands inside substitutions.
pub(crate) fn all_words<'a>(read: &'a ShellLex, out: &mut Vec<&'a ShellWord>) {
    out.extend(read.commands.iter().flatten());
    for nested in &read.nested {
        all_words(nested, out);
    }
}

fixed!(PERCENT, r"%[^%\s]+%", "");

/// cmd.exe's reading: `"` and `^` are removed, `\` is literal, `%NAME%` expands.
pub(crate) fn cmd_reading(word: &Word) -> Result<Word, JsError> {
    let value = units(&word.raw.replace(['"', '^'], ""));
    let expands = if test(&PERCENT, &value)? {
        vec!["%".to_owned()]
    } else {
        Vec::new()
    };
    let glob = value
        .iter()
        .any(|&u| u == u16::from(b'*') || u == u16::from(b'?'));
    Ok(Word {
        value,
        raw: word.raw.clone(),
        expands,
        glob,
    })
}
