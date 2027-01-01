//! `commitLease`: walk the lease, decide what of it travels home, and run the phases that
//! publish it.

use std::cell::{Cell, RefCell};
use std::fs;
use std::rc::Rc;

use hashlink::LinkedHashSet;
use sb_js::dir::{Kind, read_dir_sorted};
use sb_js::{path, slice16};
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_rt::common::project_write_lock::{LockOptions, acquire_project_write_lock};
use sb_rt::{start, try_all, yield_now};
use sb_security::security::framework_package_path::{
    is_framework_package_path, is_unity_manifest_path, strada_manifest_change_refusal,
};

use super::super::super::capture_retention::{
    CAPTURE_ENTRIES_TO_KEEP, mark_capture_entry, prune_capture_entries,
};
use super::super::super::lease_head_guard::switched_lease_refusal;
use super::super::super::lease_seed_revision::{SeedVerdict, seed_head_verdict};
use super::super::super::lease_seed_sidecar::{SeedMap, SeedStamp};
use super::super::super::system_owned_path::{append_lease_ledger, is_system_owned_check_path};
use super::super::super::workspace_change_review::{
    RecordChangeReviewInput, ReviewedChange, ReviewedHistory, UndoAction, change_review_dir,
    hash_file, record_change_review,
};
use super::super::super::workspace_commit_result::{
    CapturesPruned, ChangeReview, CommitsReplayed, WorkspaceCommitResult,
};
use super::super::manager::Inner;
use super::super::replay::replay_lease_commits;
use super::super::seed_snapshot::{existed_at_seed, stamp_unchanged};
use super::super::seeding::{ctime_ms, map_with_concurrency};
use super::{deletions, write};
use crate::error::{Error, Result};
use crate::fsx;
use crate::re::{fixed, test};

/// The arguments of `commitLease`.
pub(in super::super) struct CommitRequest {
    pub source_root: String,
    pub workspace_path: String,
    pub lease_seed: Rc<SeedMap>,
    pub source_seed: Rc<SeedMap>,
    pub seed_head: Option<String>,
    pub quarantine_root: Option<String>,
    pub quarantine_only: bool,
}

/// One planned write.
#[derive(Clone)]
pub(super) struct Write {
    pub rel: String,
    pub full: String,
    pub target: String,
    pub target_existed: bool,
}

/// What happened, or is to happen, to one file of the lease.
#[derive(Clone, Default)]
pub(super) struct Outcome {
    pub written: Option<String>,
    pub conflict: Option<String>,
    pub system_owned: bool,
    pub framework_owned: bool,
    pub failed: Option<String>,
    pub failed_rel: Option<String>,
    pub write: Option<Write>,
}

impl Outcome {
    pub(super) fn written(rel: String) -> Self {
        Outcome {
            written: Some(rel),
            ..Outcome::default()
        }
    }

    pub(super) fn conflict(rel: String) -> Self {
        Outcome {
            conflict: Some(rel),
            ..Outcome::default()
        }
    }

    pub(super) fn failed(rel: &str, error: &Error) -> Self {
        Outcome::failed_as(format!("{rel} ({error})"), rel.to_owned())
    }

    pub(super) fn failed_as(message: String, rel: String) -> Self {
        Outcome {
            failed: Some(message),
            failed_rel: Some(rel),
            ..Outcome::default()
        }
    }
}

/// What the phases of one commit share.
pub(super) struct Commit {
    pub inner: Rc<Inner>,
    pub source_root: String,
    pub workspace_path: String,
    pub quarantine_root: Option<String>,
    pub quarantine_only: bool,
    pub lease_seed: Rc<SeedMap>,
    pub source_seed: Rc<SeedMap>,
    pub seed_head: Option<String>,
    pub outcomes: RefCell<Vec<Option<Outcome>>>,
    pub conflicts_quarantined_under: RefCell<Option<String>>,
    pub quarantined: Cell<f64>,
    failed: RefCell<Vec<String>>,
    failed_rels: RefCell<Vec<String>>,
    files: RefCell<Vec<String>>,
}

