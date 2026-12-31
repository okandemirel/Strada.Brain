//! The repository probes, the milestone's closing commit, and what git says changed.
//!
//! The probes are the non-blocking ones only: every caller waits for the answer. A disposed
//! manager starts none, so it answers as for a tree it cannot read: no revision, dirty.

use sb_acceptance::campaign::evidence_ledger::artifact_digest_async;
use sb_acceptance::campaign::model::CampaignMilestone;
use sb_acceptance::campaign::project_repository::{certainly_no_repository, git_above};
use sb_js::{JsString, js_join, number::to_number, trim};
use sb_proc::host::{ExecFileOptions, SystemHost, exec_file};
use sb_rt::common::project_write_lock::{LockOptions, acquire_project_write_lock};
use sb_rt::{Task, date_now, start, yield_now};

use super::assign::assign_milestone;
use super::git_run::{GitCall, clip, git_sync};
use super::manager::{info, warn};
use super::project_repo::DIRTY_STATUS_ARGS;
use super::scope_measure::trimmed;
use super::{CampaignCell, CampaignManager};
use crate::Error;

/// Whether the project is a git checkout, and whether that could be told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoState {
    Revision,
    None,
    Unknown,
}

#[cfg(test)]
thread_local! {
    /// A virtual clock runs out a child's timeout at once: with this, git is waited for on the spot.
    pub(crate) static GIT_ON_THE_SPOT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `execFileAsync("git", args, { cwd?, encoding: "utf8", timeout })`: stdout, or nothing where
/// the promise rejects. The child is started when this is first polled.
async fn exec_git(args: Vec<String>, cwd: Option<String>, timeout: f64) -> Option<String> {
    #[cfg(test)]
    if GIT_ON_THE_SPOT.get() {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let call = GitCall {
            cwd: cwd.as_deref(),
            timeout_ms: timeout as u64,
            ..GitCall::default()
        };
        return git_sync(&args, &call).ok();
    }
    let done: Task<Option<String>> = Task::pending();
    let settle = done.clone();
    let options = ExecFileOptions {
        cwd,
        timeout,
        ..ExecFileOptions::default()
    };
    let started = exec_file(
        &SystemHost::default(),
        "git",
        &args,
        options,
        move |error, stdout, _| {
            settle.settle(error.is_none().then(|| stdout.to_string_lossy()));
        },
    );
    if started.is_err() {
        done.settle(None);
    }
    done.await
}

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_owned()).collect()
}

/// `/^(?:\.strada|Recordings)(?:[/\\]|$)/`.
fn is_system_path(path: &str) -> bool {
    [".strada", "Recordings"].iter().any(|folder| {
        path.strip_prefix(folder)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))
    })
}

/// `line.slice(3)`: a first line lost its leading space to the trim, so this can cut a character.
fn after_columns(line: &str) -> JsString {
    JsString::from(line).slice(3, None)
}

impl CampaignManager {
    pub(crate) fn no_repository(&self) -> bool {
        certainly_no_repository(&self.project_root, |name| self.env.get(name).cloned())
    }

    async fn probe_git(&self, args: Vec<String>, cwd: Option<String>, ms: f64) -> Option<String> {
        match self.probe(exec_git(args, cwd, ms)) {
            Ok(running) => running.await,
            Err(_) => Option::None,
        }
    }

    /// The revision the project is at, or "" when it is not a git tree.
    pub(crate) async fn project_revision_async(&self) -> String {
        if self.no_repository() {
            return String::new();
        }
        let args = words(&["-C", &self.project_root, "rev-parse", "HEAD"]);
        self.probe_git(args, Option::None, 10_000.0)
            .await
            .map_or_else(String::new, |out| trim(&out).to_owned())
    }

    /// Does the project tree hold uncommitted work? Unreadable counts as dirty.
    pub(crate) async fn project_is_dirty_async(&self) -> bool {
        let cwd = Some(self.project_root.clone());
        self.probe_git(words(&DIRTY_STATUS_ARGS), cwd, 20_000.0)
            .await
            .is_none_or(|out| !trim(&out).is_empty())
    }

    /// Three answers: a revision, a confirmed absence of git, or "we do not know".
    pub(crate) async fn project_repo_state_async(&self) -> RepoState {
        let this = self.rc();
        let revision = start(async move { this.project_revision_async().await }).await;
        if !revision.is_empty() {
            return RepoState::Revision;
        }
        if self.no_repository() {
            return RepoState::None;
        }
        let args = words(&[
            "-C",
            &self.project_root,
            "rev-parse",
            "--is-inside-work-tree",
        ]);
        match self.probe_git(args, Option::None, 10_000.0).await {
            Some(out) if trim(&out) == "true" => RepoState::Unknown,
            Some(_) => RepoState::None,
            Option::None if git_above(&self.project_root) => RepoState::Unknown,
            Option::None => RepoState::None,
        }
    }

