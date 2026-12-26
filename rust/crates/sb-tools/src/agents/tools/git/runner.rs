//! How every git tool runs git: the command, its environment, and what of its output is shown.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::jsre::{RegExp, try_replace};
use sb_proc::agents::tools::shell_env_policy::{GIT_ENV_NAMES, build_shell_env};
use sb_proc::host::{Host, ProcError, SystemHost};
use sb_proc::utils::process_runner::{RunOptions, run_process_with};
use sb_rt::{AbortSignal, start};

use super::super::js;

const GIT_TIMEOUT_MS: f64 = 30_000.0;

/// `https://user:token@host` and the like, scrubbed from what git prints.
const CREDENTIAL_URL_PATTERN: &str = r"(:\/\/[^:@\s]+:)[^@\s]+(@)";

/// The host the git tools run git on.
pub(super) fn system_host() -> Rc<dyn Host> {
    Rc::new(SystemHost::default())
}

#[derive(Clone)]
pub(super) struct GitResult {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

/// What `runProcess` rejects with.
fn proc_error(error: ProcError) -> AppError {
    let mut thrown = AppError::new(error.to_string());
    thrown.name = error.name().to_owned();
    thrown.code = error.code().map(str::to_owned);
    thrown
}

fn scrub_credentials(text: &str) -> Result<String, AppError> {
    let mut pattern = RegExp::from_str(CREDENTIAL_URL_PATTERN, "g").map_err(js::js_error)?;
    let units: Vec<u16> = text.encode_utf16().collect();
    let replacement: Vec<u16> = "$1[REDACTED]$2".encode_utf16().collect();
    let scrubbed = try_replace(&units, &mut pattern, &replacement).map_err(js::js_error)?;
    Ok(String::from_utf16_lossy(&scrubbed))
}

/// `signal` is passed for commit and push only: they run hooks and reach remotes.
pub(super) async fn run_git(
    host: Rc<dyn Host>,
    args: Vec<String>,
    cwd: String,
    signal: Option<AbortSignal>,
) -> Result<GitResult, AppError> {
    let source: Vec<(String, Option<String>)> = host
        .env()
        .into_iter()
        .map(|(key, value)| (key, Some(value)))
        .collect();
    // Default-deny, as for shell_exec: git runs the repository's hooks and filters.
    let mut env: Vec<(String, Option<String>)> = build_shell_env(&source, GIT_ENV_NAMES)
        .env
        .into_iter()
        .map(|(key, value)| (key, Some(value)))
        .collect();
    let prompt = Some("0".to_owned());
    match env.iter_mut().find(|(key, _)| key == "GIT_TERMINAL_PROMPT") {
        Some(entry) => entry.1 = prompt,
        None => env.push(("GIT_TERMINAL_PROMPT".to_owned(), prompt)),
    }
    let result = run_process_with(
        host,
        RunOptions {
            command: "git".to_owned(),
            args,
            cwd,
            timeout_ms: GIT_TIMEOUT_MS,
            env: Some(env),
            max_output: None,
            signal,
        },
    )
    .await
    .map_err(proc_error)?;
    Ok(GitResult {
        stdout: scrub_credentials(&result.stdout)?,
        stderr: scrub_credentials(&result.stderr)?,
        exit_code: result.exit_code,
    })
}

/// The arguments as the strings they are.
pub(super) fn argv<const N: usize>(args: [&str; N]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

/// The checkout's top folder, or what git said instead.
pub(super) async fn top_level(
    host: Rc<dyn Host>,
    cwd: String,
) -> Result<Result<String, String>, AppError> {
    let result = start(run_git(
        host,
        argv(["rev-parse", "--show-toplevel"]),
        cwd,
        None,
    ))
    .await?;
    let path = sb_js::trim(&result.stdout);
    if result.exit_code != 0 || path.is_empty() {
        let stderr = sb_js::trim(&result.stderr);
        return Ok(Err(if stderr.is_empty() {
            format!("git rev-parse failed (exit {})", result.exit_code)
        } else {
            stderr.to_owned()
        }));
    }
    Ok(Ok(path.to_owned()))
}

/// Every git tool is an `ITool` with no metadata.
macro_rules! git_tool {
    ($tool:ident) => {
        impl $tool {
            pub fn new() -> Self {
                Self {
                    host: $crate::agents::tools::git::runner::system_host(),
                }
            }

            /// On a stand-in for the machine.
            #[cfg(any(test, feature = "test-hooks"))]
            pub fn with_host(host: std::rc::Rc<dyn sb_proc::host::Host>) -> Self {
                Self { host }
            }
        }

        impl Default for $tool {
            fn default() -> Self {
                Self::new()
            }
        }

        impl sb_contracts::agents::tools::tool_interface::ITool for $tool {}
    };
}
pub(super) use git_tool;
