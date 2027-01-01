//! `agents/tools/shell-exec.ts`.
//!
//! `redirectSourceProjectPath` and `redirectSourceWorkingDirectory` live in `sb-security`.

use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolResultMetadata,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, to_number};
use sb_js::{JsError, JsString, Regex, to_lower_case};
use sb_proc::host::{Host, SystemHost};
use sb_proc::utils::process_runner::{RunOptions, RunResult, run_process_with};
use sb_rt::{start, yield_now};
use sb_security::agents::tools::shell_exec::{
    redirect_source_project_path, redirect_source_working_directory,
};
use sb_security::security::path_guard::{PathApi, ValidatePathOptions};
use sb_security::security::shell_lexer::{ShellLex, ShellWord, lex_shell};

use super::dotnet::runner::shell_env;
use super::dotnet::shell::{LineResult, shell_dotnet};
use super::js::{self, fail, join, join_with, schema, to_js_string};
use super::shell_guard::{Carried, fixed, test, units};
pub use super::shell_sensitive_paths::{SensitiveScanOptions, sensitive_command_paths};

const DEFAULT_TIMEOUT_MS: f64 = 30_000.0; // 30 seconds
const MIN_TIMEOUT_MS: f64 = 100.0; // 100 ms minimum
const MAX_TIMEOUT_MS: f64 = 600_000.0; // 10 minutes maximum

/// Commands that are always blocked for safety.
const BLOCKED_COMMANDS: [&str; 12] = [
    "rm -rf /",
    "rm -rf /*",
    "mkfs",
    "dd if=",
    ":(){",
    "fork bomb",
    "chmod -R 777 /",
    "chown -R",
    "wget|sh",
    "curl|sh",
    "curl|bash",
    "wget|bash",
];

const DANGEROUS_PIPE_PATTERNS: [(&str, &str); 6] = [
    (r"\|\s*sh\b", "i"),
    (r"\|\s*bash\b", "i"),
    (r"\|\s*zsh\b", "i"),
    (r"\|\s*rm\b", "i"),
    (r">\s*\/dev\/sd", "i"),
    (r">\s*\/dev\/nvme", "i"),
];

/// Command substitution, inline script execution and other shell injection vectors that
/// bypass the simple blocklist: pattern, flags, label.
const INJECTION_PATTERNS: [(&str, &str, &str); 23] = [
    (
        r"\$\(",
        "",
        "command substitution $() — split into separate plain commands and run them one by one",
    ),
    (r"`[^`]+`", "", "command substitution via backticks"),
    (r"\bpython[23]?\s+-c\b", "i", "inline Python execution"),
    (r"\bnode\s+-e\b", "i", "inline Node.js execution"),
    (r"\bperl\s+-e\b", "i", "inline Perl execution"),
    (r"\bruby\s+-e\b", "i", "inline Ruby execution"),
    (r"\bphp\s+-r\b", "i", "inline PHP execution"),
    (
        r"\brm\s+(-[a-zA-Z]*f|-[a-zA-Z]*r){2}\b",
        "",
        "recursive force remove",
    ),
    (
        r"\bchmod\s+(-R\s+)?[0-7]{3,4}\s+\/(?!app\b)",
        "i",
        "chmod on system path",
    ),
    (r"\bchown\s+-R\b", "i", "recursive chown"),
    (r"\bkill\s+-9\s+-1\b", "", "kill all processes"),
    (r"\bnc\s+-[a-zA-Z]*l", "i", "netcat listener"),
    (r"\bncat\s+-[a-zA-Z]*l", "i", "ncat listener"),
    (
        r"\bbase64\s.*\|\s*(sh|bash|zsh)\b",
        "i",
        "base64-decoded shell execution",
    ),
    (
        r"\bprintf\s.*\|\s*(sh|bash|zsh)\b",
        "i",
        "printf-to-shell execution",
    ),
    (r"\bawk\b[^|;&]*\bsystem\s*\(", "i", "awk system() call"),
    (
        r"\bperl\b[^|;&]*\bsystem\s*\(|\bperl\b[^|;&]*\bexec\s*\(",
        "i",
        "perl system()/exec() call",
    ),
    (
        r"\bfind\b[^|;&]*\s-(exec|execdir|ok|okdir)\b",
        "i",
        "find -exec/-ok process execution",
    ),
    (
        r"\bxargs\b(?:\s+-[a-zA-Z]+)*\s+(?:-[a-zA-Z]+\s+)*(sh|bash|zsh|ksh|dash)\b",
        "i",
        "xargs invoking a shell",
    ),
    (
        r"(?:^|[;&|(]\s*)env\s+(?:-[a-zA-Z]+\s+)*(?:[A-Za-z_][A-Za-z0-9_]*=\S*\s+)*(sh|bash|zsh|ksh|dash)\b",
        "i",
        "env launching a shell",
    ),
    (
        r"(?:^|[;&|(]\s*)(?:\/bin\/)?(sh|bash|zsh|ksh|dash)\s+-c\b",
        "i",
        "nested shell -c invocation",
    ),
    (
        r"\bgit\b[^|;&]*core\.fsmonitor\b",
        "i",
        "git core.fsmonitor injection",
    ),
    (
        r"(?:^|[;&|(]\s*)sudo\b",
        "",
        "privilege escalation via sudo",
    ),
];

