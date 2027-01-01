//! A checkout: fetch and compare, pull, install what lags, build, prove it boots, and put the
//! checkout back where the pull found it when it does not.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_js::json::{self, Value};
use sb_js::{JsString, number, path, slice16, trim};
use sb_log::logger::{Meta, get_logger_safe};
use sb_rt::{Task, date_now, start};

use crate::core::auto_updater::process::describe_failure;
use crate::core::auto_updater::source::npm_global::VERSION_CHECK_TIMEOUT;
use crate::core::auto_updater::{AutoUpdater, Check, UPDATE_TIMEOUT, UpdateError, js};
use crate::core::update_history::{RollbackOutcome, record_update_event, update_event};

#[derive(Clone)]
struct Upstream {
    remote: String,
    branch: String,
}

/// What one update of a checkout holds across its steps.
struct Run {
    had_local_changes: bool,
    pre_pull_sha: String,
    /// `pre_pull_sha` until the pull lands; a failed pull has nothing to roll back.
    post_pull_sha: RefCell<String>,
    step: Cell<&'static str>,
    /// The packages whose dependencies the update reinstalled.
    reinstalled: RefCell<Vec<String>>,
}

/// `text.slice(0, 8)` of a commit.
fn short(sha: &str) -> String {
    slice16(sha, 0, Some(8)).into_owned()
}

impl AutoUpdater {
    fn git(&self, args: &[&str]) -> Task<Result<String, UpdateError>> {
        self.run_command(
            "git",
            args,
            VERSION_CHECK_TIMEOUT,
            Some(self.get_install_root()),
        )
    }

    /// The tracking remote and branch of the checkout, `origin/main` when unknown.
    fn resolve_git_upstream(&self) -> Task<Upstream> {
        let me = self.clone();
        start(async move {
            match me
                .git(&[
                    "rev-parse",
                    "--abbrev-ref",
                    "--symbolic-full-name",
                    "@{upstream}",
                ])
                .await
            {
                Ok(output) => {
                    if let Some((remote, branch)) = trim(&output).split_once('/')
                        && !remote.is_empty()
                    {
                        return Upstream {
                            remote: remote.to_owned(),
                            branch: branch.to_owned(),
                        };
                    }
                }
                Err(_) => {
                    me.notify(
                        &"Could not detect git upstream; falling back to origin/main.".into(),
                    );
                }
            }
            Upstream {
                remote: "origin".to_owned(),
                branch: "main".to_owned(),
            }
        })
    }

    /// The git arm of `checkForUpdate`: part of its body, so no await of its own.
    pub(crate) fn check_git(
        &self,
        current_version: Value,
    ) -> impl Future<Output = Result<Check, UpdateError>> + use<> {
        let me = self.clone();
        async move {
            let Upstream { remote, branch } = me.resolve_git_upstream().await;
            let remote_ref = format!("{remote}/{branch}");
            me.git(&["fetch", &remote, &branch]).await?;
            // Validates the state of the checkout.
            me.git(&["rev-parse", "HEAD"]).await?;
            let remote_rev = me.git(&["rev-parse", &remote_ref]).await?;
            let remote_rev = trim(&remote_rev);
            let abbreviated = || {
                if remote_rev.is_empty() {
                    Value::Null
                } else {
                    Value::String(JsString::from(remote_rev).slice(0, Some(8)))
                }
            };
            let behind = me
                .git(&["rev-list", "--count", &format!("HEAD..{remote_ref}")])
                .await?;
            let behind = number::parse_int(trim(&behind), 10);
            if !behind.is_finite() {
                return Ok(Check {
                    available: false,
                    current_version,
                    latest_version: abbreviated(),
                    latest_revision: None,
                    error: Some(
                        format!(
                            "Could not determine whether {remote_ref} is ahead of this checkout."
                        )
                        .as_str()
                        .into(),
                    ),
                });
            }

            // The remote's own version; its abbreviated commit when that cannot be read.
            let remote_version = me
                .git(&["show", &format!("{remote_ref}:package.json")])
                .await
                .ok()
                .and_then(|text| json::parse(trim(&text)).ok())
                .filter(|pkg| !matches!(pkg, Value::Null))
                .map(|pkg| {
                    js::present(pkg.get("version"))
                        .cloned()
                        .unwrap_or(Value::Null)
                });
            Ok(Check {
                available: behind > 0.0,
                current_version,
                latest_version: remote_version.unwrap_or_else(abbreviated),
                latest_revision: Some(if remote_rev.is_empty() {
                    Value::Null
                } else {
                    Value::from(remote_rev)
                }),
                error: None,
            })
        }
    }

