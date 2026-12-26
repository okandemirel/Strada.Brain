//! `dotnet_build`.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolResultMetadata,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_proc::host::{Host, SystemHost};
use sb_rt::start;

use super::ledger::{Built, record_build, workspace_key};
use super::msbuild::{BuildError, parse_build_output};
use super::runner::{BUILD_TIMEOUT_MS, project_and_configuration, run};
use crate::agents::tools::js::{self, fail, join, join_with, schema};

pub struct DotnetBuildTool {
    host: Rc<dyn Host>,
}

impl Default for DotnetBuildTool {
    fn default() -> Self {
        DotnetBuildTool {
            host: Rc::new(SystemHost::default()),
        }
    }
}

impl DotnetBuildTool {
    pub fn new() -> Self {
        Self::default()
    }

    /// On a stand-in for the machine.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn with_host(host: Rc<dyn Host>) -> Self {
        DotnetBuildTool { host }
    }
}

pub(crate) fn thrown_by_process(error: sb_proc::host::ProcError) -> AppError {
    let mut thrown = AppError::new(error.to_string());
    thrown.name = error.name().to_owned();
    thrown.code = error.code().map(str::to_owned);
    thrown
}

fn listed(entry: &BuildError) -> String {
    format!(
        "  {}({},{}): {} — {}",
        entry.file,
        number_to_string(entry.line),
        number_to_string(entry.column),
        entry.code,
        entry.message
    )
}

#[async_trait::async_trait(?Send)]
impl IToolBase for DotnetBuildTool {
    fn name(&self) -> String {
        "dotnet_build".to_owned()
    }

    fn description(&self) -> String {
        "Build a .NET/C# project or solution using 'dotnet build'. Parses MSBuild output to extract errors and warnings with file locations. Use this to verify code compiles after making changes.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"project":{"type":"string","description":"Path to .csproj or .sln file relative to project root. If omitted, builds from the project root (finds .sln/.csproj automatically)."},"configuration":{"type":"string","description":"Build configuration: 'Debug' (default) or 'Release'."},"restore":{"type":"boolean","description":"Run NuGet restore before build. Default: true."}},"required":[]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(fail("Error: dotnet build is disabled in read-only mode"));
        }

        let (mut args, target, config) =
            match project_and_configuration("build", &input, &context).await? {
                Ok(read) => read,
                Err(refused) => return Ok(refused),
            };
        if matches!(input.get("restore"), Some(Value::Bool(false))) {
            args.push("--no-restore".to_owned());
        }
        // Verbosity for parseable output
        args.push("-v".to_owned());
        args.push("minimal".to_owned());

        let result = run(
            self.host.clone(),
            "dotnet",
            args,
            &context.project_path,
            BUILD_TIMEOUT_MS,
            context.signal.clone(),
        )
        .await
        .map_err(thrown_by_process)?;

        let combined = format!("{}\n{}", result.stdout, result.stderr);
        let parsed = parse_build_output(&combined).map_err(js::js_error)?;
        let workspace = start(workspace_key(context.project_path.clone())).await;
        record_build(
            &workspace,
            "dotnet_build",
            &target,
            &JsString::from(config.as_str()),
            &Built {
                exit_code: result.exit_code,
                timed_out: result.timed_out,
                output: &combined,
            },
            result.exit_code != 0 || result.timed_out,
        )
        .map_err(js::js_error)?;

        let mut parts: Vec<JsString> = Vec::new();
        let mut push = |line: String| parts.push(JsString::from(line.as_str()));
        push(format!("dotnet build ({config})"));
        if result.timed_out {
            push("⚠ Build timed out after 2 minutes".to_owned());
        }
        push(format!("Exit code: {}", result.exit_code));
        for (title, noun, list, shown) in [
            ("Errors", "errors", &parsed.errors, 20),
            ("Warnings", "warnings", &parsed.warnings, 10),
        ] {
            if list.is_empty() {
                continue;
            }
            push(format!("\n### {title} ({})", list.len()));
            for entry in list.iter().take(shown) {
                push(listed(entry));
            }
            if list.len() > shown {
                push(format!("  ... and {} more {noun}", list.len() - shown));
            }
        }
        if parsed.errors.is_empty() && parsed.warnings.is_empty() {
            if result.exit_code == 0 {
                push("\nBuild succeeded with no errors or warnings.".to_owned());
            } else {
                let tail = JsString::from(combined.as_str()).slice(-2000, None);
                parts.push(join(&[&JsString::from("\nBuild failed.\n"), &tail]));
            }
        }

        let mut extra = Object::new();
        extra.insert("exitCode", Value::Number(f64::from(result.exit_code)));
        extra.insert("errorCount", Value::Number(parsed.errors.len() as f64));
        extra.insert("warningCount", Value::Number(parsed.warnings.len() as f64));
        extra.insert("timedOut", Value::Bool(result.timed_out));
        Ok(ToolExecutionResult {
            content: join_with(&parts, "\n"),
            is_error: Some(result.exit_code != 0),
            metadata: Some(ToolResultMetadata {
                extra,
                ..ToolResultMetadata::default()
            }),
        })
    }
}

impl ITool for DotnetBuildTool {}