pub struct ShellExecTool {
    host: Rc<dyn Host>,
}

impl Default for ShellExecTool {
    fn default() -> Self {
        ShellExecTool {
            host: Rc::new(SystemHost::default()),
        }
    }
}

impl ShellExecTool {
    pub fn new() -> Self {
        Self::default()
    }

    /// On a stand-in for the machine.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn with_host(host: Rc<dyn Host>) -> Self {
        ShellExecTool { host }
    }
}

fn js_typeof(value: &Value) -> &'static str {
    match value {
        Value::Undefined => "undefined",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Null | Value::Array(_) | Value::Object(_) => "object",
    }
}

/// `Number(value)` of a value that is neither `undefined` nor `null`.
fn js_number(value: &Value) -> Result<f64, AppError> {
    Ok(match value {
        Value::Number(n) => *n,
        Value::Bool(b) => f64::from(u8::from(*b)),
        other => to_number(&to_js_string(other)?.to_string_lossy()),
    })
}

/// The caller's `ok_exit_codes`, or `None` where it is not a list of exit codes.
fn named_exit_codes(value: &Value) -> Option<HashSet<i64>> {
    let Value::Array(codes) = value else {
        return None;
    };
    if codes.is_empty() {
        return None;
    }
    codes
        .iter()
        .map(|code| match code {
            Value::Number(c) if c.fract() == 0.0 && (0.0..=255.0).contains(c) => Some(*c as i64),
            _ => None,
        })
        .collect()
}

#[async_trait::async_trait(?Send)]
impl IToolBase for ShellExecTool {
    fn name(&self) -> String {
        "shell_exec".to_owned()
    }

    fn description(&self) -> String {
        "Execute a shell command in the project directory. Use this to run builds (dotnet build), tests (dotnet test), git commands, and other development tools. Commands run with a timeout and output is captured, using the platform shell (bash on macOS/Linux, cmd.exe on Windows). Dangerous commands (rm -rf /, shutdown, etc.) and process-execution escapes (find -exec, awk system(), xargs-to-shell, nested sh -c, sudo) are blocked, and so is a command that names a secret file or has a glob/variable that expands to one. These are best-effort guards, not a sandbox.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"command":{"type":"string","description":"The shell command to execute (e.g., 'dotnet build', 'git status', 'ls -la')"},"working_directory":{"type":"string","description":"Working directory relative to project root. Optional, defaults to project root."},"timeout_ms":{"type":"number","description":"Timeout in milliseconds (default: 30000, max: 300000). Use higher values for builds."},"ok_exit_codes":{"type":"array","items":{"type":"integer"},"description":"Exit codes that mean the command did its job (default: [0]). Use it for predicates whose non-zero exit is an answer, not a failure — e.g. [0, 1] for 'grep' or 'git diff --exit-code'. Common predicates (grep/rg/test/git diff --exit-code) already accept exit 1."}},"required":["command"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(fail("Error: shell execution is disabled in read-only mode"));
        }

