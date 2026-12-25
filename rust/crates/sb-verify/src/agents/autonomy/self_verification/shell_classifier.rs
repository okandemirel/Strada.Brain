//! Did a shell command run a verifier, and does its exit status speak for it?

use sb_js::JsError;
use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, template_string};
use sb_security::security::shell_lexer::{ShellHazard, ShellOperator, lex_shell};

use super::super::constants::is_verification_tool_name;

/// `"ran" | "maybe" | "no"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellRun {
    /// Every verifier the shell reached decides the line's exit status.
    Ran,
    /// A verifier ran, or may have, but the exit status is another command's.
    Maybe,
    /// No verifier, or one the shell could not have reached.
    No,
}

impl ShellRun {
    pub fn as_str(self) -> &'static str {
        match self {
            ShellRun::Ran => "ran",
            ShellRun::Maybe => "maybe",
            ShellRun::No => "no",
        }
    }
}

/// A shell command is a verification when the program it invokes is a verifier.
fn is_verifier_head(text: &str) -> Result<bool, JsError> {
    re!(
        concat!(
            r"^(?:[A-Za-z_][A-Za-z0-9_]*=\S*\s+)*",
            r"(?:(?:npx|bunx|pnpm\s+(?:exec|dlx)|yarn\s+dlx)\s+)?",
            r"(?:",
            r"(?:npm|pnpm|yarn|bun)\s+(?:run\s+)?(?:test|build|check|lint|typecheck|verify|compile)[\w:.-]*",
            r"|(?:tsc|eslint|vitest|jest|pytest|mocha)",
            r"|python3?\s+(?:-m\s+(?:pytest|unittest)|manage\.py\s+test)|go\s+vet",
            r"|dotnet\s+(?:build|test|vstest)",
            r"|(?:make|cargo|go|gradle|\.\/gradlew|mvn|msbuild|xcodebuild)\s+(?:test|build|check|lint|verify|compile)",
            r")(?:\s|$)"
        ),
        "iu"
    )
    .test(text)
}

fn is_pipe(op: Option<&ShellOperator>) -> bool {
    matches!(op, Some(ShellOperator::Pipe | ShellOperator::PipeBoth))
}

/// Read with the shared shell lexer, so quotes, newlines and a lone `&` split commands where the
/// shell splits them.
pub fn shell_verification(command: &str) -> Result<ShellRun, JsError> {
    let read = lex_shell(command, None)?;
    // A line the shell cannot parse fails before anything in it runs.
    if read.has(ShellHazard::Unterminated) {
        return Ok(ShellRun::No);
    }
    let mut commands = read.commands.as_slice();
    let mut operators = read.operators.as_slice();
    // A trailing `;` or newline ends the line; it adds no command.
    while let [rest @ .., last] = commands
        && !rest.is_empty()
        && last.is_empty()
        && let [
            before @ ..,
            ShellOperator::Semicolon | ShellOperator::Newline,
        ] = operators
    {
        commands = rest;
        operators = before;
    }
    let text = |i: usize| {
        commands.get(i).map_or_else(String::new, |words| {
            words
                .iter()
                .map(|word| word.value.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        })
    };
    let always_true = re!(r"^(?:true|:)\s*$", "u");
    let always_false = re!(r"^(?:false)\s*$", "u");
    let mut verdict = ShellRun::No;
    for i in 0..commands.len() {
        if !is_verifier_head(&text(i))? {
            continue;
        }
        // Whether this command runs is decided where its pipeline starts.
        let mut start = i;
        while start > 0 && is_pipe(operators.get(start - 1)) {
            start -= 1;
        }
        let before = start.checked_sub(1).and_then(|at| operators.get(at));
        let left = start.checked_sub(1).map_or_else(String::new, &text);
        if before == Some(&ShellOperator::And) && always_false.test(&left)? {
            continue;
        }
        if before == Some(&ShellOperator::Or) && always_true.test(&left)? {
            continue;
        }
        // A failure skips every later `&&`, so only an all-`&&` tail keeps its status.
        let after = operators.get(i..).unwrap_or_default();
        let decides = before != Some(&ShellOperator::Or)
            && !read.has(ShellHazard::Grouping)
            && !is_pipe(after.first())
            && after
                .iter()
                .all(|op| *op == ShellOperator::And || is_pipe(Some(op)));
        if !decides {
            return Ok(ShellRun::Maybe);
        }
        verdict = ShellRun::Ran;
    }
    Ok(verdict)
}

/// What [`tool_reports_verdict`] reads of a result.
#[derive(Clone, Copy, Debug, Default)]
pub struct VerdictResult<'a> {
    pub is_error: Option<bool>,
    pub content: Option<&'a Value>,
    pub metadata: Option<&'a Object>,
}

