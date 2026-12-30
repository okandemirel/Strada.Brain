//! A sub-agent's lease: the one commit, what it did not publish, and whether the lease holds
//! the only copy.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::agents::multi::delegation::delegation_error::DelegationError;
use sb_contracts::AppError;
use sb_contracts::agents::multi::delegation::delegation_types::DelegationCommit;
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease;
use sb_js::json::Value;
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_rt::{start, yield_now};
use sb_workspace::agents::multi::kept_lease::{KeptLease, keep_lease_for_salvage};
use sb_workspace::tasks::publication::{LeaseCommitResult, judge_publication, recorder_output_in};

#[derive(Default)]
pub(super) struct Publication {
    pub lease: RefCell<Option<Rc<dyn WorkspaceLease>>>,
    attempted: Cell<bool>,
    outcome: RefCell<Option<WorkspaceCommitResult>>,
    error: RefCell<Option<AppError>>,
}

impl Publication {
    pub(super) fn lease(&self) -> Option<Rc<dyn WorkspaceLease>> {
        self.lease.borrow().clone()
    }

    /// Commits once; a second call, and one without a lease, does nothing.
    pub(super) async fn commit_workspace(self: Rc<Self>, sub_agent_id: String) {
        let Some(lease) = self.lease() else {
            return;
        };
        if self.attempted.replace(true) {
            return;
        }
        match start(async move { lease.commit().await }).await {
            Ok(outcome) => {
                if !outcome.written.is_empty()
                    || !outcome.conflicts.is_empty()
                    || !outcome.failed.is_empty()
                    || !outcome.removed.is_empty()
                {
                    let mut meta = Meta::new();
                    meta.insert("subAgentId", sub_agent_id);
                    meta.insert("files", outcome.written.len() as f64);
                    meta.insert("conflicts", outcome.conflicts.len() as f64);
                    meta.insert("failed", outcome.failed.len() as f64);
                    meta.insert("removed", outcome.removed.len() as f64);
                    let under = outcome.conflicts_quarantined_under.as_deref();
                    meta.insert("quarantinedUnder", under.map_or(Value::Null, Value::from));
                    let _ = get_logger_safe().info("Delegated workspace committed", Some(meta));
                }
                *self.outcome.borrow_mut() = Some(outcome);
            }
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("subAgentId", sub_agent_id);
                meta.insert("error", error.message.clone());
                *self.error.borrow_mut() = Some(error);
                let _ = get_logger_safe().error(
                    "Delegated workspace commit failed — the workspace is KEPT for salvage",
                    Some(meta),
                );
            }
        }
    }

    /// Release deletes the workspace: when it is the only copy of some of the work, it stays.
    fn lease_holds_only_copy(&self) -> bool {
        if self.error.borrow().is_some() {
            return true;
        }
        let outcome = self.outcome.borrow();
        let Some(outcome) = outcome.as_ref() else {
            return false;
        };
        !outcome.failed.is_empty() || outcome.conflicts.len() as f64 - outcome.quarantined > 0.0
    }

    /// After the commit: the failure of a commit that threw, or that did not publish the work.
    pub(super) fn publication_failure(&self) -> Result<Option<AppError>, AppError> {
        let lease = self.lease();
        if let Some(error) = self.error.borrow().as_ref() {
            let kept = lease.as_ref().map_or_else(String::new, |lease| {
                format!(" (its workspace is kept at {})", lease.path())
            });
            return Ok(Some(
                DelegationError::CommitFailed {
                    kept,
                    reason: error.message.clone(),
                }
                .into(),
            ));
        }
        let outcome = self.outcome.borrow().clone();
        let Some(outcome) = outcome else {
            return Ok(None);
        };
        let recorder = lease
            .as_ref()
            .map(|lease| recorder_output_in(&lease.path(), &outcome.conflicts));
        let verdict = judge_publication(
            &LeaseCommitResult {
                written: Some(outcome.written.clone()),
                conflicts: Some(outcome.conflicts.clone()),
                removed: Some(outcome.removed.clone()),
                failed: Some(outcome.failed.clone()),
                quarantined: Some(outcome.quarantined),
            },
            recorder.as_ref(),
        )
        .map_err(|e| AppError::new(e.message))?;
        let Some(loss) = verdict.loss else {
            return Ok(None);
        };
        // Where the work is goes before the loss text: a caller may cut the reason short.
        let kept_at = match &lease {
            Some(lease) if self.lease_holds_only_copy() => {
                format!(" (its workspace is kept at {})", lease.path())
            }
            _ => outcome
                .conflicts_quarantined_under
                .as_ref()
                .filter(|under| !under.is_empty())
                .map_or_else(String::new, |under| {
                    format!(" (its conflicting versions are kept under {under})")
                }),
        };
        Ok(Some(
            DelegationError::NothingPublished {
                kept: kept_at,
                loss,
            }
            .into(),
        ))
    }

    pub(super) fn summary(&self) -> Option<DelegationCommit> {
        self.outcome
            .borrow()
            .as_ref()
            .map(|outcome| DelegationCommit {
                written: outcome.written.len() as f64,
                conflicts: outcome.conflicts.clone(),
                failed: outcome.failed.clone(),
                removed: outcome.removed.clone(),
                quarantined_under: outcome.conflicts_quarantined_under.clone(),
            })
    }

    /// The end of the run: keeps the lease that holds the only copy, else releases it.
    pub(super) async fn release_or_keep(&self, sub_agent_id: &str) {
        match self.lease() {
            Some(lease) if self.lease_holds_only_copy() => {
                let mut fields = Meta::new();
                fields.insert("subAgentId", sub_agent_id);
                fields.insert("workspace", lease.path());
                fields.insert("publishesInto", MetaValue::from(lease.source_root()));
                keep_lease_for_salvage(
                    &KeptLease {
                        path: lease.path(),
                        lease_root: lease.lease_root(),
                    },
                    "Delegated workspace NOT released — its work has not been published",
                    fields,
                );
            }
            Some(lease) => {
                // `await lease.release().catch(() => {})`.
                let _ = start(async move { lease.release().await }).await;
                yield_now().await;
            }
            None => yield_now().await,
        }
    }
}

/// The line appended to a delegation's content when the commit did not apply everything.
pub(super) fn describe_commit_shortfall(commit: &DelegationCommit) -> String {
    let mut parts = Vec::new();
    if !commit.conflicts.is_empty() {
        let place = match commit
            .quarantined_under
            .as_deref()
            .filter(|p| !p.is_empty())
        {
            Some(under) => format!("the sub-agent's version is quarantined under {under}"),
            None => "the sub-agent's version could NOT be quarantined and is gone".to_owned(),
        };
        parts.push(format!(
            "NOT applied to the project (the project copy changed while the sub-agent ran; {place}): {}",
            commit.conflicts.join(", ")
        ));
    }
    if !commit.failed.is_empty() {
        parts.push(format!(
            "NOT applied to the project (could not be processed by the commit): {}",
            commit.failed.join(", ")
        ));
    }
    if !commit.removed.is_empty() {
        parts.push(format!(
            "Deleted in the sub-agent's workspace but LEFT IN PLACE in the project: {}",
            commit.removed.join(", ")
        ));
    }
    if parts.is_empty() {
        return String::new();
    }
    format!(
        "[Workspace commit: {} file(s) applied]\n{}",
        sb_js::number::number_to_string(commit.written),
        parts.join("\n")
    )
}
