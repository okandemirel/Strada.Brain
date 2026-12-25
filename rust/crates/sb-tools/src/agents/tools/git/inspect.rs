//! `git_status`, `git_diff` and `git_log`.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_input::integer_arg;
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_js::number::number_to_string;
use sb_proc::host::Host;
use sb_rt::start;
use sb_security::security::path_guard::is_sensitive_path;

use super::super::js::{self, fail, ok, schema, to_js_string, truthy};
use super::args::sanitize_git_arg;
use super::policy::{diff_names, not_a_commit_range, sensitive_names};
use super::runner::{argv, git_tool, run_git, top_level};

/// `Error: <before><text><after>`.
pub(super) fn error_of(before: &str, text: &str) -> ToolExecutionResult {
    fail(format!("Error: {before}{text}").as_str())
}

/// `text || fallback`.
pub(super) fn or<'a>(text: &'a str, fallback: &'a str) -> &'a str {
    if text.is_empty() { fallback } else { text }
}

/// `String(input[name])` of a member that is truthy.
fn given(input: &Object, name: &str) -> Result<Option<JsString>, AppError> {
    match input.get(name) {
        Some(value) if truthy(Some(value)) => Ok(Some(to_js_string(value)?)),
        _ => Ok(None),
    }
}

// ─── git_status ───

pub struct GitStatusTool {
    host: Rc<dyn Host>,
}
git_tool!(GitStatusTool);

#[async_trait::async_trait(?Send)]
impl IToolBase for GitStatusTool {
    fn name(&self) -> String {
        "git_status".to_owned()
    }

    fn description(&self) -> String {
        "Show the working tree status. Lists changed, staged, and untracked files.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(r#"{"type":"object","properties":{},"required":[]}"#)
    }

    async fn execute(
        &self,
        _input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let result = start(run_git(
            self.host.clone(),
            argv(["status", "--porcelain=v1", "-b"]),
            context.project_path,
            None,
        ))
        .await?;
        if result.exit_code != 0 {
            return Ok(error_of("", or(&result.stderr, "git status failed")));
        }
        // `-b` always prints the `## branch` header: cleanliness is judged on the entries.
        let mut lines = result.stdout.split('\n').filter(|line| !line.is_empty());
        let head = lines.next();
        if lines.next().is_none() {
            let text = format!(
                "{}\nWorking tree is clean. No changes.",
                head.unwrap_or_default()
            );
            return Ok(ok(sb_js::trim_start(&text)));
        }
        Ok(ok(result.stdout.as_str()))
    }
}

// ─── git_diff ───

pub struct GitDiffTool {
    host: Rc<dyn Host>,
}
git_tool!(GitDiffTool);

#[async_trait::async_trait(?Send)]
impl IToolBase for GitDiffTool {
    fn name(&self) -> String {
        "git_diff".to_owned()
    }