/// Does this tool call's `isError` report a verdict rather than a broken tool?
pub fn tool_reports_verdict(
    tool_name: &str,
    input: Option<&Object>,
    result: Option<VerdictResult<'_>>,
) -> Result<bool, JsError> {
    if let Some(result) = result
        && result.is_error == Some(true)
    {
        // The metadata speaks first: only without its word is the content made a text.
        if never_started(result.metadata) {
            return Ok(false);
        }
        let content = match result.content {
            None | Some(Value::Null | Value::Undefined) => String::new(),
            Some(value) => template_string(value, &mut DepthGuard::new(4_400))?,
        };
        if says_never_started(&content)? {
            return Ok(false);
        }
    }
    if is_verification_tool_name(tool_name) {
        return Ok(true);
    }
    if tool_name != "shell_exec" {
        return Ok(false);
    }
    match input.and_then(|i| i.get("command")).and_then(Value::as_str) {
        Some(command) => Ok(shell_verification(&command.to_string_lossy())? != ShellRun::No),
        None => Ok(false),
    }
}

/// Structured signals only, of a result that says it failed: a timeout, exit 126/127, or the
/// tool's own line for a spawn error.
pub(super) fn infrastructure_failure(
    content: &str,
    metadata: Option<&Object>,
) -> Result<bool, JsError> {
    Ok(never_started(metadata) || says_never_started(content)?)
}

/// A timeout, or exit 126/127.
fn never_started(metadata: Option<&Object>) -> bool {
    let get = |key: &str| metadata.and_then(|m| m.get(key));
    get("timedOut") == Some(&Value::Bool(true))
        || get("exitCode")
            .and_then(Value::as_number)
            .is_some_and(|code| code == 126.0 || code == 127.0)
}

/// The tool's own line for a spawn error.
fn says_never_started(content: &str) -> Result<bool, JsError> {
    re!(r"^Error: failed to execute command", "u").test(content)
}

/// Did a shell verifier exit non-zero, or fail to say? `result_content` stands in for an empty
/// `output`; `command` is the echo to remove before the footer is read.
pub(super) fn shell_exited_non_zero(
    output: &str,
    result_content: &str,
    metadata: Option<&Object>,
    command: Option<&str>,
) -> Result<bool, JsError> {
    match metadata.and_then(|m| m.get("exitCode")) {
        Some(Value::Number(code)) => return Ok(*code != 0.0),
        Some(Value::String(code)) => {
            let code = code.to_string_lossy();
            let code = sb_js::trim(&code);
            if re!(r"^\d+$", "u").test(code)? {
                return Ok(sb_js::number::to_number(code) != 0.0);
            }
        }
        _ => {}
    }
    let mut body = if output.is_empty() {
        result_content
    } else {
        output
    };
    // The echo is not the footer: the exact echo of the command is removed first.
    if let Some(command) = command
        && let Some(rest) = body.strip_prefix(&format!("$ {command}\n"))
    {
        body = rest;
    }
    // The last footer before stdout.
    let head = re!(r"\n--- (?:stdout|stderr) ---", "u")
        .split(body)?
        .into_iter()
        .next()
        .unwrap_or_default();
    let footers = re!(
        r"(?:^|\n)Exit code: (\d+)(?: \| Duration: \d+ms)?[ \t]*(?=\n|$)",
        "gu"
    )
    .all(&head)?;
    Ok(footers
        .last()
        .and_then(|m| crate::re::group(m, 1))
        .is_none_or(|code| sb_js::number::to_number(&code) != 0.0))
}
