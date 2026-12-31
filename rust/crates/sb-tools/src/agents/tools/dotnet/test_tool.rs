//! `dotnet_test`.

#[cfg(unix)]
use std::ffi::{CString, OsStr};
use std::future::ready;
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolResultMetadata,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_js::{JsString, path};
use sb_proc::host::{Host, SystemHost};
use sb_rt::common::rename::FsError;
use sb_rt::start;

use super::build_tool::thrown_by_process;
use super::ledger::{
    BuildTarget, Built, has_error_line, listed, outstanding_failures, record_build, workspace_key,
};
use super::runner::{TEST_TIMEOUT_MS, project_and_configuration, run, trimmed_units};
use super::trx::{FailedTest, TestSummary, read_trx_reports};
use super::verdict::{Verdict, judge_test_run};
use crate::agents::tools::js::{self, fail, join, join_with, schema, truthy};

pub struct DotnetTestTool {
    host: Rc<dyn Host>,
}

impl Default for DotnetTestTool {
    fn default() -> Self {
        DotnetTestTool {
            host: Rc::new(SystemHost::default()),
        }
    }
}

impl DotnetTestTool {
    pub fn new() -> Self {
        Self::default()
    }

    /// On a stand-in for the machine.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn with_host(host: Rc<dyn Host>) -> Self {
        DotnetTestTool { host }
    }
}

/// `os.tmpdir()`.
fn tmpdir(host: &dyn Host) -> String {
    let env = host.env();
    if cfg!(windows) {
        return sb_log::node_process::windows_tmpdir(|name| {
            env.iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.clone())
        });
    }
    let dir = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(|name| {
            env.iter()
                .find(|(key, value)| key == name && !value.is_empty())
                .map(|(_, value)| value.clone())
        })
        .unwrap_or_else(|| "/tmp".to_owned());
    match dir.strip_suffix('/') {
        Some(cut) if !cut.is_empty() => cut.to_owned(),
        _ => dir,
    }
}

/// `mkdtemp(prefix)`: six characters of its own, as libuv draws them on Windows.
#[cfg(windows)]
fn mkdtemp(prefix: &str) -> Result<String, AppError> {
    use std::hash::{BuildHasher, Hasher, RandomState};
    const LETTERS: &[u8; 62] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let template = format!("{prefix}XXXXXX");
    loop {
        let mut value = RandomState::new().build_hasher().finish();
        let mut made = prefix.to_owned();
        for _ in 0..6 {
            let at = (value % 62) as usize;
            made.push(char::from(LETTERS.get(at).copied().unwrap_or(b'a')));
            value /= 62;
        }
        match std::fs::create_dir(&made) {
            Ok(()) => return Ok(made),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                let error = FsError::new(&error, &format!("mkdtemp '{template}'"));
                let mut thrown = AppError::new(error.message);
                thrown.code = Some(error.code);
                return Err(thrown);
            }
        }
    }
}

/// `mkdtemp(prefix)`.
#[cfg(unix)]
#[allow(unsafe_code)]
fn mkdtemp(prefix: &str) -> Result<String, AppError> {
    let template = format!("{prefix}XXXXXX");
    let fail = |error: std::io::Error| {
        let error = FsError::new(&error, &format!("mkdtemp '{template}'"));
        let mut thrown = AppError::new(error.message);
        thrown.code = Some(error.code);
        thrown
    };
    let mut bytes = CString::new(template.as_bytes())
        .map_err(|_| AppError::new("The argument 'prefix' must not contain null bytes"))?
        .into_bytes_with_nul();
    // SAFETY: a NUL-terminated buffer of its own, which mkdtemp rewrites in place.
    let made = unsafe { libc::mkdtemp(bytes.as_mut_ptr().cast()) };
    if made.is_null() {
        return Err(fail(std::io::Error::last_os_error()));
    }
    bytes.pop();
    Ok(OsStr::from_bytes(&bytes).to_string_lossy().into_owned())
}

/// The directory of this call's reports; removed however the call ends, as the original's
/// `finally` does.
fn remove(dir: &str) -> std::io::Result<()> {
    std::fs::remove_dir_all(dir)
}

