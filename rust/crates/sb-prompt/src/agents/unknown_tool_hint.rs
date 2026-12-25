//! `agents/unknown-tool-hint.ts`: what to say when the model calls a tool that does not exist.

use sb_js::{JsError, JsString, to_lower_case};

use crate::js;

const ALIASES: &[(&str, &str)] = &[
    (
        "^(bash|sh|zsh|shell|run_command|run_shell|execute_command|terminal|exec)$",
        "shell_exec",
    ),
    ("^(read_file|cat|view_file|open_file|read)$", "file_read"),
    ("^(write_file|create_file|save_file|write)$", "file_write"),
    (
        "^(edit_file|str_replace|replace_in_file|patch|edit)$",
        "file_edit",
    ),
    ("^(delete_file|remove_file|rm|unlink)$", "file_delete"),
    ("^(ls|list_files|list_dir|dir|readdir)$", "list_directory"),
    ("^(grep|rg|ripgrep|search_text|search)$", "grep_search"),
    ("^(find|glob|find_files|list_glob)$", "glob_search"),
    ("^(git)$", "git_status"),
];

/// The most plausible registered tool for `name`, or `None` when nothing is close.
pub fn suggest_tool(name: &str, registered: &[String]) -> Result<Option<String>, JsError> {
    let input = JsString::from(name);
    for &(source, target) in ALIASES {
        if js::test(&js::re(source, "i")?, &input)? && registered.iter().any(|n| n == target) {
            return Ok(Some(target.to_owned()));
        }
    }
    let lower = to_lower_case(name);
    let tokens: Vec<&str> = lower
        .split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
        .filter(|t| sb_js::len16(t) >= 3)
        .collect();
    let mut best: Option<(&String, usize)> = None;
    for candidate in registered {
        let c = to_lower_case(candidate);
        let mut score = 0;
        if c.contains(&lower) || lower.contains(&c) {
            score += 3;
        }
        score += tokens.iter().filter(|t| c.contains(**t)).count();
        if score > 0 && best.is_none_or(|(_, s)| score > s) {
            best = Some((candidate, score));
        }
    }
    Ok(best.map(|(name, _)| name.clone()))
}

pub fn unknown_tool_message(name: &str, registered: &[String]) -> Result<String, JsError> {
    let suggestion = match suggest_tool(name, registered)? {
        Some(s) if !s.is_empty() => format!(" — did you mean {s}?"),
        _ => String::new(),
    };
    Ok(format!(
        "Error: unknown tool '{name}'{suggestion} Only the tools in this request's tool list exist; call one of those by its exact name."
    ))
}