        // Explicit validation before `String()` coercion.
        let raw = match input.get("command") {
            None | Some(Value::Undefined | Value::Null) => {
                return Ok(fail("Error: 'command' is required"));
            }
            Some(Value::String(raw)) => raw,
            Some(other) => {
                return Ok(fail(
                    format!(
                        "Error: 'command' must be a string, got {}",
                        js_typeof(other)
                    )
                    .as_str(),
                ));
            }
        };
        let requested = Carried::new(&js::trimmed(raw));

        // Under a workspace lease the task text carries the user's real project path, a
        // stale name for the tree the agent works in: point it at the workspace.
        let command_text = redirect_source_project_path(
            &requested.text,
            context.source_project_path.as_deref(),
            &context.project_path,
        );
        let redirected = command_text != requested.text;
        if command_text.is_empty() {
            return Ok(fail(
                "Error: 'command' is required (must be a non-empty string)",
            ));
        }
        let command = Rc::new(Carried {
            text: command_text,
            ..requested
        });
        let shown = command.restore(&command.text);
        let head = shown.slice(0, Some(200));

        if let Some(reason) = check_command_safety(&command.text).map_err(js::js_error)? {
            return Ok(fail(join(&[
                &JsString::from(
                    format!("Error: command blocked for safety — {reason} (command=\"").as_str(),
                ),
                &head,
                &JsString::from("\")"),
            ])));
        }