fn show_failures(failures: &[FailedTest], parts: &mut Vec<JsString>) {
    if failures.is_empty() {
        return;
    }
    parts.push(JsString::from(
        format!("\n### Failed Tests ({})", failures.len()).as_str(),
    ));
    for t in failures.iter().take(20) {
        parts.push(join(&[&JsString::from("  ✗ "), &t.name]));
        let Some(message) = t.error_message.as_ref().filter(|m| !m.is_empty()) else {
            continue;
        };
        // `.split(/\r?\n/)`: a CR before a break belongs to the break.
        let cut = message.slice(0, Some(600));
        let mut pieces: Vec<&[u16]> = cut.units().split(|&u| u == u16::from(b'\n')).collect();
        let last = pieces.len().saturating_sub(1);
        for piece in pieces.iter_mut().take(last) {
            if let Some((&13, rest)) = piece.split_last() {
                *piece = rest;
            }
        }
        let lines: Vec<JsString> = pieces
            .iter()
            .map(|line| {
                join(&[
                    &JsString::from("    "),
                    &JsString::from_units(line.to_vec()),
                ])
            })
            .collect();
        parts.push(join_with(&lines, "\n"));
    }
    if failures.len() > 20 {
        parts.push(JsString::from(
            format!("  ... and {} more failures", failures.len() - 20).as_str(),
        ));
    }
}