fixed!(META, r"\.meta$", "i");

pub(super) fn is_meta(rel: &str) -> Result<bool> {
    Ok(test(&META, rel)?)
}

/// The other half of an asset and `.meta` pair.
pub(super) fn pair_of(rel: &str) -> Result<String> {
    Ok(if is_meta(rel)? {
        slice16(rel, 0, Some(-5)).into_owned()
    } else {
        format!("{rel}.meta")
    })
}

/// Async `existsSync`.
pub(super) async fn path_exists(file: String) -> bool {
    fsx::io(fs::metadata(file)).await.is_ok()
}

async fn read_file(file: String) -> Result<Vec<u8>> {
    Ok(fsx::io(fsx::read(&file)).await?)
}

/// Byte-for-byte comparison of two files. Read errors propagate.
async fn same_content(left: String, right: String) -> Result<bool> {
    let both = try_all(vec![start(read_file(left)), start(read_file(right))]).await?;
    Ok(both.first() == both.get(1))
}

impl Commit {
    pub(super) fn note_quarantine_root(&self) {
        let mut under = self.conflicts_quarantined_under.borrow_mut();
        if under.is_none() {
            under.clone_from(&self.quarantine_root);
        }
    }

    pub(super) async fn quarantine(self: Rc<Self>, rel: String, full: String) -> Result<()> {
        let Some(root) = &self.quarantine_root else {
            return Ok(());
        };
        let copied: Result<()> = async {
            let target = path::join(&[root, &rel]);
            fsx::io(fsx::make_dirs_async(&path::dirname(&target))).await?;
            fsx::io(fsx::copy_file(&full, &target)).await?;
            Ok(())
        }
        .await;
        // A failed quarantine leaves `quarantined` short of `conflicts`, so the caller knows.
        if copied.is_ok() {
            self.note_quarantine_root();
            // Counted only after the copy succeeded.
            self.quarantined.set(self.quarantined.get() + 1.0);
        }
        Ok(())
    }

    /// Both `await pathExists(target)` and, when it is there, `await sameContent`.
    async fn already_there(&self, target: &str, full: &str) -> Result<bool> {
        if !start(path_exists(target.to_owned())).await {
            return Ok(false);
        }
        start(same_content(target.to_owned(), full.to_owned())).await
    }

    async fn refuse(self: &Rc<Self>, rel: &str, full: &str) -> Result<()> {
        start(self.clone().quarantine(rel.to_owned(), full.to_owned())).await
    }

