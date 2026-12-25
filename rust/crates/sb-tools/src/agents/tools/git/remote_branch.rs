//! `git_branch_list`, `git_branch` and `git_push`.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_js::JsString;
use sb_js::json::Object;
use sb_proc::host::Host;
use sb_rt::start;
use sb_security::security::path_guard::lease_owner_root_of;

use super::super::js::{self, fail, ok, schema, string_member, to_js_string, truthy};
use super::args::sanitize_git_arg;
use super::inspect::{error_of, or};
use super::runner::{argv, git_tool, run_git};

/// `before` + `name` + `after`.
fn around(before: &str, name: &JsString, after: &str) -> JsString {
    let mut out = JsString::from(before);
    out.push(name);
    out.push_str(after);
    out
}

/// The one command both branch tools run to answer "which branches exist?".
async fn list_branches(
    host: Rc<dyn Host>,
    project_path: String,
) -> Result<ToolExecutionResult, AppError> {
    let result = start(run_git(
        host,
        argv([
            "branch",
            "-a",
            "--format=%(refname:short) %(objectname:short) %(subject)",
        ]),
        project_path,
        None,
    ))
    .await?;
    if result.exit_code != 0 {
        return Ok(error_of("", &result.stderr));
    }
    Ok(ok(or(&result.stdout, "No branches found.")))
}

pub struct GitBranchListTool {
    host: Rc<dyn Host>,
}
git_tool!(GitBranchListTool);

#[async_trait::async_trait(?Send)]
impl IToolBase for GitBranchListTool {
    fn name(&self) -> String {
        "git_branch_list".to_owned()
    }

    fn description(&self) -> String {
        "List local and remote branches. Read-only: it cannot create or switch branches — use 'git_branch' for that.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(r#"{"type":"object","properties":{},"required":[]}"#)
    }

    async fn execute(
        &self,
        _input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        start(list_branches(self.host.clone(), context.project_path)).await
    }
}

pub struct GitBranchTool {
    host: Rc<dyn Host>,
}
git_tool!(GitBranchTool);

#[async_trait::async_trait(?Send)]
impl IToolBase for GitBranchTool {
    fn name(&self) -> String {
        "git_branch".to_owned()
    }

    fn description(&self) -> String {
        "List, create, or switch branches. Actions: 'list' (default), 'create', 'checkout'. In a task workspace 'checkout' is refused: read another branch with `git show <branch>:<path>` or `git diff` instead.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"action":{"type":"string","description":"Action: 'list', 'create', 'checkout'. Default: 'list'."},"name":{"type":"string","description":"Branch name (required for create/checkout)."}},"required":[]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let action = string_member(&input, "action", "list")?;
        let name = js::trimmed(&string_member(&input, "name", "")?);

        if action == "list" {
            // The read-only path is git_branch_list; this tool is gated as a write.
            return start(list_branches(self.host.clone(), context.project_path)).await;
        }
        if action == "create" {
            if name.is_empty() {
                return Ok(fail("Error: branch name is required"));
            }
            if context.read_only {
                return Ok(fail("Error: branch creation disabled in read-only mode"));
            }
            let name = match sanitize_git_arg(&name, "branch name", false) {
                Ok(name) => name,
                Err(error) => return Ok(error_of("", &error)),
            };
            let mut args = argv(["checkout", "-b"]);
            args.push(name.to_string_lossy());
            let result =
                start(run_git(self.host.clone(), args, context.project_path, None)).await?;
            if result.exit_code != 0 {
                return Ok(error_of("", &result.stderr));
            }
            return Ok(ok(around("Created and switched to branch '", &name, "'")));
        }
        if action == "checkout" {
            if name.is_empty() {
                return Ok(fail("Error: branch name is required"));
            }
            if context.read_only {
                return Ok(fail("Error: checkout is disabled in read-only mode"));
            }
            let name = match sanitize_git_arg(&name, "branch name", false) {
                Ok(name) => name,
                Err(error) => return Ok(error_of("", &error)),
            };
            // A lease is published file by file: another branch's files would land in the
            // project as this run's work, and the publication refuses them.
            if lease_owner_root_of(&context.project_path).is_some() {
                return Ok(fail(
                    "Error: checkout is not available in a task workspace, because its files are what gets published. Read the other branch with `git show <branch>:<path>`, or compare with `git diff <branch>`.",
                ));
            }
            // `git switch`, not `git checkout`: checkout reads a name that is not a ref as a
            // pathspec and restores those paths from the index.
            let mut args = argv(["switch"]);
            args.push(name.to_string_lossy());
            let result =
                start(run_git(self.host.clone(), args, context.project_path, None)).await?;
            if result.exit_code != 0 {
                return Ok(error_of("", &result.stderr));
            }
            return Ok(ok(around("Switched to branch '", &name, "'")));
        }
        Ok(fail(around(
            "Error: unknown action '",
            &action,
            "'. Use 'list', 'create', or 'checkout'.",
        )))
    }
}