    fn description(&self) -> String {
        "Show changes between commits, working tree, and staging area. Use 'staged: true' to see staged changes. Optionally specify a file path.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"staged":{"type":"boolean","description":"If true, show staged (cached) changes instead of unstaged."},"path":{"type":"string","description":"Optional file path to diff (relative to project root)."},"ref":{"type":"string","description":"Optional ref to diff against (e.g., 'HEAD~3', 'main', commit hash)."}},"required":[]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let cwd = context.project_path;
        let mut revs: Vec<String> = Vec::new();
        if truthy(input.get("staged")) {
            revs.push("--cached".to_owned());
        }
        if let Some(raw) = given(&input, "ref")? {
            let reference = match sanitize_git_arg(&raw, "ref", false) {
                Ok(reference) => reference,
                Err(error) => return Ok(error_of("", &error)),
            };
            let not_commits = start(not_a_commit_range(
                self.host.clone(),
                reference.clone(),
                cwd.clone(),
            ))
            .await?;
            if let Some(why) = not_commits {
                let mut content = JsString::from("Error: ");
                content.push(&why);
                return Ok(fail(content));
            }
            revs.push(reference.to_string_lossy());
        }
        let mut pathspec: Vec<String> = Vec::new();
        if let Some(raw) = given(&input, "path")? {
            let path = match sanitize_git_arg(&raw, "path", true) {
                Ok(path) => path,
                Err(error) => return Ok(error_of("", &error)),
            };
            let text = path.to_string_lossy();
            if is_sensitive_path(&js::resolve(&[&cwd, &text])).map_err(js::js_error)? {
                let mut content = JsString::from("Error: '");
                content.push(&path);
                content
                    .push_str("' is on the sensitive-file blocklist; git_diff does not show it.");
                return Ok(fail(content));
            }
            pathspec.push(text);
        }

        // A ref, a directory or no path at all reaches secret files no name check sees, so
        // what this diff covers is listed first and those are left out.
        let root = match start(top_level(self.host.clone(), cwd.clone())).await? {
            Ok(root) => root,
            Err(error) => return Ok(error_of("", &error)),
        };
        let spec = |revs: &[String], pathspec: &[String]| {
            let mut args = revs.to_vec();
            args.push("--".to_owned());
            args.extend_from_slice(pathspec);
            args
        };
        let listed = start(diff_names(
            self.host.clone(),
            spec(&revs, &pathspec),
            cwd.clone(),
        ))
        .await?;
        if listed.exit_code != 0 {
            return Ok(error_of("", or(&listed.stderr, "git diff failed")));
        }
        let omitted = sensitive_names(&listed.stdout, &root)?;
        if !omitted.is_empty() {
            for name in &omitted {
                pathspec.push(format!(":(top,exclude,literal){name}"));
            }
            // Confirm the exclusion took before anything is printed.
            let recheck = start(diff_names(
                self.host.clone(),
                spec(&revs, &pathspec),
                cwd.clone(),
            ))
            .await?;
            if recheck.exit_code != 0 || !sensitive_names(&recheck.stdout, &root)?.is_empty() {
                return Ok(fail(
                    format!(
                        "Error: this diff shows files on the sensitive-file blocklist ({}) and they cannot be left out of it.",
                        omitted.join(", ")
                    )
                    .as_str(),
                ));
            }
        }

        let mut args = argv(["diff", "--stat", "--patch"]);
        args.extend(spec(&revs, &pathspec));
        let result = start(run_git(self.host.clone(), args, cwd, None)).await?;
        if result.exit_code != 0 {
            return Ok(error_of("", or(&result.stderr, "git diff failed")));
        }
        let note = if omitted.is_empty() {
            String::new()
        } else {
            format!(
                "Left out (sensitive-file blocklist): {}",
                omitted.join(", ")
            )
        };
        if sb_js::trim(&result.stdout).is_empty() {
            return Ok(ok(if note.is_empty() {
                "No differences found.".to_owned()
            } else {
                format!("No differences outside the sensitive-file blocklist.\n{note}")
            }
            .as_str()));
        }
        Ok(ok(if note.is_empty() {
            result.stdout
        } else {
            format!("{}\n{note}", result.stdout)
        }
        .as_str()))
    }
}

// ─── git_log ───

pub struct GitLogTool {
    host: Rc<dyn Host>,
}
git_tool!(GitLogTool);

#[async_trait::async_trait(?Send)]
impl IToolBase for GitLogTool {
    fn name(&self) -> String {
        "git_log".to_owned()
    }

    fn description(&self) -> String {
        "Show commit history. Defaults to last 20 commits in one-line format.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"count":{"type":"number","description":"Number of commits to show (default: 20, max: 100)."},"path":{"type":"string","description":"Optional file path to filter history."},"format":{"type":"string","description":"Output format: 'oneline' (default), 'short', 'full'."}},"required":[]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let count = match integer_arg(&input, "count") {
            Ok(count) => count,
            Err(error) => return Ok(fail(error.as_str())),
        };
        let count = count.unwrap_or(20.0).max(1.0).min(100.0);
        // An enum: any other value is refused by name.
        let fmt = match js::member(&input, "format") {
            None => "oneline".to_owned(),
            Some(value) => match value {
                Value::String(s) if *s == "oneline" || *s == "short" || *s == "full" => {
                    s.to_string_lossy()
                }
                other => {
                    let shown = stringify(other).map_err(js::js_error)?;
                    return Ok(fail(
                        format!(
                            "Error: 'format' must be one of oneline, short, full (got {shown})"
                        )
                        .as_str(),
                    ));
                }
            },
        };

        let mut args = vec!["log".to_owned(), format!("-{}", number_to_string(count))];
        if fmt == "oneline" {
            args.extend(argv(["--oneline", "--decorate"]));
        } else {
            args.push(format!("--format={fmt}"));
        }

        if let Some(raw) = given(&input, "path")? {
            let path = match sanitize_git_arg(&raw, "path", true) {
                Ok(path) => path,
                Err(error) => return Ok(error_of("", &error)),
            };
            args.push("--".to_owned());
            args.push(path.to_string_lossy());
        }

        let result = start(run_git(self.host.clone(), args, context.project_path, None)).await?;
        if result.exit_code != 0 {
            return Ok(error_of("", or(&result.stderr, "git log failed")));
        }
        Ok(ok(or(&result.stdout, "No commits found.")))
    }
}