    /// The remote commit the pull merged, which is what a failure holds back.
    fn pulled_revision(&self, upstream: Upstream, fallback: String) -> Task<String> {
        let me = self.clone();
        start(async move {
            let Upstream { remote, branch } = upstream;
            match me.git(&["rev-parse", &format!("{remote}/{branch}")]).await {
                Ok(sha) if !trim(&sha).is_empty() => trim(&sha).to_owned(),
                _ => fallback,
            }
        })
    }

    /// Tracked files with uncommitted changes, except the lockfiles of the packages in
    /// `reinstalled`: their `npm install` may rewrite them.
    fn uncommitted_edits(
        &self,
        reinstalled: Vec<String>,
    ) -> Task<Result<Vec<String>, UpdateError>> {
        let me = self.clone();
        start(async move {
            let output = me
                .git(&["status", "--porcelain", "--untracked-files=no"])
                .await?;
            let own_writes: Vec<String> = reinstalled
                .iter()
                .map(|dir| {
                    path::relative(
                        me.get_install_root(),
                        &path::join(&[dir, "package-lock.json"]),
                        || {
                            std::env::current_dir()
                                .map(|d| d.to_string_lossy().into_owned())
                                .unwrap_or_default()
                        },
                    )
                    // `.split(path.sep).join("/")`: git names its paths so.
                    .replace(std::path::MAIN_SEPARATOR, "/")
                })
                .collect();
            Ok(output
                .split('\n')
                .map(|line| line.strip_suffix('\r').unwrap_or(line))
                .filter(|line| !trim(line).is_empty())
                // "XY path", or "XY old -> new" for a rename.
                .map(|line| {
                    let named = slice16(line, 3, None);
                    let file = named.split(" -> ").last().unwrap_or_default();
                    let unquoted = file
                        .strip_prefix('"')
                        .and_then(|f| f.strip_suffix('"'))
                        // `.` of the original stops at a line terminator.
                        .filter(|f| !f.contains(['\r', '\u{2028}', '\u{2029}']));
                    unquoted.unwrap_or(file).to_owned()
                })
                .filter(|file| !own_writes.contains(file))
                .collect())
        })
    }

    /// Undoes a merge a failed pull left half-done.
    fn abort_unfinished_merge(&self) -> Task<()> {
        let me = self.clone();
        start(async move {
            match me.git(&["rev-parse", "-q", "--verify", "MERGE_HEAD"]).await {
                Ok(merging) if !trim(&merging).is_empty() => {}
                // It exits 1 when no merge is in progress.
                _ => return,
            }
            if let Err(error) = me.git(&["merge", "--abort"]).await {
                let mut meta = Meta::new();
                meta.insert(
                    "detail",
                    Value::String(describe_failure(&error.message(), 400)),
                );
                meta.insert(
                    "recovery",
                    "git merge --abort, or resolve the conflicts and commit",
                );
                let _ = get_logger_safe().warn(
                    "Auto-update could not undo the merge its failed pull left",
                    Some(meta),
                );
            }
        })
    }

    fn pop_stash(&self, run: Rc<Run>) -> Task<()> {
        let me = self.clone();
        start(async move {
            if !run.had_local_changes {
                return;
            }
            let Err(error) = me.git(&["stash", "pop"]).await else {
                return;
            };
            let mut meta = Meta::new();
            meta.insert(
                "detail",
                Value::String(describe_failure(&error.message(), 400)),
            );
            meta.insert("recovery", "git stash list / git stash pop");
            let _ = get_logger_safe().warn(
                "Auto-update could not restore the stashed working tree",
                Some(meta),
            );
            if let Ok(status) = me.git(&["status", "--porcelain"]).await
                && status.split('\n').any(|line| line.starts_with("UU "))
                && me.has_notify()
            {
                me.notify(
                    &"Update completed but your local changes conflict with the updated code. \
                      Conflict markers are present in the working tree. \
                      Run `git stash pop` manually to resolve conflicts."
                        .into(),
                );
                return;
            }
            me.notify(
                &"Update completed but your local changes could not be restored automatically. \
                  Run `git stash pop` to recover them."
                    .into(),
            );
        })
    }