        // The caller's list is exclusive when given; the predicate allowance applies only
        // when it is omitted.
        let ok_exit_codes = match input.get("ok_exit_codes") {
            None | Some(Value::Undefined) => {
                let mut codes = predicate_exit_codes(&command.text).map_err(js::js_error)?;
                codes.insert(0);
                codes
            }
            Some(named) => match named_exit_codes(named) {
                Some(codes) => codes,
                None => {
                    return Ok(fail(
                        "Error: 'ok_exit_codes' must be a non-empty array of integers between 0 and 255",
                    ));
                }
            },
        };
        let mut timeout_ms = DEFAULT_TIMEOUT_MS;
        if let Some(raw_timeout) = js::member(&input, "timeout_ms") {
            let parsed = js_number(raw_timeout)?;
            if !parsed.is_finite() {
                return Ok(fail(join(&[
                    &JsString::from("Error: 'timeout_ms' must be a finite number, got "),
                    &to_js_string(raw_timeout)?,
                ])));
            }
            if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&parsed) {
                return Ok(fail(
                    format!(
                        "Error: 'timeout_ms' out of range — got {}ms, must be between {}ms and {}ms (10 min max)",
                        number_to_string(parsed),
                        number_to_string(MIN_TIMEOUT_MS),
                        number_to_string(MAX_TIMEOUT_MS)
                    )
                    .as_str(),
                ));
            }
            timeout_ms = parsed.floor();
        }

        // Under a workspace lease `projectPath` is the lease copy, and naming the real root
        // is not an escape: map the source root onto the lease.
        let requested_wd = Carried::new(&js::string_member(&input, "working_directory", "")?);
        let rel_wd = redirect_source_working_directory(
            &requested_wd.text,
            context.source_project_path.as_deref(),
            &context.project_path,
            PathApi::native(),
        );
        let mut cwd = context.project_path.clone();
        if !rel_wd.is_empty() {
            let check = js::validate(
                &context.project_path,
                &requested_wd.for_system(&rel_wd),
                ValidatePathOptions::default(),
            )
            .await?;
            if !check.valid {
                return Ok(fail(join(&[
                    &JsString::from(
                        "Error: working directory must be within the project (working_directory=\"",
                    ),
                    &requested_wd.restore(&rel_wd),
                    &JsString::from(
                        format!(
                            "\", reason={})",
                            check.error.as_deref().unwrap_or("validation failed")
                        )
                        .as_str(),
                    ),
                ])));
            }
            cwd = check.full_path;
        }

        // Default-deny environment: the command is model-authored.
        let child_env = shell_env(&*self.host);

        // The same sensitive-path blocklist the file tools apply, over every word as the
        // shell will expand it. A best-effort name check, not a sandbox.
        let options = SensitiveScanOptions {
            env: child_env.clone(),
            cmd: Some(self.host.platform() == "win32"),
            ..SensitiveScanOptions::default()
        };
        let sensitive =
            sensitive_command_paths(&command.text, &cwd, &options).map_err(js::js_error)?;
        if !sensitive.is_empty() {
            let named: Vec<JsString> = sensitive.iter().map(|s| command.restore(s)).collect();
            return Ok(fail(join(&[
                &JsString::from("Error: command names, or could expand to, a sensitive path ("),
                &join_with(&named, ", "),
                &JsString::from(
                    ") — refused. Name the files you need explicitly (narrow a glob by extension, avoid unknown variables) and leave secrets and lease sidecars alone.",
                ),
            ])));
        }
        // `dotnet test --no-build` runs what bin/ holds, which a failed build left older
        // than the code on disk; the dotnet tools keep that record.
        let dotnet = start(shell_dotnet(
            command.clone(),
            cwd.clone(),
            context.project_path.clone(),
        ))
        .await
        .map_err(js::js_error)?;
        if let Some(refusal) = dotnet.as_ref().and_then(|d| d.refusal.clone()) {
            let mut extra = Object::new();
            extra.insert("verdict", Value::String(JsString::from("NOT MEASURED")));
            return Ok(ToolExecutionResult {
                content: refusal,
                is_error: Some(false),
                metadata: Some(ToolResultMetadata {
                    extra,
                    ..ToolResultMetadata::default()
                }),
            });
        }
        let started_at = self.host.now();
        let (shell, mut args) = resolve_platform_shell(&*self.host);
        args.push(command.for_system(&command.text));
        let attempt = async {
            let result = run_process_with(
                self.host.clone(),
                RunOptions {
                    command: shell,
                    args,
                    cwd,
                    timeout_ms,
                    env: Some(child_env.into_iter().map(|(k, v)| (k, Some(v))).collect()),
                    max_output: None,
                    signal: context.signal.clone(),
                },
            )
            .await
            .map_err(|error| {
                let code = error.code().map(str::to_owned);
                (error.to_string(), code)
            })?;
            let stale = match dotnet {
                Some(dotnet) => start(dotnet.settle(LineResult {
                    exit_code: result.exit_code,
                    timed_out: result.timed_out,
                    stdout: result.stdout.clone(),
                    stderr: result.stderr.clone(),
                }))
                .await
                .map_err(|error| (error.message, None))?,
                // `await undefined`.
                None => {
                    yield_now().await;
                    None
                }
            };
            Ok::<_, (String, Option<String>)>((result, stale))
        };
        match attempt.await {
            Ok((result, stale)) => {
                let mut body = format_result(&shown, &result);
                if let Some(stale) = &stale {
                    body = join(&[stale, &JsString::from("\n\n"), &body]);
                }
                if redirected {
                    body = join(&[
                        &JsString::from(
                            format!(
                                "Note: this command named the project's source path, which does not hold your work. It was redirected to your workspace at {} — use that path directly.\n\n",
                                context.project_path
                            )
                            .as_str(),
                        ),
                        &body,
                    ]);
                }
                let mut extra = Object::new();
                extra.insert("exitCode", Value::Number(result.exit_code as f64));
                extra.insert("timedOut", Value::Bool(result.timed_out));
                extra.insert("durationMs", Value::Number(result.duration_ms));
                if stale.is_some() {
                    extra.insert("verdict", Value::String(JsString::from("NOT MEASURED")));
                }
                Ok(ToolExecutionResult {
                    content: body,
                    // A non-zero exit or a timeout is an error, unless the exit is the
                    // answer.
                    is_error: Some(result.timed_out || !ok_exit_codes.contains(&result.exit_code)),
                    metadata: Some(ToolResultMetadata {
                        extra,
                        ..ToolResultMetadata::default()
                    }),
                })
            }
            Err((message, code)) => {
                let elapsed = self.host.now() - started_at;
                let mut parts = vec![
                    JsString::from(
                        format!("Error: failed to execute command — {message}").as_str(),
                    ),
                    join(&[&JsString::from("  command: "), &head]),
                    JsString::from(format!("  elapsed: {}ms", number_to_string(elapsed)).as_str()),
                ];
                if let Some(code) = code.filter(|c| !c.is_empty()) {
                    parts.push(JsString::from(format!("  code: {code}").as_str()));
                }
                Ok(fail(join_with(&parts, "\n")))
            }
        }
    }
}

