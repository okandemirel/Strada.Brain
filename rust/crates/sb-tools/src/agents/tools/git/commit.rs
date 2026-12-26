//! `git_commit`.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_js::json::{Object, Value};
use sb_proc::host::Host;
use sb_rt::{start, try_all};

use super::super::js::{self, fail, ok, schema, string_member, to_js_string};
use super::args::sanitize_git_arg;
use super::inspect::{error_of, or};
use super::policy::{LEASE_SIDECAR_FILES, diff_names, sensitive_names};
use super::runner::{argv, git_tool, run_git, top_level};

/// The pathspec that leaves one of the lease's own files out.
fn excluded(name: &str) -> String {
    format!(":(top,exclude,literal){name}")
}

pub struct GitCommitTool {
    host: Rc<dyn Host>,
}
git_tool!(GitCommitTool);

#[async_trait::async_trait(?Send)]
impl IToolBase for GitCommitTool {
    fn name(&self) -> String {
        "git_commit".to_owned()
    }

    fn description(&self) -> String {
        "Stage files and create a git commit. Can stage specific files or all changes. Always requires a commit message.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"message":{"type":"string","description":"Commit message (required)."},"files":{"type":"array","items":{"type":"string"},"description":"Files to stage before committing. If empty or omitted, commits only already-staged files. Use ['.'] to stage all changes."}},"required":["message"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(fail("Error: git commit is disabled in read-only mode"));
        }

        let message = js::trimmed(&string_member(&input, "message", "")?);
        if message.is_empty() {
            return Ok(fail("Error: commit message is required"));
        }

        // A string is one path; anything else that is not an array is refused by name.
        let files: Option<Vec<Value>> = match input.get("files") {
            Some(Value::String(path)) => Some(vec![Value::String(path.clone())]),
            Some(Value::Array(items)) => Some(items.clone()),
            None | Some(Value::Undefined | Value::Null) => None,
            Some(_) => {
                return Ok(fail(
                    "Error: 'files' must be an array of file paths (or a single path string)",
                ));
            }
        };
        let cwd = context.project_path;
        let root = match start(top_level(self.host.clone(), cwd.clone())).await? {
            Ok(root) => root,
            Err(error) => return Ok(error_of("", &error)),
        };
        if let Some(files) = files.filter(|files| !files.is_empty()) {
            // Each path is checked, and `--` keeps it from being read as a flag.
            let mut staged: Vec<String> = Vec::new();
            for file in &files {
                match sanitize_git_arg(&to_js_string(file)?, "file path", true) {
                    Ok(path) => staged.push(path.to_string_lossy()),
                    Err(error) => return Ok(error_of("", &error)),
                }
            }
            // What `git add` would stage, checked before it does. A deletion carries no
            // content, so removing a tracked secret still works.
            let mut pathspec = staged.clone();
            pathspec.extend(LEASE_SIDECAR_FILES.iter().map(|name| excluded(name)));
            let mut tracked_args = argv(["--diff-filter=d", "--"]);
            tracked_args.extend(pathspec.iter().cloned());
            let mut untracked_args = argv([
                "ls-files",
                "-z",
                "--full-name",
                "--others",
                "--exclude-standard",
                "--",
            ]);
            untracked_args.extend(pathspec);
            let tracked = start(diff_names(self.host.clone(), tracked_args, cwd.clone()));
            let untracked = start(run_git(
                self.host.clone(),
                untracked_args,
                cwd.clone(),
                None,
            ));
            let listed = try_all(vec![tracked, untracked]).await?;
            if let Some(failed) = listed.iter().find(|result| result.exit_code != 0) {
                return Ok(fail(
                    format!("Error staging files: {}", failed.stderr).as_str(),
                ));
            }
            let names: String = listed.iter().map(|result| result.stdout.as_str()).collect();
            let refused = sensitive_names(&names, &root)?;
            if !refused.is_empty() {
                return Ok(fail(
                    format!(
                        "Error: refusing to stage files on the sensitive-file blocklist: {}. Name the files to commit without them.",
                        refused.join(", ")
                    )
                    .as_str(),
                ));
            }
            // git refuses an add whose :(exclude) names an ignored file that exists, so only
            // the sidecars it would pick up are excluded.
            let mut check = argv(["check-ignore", "--no-index", "--"]);
            check.extend(argv(LEASE_SIDECAR_FILES));
            let ignored = start(run_git(self.host.clone(), check, root.clone(), None)).await?;
            let ignored_sidecars: Vec<&str> = if ignored.exit_code == 0 {
                ignored.stdout.split('\n').map(sb_js::trim).collect()
            } else {
                Vec::new()
            };
            let mut add = argv(["add", "--"]);
            add.extend(staged);
            add.extend(
                LEASE_SIDECAR_FILES
                    .iter()
                    .filter(|name| !ignored_sidecars.contains(name))
                    .map(|name| excluded(name)),
            );
            let added = start(run_git(self.host.clone(), add, cwd.clone(), None)).await?;
            if added.exit_code != 0 {
                return Ok(fail(
                    format!("Error staging files: {}", added.stderr).as_str(),
                ));
            }
        }

        // A shell `git add -A` in a lease stages the lease's own files: they are unstaged,
        // neither committed nor a reason to refuse the rest.
        let index = start(diff_names(
            self.host.clone(),
            argv(["--cached", "--diff-filter=d"]),
            cwd.clone(),
        ))
        .await?;
        if index.exit_code != 0 {
            return Ok(error_of("", or(&index.stderr, "git diff --cached failed")));
        }
        let sidecars: Vec<&str> = index
            .stdout
            .split('\0')
            .filter(|name| LEASE_SIDECAR_FILES.contains(name))
            .collect();
        if !sidecars.is_empty() {
            let mut reset = argv(["reset", "-q", "--"]);
            reset.extend(sidecars.iter().map(|name| format!(":(top,literal){name}")));
            let reset = start(run_git(self.host.clone(), reset, cwd.clone(), None)).await?;
            if reset.exit_code != 0 {
                return Ok(fail(
                    format!(
                        "Error: could not unstage {}: {}",
                        sidecars.join(", "),
                        reset.stderr
                    )
                    .as_str(),
                ));
            }
        }

        // Are there staged changes at all.
        let status = start(run_git(
            self.host.clone(),
            argv(["diff", "--cached", "--quiet"]),
            cwd.clone(),
            None,
        ))
        .await?;
        if status.exit_code == 0 {
            return Ok(fail(
                "Nothing to commit: no staged changes. Stage files first.",
            ));
        }
        // ...and none of them may be a secret file something else staged.
        let staged_secrets: Vec<String> = sensitive_names(&index.stdout, &root)?
            .into_iter()
            .filter(|name| !sidecars.contains(&name.as_str()))
            .collect();
        if !staged_secrets.is_empty() {
            return Ok(fail(
                format!(
                    "Error: refusing to commit: the index holds files on the sensitive-file blocklist: {}. They were staged outside git_commit; unstage them first.",
                    staged_secrets.join(", ")
                )
                .as_str(),
            ));
        }

        let mut commit = argv(["commit", "-m"]);
        commit.push(message.to_string_lossy());
        let committed = start(run_git(self.host.clone(), commit, cwd, context.signal)).await?;
        if committed.exit_code != 0 {
            return Ok(fail(
                format!(
                    "Error: commit failed\n{}\n{}",
                    committed.stderr, committed.stdout
                )
                .as_str(),
            ));
        }

        Ok(ok(committed.stdout.as_str()))
    }
}
