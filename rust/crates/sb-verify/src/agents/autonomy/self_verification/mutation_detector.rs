//! Which calls verify, and which files a mutating call touched.

use std::collections::HashSet;

use sb_js::JsError;
use sb_js::json::{Object, Value};
use sb_security::security::shell_lexer::lex_shell;

use super::super::constants::{
    STRADA_GENERATOR_TOOLS, extract_file_paths, generator_written_files, has_compilable_ext,
    is_verification_tool_name,
};
use super::super::executed_tools::ExecutedToolCall;
use super::shell_classifier::{ShellRun, shell_verification};

/// `input.command` when it is a string.
pub(super) fn command_of(input: &Object) -> Option<String> {
    input
        .get("command")
        .and_then(Value::as_str)
        .map(sb_js::JsString::to_string_lossy)
}

pub(super) fn is_verification_tool(tool_name: &str, input: &Object) -> Result<bool, JsError> {
    if is_verification_tool_name(tool_name) {
        return Ok(true);
    }
    if tool_name != "shell_exec" {
        return Ok(false);
    }
    let command = command_of(input).unwrap_or_default();
    let command = sb_js::trim(&command);
    Ok(!command.is_empty() && shell_verification(command)? != ShellRun::No)
}

/// Programs that write the files named on their command line.
const SHELL_WRITERS: &[&str] = &[
    "mv", "cp", "rm", "touch", "tee", "sed", "perl", "truncate", "install", "ln",
];

/// An insertion-ordered set, as the original's `Set`.
#[derive(Default)]
struct Named {
    order: Vec<String>,
    seen: HashSet<String>,
}

impl Named {
    fn add(&mut self, item: &str) {
        if self.seen.insert(item.to_owned()) {
            self.order.push(item.to_owned());
        }
    }
}

/// The files a mutation touched. For `shell_exec`, the compilable files a writing command names.
pub(super) fn mutated_files(
    call: &ExecutedToolCall,
    metadata: Option<&Object>,
) -> Result<Vec<String>, JsError> {
    let tool_name = call.tool_name.as_str();
    if STRADA_GENERATOR_TOOLS.contains(&tool_name) {
        let mut named = Named::default();
        for file in extract_file_paths(&call.input)? {
            named.add(&file);
        }
        let output = call.output.to_string_lossy();
        for file in generator_written_files(&output, call.is_error, metadata)? {
            named.add(&file);
        }
        return Ok(named.order);
    }
    if tool_name != "shell_exec" {
        return extract_file_paths(&call.input);
    }
    let read = lex_shell(&command_of(&call.input).unwrap_or_default(), None)?;
    let mut named = Named::default();
    for target in read
        .redirect_targets
        .iter()
        .filter(|t| has_compilable_ext(t))
    {
        named.add(target);
    }
    let assignment = re!(r"^[A-Za-z_]\w*=", "u");
    let separator = re!(r"[/\\]", "u");
    let in_place = re!(r"^-[A-Za-z]*i|^--in-place", "u");
    for words in &read.commands {
        let mut at = 0;
        while let Some(word) = words.get(at)
            && assignment.test(&word.value)?
        {
            at += 1;
        }
        let program = words.get(at).map_or("", |w| w.value.as_str());
        let program = separator.split(program)?.pop().unwrap_or_default();
        if !SHELL_WRITERS.contains(&program.as_str()) {
            continue;
        }
        let args: Vec<&str> = words
            .iter()
            .skip(at + 1)
            .map(|w| w.value.as_str())
            .collect();
        // sed and perl only write in place.
        if program == "sed" || program == "perl" {
            let mut writes = false;
            for arg in &args {
                writes = writes || in_place.test(arg)?;
            }
            if !writes {
                continue;
            }
        }
        for arg in args.iter().filter(|a| has_compilable_ext(a)) {
            named.add(arg);
        }
    }
    Ok(named.order)
}

/// Does this change reach the compiler? A deleted directory under Assets/ or Packages/ took its
/// scripts with it.
pub(super) fn affects_compilation(tool_name: &str, file: &str) -> Result<bool, JsError> {
    if has_compilable_ext(file) {
        return Ok(true);
    }
    Ok(tool_name == "file_delete_directory"
        && re!(r"(^|[/\\])(?:Assets|Packages)(?:[/\\]|$)", "u").test(file)?)
}

/// A path that holds tests rather than the code under test.
pub fn looks_like_test_file(path: &str) -> Result<bool, JsError> {
    let normalized = path.replace('\\', "/");
    // A Tests/ directory is one whatever its casing.
    if re!(r"(?:^|\/)[Tt]ests?\/", "u").test(&normalized)? {
        return Ok(true);
    }
    Ok(re!(r"Tests?\.(?:cs|ts|tsx|js)$", "u").test(&normalized)?
        || re!(r"\.(?:test|spec)\.(?:ts|tsx|js)$", "u").test(&normalized)?)
}
