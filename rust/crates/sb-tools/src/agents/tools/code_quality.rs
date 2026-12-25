//! `agents/tools/code-quality.ts`: the C# quality analysis of one file or the project.

use std::future::ready;

use sb_codeintel::intelligence::code_quality::{
    QualityError, analyze_file, analyze_project, format_quality_report,
};
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;
use sb_js::json::Object;
use sb_rt::start;
use sb_security::security::path_guard::ValidatePathOptions;

use super::fsx;
use super::js::{self, fail, join, ok, schema, to_js_string, truthy};

pub struct CodeQualityTool;

#[async_trait::async_trait(?Send)]
impl IToolBase for CodeQualityTool {
    fn name(&self) -> String {
        "code_quality".to_owned()
    }

    fn description(&self) -> String {
        "Analyze C# code quality: detect anti-patterns, Strada-specific issues, compute quality scores, and suggest refactoring. Use mode='file' for a single file or mode='project' for full project scan.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"mode":{"type":"string","enum":["file","project"],"description":"Analyze a single file or the entire project"},"path":{"type":"string","description":"File path (for mode='file') or directory (for mode='project', optional — defaults to project root)"}},"required":["mode"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        // `String(input["mode"])`, with no `??`.
        let mode = match input.get("mode") {
            Some(value) => to_js_string(value)?,
            None => JsString::from("undefined"),
        };
        let path_arg = match input.get("path") {
            Some(value) if truthy(Some(value)) => Some(to_js_string(value)?),
            _ => None,
        };

        match mode.to_utf8().as_deref() {
            Some("file") => start(analyze_file_mode(path_arg, context.project_path)).await,
            Some("project") => start(analyze_project_mode(path_arg, context.project_path)).await,
            _ => Ok(fail(join(&[
                &JsString::from("Unknown mode '"),
                &mode,
                &JsString::from("'. Use 'file' or 'project'."),
            ]))),
        }
    }
}

impl ITool for CodeQualityTool {}

async fn analyze_file_mode(
    path_arg: Option<JsString>,
    project_path: String,
) -> Result<ToolExecutionResult, AppError> {
    let Some(path_arg) = path_arg.filter(|p| !p.is_empty()) else {
        return Ok(fail("mode='file' requires a 'path' parameter"));
    };
    let path_arg = path_arg.to_string_lossy();

    let abs_path = js::resolve(&[&project_path, &path_arg]);
    let validation = js::validate(&project_path, &path_arg, ValidatePathOptions::default()).await?;
    if !validation.valid {
        return Ok(fail(
            format!("Access denied: {}", js::refusal(&validation)).as_str(),
        ));
    }

    let content = match ready(fsx::read_utf8(&abs_path)).await {
        Ok(content) => JsString::from(content.as_str()),
        Err(error) => {
            return Ok(fail(
                format!("Failed to analyze file: {}", error.message).as_str(),
            ));
        }
    };
    let rel_path = js::relative(&project_path, &abs_path);
    let report = match analyze_file(&content, &rel_path) {
        Ok(report) => report,
        // Was: an unread oversized file printed "Score: 100/100 / No issues
        // found — code looks clean!". Audited 2026-09-02.
        Err(QualityError::NotAnalyzed { file_path, reason }) => {
            return Ok(fail(format!("Not analyzed: {file_path} {reason}").as_str()));
        }
        Err(error) => {
            return Ok(fail(format!("Failed to analyze file: {error}").as_str()));
        }
    };

    let text = |s: String| JsString::from(s.as_str());
    let mut lines = vec![
        text(format!("File: {rel_path}")),
        text(format!("Score: {}/100", report.score)),
        text(format!("Issues: {}", report.issues.len())),
        text(String::new()),
    ];

    if report.issues.is_empty() {
        lines.push(JsString::from("No issues found — code looks clean!"));
    } else {
        for issue in &report.issues {
            let icon = match issue.severity.name() {
                "error" => "[ERROR]",
                "warning" => "[WARN]",
                _ => "[INFO]",
            };
            lines.push(join(&[&text(format!("{icon} ")), &issue.message]));
            lines.push(text(format!(
                "  Line {} | Rule: {}",
                issue.line, issue.rule
            )));
            if let Some(suggestion) = issue.suggestion.as_ref().filter(|s| !s.is_empty()) {
                lines.push(join(&[&JsString::from("  → "), suggestion]));
            }
            lines.push(JsString::from(""));
        }
    }

    let metrics = &report.metrics;
    lines.push(JsString::from("Metrics:"));
    lines.push(text(format!("  Classes: {}", metrics.class_count)));
    lines.push(text(format!("  Methods: {}", metrics.method_count)));
    lines.push(text(format!("  Fields: {}", metrics.field_count)));
    lines.push(text(format!(
        "  Max method body: {} lines",
        metrics.max_method_body_lines
    )));
    lines.push(text(format!(
        "  Dependencies: {}",
        metrics.dependency_count
    )));

    Ok(ok(js::join_with(&lines, "\n")))
}

async fn analyze_project_mode(
    path_arg: Option<JsString>,
    project_path: String,
) -> Result<ToolExecutionResult, AppError> {
    let target = match path_arg.filter(|p| !p.is_empty()) {
        Some(path_arg) => js::resolve(&[&project_path, &path_arg.to_string_lossy()]),
        None => project_path,
    };

    let report = start(async move { analyze_project(&target).await.map_err(|e| e.to_string()) });
    match report.await {
        Ok(report) => Ok(ok(format_quality_report(&report))),
        Err(msg) => Ok(fail(format!("Failed to analyze project: {msg}").as_str())),
    }
}