    /// An artifact's digest, read as a probe; a disposed manager reads nothing, which is "no
    /// digest".
    pub(crate) async fn digest_artifact(&self, path: Option<String>) -> Option<String> {
        let signal = self.stop_reads.signal().clone();
        let read = async move { artifact_digest_async(path.as_deref(), Some(&signal)).await };
        match self.probe(read) {
            Ok(running) => running.await,
            Err(_) => Option::None,
        }
    }

    /// Commit whatever the sprint left in the working tree as the milestone's closing commit.
    /// Answers the note for the chat: "" for a clean tree or no repository. Never fails.
    pub(crate) async fn commit_milestone_work(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) -> Result<JsString, Error> {
        let git = |args: &[&str], timeout_ms: u64| {
            let mut all = vec!["-C", self.project_root.as_str()];
            all.extend_from_slice(args);
            git_sync(
                &all,
                &GitCall {
                    timeout_ms,
                    max_buffer: 16 * 1024 * 1024,
                    ..GitCall::default()
                },
            )
        };
        if git(&["rev-parse", "--is-inside-work-tree"], 10_000).is_err() {
            return Ok(JsString::new());
        }
        // `await import("../common/project-write-lock.js")`.
        yield_now().await;
        let root = self.project_root.clone();
        let timeout_ms = Some(self.project_lock_timeout_ms);
        let lock = start(async move {
            std::rc::Rc::new(
                acquire_project_write_lock(
                    &root,
                    LockOptions {
                        timeout_ms,
                        stale_ms: Option::None,
                    },
                )
                .await,
            )
        })
        .await;
        let id = campaign.with(|c| c.id.clone());
        if !lock.acquired {
            let _ = sb_log::logger::get_logger_safe().error(
                "Milestone commit skipped — the project write lock could not be taken",
                Some(meta_of(&id, milestone_id)),
            );
            return Ok(" — the milestone commit was SKIPPED: another writer holds the project lock, so the work is still uncommitted in the tree".into());
        }
        let done = (|| -> Result<JsString, String> {
            let status = git(&["status", "--porcelain"], 60_000)?;
            let dirty = status
                .split('\n')
                .filter(|line| {
                    let mut path = after_columns(line).to_string_lossy();
                    if path.starts_with('"') {
                        path.remove(0);
                    }
                    !trim(line).is_empty() && !is_system_path(&path)
                })
                .collect::<Vec<_>>()
                .join("\n");
            let dirty = trim(&dirty).to_owned();
            if dirty.is_empty() {
                return Ok(JsString::new());
            }
            let system_paths = [".strada", "Recordings"];
            let mut check = vec!["check-ignore", "--no-index", "--"];
            check.extend(system_paths);
            // Exit 1 is "none ignored"; any other failure keeps every exclude too.
            let ignored: Vec<String> = git(&check, 10_000)
                .map(|out| out.split('\n').map(|l| trim(l).to_owned()).collect())
                .unwrap_or_default();
            let excludes: Vec<String> = system_paths
                .iter()
                .filter(|path| !ignored.iter().any(|i| i == *path))
                .map(|path| format!(":(exclude){path}"))
                .collect();
            let mut add = vec!["add", "-A", "--", "."];
            add.extend(excludes.iter().map(String::as_str));
            git(&add, 120_000)?;
            let mut ls = vec!["ls-files", "--"];
            ls.extend(system_paths);
            let tracked = git(&ls, 60_000)?;
            let tracked = trim(&tracked);
            if !tracked.is_empty() {
                let mut rm = vec!["rm", "-r", "--cached", "--quiet", "--ignore-unmatch", "--"];
                rm.extend(system_paths);
                git(&rm, 120_000)?;
                info(
                    "Campaign envelope untracked the system's own paths",
                    [
                        ("id", id.as_str().into()),
                        ("files", (tracked.split('\n').count() as f64).into()),
                    ],
                );
            }
            let (title, sprint, total) = campaign.with(|c| {
                let title = c
                    .milestones
                    .iter()
                    .find(|m| m.spec.id == milestone_id)
                    .map(|m| m.spec.title.to_string_lossy())
                    .unwrap_or_default();
                (title, c.current_milestone + 1.0, c.milestones.len())
            });
            let subject = format!("campaign: {title} — milestone green");
            let body = format!(
                "Campaign {id}, sprint {}/{total}. Working tree committed by the campaign envelope at milestone close.",
                sb_js::number::number_to_string(sprint)
            );
            git(&["commit", "-m", &subject, "-m", &body], 120_000)?;
            let hash = git(&["rev-parse", "--short", "HEAD"], 10_000)?;
            let hash = trim(&hash).to_owned();
            // The FULL sha, remembered on the milestone. A rev-parse that fails leaves the
            // attribution to the time window.
            if let Ok(full) = git(&["rev-parse", "HEAD"], 10_000) {
                let full = trim(&full);
                if sb_js::len16(full) == 40
                    && full.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                {
                    campaign.with(|c| {
                        assign_milestone(c, milestone_id, &["commits"], |m| {
                            let mut commits = m.evidence.commits.take().unwrap_or_default();
                            commits.retain(|sha| sha != full);
                            commits.push(full.to_owned());
                            m.evidence.commits = Some(commits);
                        });
                    });
                }
            }
            let file_count = dirty.split('\n').count();
            info(
                "Campaign milestone work committed",
                [
                    ("id", id.as_str().into()),
                    ("milestone", milestone_id.into()),
                    ("hash", hash.as_str().into()),
                    ("files", (file_count as f64).into()),
                ],
            );
            // WHICH FILES, not just how many.
            let named: Vec<JsString> = dirty
                .split('\n')
                .map(|line| trimmed(&after_columns(line)))
                .filter(|path| !path.is_empty())
                .take(12)
                .collect();
            let mut note =
                JsString::from(format!(" Committed {file_count} file(s) as `{hash}`").as_str());
            if !named.is_empty() {
                note.push_str(": ");
                note.push(&js_join(&named, ", "));
            }
            if !named.is_empty() && file_count > named.len() {
                note.push_str(&format!(", and {} more", file_count - named.len()));
            }
            note.push_str(".");
            Ok(note)
        })();
        let note = done.unwrap_or_else(|message| {
            warn(
                "Campaign milestone commit failed — tree left dirty",
                [
                    ("id", id.as_str().into()),
                    ("milestone", milestone_id.into()),
                    ("error", message.as_str().into()),
                ],
            );
            let mut note = JsString::from(" ⚠️ Could not commit the sprint's working tree (");
            note.push(&clip(&message, 120));
            note.push_str(") — commit it manually before the next sprint.");
            note
        });
        lock.release();
        Ok(note)
    }