    fn record(&self, kind: &str, from: &str, to: &str, reason: JsString) {
        record_update_event(
            self.get_install_root(),
            update_event(
                date_now(),
                kind,
                Some(from.into()),
                Some(to.into()),
                Some(reason),
            ),
        );
    }

    /// Rolls the checkout back to where the pull found it, but only if nothing else has
    /// committed since and nobody has edited it: otherwise it refuses and says so.
    fn rollback_to(&self, run: Rc<Run>, why: String) -> Task<Result<RollbackOutcome, UpdateError>> {
        let me = self.clone();
        start(async move {
            let post_pull_sha = run.post_pull_sha.borrow().clone();
            let pre_pull_sha = run.pre_pull_sha.clone();
            let head_now = me.git(&["rev-parse", "HEAD"]).await?;
            let head_now = trim(&head_now);
            if head_now != post_pull_sha {
                let message = format!(
                    "Update rollback REFUSED ({why}): the branch moved to {} after the pull left it at {}, so resetting to {} would discard commits this updater did not make. The checkout is left as it is — resolve it by hand.",
                    short(head_now),
                    short(&post_pull_sha),
                    short(&pre_pull_sha)
                );
                let mut meta = Meta::new();
                meta.insert("prePullSha", pre_pull_sha.as_str());
                meta.insert("postPullSha", post_pull_sha.as_str());
                meta.insert("headNow", head_now);
                meta.insert("reason", why.as_str());
                let _ = get_logger_safe().error(
                    "Auto-update rollback refused — the branch moved after the pull",
                    Some(meta),
                );
                me.notify(&message.as_str().into());
                me.record(
                    "rollback-refused",
                    &pre_pull_sha,
                    head_now,
                    why.as_str().into(),
                );
                return Ok(RollbackOutcome::Refused);
            }
            let reinstalled = run.reinstalled.borrow().clone();
            let edited = me.uncommitted_edits(reinstalled).await?;
            if !edited.is_empty() {
                let mut shown = edited
                    .iter()
                    .take(5)
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                if edited.len() > 5 {
                    shown.push_str(&format!(" and {} more", edited.len() - 5));
                }
                let message = format!(
                    "Update rollback REFUSED ({why}): {shown} changed in the checkout during the update, and resetting to {} would discard that uncommitted work. The checkout is left at {} with the changes — commit or stash them, then reset or rebuild by hand.",
                    short(&pre_pull_sha),
                    short(&post_pull_sha)
                );
                let mut meta = Meta::new();
                meta.insert("prePullSha", pre_pull_sha.as_str());
                meta.insert("postPullSha", post_pull_sha.as_str());
                meta.insert(
                    "edited",
                    Value::Array(edited.iter().take(20).map(|f| f.as_str().into()).collect()),
                );
                meta.insert("reason", why.as_str());
                let _ = get_logger_safe().error(
                    "Auto-update rollback refused — the checkout has uncommitted changes",
                    Some(meta),
                );
                me.notify(&message.as_str().into());
                me.record(
                    "rollback-refused",
                    &pre_pull_sha,
                    &post_pull_sha,
                    format!("{why}; uncommitted changes to {shown}")
                        .as_str()
                        .into(),
                );
                return Ok(RollbackOutcome::Refused);
            }
            let mut meta = Meta::new();
            meta.insert("to", pre_pull_sha.as_str());
            meta.insert("reason", why.as_str());
            let _ = get_logger_safe().warn("Auto-update rolling back", Some(meta));
            me.git(&["reset", "--hard", &pre_pull_sha]).await?;
            me.record(
                "rolled-back",
                &post_pull_sha,
                &pre_pull_sha,
                why.as_str().into(),
            );
            Ok(RollbackOutcome::RolledBack)
        })
    }