    /// The `try` of one file's decision.
    async fn decide(self: &Rc<Self>, rel: &str, full: &str) -> Result<Outcome> {
        let target = path::join(&[&self.source_root, rel]);

        // Did the agent touch this file? Only its own work may travel back.
        let lease_seeded = self.lease_seed.get(rel);
        if let Some(seeded) = lease_seeded {
            let now = fsx::io(fs::metadata(full))
                .await
                .map_err(|e| fsx::error(&e, "stat", full))?;
            let untouched = if seeded.s.is_nan() {
                fsx::mtime_ms(&now) == seeded.m
            } else {
                stamp_unchanged(
                    Some(seeded),
                    fsx::mtime_ms(&now),
                    now.len() as f64,
                    Some(ctime_ms(&now, full)),
                )
            };
            if untouched {
                return Ok(Outcome::default());
            }
        }

        // The acceptance checks are the system's: judged against the project by both names.
        if is_system_owned_check_path(rel, Some(&self.source_root)) {
            if self.already_there(&target, full).await? {
                return Ok(Outcome::default());
            }
            self.refuse(rel, full).await?;
            return Ok(Outcome {
                system_owned: true,
                ..Outcome::conflict(rel.to_owned())
            });
        }

        // The framework packages are upstream's.
        let framework_owned = |rel: &str| Outcome {
            framework_owned: true,
            ..Outcome::conflict(rel.to_owned())
        };
        if is_framework_package_path(rel)? {
            if self.already_there(&target, full).await? {
                return Ok(Outcome::default());
            }
            self.refuse(rel, full).await?;
            return Ok(framework_owned(rel));
        }
        // Nor the manifest lines that point Unity at those packages.
        if is_unity_manifest_path(rel)? {
            let before = start_read_text(&target).await;
            let after = start_read_text(full).await;
            if strada_manifest_change_refusal(before.as_deref(), after.as_deref())?
                .is_some_and(|r| !r.is_empty())
            {
                self.refuse(rel, full).await?;
                return Ok(framework_owned(rel));
            }
        }

        // Quarantine-only mode (orphan salvage): nothing is written into the project.
        if self.quarantine_only {
            if self.already_there(&target, full).await? {
                return Ok(Outcome::default());
            }
            self.refuse(rel, full).await?;
            return Ok(Outcome::conflict(rel.to_owned()));
        }

        let source_seeded = self.source_seed.get(rel);
        let target_exists = start(path_exists(target.clone())).await;

        // The agent never saw the project's copy: its version is kept for review.
        if lease_seeded.is_none() && source_seeded.is_some() && target_exists {
            if start(same_content(target.clone(), full.to_owned())).await? {
                return Ok(Outcome::default());
            }
            self.refuse(rel, full).await?;
            return Ok(Outcome::conflict(rel.to_owned()));
        }

        // The user deleted it while the agent ran.
        if existed_at_seed(source_seeded) && !target_exists {
            self.refuse(rel, full).await?;
            return Ok(Outcome::conflict(rel.to_owned()));
        }

        // Did the user change it while the agent ran? Their copy wins.
        if target_exists {
            if start(same_content(target.clone(), full.to_owned())).await? {
                return Ok(Outcome::default());
            }
            if self.user_changed(source_seeded, rel, &target).await? {
                self.refuse(rel, full).await?;
                return Ok(Outcome::conflict(rel.to_owned()));
            }
        }

        Ok(Outcome {
            write: Some(Write {
                rel: rel.to_owned(),
                full: full.to_owned(),
                target,
                target_existed: target_exists,
            }),
            ..Outcome::default()
        })
    }

    async fn user_changed(
        &self,
        source_seeded: Option<&SeedStamp>,
        rel: &str,
        target: &str,
    ) -> Result<bool> {
        let now = fsx::io(fs::metadata(target))
            .await
            .map_err(|e| fsx::error(&e, "stat", target))?;
        let mtime_moved = source_seeded.is_none_or(|seeded| {
            seeded.absent
                || fsx::mtime_ms(&now) != seeded.m
                || (!seeded.s.is_nan() && now.len() as f64 != seeded.s)
        });
        // ctime is consulted only where the answer can be checked, against the seed commit.
        let ctime_moved = source_seeded.is_some_and(|seeded| {
            !seeded.absent && !seeded.c.is_nan() && ctime_ms(&now, target) != seeded.c
        });
        let at_seed = if mtime_moved || ctime_moved {
            start(seed_head_verdict(
                self.inner.command_runner.clone(),
                self.source_root.clone(),
                self.seed_head.clone(),
                rel.to_owned(),
                target.to_owned(),
            ))
            .await
        } else {
            SeedVerdict::Same
        };
        // And no stamp moved but the bytes did: a stamp taken inside the tick of the file's
        // last write carries their hash.
        let mut bytes_moved = false;
        if !mtime_moved
            && !ctime_moved
            && let Some(seen) = source_seeded.and_then(|seeded| seeded.h.as_ref())
        {
            bytes_moved = start(hash_file(target.to_owned())).await.as_ref() != Some(seen);
        }
        let differs = at_seed != SeedVerdict::Same;
        Ok(((mtime_moved || ctime_moved) && differs) || bytes_moved)
    }

