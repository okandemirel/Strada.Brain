//! `agents/tools/shell-sensitive-paths.ts`.
//!
//! The sensitive-path check `shell_exec` runs over a command's words.
//!
//! A best-effort guard, not a sandbox: a program can open files its command line never names.
//! Every word is read the way the shell reads it (the shared lexer) and expanded the way the
//! shell will expand it: variables from the child's environment and the command's own literal
//! assignments, globs against the files on disk. What cannot be known before the command runs
//! is judged conservatively.

use sb_js::JsError;
use sb_security::security::shell_lexer::lex_shell;

use super::shell_guard::bindings::bindings;
use super::shell_guard::expand::word_patterns;
use super::shell_guard::judge::{candidates, judge};
use super::shell_guard::prepare::{all_words, cmd_reading, prepare, shown_as, word};
use super::shell_guard::{Scope, TARGET, fixed, group, lossy, test, units};

const DEFAULT_GLOB_ENTRY_BUDGET: f64 = 10_000.0;

#[derive(Clone, Debug, Default)]
pub struct SensitiveScanOptions {
    /// The environment the child will get (`shell_exec` passes `buildShellEnv`'s output).
    pub env: Vec<(String, String)>,
    pub home: Option<String>,
    /// Also read the words as cmd.exe would. Defaults to running on Windows.
    pub cmd: Option<bool>,
    /// Directory entries a glob may examine before it is judged conservatively instead.
    pub glob_entry_budget: Option<f64>,
}

/// `os.homedir()`.
fn home_dir() -> String {
    std::env::home_dir()
        .map(|home| home.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Words of a shell command that name, or expand to, a path the sensitive-file blocklist
/// refuses, resolved against `cwd`. Returned as written. Flags are skipped but their `=value`
/// (and a short option's attached value) is read.
///
/// # Errors
/// What the original throws: `$constructor` and its like, and the matcher's own limits.
pub fn sensitive_command_paths(
    command: &str,
    cwd: &str,
    options: &SensitiveScanOptions,
) -> Result<Vec<String>, JsError> {
    scan_command(command, cwd, options, 0)
}

fixed!(IDENTIFIER, r"[A-Za-z_]\w*", "g");
fixed!(NOT_A_VERB, r"^(?:[A-Za-z_]\w*=.*|builtin|command)$", "");

fn scan_command(
    command: &str,
    cwd: &str,
    options: &SensitiveScanOptions,
    eval_depth: u32,
) -> Result<Vec<String>, JsError> {
    let cmd = options.cmd.unwrap_or(cfg!(windows));
    let prepared = prepare(command)?;
    let read = lex_shell(&prepared, Some(cmd))?;
    let prepared = units(&prepared);
    let flags: std::collections::HashSet<String> = sb_js::jsre::match_all(&prepared, &IDENTIFIER)?
        .iter()
        .filter_map(|found| group(found, &prepared, 0))
        .map(|name| lossy(&name))
        .collect();
    let env = options.env.as_slice();
    let home = options.home.clone().unwrap_or_else(|| {
        env.iter()
            .find(|(key, _)| key == "HOME")
            .map_or_else(home_dir, |(_, value)| value.clone())
    });
    let scope = Scope {
        cwd,
        home,
        cmd,
        env,
        vars: bindings(&read.commands, &prepared)?,
        dot_matches: cmd || flags.contains("dotglob") || flags.contains("GLOBIGNORE"),
        globstar: flags.contains("globstar"),
        nocase: cmd || flags.contains("nocaseglob"),
        glob_entry_budget: options
            .glob_entry_budget
            .unwrap_or(DEFAULT_GLOB_ENTRY_BUDGET),
    };

    let mut hits: Vec<String> = Vec::new();
    let mut words = Vec::new();
    all_words(&read, &mut words);
    for marked in words {
        let mut held = word(marked);
        let target = held.value.first() == Some(&TARGET);
        if target {
            held.value.remove(0);
            let mut raw = held.raw.chars();
            raw.next();
            held.raw = raw.as_str().to_owned();
        }
        let shown = shown_as(&held.raw);
        if shown.is_empty() || hits.contains(&shown) {
            continue;
        }
        let mut variants = word_patterns(&held, &scope, 0)?;
        if cmd {
            variants.extend(word_patterns(&cmd_reading(&held)?, &scope, 0)?);
        }
        'variants: for variant in &variants {
            for candidate in candidates(variant)? {
                if judge(&candidate, &scope, target)? {
                    hits.push(shown);
                    break 'variants;
                }
            }
        }
    }
    // `eval` joins its arguments and parses them again: read that line too.
    for words in &read.commands {
        let mut at = None;
        for (i, w) in words.iter().enumerate() {
            if !test(&NOT_A_VERB, &units(&w.value))? {
                at = Some(i);
                break;
            }
        }
        let Some(at) = at else { continue };
        if words.get(at).is_none_or(|w| w.value != "eval") || eval_depth >= 3 {
            continue;
        }
        let tail = words.get(at..).unwrap_or_default();
        let line: Vec<&str> = tail.iter().skip(1).map(|w| w.value.as_str()).collect();
        let inner = scan_command(&shown_as(&line.join(" ")), cwd, options, eval_depth + 1)?;
        if !inner.is_empty() {
            let raws: Vec<&str> = tail.iter().map(|w| w.raw.as_str()).collect();
            hits.push(shown_as(&raws.join(" ")));
        }
    }
    Ok(hits)
}
