//! Delivered milestone and feature branches, merged at the source root after a successful run.

use std::collections::HashSet;
use std::rc::Rc;

use hashlink::LinkedHashSet;
use sb_contracts::tasks::types::Task;
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::logger::{Level, MetaValue};
use sb_proc::host::ErrorCode;
use sb_rt::common::project_write_lock::{LockOptions, acquire_project_write_lock};
use sb_rt::{start, yield_now};
use sb_workspace::agents::multi::lease_code_index::{
    INDEX_WAIT_MS, MILESTONE_INTEGRATION, checkout_code_index, index_changed_files,
};
use sb_workspace::error::{Error, Result};
use sb_workspace::tasks::background_executor_git::{
    files_changed_between, git_at_root, list_integration_branches, merge_delivered_branch,
};

use super::log;
use super::scheduler::BackgroundExecutor;

const BRANCH_LINE: &str = "branch refs/heads/";

fn args(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_owned()).collect()
}

/// `text.slice(0, max)`.
fn head(text: &str, max: usize) -> JsString {
    JsString::from_units(text.encode_utf16().take(max).collect::<Vec<_>>())
}

/// The `status` of a failed git call, or its `code`: a git that was killed has `null`.
fn status_of(code: &ErrorCode) -> MetaValue {
    match code {
        ErrorCode::Exit(code) => f64::from(*code).into(),
        ErrorCode::Name(name) => name.clone().into(),
        ErrorCode::Null => MetaValue::Data(Value::Null),
    }
}

fn merge_failed(task_id: &str, error: &Error) {
    log::safe(
        Level::Warn,
        "Milestone integration failed — delivered branches may be left unmerged",
        &[
            ("task", task_id.into()),
            ("error", error.to_string().into()),
        ],
    );
}

impl BackgroundExecutor {
    /// Only branches a run of ours created, and never one checked out in some worktree.
    pub(super) async fn integrate_milestone_branches(
        &self,
        task: &Task,
        baseline: Option<&LinkedHashSet<String>>,
    ) -> Result<()> {
        let Some(root) = self.project_path.clone().filter(|root| !root.is_empty()) else {
            return Ok(());
        };
        let checked_out = match self.collect_integrable(&root, baseline).await {
            Ok(Some(checked_out)) => checked_out,
            Ok(None) => return Ok(()),
            Err(error) => {
                merge_failed(&task.id, &error);
                return Ok(());
            }
        };
        // Merging is a bulk write. The import is awaited.
        yield_now().await;
        let options = LockOptions {
            timeout_ms: Some(15_000.0),
            stale_ms: None,
        };
        let lock = {
            let root = root.clone();
            start(async move { Rc::new(acquire_project_write_lock(&root, options).await) }).await
        };
        if !lock.acquired {
            let _ = log::strict(
                Level::Error,
                "Milestone branch integration skipped — the project write lock could not be taken",
                &[("taskId", task.id.as_str().into())],
            );
            return Ok(());
        }
        // What the merges bring in reaches the shared code index.
        let mut head_before = None;
        if let Err(error) = self
            .merge_ledger(task, &root, &checked_out, &mut head_before)
            .await
        {
            merge_failed(&task.id, &error);
        }
        lock.release();
        self.index_merged(task, &root, head_before).await;
        Ok(())
    }

    /// Records the run's new branches; the branches some worktree has checked out, or `None`
    /// when there is nothing of ours to integrate.
    async fn collect_integrable(
        &self,
        root: &str,
        baseline: Option<&LinkedHashSet<String>>,
    ) -> Result<Option<HashSet<String>>> {
        if let Some(baseline) = baseline {
            for branch in start(list_integration_branches(root.to_owned())).await? {
                if !baseline.contains(&branch)
                    && !self.integration_ledger.borrow().contains(&branch)
                {
                    self.integration_ledger.borrow_mut().insert(branch);
                }
            }
        }
        if self.integration_ledger.borrow().is_empty() {
            return Ok(None);
        }
        let listed = start(git_at_root(
            root.to_owned(),
            args(&["worktree", "list", "--porcelain"]),
        ))
        .await?;
        Ok(Some(
            listed
                .split('\n')
                .filter_map(|line| line.strip_prefix(BRANCH_LINE))
                .map(sb_js::trim)
                .map(str::to_owned)
                .collect(),
        ))
    }