    async fn process_file(self: Rc<Self>, full: String) -> Result<Outcome> {
        let rel = fsx::relative(&self.workspace_path, &full);
        match self.decide(&rel, &full).await {
            Ok(outcome) => Ok(outcome),
            // One locked or half-deleted file must not cost the rest of the commit; its only
            // copy is in the lease, so it is kept.
            Err(error) => {
                self.refuse(&rel, &full).await?;
                Ok(Outcome::failed(&rel, &error))
            }
        }
    }
}

/// `fsp.readFile(file, "utf8").catch(() => undefined)`.
async fn start_read_text(file: &str) -> Option<String> {
    let read = fsx::io(fsx::read(file)).await;
    yield_now().await;
    read.ok()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

fn walk(commit: Rc<Commit>, dir: String) -> std::pin::Pin<Box<dyn Future<Output = Result<()>>>> {
    Box::pin(async move {
        let listed = fsx::allowed("scandir", &dir, "").and_then(|()| read_dir_sorted(&dir));
        let entries = match fsx::io(listed).await {
            Ok(entries) => entries,
            Err(e) => {
                // A directory that cannot be listed must not abort the walk.
                let rel = fsx::relative(&commit.workspace_path, &dir);
                let rel = if rel.is_empty() { ".".to_owned() } else { rel };
                let why = fsx::error(&e, "scandir", &dir);
                commit
                    .failed
                    .borrow_mut()
                    .push(format!("{rel} (unreadable: {why})"));
                commit.failed_rels.borrow_mut().push(rel);
                return Ok(());
            }
        };
        for entry in entries {
            let full = path::join(&[&dir, &entry.name]);
            if !commit
                .inner
                .should_commit_entry(&commit.workspace_path, &full)?
            {
                continue;
            }
            if entry.kind == Kind::Directory {
                start(walk(commit.clone(), full)).await?;
                continue;
            }
            if entry.kind != Kind::File {
                continue;
            }
            commit.files.borrow_mut().push(full);
        }
        Ok(())
    })
}

/// A commit that did not run: nothing but why.
fn refused(why: String) -> WorkspaceCommitResult {
    WorkspaceCommitResult {
        written: Vec::new(),
        conflicts: Vec::new(),
        refused_system_owned: None,
        refused_framework_package: None,
        removed: Vec::new(),
        deleted: Vec::new(),
        failed: vec![why],
        conflicts_quarantined_under: None,
        quarantined: 0.0,
        captures_pruned: None,
        commits_replayed: None,
        change_review: None,
    }
}

fn not_run(message: &str, request: &CommitRequest) -> Result<()> {
    let meta: Meta = [
        ("sourceRoot", MetaValue::from(request.source_root.as_str())),
        (
            "workspacePath",
            MetaValue::from(request.workspace_path.as_str()),
        ),
    ]
    .into_iter()
    .collect();
    get_logger_safe().error(message, Some(meta))?;
    Ok(())
}

/// Walks the lease and copies changed and new files back into the source root.
pub(in super::super) async fn commit_lease(
    inner: Rc<Inner>,
    request: CommitRequest,
) -> Result<WorkspaceCommitResult> {
    // A workspace that is gone published nothing; it did not have nothing to publish.
    if !fsx::exists(&request.workspace_path) {
        not_run(
            "Lease commit did NOT run — the workspace it publishes from no longer exists",
            &request,
        )?;
        return Ok(refused(format!(
            "(the whole commit): the workspace this run worked in no longer exists — {}",
            request.workspace_path
        )));
    }
    // A tree that is gone is not a target.
    if !fsx::exists(&request.source_root) {
        not_run(
            "Lease commit did NOT run — the tree it publishes into no longer exists",
            &request,
        )?;
        return Ok(refused(format!(
            "(the whole commit): the tree this workspace publishes into no longer exists — {}",
            request.source_root
        )));
    }

    // Salvage without seed maps writes nothing into the project, so it may read a switched lease.
    let switched = if request.quarantine_only {
        None
    } else {
        let baseline = inner
            .lease_baselines
            .borrow()
            .get(&request.workspace_path)
            .cloned()
            .flatten();
        start(switched_lease_refusal(
            inner.command_runner.clone(),
            inner.project_root.clone(),
            request.workspace_path.clone(),
            baseline,
            inner.worktree_timeout_ms,
        ))
        .await?
    };
    if let Some(switched) = switched.filter(|why| !why.is_empty()) {
        return Ok(refused(switched));
    }

    // Bulk writes into any shared target are serialized: the lock is keyed on the write target.
    // `await import(..)`, then the call.
    yield_now().await;
    let options = LockOptions {
        timeout_ms: Some(inner.project_lock_timeout_ms),
        stale_ms: None,
    };
    let source_root = request.source_root.clone();
    let lock =
        start(async move { Rc::new(acquire_project_write_lock(&source_root, options).await) })
            .await;
    if !lock.acquired {
        // Publishing unlocked is how two trees interleave: the lease is kept instead.
        not_run(
            "Lease commit did NOT run — the project write lock could not be taken",
            &request,
        )?;
        return Ok(refused(
            "(the whole commit): the project write lock could not be taken — another writer holds it"
                .to_owned(),
        ));
    }
    let published = publish(inner, request).await;
    lock.release();
    published
}

/// What runs under the project write lock.
async fn publish(inner: Rc<Inner>, request: CommitRequest) -> Result<WorkspaceCommitResult> {
    let commit = Rc::new(Commit {
        inner: inner.clone(),
        source_root: request.source_root,
        workspace_path: request.workspace_path,
        quarantine_root: request.quarantine_root,
        quarantine_only: request.quarantine_only,
        lease_seed: request.lease_seed,
        source_seed: request.source_seed,
        seed_head: request.seed_head,
        outcomes: RefCell::default(),
        conflicts_quarantined_under: RefCell::default(),
        quarantined: Cell::new(0.0),
        failed: RefCell::default(),
        failed_rels: RefCell::default(),
        files: RefCell::default(),
    });
    let workspace_path = commit.workspace_path.clone();
    let source_root = commit.source_root.clone();

    // List the lease, then process the files it holds with a bounded number in flight.
    // Decisions first, writes second: an asset and its `.meta` are one unit.
    start(walk(commit.clone(), workspace_path.clone())).await?;
    let files = Rc::new(commit.files.take());
    let count = files.len();
    commit.outcomes.borrow_mut().resize_with(count, || None);
    let shared = commit.clone();
    let worker = move |index: usize| {
        let commit = shared.clone();
        let full = files.get(index).cloned().unwrap_or_default();
        start(async move {
            let outcome = start(commit.clone().process_file(full)).await?;
            if let Some(slot) = commit.outcomes.borrow_mut().get_mut(index) {
                *slot = Some(outcome);
            }
            Ok(())
        })
    };
    start(map_with_concurrency(count, Rc::new(worker))).await?;

    // An asset and its `.meta` travel together or not at all.
    let mut held = LinkedHashSet::new();
    for outcome in commit.outcomes.borrow().iter().flatten() {
        held.extend(outcome.conflict.iter().chain(&outcome.failed_rel).cloned());
    }
    for i in 0..count {
        let write = commit
            .outcomes
            .borrow()
            .get(i)
            .and_then(Option::as_ref)
            .and_then(|o| o.write.clone());
        let Some(write) = write else { continue };
        if held.contains(&pair_of(&write.rel)?) {
            start(commit.clone().quarantine(write.rel.clone(), write.full)).await?;
            if let Some(slot) = commit.outcomes.borrow_mut().get_mut(i) {
                *slot = Some(Outcome::conflict(write.rel));
            }
        }
    }

    let quarantine_name = commit.quarantine_root.as_deref().map(path::basename);
    let review_id = quarantine_name
        .unwrap_or_else(|| path::basename(&workspace_path))
        .to_owned();
    let records_review = !commit.quarantine_only
        && fsx::resolve(&[&source_root]) == fsx::resolve(&[&inner.project_root]);
    let mut review_changes =
        write::write_phase(commit.clone(), review_id.clone(), records_review).await?;

    let mut written = Vec::new();
    let mut conflicts = Vec::new();
    let mut refused_system_owned = Vec::new();
    let mut refused_framework_package = Vec::new();
    let mut failed = commit.failed.take();
    let mut failed_rels = commit.failed_rels.take();
    for outcome in commit.outcomes.borrow().iter().flatten() {
        written.extend(outcome.written.clone());
        if let Some(conflict) = &outcome.conflict {
            conflicts.push(conflict.clone());
            if outcome.system_owned {
                refused_system_owned.push(conflict.clone());
            }
            if outcome.framework_owned {
                refused_framework_package.push(conflict.clone());
            }
        }
        failed.extend(outcome.failed.clone());
        failed_rels.extend(outcome.failed_rel.clone());
    }

    // A file the agent removed is a decision it made about the project.
    let (removed, deleted) = deletions::decide_deletions(commit.clone()).await?;

    // What the system wrote is the only evidence a later deletion can rely on.
    if !commit.quarantine_only {
        append_lease_ledger(&source_root, &written);
    }
    let sample = |items: &[String]| {
        let meta: Meta = [
            ("count", MetaValue::from(items.len() as f64)),
            (
                "sample",
                MetaValue::from(items.iter().take(5).cloned().collect::<Vec<_>>()),
            ),
        ]
        .into_iter()
        .collect();
        meta
    };
    if !deleted.is_empty() {
        get_logger_safe().info(
            "Workspace deletions applied to the system's own files",
            Some(sample(&deleted)),
        )?;
    }
    if !removed.is_empty() {
        get_logger_safe().info("Workspace deletions left in place", Some(sample(&removed)))?;
    }
    if !failed.is_empty() {
        get_logger_safe().warn(
            "Workspace commit skipped files it could not process",
            Some(sample(&failed)),
        )?;
    }
    if !refused_system_owned.is_empty() {
        get_logger_safe().warn(
            "Workspace commit refused writes into the system-owned acceptance folder",
            Some(sample(&refused_system_owned)),
        )?;
    }
    if !refused_framework_package.is_empty() {
        get_logger_safe().warn(
            "Workspace commit refused writes into Strada framework packages",
            Some(sample(&refused_framework_package)),
        )?;
    }

    // The same step retires the oldest captures, so `Recordings/` stays a recent window.
    let mut captures_pruned = None;
    if !commit.quarantine_only
        && fsx::resolve(&[&source_root]) == fsx::resolve(&[&inner.project_root])
    {
        match prune_captures(&inner.project_root, &written) {
            Ok(pruned) => captures_pruned = pruned,
            Err(error) => {
                let meta: Meta = [("error", MetaValue::from(error.to_string()))]
                    .into_iter()
                    .collect();
                get_logger_safe().warn("Capture retention could not run", Some(meta))?;
            }
        }
    }

    let mut commits_replayed: Option<CommitsReplayed> = None;
    let mut replay_history: Option<ReviewedHistory> = None;
    if !commit.quarantine_only {
        // Structured rels, not the report strings.
        let held_rels: LinkedHashSet<String> =
            conflicts.iter().chain(&failed_rels).cloned().collect();
        let mut reason = sb_js::Regex::new(" — .*$", "")?;
        let mut deleted_rels = LinkedHashSet::new();
        for line in &deleted {
            deleted_rels.insert(reason.replace(line, "")?);
        }
        let replay = start(replay_lease_commits(
            inner.clone(),
            source_root.clone(),
            workspace_path.clone(),
            held_rels,
            deleted_rels,
        ))
        .await?;
        if let Some((report, history)) = replay {
            commits_replayed = Some(report);
            replay_history = history;
        }
    }

    // The keep/undo record; deletions join it here.
    let mut change_review = None;
    if records_review {
        if let Some(quarantine_root) = &commit.quarantine_root {
            for line in &deleted {
                let mut reason = sb_js::Regex::new(" — .*$", "")?;
                let rel = reason.replace(line, "")?;
                let change = deleted_change(quarantine_root, rel).await;
                review_changes.push(change);
            }
        }
        let record = record_change_review(RecordChangeReviewInput {
            project_root: inner.project_root.clone(),
            review_id,
            lease_id: path::basename(&workspace_path).into(),
            label: None,
            task_id: None,
            changes: review_changes,
            history: replay_history,
        });
        if let Some(record) = record {
            change_review = Some(ChangeReview {
                path: change_review_dir(&inner.project_root, &record.review_id)?,
                changes: record.changes.len() as f64,
                undoable: record
                    .changes
                    .iter()
                    .filter(|c| c.unrecoverable.is_none())
                    .count() as f64,
                id: record.review_id,
            });
        }
    }
    let some = |list: Vec<String>| (!list.is_empty()).then_some(list);
    Ok(WorkspaceCommitResult {
        written,
        conflicts,
        refused_system_owned: some(refused_system_owned),
        refused_framework_package: some(refused_framework_package),
        removed,
        deleted,
        failed,
        conflicts_quarantined_under: commit.conflicts_quarantined_under.borrow().clone(),
        quarantined: commit.quarantined.get(),
        captures_pruned,
        commits_replayed,
        change_review,
    })
}

/// The review's entry for one applied deletion; its copy is the one put in the quarantine.
async fn deleted_change(quarantine_root: &str, rel: String) -> ReviewedChange {
    let previous = path::join(&[quarantine_root, "deleted", &rel]);
    let hash = start(hash_file(previous.clone())).await;
    let bytes = fsx::io(fs::metadata(&previous))
        .await
        .ok()
        .map(|st| st.len() as f64);
    let mut change = ReviewedChange::new(rel, UndoAction::RestoreDeleted);
    match (hash, bytes) {
        (Some(hash), Some(bytes)) => {
            change.previous_path = Some(previous);
            change.previous_hash = Some(hash);
            change.previous_bytes = Some(bytes);
        }
        _ => {
            change.unrecoverable = Some(
                "the deleted file's preserved copy could not be read, so it cannot be put back"
                    .to_owned(),
            );
        }
    }
    change
}

/// Only entries a lease wrote are ever pruned; mark this commit's.
fn prune_captures(project_root: &str, written: &[String]) -> Result<Option<CapturesPruned>> {
    let mut marked = LinkedHashSet::new();
    for rel in written {
        let parts: Vec<&str> = rel.split(['\\', '/']).collect();
        if let [first, name, _, ..] = parts.as_slice()
            && *first == "Recordings"
            && !name.is_empty()
            && !marked.contains(*name)
        {
            marked.insert((*name).to_owned());
        }
    }
    for name in &marked {
        mark_capture_entry(project_root, name);
    }
    let pruned = prune_capture_entries(project_root, CAPTURE_ENTRIES_TO_KEEP)?;
    if pruned.removed <= 0.0 {
        return Ok(None);
    }
    let meta: Meta = [
        ("removed", MetaValue::from(pruned.removed)),
        ("kept", MetaValue::from(pruned.kept)),
        (
            "freedMb",
            MetaValue::from((pruned.bytes / (1024.0 * 1024.0) + 0.5).floor()),
        ),
    ]
    .into_iter()
    .collect();
    get_logger_safe().info("Capture retention pruned old recordings", Some(meta))?;
    Ok(Some(CapturesPruned {
        removed: pruned.removed,
        bytes: pruned.bytes,
        kept: pruned.kept,
        unmarked: pruned.unmarked,
    }))
}