impl DotnetTestTool {
    /// The `try` block.
    #[allow(clippy::too_many_arguments)]
    async fn run_and_read(
        &self,
        args: Vec<String>,
        results_dir: &str,
        context: &ToolContext,
        workspace: &str,
        target: &BuildTarget,
        config: &str,
        no_build: bool,
    ) -> Result<ToolExecutionResult, AppError> {
        let result = run(
            self.host.clone(),
            "dotnet",
            args,
            &context.project_path,
            TEST_TIMEOUT_MS,
            context.signal.clone(),
        )
        .await
        .map_err(thrown_by_process)?;
        let combined = format!("{}\n{}", result.stdout, result.stderr);
        let (reports, unreadable) = start(read_trx_reports(results_dir.to_owned()))
            .await
            .map_err(js::js_error)?;
        // A run that built is a build: a clean exit leaves bin/ current, and a compile error
        // leaves it as stale as a failed dotnet_build. A test host writes a report, so a
        // failed run that left none never got past its build. One that left a report failed
        // its tests, unless an error line says another project in it did not compile.
        if !no_build {
            let clean = result.exit_code == 0 && !result.timed_out;
            let tested = !reports.is_empty() || unreadable > 0;
            if clean || !tested || has_error_line(&combined).map_err(js::js_error)? {
                record_build(
                    workspace,
                    "dotnet_test",
                    target,
                    &JsString::from(config),
                    &Built {
                        exit_code: result.exit_code,
                        timed_out: result.timed_out,
                        output: &combined,
                    },
                    !clean,
                )
                .map_err(js::js_error)?;
            }
        }
        let mut summary = TestSummary::default();
        for report in &reports {
            summary.total += report.summary.total;
            summary.passed += report.summary.passed;
            summary.failed += report.summary.failed;
            summary.skipped += report.summary.skipped;
        }
        let failures: Vec<FailedTest> = reports
            .iter()
            .flat_map(|report| report.failures.iter().cloned())
            .collect();
        let (verdict, reason) = judge_test_run(
            result.exit_code,
            result.timed_out,
            &summary,
            reports.len(),
            unreadable,
        );

        let mut parts: Vec<JsString> = Vec::new();
        parts.push(JsString::from(format!("dotnet test ({config})").as_str()));
        if result.timed_out {
            parts.push(JsString::from("⚠ Tests timed out after 5 minutes"));
        }
        parts.push(JsString::from(
            format!("\nResult: {}", verdict.as_str()).as_str(),
        ));
        if !reports.is_empty() {
            parts.push(JsString::from(
                format!(
                    "Total: {} | Passed: {} | Failed: {} | Skipped: {}",
                    number_to_string(summary.total),
                    number_to_string(summary.passed),
                    number_to_string(summary.failed),
                    number_to_string(summary.skipped)
                )
                .as_str(),
            ));
        }
        if let Some(reason) = reason {
            parts.push(JsString::from(reason.as_str()));
        }
        show_failures(&failures, &mut parts);
        // What the reports do not explain the output still can.
        if verdict != Verdict::Passed && failures.is_empty() && !trimmed_units(&combined).is_empty()
        {
            let tail = JsString::from(combined.as_str()).slice(-3000, None);
            parts.push(join(&[&JsString::from("\n--- Raw Output ---\n"), &tail]));
        }

        let mut extra = Object::new();
        extra.insert("exitCode", Value::Number(f64::from(result.exit_code)));
        extra.insert("verdict", Value::String(JsString::from(verdict.as_str())));
        if !reports.is_empty() {
            extra.insert("total", Value::Number(summary.total));
            extra.insert("passed", Value::Number(summary.passed));
            extra.insert("failed", Value::Number(summary.failed));
            extra.insert("skipped", Value::Number(summary.skipped));
        }
        extra.insert("timedOut", Value::Bool(result.timed_out));
        Ok(ToolExecutionResult {
            content: join_with(&parts, "\n"),
            is_error: Some(verdict == Verdict::Failed),
            metadata: Some(ToolResultMetadata {
                extra,
                ..ToolResultMetadata::default()
            }),
        })
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for DotnetTestTool {
    fn name(&self) -> String {
        "dotnet_test".to_owned()
    }

    fn description(&self) -> String {
        "Run .NET tests using 'dotnet test'. Reads the run's TRX report to show passed, failed, and skipped tests with error messages; a run in which no test executed is reported as NOT MEASURED, not as a pass. Use this to verify code changes don't break existing functionality.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"project":{"type":"string","description":"Path to test .csproj or .sln relative to project root. If omitted, runs all tests from project root."},"filter":{"type":"string","description":"Test filter expression (e.g., 'FullyQualifiedName~MyTest', 'Category=Unit')."},"configuration":{"type":"string","description":"Build configuration: 'Debug' (default) or 'Release'."},"no_build":{"type":"boolean","description":"Skip build before testing. Use after a successful build; while a build in this workspace has failed since, the run is refused as NOT MEASURED (bin/ holds older code)."}},"required":[]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(fail("Error: dotnet test is disabled in read-only mode"));
        }

        let (mut args, target, config) =
            match project_and_configuration("test", &input, &context).await? {
                Ok(read) => read,
                Err(refused) => return Ok(refused),
            };
        if truthy(input.get("filter")) {
            args.push("--filter".to_owned());
            args.push(js::string_member(&input, "filter", "")?.to_string_lossy());
        }

        let workspace = start(workspace_key(context.project_path.clone())).await;
        let no_build = truthy(input.get("no_build"));
        if no_build {
            // Any failed build in the workspace, not only this target's: a test project's
            // bin/ holds a copy of every library it references.
            let stale = outstanding_failures(&workspace);
            if !stale.is_empty() {
                let mut lines = vec![
                    JsString::from(format!("dotnet test ({config})").as_str()),
                    JsString::from("\nResult: NOT MEASURED"),
                    JsString::from(
                        "Not run: with no_build, dotnet test runs the DLLs the last successful build left in bin/, and a build that failed after it means they are not the code on disk:",
                    ),
                ];
                lines.extend(listed(&stale));
                lines.push(JsString::from(
                    "Fix the build and run dotnet_build again, or run dotnet_test without no_build so it compiles what it tests.",
                ));
                let mut extra = Object::new();
                extra.insert("verdict", Value::String(JsString::from("NOT MEASURED")));
                return Ok(ToolExecutionResult {
                    content: join_with(&lines, "\n"),
                    is_error: Some(false),
                    metadata: Some(ToolResultMetadata {
                        extra,
                        ..ToolResultMetadata::default()
                    }),
                });
            }
            args.push("--no-build".to_owned());
        }
        args.push("-v".to_owned());
        args.push("normal".to_owned());

        // The outcome is read from the TRX reports, written to a directory of this call's own
        // so no earlier run's report can stand in for this one.
        let prefix = path::join(&[&tmpdir(&*self.host), "strada-dotnet-test-"]);
        let results_dir = ready(mkdtemp(&prefix)).await?;
        args.extend(["--logger", "trx", "--results-directory"].map(str::to_owned));
        args.push(results_dir.clone());

        let outcome = self
            .run_and_read(
                args,
                &results_dir,
                &context,
                &workspace,
                &target,
                &config,
                no_build,
            )
            .await;
        // `rm(…).catch(() => undefined)`: a directory that stays is not an error.
        let _ = ready(remove(&results_dir)).await;
        outcome
    }
}

impl ITool for DotnetTestTool {}
