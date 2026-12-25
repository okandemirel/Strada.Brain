//! `src/utils/execFileNoThrow.ts`: `execFile` that answers a failure instead of raising it.

use std::rc::Rc;

use sb_js::JsString;
use sb_rt::Task;

use crate::host::{ErrorCode, ExecError, ExecFileOptions, Host, ProcError, SystemHost, exec_file};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecFileResult {
    pub exit_code: i32,
    pub stdout: JsString,
    pub stderr: JsString,
    /// True when the timeout killed the process (`exit_code` is then 124). Absent for a missing
    /// binary.
    pub timed_out: Option<bool>,
}

/// Exit code reported for a process the timeout killed (as `timeout(1)` does).
const TIMEOUT_EXIT_CODE: i32 = 124;

/// The default of `timeoutMs`.
pub const DEFAULT_TIMEOUT_MS: f64 = 5000.0;

/// A run that failed to start at all rejects; every other failure is a result.
pub type Outcome = Result<ExecFileResult, ProcError>;

/// Runs a command and returns its result without failing on a non-zero exit.
pub fn exec_file_no_throw(
    command: &str,
    args: &[String],
    timeout_ms: Option<f64>,
    extra_env: Option<&[(String, String)]>,
    cwd: Option<&str>,
) -> Task<Outcome> {
    exec_file_no_throw_with(
        Rc::new(SystemHost::default()),
        command,
        args,
        timeout_ms,
        extra_env,
        cwd,
    )
}

pub fn exec_file_no_throw_with(
    host: Rc<dyn Host>,
    command: &str,
    args: &[String],
    timeout_ms: Option<f64>,
    extra_env: Option<&[(String, String)]>,
    cwd: Option<&str>,
) -> Task<Outcome> {
    let task = Task::pending();
    // `{ ...process.env, ...extraEnv }`.
    let env = extra_env.map(|extra| {
        let mut env = host.env();
        for (key, value) in extra {
            match env.iter_mut().find(|(known, _)| known == key) {
                Some((_, old)) => old.clone_from(value),
                None => env.push((key.clone(), value.clone())),
            }
        }
        env.into_iter().map(|(k, v)| (k, Some(v))).collect()
    });
    let settle = task.clone();
    let started = exec_file(
        &*host,
        command,
        args,
        ExecFileOptions {
            cwd: cwd.map(str::to_owned),
            env,
            timeout: timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS),
            windows_hide: false,
        },
        move |error, stdout, stderr| settle.settle(Ok(result(error, stdout, stderr))),
    );
    if let Err(error) = started {
        task.settle(Err(error));
    }
    task
}

fn result(error: Option<ExecError>, stdout: JsString, stderr: JsString) -> ExecFileResult {
    if let Some(error) = &error
        && error.code == ErrorCode::Name("ENOENT".to_owned())
    {
        // The command binary itself was not found.
        let mut message = JsString::new();
        message.push_str(&error.message);
        return ExecFileResult {
            exit_code: 127,
            stdout: JsString::new(),
            stderr: message,
            timed_out: None,
        };
    }
    // Killed with no code of its own: the timeout did it (a `maxBuffer` overflow also kills,
    // but carries a string code).
    let timed_out = error
        .as_ref()
        .is_some_and(|e| e.killed && !matches!(e.code, ErrorCode::Name(_)));
    let exit_code = match error.map(|e| e.code) {
        None => 0,
        Some(ErrorCode::Exit(code)) => code,
        Some(_) if timed_out => TIMEOUT_EXIT_CODE,
        Some(_) => 1,
    };
    ExecFileResult {
        exit_code,
        stdout,
        stderr,
        timed_out: Some(timed_out),
    }
}