    /// Rolls back after a failed step and puts the old dependencies and build back.
    fn roll_back_git(&self, run: Rc<Run>, why: String, rebuild: bool) -> Task<RollbackOutcome> {
        let me = self.clone();
        start(async move {
            let attempt = async {
                let outcome = me.rollback_to(run.clone(), why.clone()).await?;
                if outcome == RollbackOutcome::Refused {
                    return Ok(outcome);
                }
                let reinstalled = run.reinstalled.borrow().clone();
                me.install_project_dependencies(reinstalled).await?;
                if rebuild {
                    me.run_command(
                        "npm",
                        &["run", "build"],
                        me.step_timeout_ms(),
                        Some(me.get_install_root()),
                    )
                    .await?;
                }
                Ok::<_, UpdateError>(outcome)
            }
            .await;
            attempt.unwrap_or_else(|error| {
                let mut meta = Meta::new();
                meta.insert(
                    "detail",
                    Value::String(describe_failure(&error.message(), 1200)),
                );
                let _ = get_logger_safe().warn("Auto-update rollback did not complete", Some(meta));
                let mut reason =
                    JsString::from(format!("{why}; the rollback did not complete: ").as_str());
                reason.push(&describe_failure(&error.message(), 300));
                me.record(
                    "failed",
                    &run.post_pull_sha.borrow(),
                    &run.pre_pull_sha,
                    reason,
                );
                RollbackOutcome::Incomplete
            })
        })
    }

    pub(crate) fn perform_git_update(&self) -> Task<Result<bool, UpdateError>> {
        let me = self.clone();
        start(async move {
            let upstream = me.resolve_git_upstream().await;
            let root = me.get_install_root();

            // Uncommitted changes are stashed before the pull and restored after.
            let status = me.git(&["status", "--porcelain"]).await?;
            let status = trim(&status);
            // The updater's own lock file is untracked in this checkout.
            let had_local_changes = status
                .split('\n')
                .any(|line| !trim(line).is_empty() && !line.ends_with(".strada-update.lock"));
            if had_local_changes {
                // A dirty tree defers the update unless the operator opts into stashing.
                let stash = me.0.machine.env.get("STRADA_AUTO_UPDATE_STASH");
                if stash.map(String::as_str) != Some("1") {
                    if !me.0.deferred_for_local_changes.replace(true) {
                        let mut meta = Meta::new();
                        meta.insert("installRoot", root);
                        let changed = status.split('\n').filter(|l| !trim(l).is_empty()).count();
                        meta.insert("changed", Value::Number(changed as f64));
                        let _ = get_logger_safe().warn("Auto-update deferred — the checkout has local changes; commit or stash them, or set STRADA_AUTO_UPDATE_STASH=1", Some(meta));
                        me.notify(&"Auto-update deferred: this checkout has uncommitted changes. Commit or stash them and the next cycle will update; set STRADA_AUTO_UPDATE_STASH=1 to let the updater stash them itself.".into());
                        record_update_event(
                            root,
                            update_event(
                                date_now(),
                                "deferred",
                                None,
                                None,
                                Some("local changes in the checkout".into()),
                            ),
                        );
                    }
                    return Ok(false);
                }
                // git refuses a pathspec that names an ignored path which exists, after
                // saving the stash, so only an unignored lock gets the exclude.
                let ignored = me.git(&["check-ignore", "--no-index", "--", ".strada-update.lock"]);
                // `.catch(() => "")` is a promise of its own.
                let ignored = start(async move { ignored.await.unwrap_or_default() }).await;
                let lock_ignored = ignored
                    .split('\n')
                    .any(|line| trim(line) == ".strada-update.lock");
                let mut args = vec![
                    "stash",
                    "push",
                    "-u",
                    "-m",
                    "auto-updater: stash before pull",
                    "--",
                    ".",
                ];
                if !lock_ignored {
                    args.push(":(exclude).strada-update.lock");
                }
                me.git(&args).await?;
            }
            me.0.deferred_for_local_changes.set(false);

            let pre_pull_sha = me.git(&["rev-parse", "HEAD"]).await?;
            let pre_pull_sha = trim(&pre_pull_sha).to_owned();
            let run = Rc::new(Run {
                had_local_changes,
                post_pull_sha: RefCell::new(pre_pull_sha.clone()),
                pre_pull_sha,
                step: Cell::new("git pull"),
                reinstalled: RefCell::default(),
            });
            me.apply_git(upstream, run).await
        })
    }

