//! The `.env` line codec and merge.

use std::collections::HashSet;

use sb_js::Regex;

use super::{EnvFileError, PersistSetupOptions};

const ENV_LINE: &str = r"^\s*(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=(.*)$";
const ADDED_HEADER: &str = "# Added by Strada.Brain Setup Wizard";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvUpdateEntry {
    pub key: String,
    /// The full `KEY=value` line, as it appears in the file.
    pub line: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergeEnvResult {
    pub content: String,
    pub replaced: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// Keys in the file that were not touched.
    pub preserved: Vec<String>,
}

/// A value quoted so that dotenv reads back the same string; `None` stands for anything that is
/// no string. Line breaks are dropped, so a value cannot start a second line.
pub fn format_env_value(value: Option<&str>) -> Result<String, EnvFileError> {
    let text: String = value
        .unwrap_or_default()
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n'))
        .collect();
    if !text.contains('\'') {
        return Ok(format!("'{text}'"));
    }
    if !text.contains('`') {
        return Ok(format!("`{text}`"));
    }
    if !text.contains('"') && !text.contains("\\n") && !text.contains("\\r") {
        return Ok(format!("\"{text}\""));
    }
    Err(EnvFileError::Unstorable)
}

/// The key and the rest of a `KEY=rest` line.
fn split_line(re: &mut Regex, line: &str) -> Result<Option<(String, String)>, EnvFileError> {
    Ok(re.exec(line)?.and_then(|found| {
        let mut groups = found.groups.into_iter().skip(1);
        Some((
            groups.next().flatten()?,
            groups.next().flatten().unwrap_or_default(),
        ))
    }))
}

/// Generated `KEY=value` lines as entries; comments, blanks and later repeats are dropped.
pub fn parse_env_lines<S: AsRef<str>>(lines: &[S]) -> Result<Vec<EnvUpdateEntry>, EnvFileError> {
    let mut re = Regex::new(ENV_LINE, "")?;
    let mut entries: Vec<EnvUpdateEntry> = Vec::new();
    let mut seen = HashSet::new();
    for line in lines {
        let line = line.as_ref();
        let Some((key, _)) = split_line(&mut re, line)? else {
            continue;
        };
        if seen.insert(key.clone()) {
            let line = sb_js::trim_end(line).to_owned();
            entries.push(EnvUpdateEntry { key, line });
        }
    }
    Ok(entries)
}

/// How many physical lines a value takes: more than one when it is quoted across lines.
fn quoted_block_length(lines: &[&str], start: usize, rest: &str) -> Result<usize, EnvFileError> {
    let trimmed = sb_js::trim(rest);
    let Some(quote) = trimmed
        .chars()
        .next()
        .filter(|c| matches!(c, '"' | '\'' | '`'))
    else {
        return Ok(1);
    };
    let body = trimmed.get(1..).unwrap_or_default();
    // dotenv also closes on a quote after a backslash when only a comment follows it.
    let mut unescaped = Regex::new(&format!(r"(?<!\\){quote}"), "")?;
    let mut last = Regex::new(
        &format!(r"^(?:\\{quote}|[^{quote}])*{quote}\s*(?:#.*)?$"),
        "",
    )?;
    if unescaped.test(body)? || last.test(body)? {
        return Ok(1);
    }
    for (i, line) in lines.iter().enumerate().skip(start + 1) {
        if unescaped.test(line)? {
            return Ok(i - start + 1);
        }
    }
    Ok(1)
}

/// `text.split(/\r?\n/)`, without the empty piece a final newline leaves.
fn split_lines(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text.split('\n').collect();
    let ended = lines.len().saturating_sub(1);
    for line in lines.iter_mut().take(ended) {
        *line = line.strip_suffix('\r').unwrap_or(line);
    }
    if lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

pub fn merge_env_content(
    existing: &str,
    updates: &[EnvUpdateEntry],
    options: &PersistSetupOptions,
) -> Result<MergeEnvResult, EnvFileError> {
    let mut re = Regex::new(ENV_LINE, "")?;
    // A `Map` of the updates: a repeated key keeps its first place and its last line.
    let mut pending: Vec<(&str, &str)> = Vec::new();
    for entry in updates {
        match pending.iter_mut().find(|(key, _)| *key == entry.key) {
            Some(slot) => slot.1 = &entry.line,
            None => pending.push((&entry.key, &entry.line)),
        }
    }
    let is_default = |key: &str| options.default_keys.iter().any(|k| k == key);
    let is_owned = |key: &str| options.owned_keys.iter().any(|k| k == key);

    let mut result = MergeEnvResult::default();
    let mut out: Vec<&str> = Vec::new();
    let source = split_lines(existing);
    let mut i = 0;
    while let Some(&line) = source.get(i) {
        let Some((key, rest)) = split_line(&mut re, line)? else {
            out.push(line);
            i += 1;
            continue;
        };
        let span = quoted_block_length(&source, i, &rest)?;
        let block = source.get(i..i + span).unwrap_or_default();
        i += span;

        if let Some(at) = pending.iter().position(|(k, _)| *k == key) {
            let (_, replacement) = pending.remove(at);
            if is_default(&key) {
                // The file already defines it: the person's value stays.
                result.preserved.push(key);
                out.extend_from_slice(block);
            } else {
                out.push(replacement);
                result.replaced.push(key);
            }
        } else if result.replaced.contains(&key) {
            // A later copy of a rewritten key would be the one dotenv reads: dropped.
        } else if is_owned(&key) && !is_default(&key) {
            result.removed.push(key);
        } else {
            result.preserved.push(key);
            out.extend_from_slice(block);
        }
    }

    if !pending.is_empty() {
        if out.last().is_some_and(|l| !l.is_empty()) {
            out.push("");
        }
        out.push(ADDED_HEADER);
        for (key, line) in &pending {
            result.added.push((*key).to_owned());
            out.push(line);
        }
    }
    if !out.is_empty() {
        result.content = out.join("\n") + "\n";
    }
    Ok(result)
}