impl ITool for ShellExecTool {}

/// Exit codes that are an answer for a single simple command, not a failure: `grep`/`rg` and
/// `test`/`[` exit 1 for "no", `git diff --exit-code|--quiet` for "there are differences",
/// `diff`/`cmp` for "different". A chain gets no implicit allowance.
///
/// # Errors
/// The matcher's own limits.
pub fn predicate_exit_codes(command: &str) -> Result<HashSet<i64>, JsError> {
    // Operators outside quotes: grep -E "a|b" is one command.
    let unquoted = Regex::new(r#""(?:[^"\\]|\\.)*"|'[^']*'"#, "gu")?.replace(command, "\"\"")?;
    if test(&CHAINED, &units(&unquoted))? {
        return Ok(HashSet::new());
    }
    let head = Regex::new(r"^(?:[A-Za-z_][A-Za-z0-9_]*=\S*\s+)*", "u")?
        .replace(sb_js::trim(command), "")?;
    let head = units(&head);
    if test(&GREP_OR_TEST, &head)? || test(&GIT_DIFF, &head)? || test(&DIFF, &head)? {
        return Ok(HashSet::from([1]));
    }
    Ok(HashSet::new())
}

fixed!(CHAINED, r"&&|\|\||;|\||\n|<|>", "u");
fixed!(
    GREP_OR_TEST,
    r"^(?:\S*\/)?(?:e|f)?grep\b|^(?:\S*\/)?rg\b|^test\b|^\[\s",
    "u"
);
fixed!(
    GIT_DIFF,
    r"^(?:\S*\/)?git\s+diff(?:-index|-files)?\b[^|;&]*--(?:exit-code|quiet)\b",
    "u"
);
fixed!(DIFF, r"^(?:\S*\/)?diff\b|^(?:\S*\/)?cmp\b", "u");

fn format_result(command: &JsString, result: &RunResult) -> JsString {
    let text = |s: String| JsString::from(s.as_str());
    let mut parts = vec![
        join(&[&JsString::from("$ "), command]),
        text(format!(
            "Exit code: {} | Duration: {}ms",
            result.exit_code,
            number_to_string(result.duration_ms)
        )),
    ];
    if result.timed_out {
        parts.push(JsString::from("⚠ Command timed out and was killed"));
    }
    if !result.stdout.is_empty() {
        parts.push(text(format!("\n--- stdout ---\n{}", result.stdout)));
    }
    if !result.stderr.is_empty() {
        parts.push(text(format!("\n--- stderr ---\n{}", result.stderr)));
    }
    if result.stdout.is_empty() && result.stderr.is_empty() {
        parts.push(JsString::from("(no output)"));
    }
    join_with(&parts, "\n")
}

/// The platform's own shell, in which the commands are authored.
fn resolve_platform_shell(host: &dyn Host) -> (String, Vec<String>) {
    if host.platform() == "win32" {
        let comspec = host
            .env()
            .into_iter()
            // `process.env` on Windows takes a name in any case (it is `ComSpec` there).
            .find(|(key, _)| key.eq_ignore_ascii_case("COMSPEC"))
            .map_or_else(|| "cmd.exe".to_owned(), |(_, value)| value);
        return (comspec, ["/d", "/s", "/c"].map(str::to_owned).to_vec());
    }
    ("/bin/bash".to_owned(), vec!["-c".to_owned()])
}

/// Why the command is refused, if it is.
fn check_command_safety(command: &str) -> Result<Option<String>, JsError> {
    let lower = to_lower_case(command);
    let lower = sb_js::trim(&lower);
    for blocked in BLOCKED_COMMANDS {
        if lower.contains(blocked) {
            return Ok(Some(format!("blocked command pattern: {blocked}")));
        }
    }
    let text = units(command);
    for (source, flags) in DANGEROUS_PIPE_PATTERNS {
        if Regex::new(source, flags)?.engine().try_test(&text)? {
            return Ok(Some("dangerous pipe pattern detected".to_owned()));
        }
    }
    for (source, flags, label) in INJECTION_PATTERNS {
        if Regex::new(source, flags)?.engine().try_test(&text)? {
            return Ok(Some(format!("blocked: {label}")));
        }
    }
    Ok(power_state_command(command)?.map(|power| format!("blocked command pattern: {power}")))
}

const POWER_VERBS: [&str; 4] = ["shutdown", "reboot", "halt", "poweroff"];
const POWER_SUBCOMMANDS: [&str; 4] = ["poweroff", "reboot", "halt", "kexec"];
/// Words that put the next word in command position (wrappers and shell keywords).
const COMMAND_PREFIXES: [&str; 25] = [
    "sudo", "doas", "nohup", "exec", "command", "builtin", "eval", "env", "nice", "ionice",
    "timeout", "time", "xargs", "watch", "setsid", "stdbuf", "busybox", "if", "then", "else",
    "elif", "do", "while", "until", "!",
];

fixed!(
    WRAPPER_WORD,
    r"^(?:[a-z_]\w*=|-)|^\d+(?:\.\d+)?[smhd]?$",
    ""
);

fn simple_commands<'a>(read: &'a ShellLex, out: &mut Vec<&'a [ShellWord]>) {
    out.extend(read.commands.iter().map(Vec::as_slice));
    for nested in &read.nested {
        simple_commands(nested, out);
    }
}