pub struct GitPushTool {
    host: Rc<dyn Host>,
}
git_tool!(GitPushTool);

#[async_trait::async_trait(?Send)]
impl IToolBase for GitPushTool {
    fn name(&self) -> String {
        "git_push".to_owned()
    }

    fn description(&self) -> String {
        "Push commits to the remote repository. Can set upstream tracking.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"remote":{"type":"string","description":"Configured remote name, as listed by `git remote` (default: 'origin'). URLs and paths are refused."},"branch":{"type":"string","description":"Local branch to push to the remote branch of the same name. Default: current branch."},"set_upstream":{"type":"boolean","description":"Set upstream tracking (-u flag). Default: false."}},"required":[]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(fail("Error: git push is disabled in read-only mode"));
        }

        let remote_raw = string_member(&input, "remote", "origin")?;
        let remote = match sanitize_git_arg(&remote_raw, "remote", false) {
            Ok(remote) => remote,
            Err(error) => return Ok(error_of("", &error)),
        };
        let cwd = context.project_path;

        // The refspec is built here, never passed through: git reads a pushed argument as a
        // refspec, whose syntax can force-update or delete the remote branch.
        let mut refspec: Option<String> = None;
        if let Some(raw) = input.get("branch").filter(|value| truthy(Some(value))) {
            let checked = match sanitize_git_arg(&to_js_string(raw)?, "branch", false) {
                Ok(checked) => checked,
                Err(error) => return Ok(error_of("", &error)),
            };
            let mut args = argv(["check-ref-format", "--branch"]);
            args.push(checked.to_string_lossy());
            let format = start(run_git(self.host.clone(), args, cwd.clone(), None)).await?;
            let branch = sb_js::trim(&format.stdout);
            if format.exit_code != 0 || branch.is_empty() {
                return Ok(fail(around(
                    "Error: '",
                    &checked,
                    "' is not a valid branch name",
                )));
            }
            refspec = Some(format!("refs/heads/{branch}:refs/heads/{branch}"));
        }

        // A configured remote name only: git also accepts a URL or a path here.
        let remotes = start(run_git(
            self.host.clone(),
            argv(["remote"]),
            cwd.clone(),
            None,
        ))
        .await?;
        if remotes.exit_code != 0 {
            return Ok(fail(
                format!("Error: could not list remotes\n{}", remotes.stderr).as_str(),
            ));
        }
        let names: Vec<&str> = remotes
            .stdout
            .split('\n')
            .map(sb_js::trim)
            .filter(|line| !line.is_empty())
            .collect();
        if !names.iter().any(|name| remote == *name) {
            let configured = if names.is_empty() {
                "this repository has none".to_owned()
            } else {
                format!("configured: {}", names.join(", "))
            };
            return Ok(fail(around(
                "Error: '",
                &remote,
                &format!(
                    "' is not a configured remote ({configured}). Push to a remote name listed by `git remote`, not a URL or path."
                ),
            )));
        }

        let mut args = argv(["push"]);
        if truthy(input.get("set_upstream")) {
            args.push("-u".to_owned());
        }
        args.push(remote.to_string_lossy());
        if let Some(refspec) = refspec {
            args.push(refspec);
        }

        let result = start(run_git(self.host.clone(), args, cwd, context.signal)).await?;
        if result.exit_code != 0 {
            return Ok(fail(
                format!("Error: push failed\n{}", result.stderr).as_str(),
            ));
        }
        Ok(ok(or(
            &result.stderr,
            or(&result.stdout, "Push successful."),
        )))
    }
}