    /// The pull and what follows it.
    fn apply_git(
        &self,
        upstream: Upstream,
        run: Rc<Run>,
    ) -> impl Future<Output = Result<bool, UpdateError>> + use<> {
        let me = self.clone();
        async move {
            let root = me.get_install_root();
            let built = async {
                let Upstream { remote, branch } = &upstream;
                me.run_command(
                    "git",
                    &["pull", "--no-rebase", remote, branch],
                    UPDATE_TIMEOUT,
                    Some(root),
                )
                .await?;
                let post = me.git(&["rev-parse", "HEAD"]).await?;
                *run.post_pull_sha.borrow_mut() = trim(&post).to_owned();
                let mut meta = Meta::new();
                meta.insert("remote", remote.as_str());
                meta.insert("branch", branch.as_str());
                meta.insert("from", run.pre_pull_sha.as_str());
                meta.insert("to", run.post_pull_sha.borrow().as_str());
                let _ = get_logger_safe().info("Auto-update pulled", Some(meta));
                run.step.set("npm install");
                let reinstalled = me.packages_needing_install();
                *run.reinstalled.borrow_mut() = reinstalled.clone();
                me.install_project_dependencies(reinstalled).await?;
                run.step.set("npm run build");
                me.run_command("npm", &["run", "build"], me.step_timeout_ms(), Some(root))
                    .await?;
                Ok::<_, UpdateError>(())
            }
            .await;
            if let Err(build_error) = built {
                let step = run.step.get();
                let mut meta = Meta::new();
                meta.insert("step", step);
                meta.insert(
                    "detail",
                    Value::String(describe_failure(&build_error.message(), 1200)),
                );
                let _ = get_logger_safe().warn("Auto-update step failed", Some(meta));
                if step == "git pull" {
                    // Nothing landed, so there is nothing to roll back.
                    me.abort_unfinished_merge().await;
                    let mut reason = JsString::from("git pull failed: ");
                    reason.push(&describe_failure(&build_error.message(), 300));
                    record_update_event(
                        root,
                        update_event(
                            date_now(),
                            "failed",
                            Some(run.pre_pull_sha.as_str().into()),
                            None,
                            Some(reason),
                        ),
                    );
                    me.pop_stash(run.clone()).await;
                    return Err(build_error);
                }
                // A failed build still writes dist/, so the rolled-back source is built again.
                let rollback = me
                    .roll_back_git(
                        run.clone(),
                        format!("{step} failed"),
                        step == "npm run build",
                    )
                    .await;
                me.pop_stash(run.clone()).await;
                // A pull that moved nothing brought no commit to hold back.
                let post = run.post_pull_sha.borrow().clone();
                if post != run.pre_pull_sha {
                    let target = me.pulled_revision(upstream.clone(), post).await;
                    me.hold_back(&target.as_str().into(), step, &build_error, rollback)?;
                }
                return Err(build_error);
            }

            if let Err(error) = me.refresh_source_launcher_bindings().await {
                let mut notice = JsString::from(
                    "Update succeeded, but launcher bindings were not refreshed. Run `./strada install-command`. Reason: ",
                );
                notice.push(&error.message());
                me.notify(&notice);
            }

            if let Err(health_error) = me.run_post_update_health_check().await {
                let mut meta = Meta::new();
                meta.insert("step", "the post-update health check");
                meta.insert(
                    "detail",
                    Value::String(describe_failure(&health_error.message(), 1200)),
                );
                let _ = get_logger_safe().warn("Auto-update step failed", Some(meta));
                let mut notice = JsString::from("Update build succeeded but health check failed: ");
                notice.push(&describe_failure(&health_error.message(), 600));
                notice.push_str(". Rolling back...");
                me.notify(&notice);
                let rollback = me
                    .roll_back_git(
                        run.clone(),
                        "the post-update health check failed".to_owned(),
                        true,
                    )
                    .await;
                me.pop_stash(run.clone()).await;
                let post = run.post_pull_sha.borrow().clone();
                if post != run.pre_pull_sha {
                    let target = me.pulled_revision(upstream.clone(), post).await;
                    me.hold_back(
                        &target.as_str().into(),
                        "the post-update health check",
                        &health_error,
                        rollback,
                    )?;
                }
                return Err(health_error);
            }

            me.pop_stash(run.clone()).await;
            let post = run.post_pull_sha.borrow().clone();
            record_update_event(
                root,
                update_event(
                    date_now(),
                    "pulled",
                    Some(run.pre_pull_sha.as_str().into()),
                    Some(post.as_str().into()),
                    None,
                ),
            );
            Ok(true)
        }
    }
}