/// A power-state command in command position, read with the shared lexer.
fn power_state_command(command: &str) -> Result<Option<String>, JsError> {
    let read = lex_shell(command, None)?;
    let mut commands = Vec::new();
    simple_commands(&read, &mut commands);
    for words in commands {
        let names: Vec<String> = words
            .iter()
            .map(|w| {
                let base = w.value.rsplit(['/', '\\']).next().unwrap_or_default();
                let lower = to_lower_case(base);
                match lower.strip_suffix(".exe") {
                    Some(name) => name.to_owned(),
                    None => lower,
                }
            })
            .collect();
        // Assignments, wrapper options and wrapper arguments before the verb.
        let mut at = 0;
        while let Some(name) = names.get(at) {
            if !(COMMAND_PREFIXES.contains(&name.as_str()) || test(&WRAPPER_WORD, &units(name))?) {
                break;
            }
            at += 1;
        }
        let verb = names.get(at).map_or("", String::as_str);
        let arg = names
            .iter()
            .skip(at + 1)
            .find(|name| !name.starts_with('-'))
            .map_or("", String::as_str);
        if POWER_VERBS.contains(&verb) {
            return Ok(Some(verb.to_owned()));
        }
        if (verb == "init" || verb == "telinit") && (arg == "0" || arg == "6") {
            return Ok(Some(format!("{verb} {arg}")));
        }
        if (verb == "systemctl" || verb == "loginctl") && POWER_SUBCOMMANDS.contains(&arg) {
            return Ok(Some(format!("{verb} {arg}")));
        }
    }
    Ok(None)
}