    async fn merge_ledger(
        &self,
        task: &Task,
        root: &str,
        checked_out: &HashSet<String>,
        head_before: &mut Option<String>,
    ) -> Result<()> {
        let at_root = |list: &[&str]| start(git_at_root(root.to_owned(), args(list)));
        let current = at_root(&["rev-parse", "--abbrev-ref", "HEAD"]).await?;
        let current = sb_js::trim(&current).to_owned();
        let head = at_root(&["rev-parse", "HEAD"]).await?;
        *head_before = Some(sb_js::trim(&head).to_owned());
        let existing: HashSet<String> = start(list_integration_branches(root.to_owned()))
            .await?
            .into_iter()
            .collect();
        let mut ledger: Vec<String> = self.integration_ledger.borrow().iter().cloned().collect();
        ledger.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        for branch in ledger {
            if !existing.contains(&branch) {
                // Deleted since: nothing left to deliver.
                self.integration_ledger.borrow_mut().remove(&branch);
                continue;
            }
            if branch == current || checked_out.contains(&branch) {
                continue;
            }
            // `merge-base --is-ancestor` answers with its exit code: 0 integrated, 1 not.
            let reference = format!("refs/heads/{branch}");
            let probe = at_root(&["merge-base", "--is-ancestor", &reference, &current]).await;
            let integrated = match probe {
                Ok(_) => true,
                Err(Error::Git {
                    code: ErrorCode::Exit(1),
                    ..
                }) => false,
                Err(error) => {
                    // Not "unmerged" but "could not tell": not merged blind.
                    let mut fields: Vec<(&str, MetaValue)> = vec![
                        ("branch", branch.as_str().into()),
                        ("task", task.id.as_str().into()),
                    ];
                    if let Error::Git { code, .. } = &error {
                        fields.push(("status", status_of(code)));
                    }
                    fields.push(("error", self::head(&error.to_string(), 200).into()));
                    log::safe(
                        Level::Warn,
                        "Milestone branch merge state could not be determined",
                        &fields,
                    );
                    continue;
                }
            };
            if integrated {
                self.integration_ledger.borrow_mut().remove(&branch);
                continue;
            }
            match start(merge_delivered_branch(root.to_owned(), branch.clone())).await {
                Ok(()) => {
                    self.integration_ledger.borrow_mut().remove(&branch);
                    log::safe(
                        Level::Info,
                        "Integrated delivered milestone branch",
                        &[
                            ("branch", branch.as_str().into()),
                            ("task", task.id.as_str().into()),
                        ],
                    );
                }
                Err(error) => log::safe(
                    Level::Warn,
                    "Milestone branch needs manual integration (conflict)",
                    &[
                        ("branch", branch.as_str().into()),
                        ("task", task.id.as_str().into()),
                        ("error", self::head(&error.to_string(), 200).into()),
                    ],
                ),
            }
        }
        Ok(())
    }

    async fn index_merged(&self, task: &Task, root: &str, head_before: Option<String>) {
        let Some(before) = head_before else {
            return;
        };
        let listed = async {
            let after = start(git_at_root(root.to_owned(), args(&["rev-parse", "HEAD"]))).await?;
            let after = sb_js::trim(&after).to_owned();
            if after == before {
                return Ok::<_, Error>(Vec::new());
            }
            start(files_changed_between(
                root.to_owned(),
                before.clone(),
                after,
            ))
            .await
        };
        match listed.await {
            Ok(merged) => {
                start(index_changed_files(
                    checkout_code_index(root),
                    root.to_owned(),
                    merged,
                    MILESTONE_INTEGRATION,
                    INDEX_WAIT_MS,
                ))
                .await;
            }
            Err(error) => {
                log::safe(
                    Level::Warn,
                    "Files merged from delivered branches could not be listed — the code index catches up at the next full index",
                    &[
                        ("task", task.id.as_str().into()),
                        ("error", error.to_string().into()),
                    ],
                );
                start(index_changed_files(
                    checkout_code_index(root),
                    root.to_owned(),
                    Vec::new(),
                    MILESTONE_INTEGRATION,
                    INDEX_WAIT_MS,
                ))
                .await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_git_that_was_killed_logs_a_null_status() {
        let said = |code| match status_of(&code) {
            MetaValue::Data(value) => value,
            other => panic!("{other:?}"),
        };
        assert_eq!(said(ErrorCode::Null), Value::Null);
        assert_eq!(said(ErrorCode::Exit(128)), Value::Number(128.0));
        assert_eq!(
            said(ErrorCode::Name("ENOENT".into())),
            Value::from("ENOENT")
        );
    }

    #[test]
    fn an_error_is_cut_by_units() {
        let cut = head(&format!("{}\u{1f6a2}", "a".repeat(199)), 200);
        assert_eq!(cut.units().len(), 200);
        assert_eq!(cut.units()[199], 0xd83d);
    }
}