    /// Did the project repo gain any commit since this milestone's lineage began?
    pub(crate) fn repo_changed_since(&self, milestone: &CampaignMilestone) -> bool {
        // Unknown start time must not veto a green, nor may a repository nobody can read.
        let since = match self.lineage_root(milestone) {
            Ok(root) => root.map(|r| r.created_at),
            Err(_) => return true,
        };
        let Some(since) = since.filter(|s| *s != 0.0 && !s.is_nan()) else {
            return true;
        };
        let head = git_sync(
            &[
                "-C",
                &self.project_root,
                "log",
                "-1",
                "--format=%ct",
                "HEAD",
            ],
            &GitCall {
                timeout_ms: 20_000,
                ..GitCall::default()
            },
        );
        let Ok(head) = head else {
            return true;
        };
        let head = to_number(trim(&head));
        !head.is_finite() || head * 1000.0 >= since
    }

    /// The task at the root of the milestone's lineage.
    fn lineage_root(
        &self,
        milestone: &CampaignMilestone,
    ) -> Result<Option<sb_contracts::tasks::types::Task>, Error> {
        let Some(task_id) = milestone
            .evidence
            .task_id
            .as_deref()
            .filter(|t| !t.is_empty())
        else {
            return Ok(Option::None);
        };
        match self.task_manager.find_lineage_root_id(task_id)? {
            Some(root) if !root.is_empty() => Ok(self.task_manager.get_status(&root)?),
            _ => Ok(Option::None),
        }
    }

    /// When this milestone's lineage began: evidence older than this was earned by another
    /// build.
    pub(crate) fn sprint_start_ms(&self, milestone: &CampaignMilestone) -> f64 {
        let attempt = milestone
            .evidence
            .attempt_started_at_ms
            .or(milestone.evidence.started_at_ms)
            .unwrap_or(0.0);
        let six_hours_ago = || date_now() - 6.0 * 60.0 * 60_000.0;
        let began = match self.lineage_root(milestone) {
            Ok(root) => root.map_or_else(six_hours_ago, |r| r.created_at),
            Err(_) => six_hours_ago(),
        };
        math_max(began, attempt)
    }
}

fn meta_of(id: &str, milestone_id: &str) -> sb_log::logger::Meta {
    let mut meta = sb_log::logger::Meta::new();
    meta.insert("id", id);
    meta.insert("milestone", milestone_id);
    meta
}

/// `Math.max(a, b)`: either one NaN answers NaN.
pub(crate) fn math_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}
