//! `git_stash`: only the entries it pushed in the checkout it runs in.

use std::fmt::Write as _;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_js::JsString;
use sb_js::json::Object;
use sb_proc::host::Host;
use sb_rt::start;
use sha2::{Digest, Sha256};

use super::super::js::{fail, ok, schema, string_member, to_js_string, truthy};
use super::args::sanitize_git_arg;
use super::inspect::{error_of, or};
use super::runner::{argv, git_tool, run_git, top_level};

struct StashEntry {
    selector: String,
    subject: String,
}

struct StashState {
    /// Ends the message of every entry git_stash pushes in this checkout.
    tag: String,
    /// This checkout's entries, newest first.
    own: Vec<StashEntry>,
    /// Entries on the stack that are not this checkout's.
    others: usize,
}

type Stash = Result<Rc<StashState>, String>;

/// refs/stash belongs to the repository, not the checkout: every linked worktree pushes onto
/// and pops from one stack, so entries are tagged with the checkout they were pushed in.
async fn read_stash(host: Rc<dyn Host>, cwd: String) -> Result<Stash, AppError> {
    let root = match start(top_level(host.clone(), cwd.clone())).await? {
        Ok(root) => root,
        Err(error) => return Ok(Err(error)),
    };
    let mut hex = String::new();
    for byte in Sha256::digest(root.as_bytes()).iter().take(6) {
        // Writing to a `String` cannot fail.
        let _ = write!(hex, "{byte:02x}");
    }
    let tag = format!("[git_stash {hex}]");
    let result = start(run_git(
        host,
        argv(["stash", "list", "--format=%gs"]),
        cwd,
        None,
    ))
    .await?;
    if result.exit_code != 0 {
        return Ok(Err(if result.stderr.is_empty() {
            format!("git stash list failed (exit {})", result.exit_code)
        } else {
            result.stderr
        }));
    }
    // The stack is listed newest first, so line n is stash@{n}.
    let subjects: Vec<&str> = result
        .stdout
        .split('\n')
        .filter(|line| !line.is_empty())
        .collect();
    let own: Vec<StashEntry> = subjects
        .iter()
        .enumerate()
        .filter(|(_, subject)| subject.ends_with(&tag))
        .map(|(n, subject)| StashEntry {
            selector: format!("stash@{{{n}}}"),
            subject: (*subject).to_owned(),
        })
        .collect();
    let others = subjects.len() - own.len();
    Ok(Ok(Rc::new(StashState { tag, own, others })))
}

fn other_stashes_note(others: usize) -> String {
    if others == 0 {
        return String::new();
    }
    let entries = if others == 1 { "entry" } else { "entries" };
    format!(
        "{others} other stash {entries} in this repository (the user's, or another checkout's) not shown: git_stash only touches what it stashed in this checkout."
    )
}

fn flagged(mut result: ToolExecutionResult, is_error: bool) -> ToolExecutionResult {
    result.is_error = Some(is_error);
    result
}

pub struct GitStashTool {
    host: Rc<dyn Host>,
}
git_tool!(GitStashTool);

#[async_trait::async_trait(?Send)]
impl IToolBase for GitStashTool {
    fn name(&self) -> String {
        "git_stash".to_owned()
    }

    fn description(&self) -> String {
        "Stash or restore changes in this checkout. Actions: 'push' (default), 'pop', 'list', 'drop'. pop, drop and list see only the entries git_stash pushed in this same checkout; untracked files are not stashed.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"action":{"type":"string","description":"Action: 'push', 'pop', 'list', 'drop'. Default: 'push'."},"message":{"type":"string","description":"Stash message (for push action)."}},"required":[]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let action = string_member(&input, "action", "push")?;
        let cwd = context.project_path;
        let read = |cwd: String| start(read_stash(self.host.clone(), cwd));

        if action == "push" {
            if context.read_only {
                return Ok(fail("Error: git stash is disabled in read-only mode"));
            }
            let mut message = JsString::from("");
            if let Some(raw) = input.get("message").filter(|value| truthy(Some(value))) {
                match sanitize_git_arg(&to_js_string(raw)?, "stash message", false) {
                    Ok(checked) => {
                        message = checked;
                        message.push_str(" ");
                    }
                    Err(error) => return Ok(error_of("", &error)),
                }
            }
            let before = match read(cwd.clone()).await? {
                Ok(before) => before,
                Err(error) => return Ok(error_of("", &error)),
            };
            let mut args = argv(["stash", "push", "-m"]);
            args.push(format!("{}{}", message.to_string_lossy(), before.tag));
            let result = start(run_git(self.host.clone(), args, cwd.clone(), None)).await?;
            if result.exit_code != 0 {
                return Ok(error_of("", &result.stderr));
            }
            // git exits 0 when there was nothing to save, in a localized message: judge by
            // whether this checkout gained an entry.
            let after = match read(cwd).await? {
                Ok(after) => after,
                Err(error) => return Ok(error_of("", &error)),
            };
            if after.own.len() <= before.own.len() {
                return Ok(ok(
                    "Nothing was stashed: no local changes to tracked files (untracked files are not stashed), so there is no entry to pop.",
                ));
            }
            return Ok(flagged(ok(or(&result.stdout, "Changes stashed.")), false));
        }
        if action == "pop" || action == "drop" {
            let pop = action == "pop";
            let action = if pop { "pop" } else { "drop" };
            if context.read_only {
                return Ok(fail("Error: git stash is disabled in read-only mode"));
            }
            let stash = match read(cwd.clone()).await? {
                Ok(stash) => stash,
                Err(error) => return Ok(error_of("", &error)),
            };
            let Some(entry) = stash.own.first() else {
                let note = other_stashes_note(stash.others);
                let space = if note.is_empty() { "" } else { " " };
                return Ok(fail(
                    format!(
                        "Error: there is no stash entry git_stash pushed in this checkout to {action}.{space}{note}"
                    )
                    .as_str(),
                ));
            };
            let mut args = argv(["stash", action]);
            args.push(entry.selector.clone());
            let result = start(run_git(self.host.clone(), args, cwd, None)).await?;
            let failed = result.exit_code != 0;
            let done = if pop {
                "Stash applied and removed."
            } else {
                "Stash dropped."
            };
            let outcome = if failed {
                error_of("", &result.stderr)
            } else {
                ok(or(&result.stdout, done))
            };
            return Ok(flagged(outcome, failed));
        }
        if action == "list" {
            // A failed `git stash list` is an error, not an empty stack.
            let stash = match read(cwd).await? {
                Ok(stash) => stash,
                Err(error) => return Ok(error_of("", &error)),
            };
            let mut lines: Vec<String> = stash
                .own
                .iter()
                .map(|entry| format!("{}: {}", entry.selector, entry.subject))
                .collect();
            let note = other_stashes_note(stash.others);
            if !note.is_empty() {
                lines.push(note);
            }
            return Ok(ok(or(&lines.join("\n"), "No stashes found.")));
        }
        let mut content = JsString::from("Error: unknown action '");
        content.push(&action);
        content.push_str("'.");
        Ok(fail(content))
    }
}
