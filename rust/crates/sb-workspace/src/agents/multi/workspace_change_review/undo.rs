//! Put the project back the way it was before the run: all or nothing by default, rolled back
//! from copies taken on the way in.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::rc::Rc;

use hashlink::LinkedHashSet;
use sb_js::path;
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_rt::agents::multi::project_mutation_queue::with_project_mutation;
use sb_rt::common::project_write_lock::{LockOptions, acquire_project_write_lock};
use sb_rt::{date_now, start};

use super::confinement::resolves_inside_on_disk;
use super::model::{
    ChangeReviewRecord, ChangeReviewStatus, ReviewedChange, UndoAction, change_review_dir,
    hash_buffer_hex, hash_file,
};
use super::preview::{
    DEFAULT_GIT_TIMEOUT_MS, HistoryState, UndoEntryState, UndoOptions, UndoPreview, default_runner,
    preview_record, stat_or_undefined,
};
use super::store::{read_change_review, short_id, write_change_review};
use crate::agents::multi::git::{clip, params};
use crate::agents::multi::lease_code_index::{
    CHANGE_REVIEW_UNDO, INDEX_WAIT_MS, checkout_code_index, index_changed_files,
};
use crate::agents::multi::workspace_lease_manager::WorkspaceCommandRunner;
use crate::error::Result;
use crate::fsx;

/// Where an undo puts the version the run published, so the undo is itself recoverable.
const UNDONE_DIR: &str = "undone";
const STAGING_DIR: &str = "staging";
/// An undo waits this long for a publisher to finish: a person is waiting on the answer.
const UNDO_LOCK_TIMEOUT_MS: f64 = 30_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnBlocked {
    /// Change nothing at all, and say why.
    Refuse,
    /// Undo everything that is ready and leave the rest.
    Skip,
}

impl OnBlocked {
    pub fn as_str(self) -> &'static str {
        match self {
            OnBlocked::Refuse => "refuse",
            OnBlocked::Skip => "skip",
        }
    }

    pub(super) fn parse(text: &str) -> Option<Self> {
        [OnBlocked::Refuse, OnBlocked::Skip]
            .into_iter()
            .find(|o| o.as_str() == text)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoStatus {
    Undone,
    PartiallyUndone,
    Refused,
}

impl UndoStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            UndoStatus::Undone => "undone",
            UndoStatus::PartiallyUndone => "partially-undone",
            UndoStatus::Refused => "refused",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UndoResult {
    pub review_id: String,
    pub status: UndoStatus,
    pub restored: Vec<String>,
    pub deleted: Vec<String>,
    /// Left as they are, because someone edited them after the run.
    pub kept: Vec<String>,
    pub failed: Vec<String>,
    pub history_moved: bool,
    /// Why nothing (or not everything) was undone.
    pub reason: Option<String>,
    /// Anything of the run's change still in the project after this undo claimed to be
    /// complete.
    pub left_over: Vec<String>,
}

fn refused(review_id: &str, reason: String) -> UndoResult {
    UndoResult {
        review_id: review_id.to_owned(),
        status: UndoStatus::Refused,
        restored: Vec::new(),
        deleted: Vec::new(),
        kept: Vec::new(),
        failed: Vec::new(),
        history_moved: false,
        reason: Some(reason),
        left_over: Vec::new(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StepKind {
    Restored,
    Removed,
    Recreated,
    /// The path was already gone when the undo reached it.
    Absent,
}

#[derive(Clone)]
struct AppliedStep {
    change: ReviewedChange,
    kind: StepKind,
    /// Copy of the version the run published, kept so this step can be put back.
    published_copy: Option<String>,
}

/// The bytes this undo is about to replace, read once and checked against what the run
/// published; the outer error is a file that cannot be read or may not be replaced.
async fn capture_target(
    change: ReviewedChange,
    target: String,
) -> std::result::Result<Option<Rc<Vec<u8>>>, String> {
    let stat = start(stat_or_undefined(target.clone())).await;
    let mut bytes = None;
    if stat.is_some() {
        match fsx::io(fs::read(&target)).await {
            Ok(read) => bytes = Some(Rc::new(read)),
            Err(e) => {
                let why = if e.kind() == std::io::ErrorKind::IsADirectory {
                    "EISDIR: illegal operation on a directory, read".to_owned()
                } else {
                    fsx::error(&e, "open", &target).message
                };
                return Err(format!(
                    "this file could not be read before replacing it ({why})"
                ));
            }
        }
    }
    let Some(bytes) = bytes else {
        // For a file the run deleted this is the expected state; for one it wrote, somebody
        // removed it after the preview and putting it back would resurrect that deletion.
        return match change.action {
            UndoAction::RestoreDeleted | UndoAction::Delete => Ok(None),
            UndoAction::Restore => Err(
                "this file was removed after the undo was previewed, so it was not put back"
                    .to_owned(),
            ),
        };
    };
    if change.action == UndoAction::RestoreDeleted {
        return Err(
            "a different version of this file appeared after the undo was previewed".to_owned(),
        );
    }
    if let Some(published) = &change.published_hash {
        if hash_buffer_hex(&bytes) != *published {
            return Err("this file changed after the undo was previewed — the bytes on disk are not the ones the run wrote".to_owned());
        }
        return Ok(Some(bytes));
    }
    // The recorded stamp cannot stand in for the hash.
    Err("nothing recorded proves the bytes on disk are the ones the run wrote, so they were left alone".to_owned())
}

async fn make_dirs(dir: String) -> std::result::Result<(), String> {
    fsx::io(fsx::make_dirs(&dir)).await.map_err(|e| e.message)
}

async fn write_bytes(file: String, bytes: Rc<Vec<u8>>) -> std::result::Result<(), String> {
    fsx::io(fs::write(&file, bytes.as_slice()))
        .await
        .map_err(|e| fsx::error(&e, "open", &file).message)
}

/// `fsp.copyFile(from, to)`.
async fn copy_file(from: String, to: String) -> std::result::Result<(), String> {
    let copied = if fs::metadata(&from).is_ok_and(|m| m.is_dir()) {
        Err(std::io::Error::from_raw_os_error(libc::EISDIR))
    } else {
        fs::copy(&from, &to).map(drop)
    };
    fsx::io(copied)
        .await
        .map_err(|e| fsx::error2(&e, "copyfile", &from, &to).message)
}

/// `fsp.rm(target, { force: true })`.
async fn remove_file(target: String) -> std::result::Result<(), String> {
    let removed = match fs::symlink_metadata(&target) {
        Ok(found) if found.is_dir() => Err(format!(
            "Path is a directory: rm returned EISDIR (is a directory) {target}"
        )),
        _ => match fs::remove_file(&target) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(fsx::error(&e, "unlink", &target).message)
            }
            _ => Ok(()),
        },
    };
    fsx::io(removed).await
}

const NOT_PRESERVED: &str = "the version this run published could not be preserved, so the undo could not be made reversible";
const OUTSIDE: &str = "this path resolves outside the project";

/// The state one application of an undo works on.
struct Run {
    record: Rc<ChangeReviewRecord>,
    review_id: String,
    staging_root: String,
    undone_root: String,
    /// This operation's own copies of what it replaced: a rollback source is never shared.
    rollback_root: String,
    applied: RefCell<Vec<AppliedStep>>,
    restored: RefCell<Vec<String>>,
    deleted: RefCell<Vec<String>>,
    failed: RefCell<Vec<String>>,
}

impl Run {
    fn target(&self, change: &ReviewedChange) -> String {
        path::join(&[&self.record.project_root, &change.path])
    }

    fn fail(&self, change: &ReviewedChange, why: &str) {
        self.failed
            .borrow_mut()
            .push(format!("{} ({why})", change.path));
    }

    async fn inside(&self, target: &str) -> bool {
        start(resolves_inside_on_disk(
            self.record.project_root.clone(),
            target.to_owned(),
        ))
        .await
    }
}

/// Keep the run's own version before undoing it, written from the bytes `capture_target`
/// validated. Returns this operation's rollback copy.
async fn keep_published(run: Rc<Run>, rel: String, bytes: Rc<Vec<u8>>) -> Option<String> {
    let journal = path::join(&[&run.undone_root, &rel]);
    let rollback_copy = path::join(&[&run.rollback_root, &rel]);
    make_dirs(path::dirname(&rollback_copy)).await.ok()?;
    write_bytes(rollback_copy.clone(), bytes.clone())
        .await
        .ok()?;
    let journalled = match make_dirs(path::dirname(&journal)).await {
        Ok(()) => write_bytes(journal, bytes).await,
        Err(error) => Err(error),
    };
    if journalled.is_err() {
        let meta: Meta = [
            ("reviewId", MetaValue::from(run.review_id.as_str())),
            ("path", MetaValue::from(rel)),
        ]
        .into_iter()
        .collect();
        // Losing the journal is not a reason to refuse an undo whose rollback copy is safe.
        let _ = get_logger_safe().warn(
            "The run's version could not be journalled before the undo",
            Some(meta),
        );
    }
    Some(rollback_copy)
}

async fn put_back(
    run: Rc<Run>,
    change: ReviewedChange,
    target: String,
    staged: String,
) -> std::result::Result<(), String> {
    // Re-checked at write time: a directory can be swapped for a link after the preview.
    if !run.inside(&target).await {
        return Err(OUTSIDE.to_owned());
    }
    // What is on disk now decides, not what the preview saw.
    let capture = start(capture_target(change.clone(), target.clone())).await?;
    let existed = capture.is_some();
    let mut published_copy = None;
    if let Some(bytes) = capture {
        published_copy = start(keep_published(run.clone(), change.path.clone(), bytes)).await;
        if published_copy.is_none() {
            return Err(NOT_PRESERVED.to_owned());
        }
    }
    make_dirs(run.staging_root.clone()).await?;
    make_dirs(path::dirname(&target)).await?;
    // Stage, then rename: a copy straight onto the destination that fails half-way leaves
    // neither version whole.
    let Some(previous) = change.previous_path.clone() else {
        return Err("The \"src\" argument must be of type string or an instance of Buffer or URL. Received undefined".to_owned());
    };
    copy_file(previous, staged.clone()).await?;
    fsx::io(rename(&staged, &target))
        .await
        .map_err(|e| fsx::error2(&e, "rename", &staged, &target).message)?;
    let path = change.path.clone();
    run.applied.borrow_mut().push(AppliedStep {
        change,
        kind: if existed {
            StepKind::Restored
        } else {
            StepKind::Recreated
        },
        published_copy,
    });
    run.restored.borrow_mut().push(path);
    Ok(())
}

async fn restore_file(run: Rc<Run>, change: ReviewedChange) -> bool {
    let target = run.target(&change);
    let staged = path::join(&[&run.staging_root, &format!("{}.part", short_id())]);
    let done = put_back(run.clone(), change.clone(), target, staged.clone());
    match done.await {
        Ok(()) => true,
        Err(why) => {
            // Nothing staged, or it is removed.
            let _ = fsx::io(fs::remove_file(&staged)).await;
            run.fail(&change, &why);
            false
        }
    }
}

async fn remove_published(run: Rc<Run>, change: ReviewedChange) -> std::result::Result<(), String> {
    let target = run.target(&change);
    if !run.inside(&target).await {
        return Err(OUTSIDE.to_owned());
    }
    let capture = start(capture_target(change.clone(), target.clone())).await?;
    let path = change.path.clone();
    let step = match capture {
        // Already gone: the end state this step wanted, and nothing to put back.
        None => AppliedStep {
            change,
            kind: StepKind::Absent,
            published_copy: None,
        },
        Some(bytes) => {
            let copy = start(keep_published(run.clone(), path.clone(), bytes)).await;
            if copy.is_none() {
                return Err(NOT_PRESERVED.to_owned());
            }
            remove_file(target).await?;
            AppliedStep {
                change,
                kind: StepKind::Removed,
                published_copy: copy,
            }
        }
    };
    run.applied.borrow_mut().push(step);
    run.deleted.borrow_mut().push(path);
    Ok(())
}

async fn delete_file(run: Rc<Run>, change: ReviewedChange) -> bool {
    match remove_published(run.clone(), change.clone()).await {
        Ok(()) => true,
        Err(why) => {
            run.fail(&change, &why);
            false
        }
    }
}

/// Put every applied step back, so a failed undo leaves the tree as it found it.
async fn rollback(run: Rc<Run>) -> Vec<String> {
    let mut problems = Vec::new();
    let steps: Vec<AppliedStep> = run.applied.borrow().iter().rev().cloned().collect();
    for step in steps {
        let target = run.target(&step.change);
        let done = match (step.kind, step.published_copy) {
            // Nothing was there when the undo reached it, so nothing is owed back.
            (StepKind::Absent, _) => Ok(()),
            (StepKind::Recreated, _) => remove_file(target).await,
            (_, Some(copy)) => match make_dirs(path::dirname(&target)).await {
                Ok(()) => copy_file(copy, target).await,
                Err(why) => Err(why),
            },
            (_, None) => Err("no preserved copy to put back".to_owned()),
        };
        if let Err(why) = done {
            problems.push(format!("{} ({why})", step.change.path));
        }
    }
    run.applied.borrow_mut().clear();
    run.restored.borrow_mut().clear();
    run.deleted.borrow_mut().clear();
    problems
}

/// Another undo may still be staging there, or nothing was staged.
async fn prune_staging(staging_root: String) {
    if fsx::io(fsx::remove_tree(&staging_root)).await.is_ok() {
        let _ = fsx::io(fs::remove_dir(path::dirname(&staging_root))).await;
    }
}

/// Remove directories the undo just emptied, never one that still holds anything.
async fn prune_empty_parents(project_root: String, rel: String) {
    let mut dir = path::dirname(&path::join(&[&project_root, &rel]));
    let root = fsx::resolve(&[&project_root]);
    for _ in 0..64 {
        if dir == root || !dir.starts_with(&format!("{root}/")) {
            return;
        }
        // Fails when non-empty: exactly the guard wanted.
        if fsx::io(fs::remove_dir(&dir)).await.is_err() {
            return;
        }
        dir = path::dirname(&dir);
    }
}

/// The refusal of an undo that stopped part-way and was rolled back.
async fn give_up(
    run: Rc<Run>,
    kept: Vec<String>,
    reason: impl FnOnce(&[String]) -> String,
) -> UndoResult {
    let problems = start(rollback(run.clone())).await;
    start(prune_staging(run.staging_root.clone())).await;
    let mut failed = run.failed.borrow().clone();
    failed.extend(problems.iter().map(|p| format!("rollback: {p}")));
    UndoResult {
        kept,
        failed,
        reason: Some(reason(&problems)),
        left_over: problems,
        ..refused(&run.review_id, String::new())
    }
}

/// Put the project back the way it was before the run, serialized per project and against the
/// other bulk writers by the project write lock. The code index follows.
pub async fn apply_undo(
    project_root: String,
    review_id: String,
    opts: UndoOptions,
) -> Result<UndoResult> {
    let (root, id) = (project_root.clone(), review_id.clone());
    let result = start(async move {
        with_project_mutation(&root.clone(), move || async move {
            let lock = start({
                let root = root.clone();
                let options = LockOptions {
                    timeout_ms: Some(opts.lock_timeout_ms.unwrap_or(UNDO_LOCK_TIMEOUT_MS)),
                    stale_ms: None,
                };
                async move { Rc::new(acquire_project_write_lock(&root, options).await) }
            })
            .await;
            if !lock.acquired {
                // Never unlocked: interleaving is exactly what the lock exists to stop.
                return Ok(refused(
                    &id,
                    "nothing was undone: another writer holds the project write lock (a run is publishing into the project). \
                     Try again once it has finished."
                        .to_owned(),
                ));
            }
            let out = start(apply_undo_exclusive(root, id, opts)).await;
            lock.release();
            out
        })
        .await
    })
    .await?;
    let changed = result
        .restored
        .iter()
        .chain(&result.deleted)
        .cloned()
        .collect();
    start(index_changed_files(
        checkout_code_index(&project_root),
        project_root.clone(),
        changed,
        CHANGE_REVIEW_UNDO,
        INDEX_WAIT_MS,
    ))
    .await;
    Ok(result)
}

fn blocked_reason(
    preview: &UndoPreview,
    history_blocked: bool,
    review_id: &str,
) -> Option<UndoResult> {
    let blocked: Vec<_> = preview
        .entries
        .iter()
        .filter(|e| {
            matches!(
                e.state,
                UndoEntryState::ChangedSince | UndoEntryState::Unrecoverable
            )
        })
        .collect();
    if blocked.is_empty() && !history_blocked {
        return None;
    }
    let mut reasons: Vec<String> = blocked
        .iter()
        .take(20)
        .map(|e| {
            format!(
                "{}: {}",
                e.path,
                e.detail.as_deref().unwrap_or(e.state.as_str())
            )
        })
        .collect();
    if let Some(history) = preview.history.as_ref().filter(|_| history_blocked) {
        reasons.push(format!(
            "git history: {}",
            history.detail.as_deref().unwrap_or(history.state.as_str())
        ));
    }
    let paths = |state: UndoEntryState| {
        blocked
            .iter()
            .filter(|b| b.state == state)
            .map(|b| b.path.clone())
            .collect()
    };
    Some(UndoResult {
        kept: paths(UndoEntryState::ChangedSince),
        failed: paths(UndoEntryState::Unrecoverable),
        ..refused(
            review_id,
            format!(
                "nothing was undone: {} path(s){} are not in the state this run left them in. \
                 Pass onBlocked: \"skip\" to undo the rest and keep them. ({})",
                blocked.len(),
                if history_blocked {
                    " and the git history"
                } else {
                    ""
                },
                reasons.join("; ")
            ),
        )
    })
}

async fn apply_undo_exclusive(
    project_root: String,
    review_id: String,
    opts: UndoOptions,
) -> Result<UndoResult> {
    let Some(record) = read_change_review(&project_root, &review_id) else {
        return Ok(refused(
            &review_id,
            format!("no change review named {review_id} in this project"),
        ));
    };
    let runner: WorkspaceCommandRunner = opts.runner.clone().unwrap_or_else(default_runner);
    let timeout_ms = opts.timeout_ms.unwrap_or(DEFAULT_GIT_TIMEOUT_MS);
    let on_blocked = opts.on_blocked.unwrap_or(OnBlocked::Refuse);
    let preview = start(preview_record(record.clone(), opts)).await?;
    let by_path: HashMap<String, ReviewedChange> = record
        .changes
        .iter()
        .map(|c| (c.path.clone(), c.clone()))
        .collect();

    let history_state = preview.history.as_ref().map(|h| h.state);
    let history_blocked = matches!(
        history_state,
        Some(HistoryState::MovedOn | HistoryState::Unreadable)
    );
    // Nothing is touched before this decision.
    if on_blocked == OnBlocked::Refuse
        && let Some(result) = blocked_reason(&preview, history_blocked, &review_id)
    {
        return Ok(result);
    }

    let dir = change_review_dir(&record.project_root, &record.review_id)?;
    let record = Rc::new(record);
    let staging_root = path::join(&[&dir, STAGING_DIR, &short_id()]);
    let run = Rc::new(Run {
        record: record.clone(),
        review_id: review_id.clone(),
        undone_root: path::join(&[&dir, UNDONE_DIR]),
        rollback_root: path::join(&[&staging_root, "rollback"]),
        staging_root: staging_root.clone(),
        applied: RefCell::default(),
        restored: RefCell::default(),
        deleted: RefCell::default(),
        failed: RefCell::default(),
    });
    let kept: Vec<String> = preview
        .entries
        .iter()
        .filter(|e| e.state == UndoEntryState::ChangedSince)
        .map(|e| e.path.clone())
        .collect();
    for entry in &preview.entries {
        if entry.state == UndoEntryState::Unrecoverable {
            run.failed.borrow_mut().push(format!(
                "{} ({})",
                entry.path,
                entry.detail.as_deref().unwrap_or("cannot be put back")
            ));
        }
    }

    let mut aborted = None;
    for entry in &preview.entries {
        if entry.state != UndoEntryState::Ready {
            continue;
        }
        let Some(change) = by_path.get(&entry.path).cloned() else {
            continue;
        };
        let ok = if change.action == UndoAction::Delete {
            start(delete_file(run.clone(), change)).await
        } else {
            start(restore_file(run.clone(), change)).await
        };
        if ok {
            continue;
        }
        if on_blocked == OnBlocked::Refuse {
            aborted = Some(format!(
                "the undo stopped at {} and was rolled back",
                entry.path
            ));
            break;
        }
    }

    if let Some(aborted) = aborted {
        return Ok(give_up(run, kept, |problems| {
            if problems.is_empty() {
                format!("{aborted}; the project is as it was before the undo")
            } else {
                format!("{aborted}, but the rollback did not finish — see failed")
            }
        })
        .await);
    }

    // The history moves last and only on git's own compare-and-swap.
    let mut history_moved = false;
    if let Some(history) = &record.history
        && history_state == Some(HistoryState::Ready)
    {
        let message = format!("strada change-review undo: {}", record.review_id);
        let moved = runner(params(
            &[
                "-C",
                &record.project_root,
                "update-ref",
                "-m",
                &message,
                "HEAD",
                &history.base,
                &history.head,
            ],
            &record.project_root,
            timeout_ms,
        ))
        .await?;
        if moved.exit_code != 0 {
            let why = format!(
                "the project's HEAD could not be moved back to {} ({}); the files were put back as they were",
                sb_js::slice16(&history.base, 0, Some(12)),
                clip(&moved.stderr, 200)
            );
            return Ok(give_up(run, kept, |_| why).await);
        }
        history_moved = true;
        // Point the index at the restored HEAD for exactly these paths.
        let mut paths = LinkedHashSet::new();
        for p in run
            .restored
            .borrow()
            .iter()
            .chain(run.deleted.borrow().iter())
        {
            if !paths.contains(p) {
                paths.insert(p.clone());
            }
        }
        let paths: Vec<String> = paths.into_iter().collect();
        for chunk in paths.chunks(200) {
            let mut args = vec![
                "-C",
                record.project_root.as_str(),
                "reset",
                "-q",
                "HEAD",
                "--",
            ];
            args.extend(chunk.iter().map(String::as_str));
            runner(params(&args, &record.project_root, timeout_ms)).await?;
        }
    }

    // Directories the run created and this undo emptied are part of "nothing left over".
    let restored = run.restored.borrow().clone();
    let deleted = run.deleted.borrow().clone();
    let failed = run.failed.borrow().clone();
    for rel in &deleted {
        start(prune_empty_parents(
            record.project_root.clone(),
            rel.clone(),
        ))
        .await;
    }
    start(prune_staging(staging_root)).await;

    // Verify: every path this undo claims to have reverted is inspected again.
    let mut left_over = Vec::new();
    for rel in &restored {
        let Some(recorded) = by_path
            .get(rel)
            .and_then(|c| c.previous_hash.clone())
            .filter(|h| !h.is_empty())
        else {
            continue;
        };
        let hash = start(hash_file(path::join(&[&record.project_root, rel]))).await;
        if hash != Some(recorded) {
            left_over.push(format!("{rel} (not the pre-run bytes after the undo)"));
        }
    }
    for rel in &deleted {
        if fsx::exists(&path::join(&[&record.project_root, rel])) {
            left_over.push(format!("{rel} (still in the project after the undo)"));
        }
    }

    let history_left = preview.history.is_some() && !history_moved;
    let partial = !kept.is_empty()
        || !failed.is_empty()
        || !left_over.is_empty()
        || (history_left && history_state != Some(HistoryState::AlreadyUndone));
    let status = if partial {
        UndoStatus::PartiallyUndone
    } else {
        UndoStatus::Undone
    };
    write_change_review(&ChangeReviewRecord {
        status: if partial {
            ChangeReviewStatus::PartiallyUndone
        } else {
            ChangeReviewStatus::Undone
        },
        resolved_at: Some(date_now()),
        ..(*record).clone()
    })?;
    if !left_over.is_empty() {
        let meta: Meta = [
            ("reviewId", MetaValue::from(review_id.as_str())),
            (
                "leftOver",
                MetaValue::from(left_over.iter().take(10).cloned().collect::<Vec<_>>()),
            ),
        ]
        .into_iter()
        .collect();
        get_logger_safe().error("Change-review undo left something behind", Some(meta))?;
    }
    let meta: Meta = [
        ("reviewId", MetaValue::from(review_id.as_str())),
        ("restored", MetaValue::from(restored.len() as f64)),
        ("deleted", MetaValue::from(deleted.len() as f64)),
        ("kept", MetaValue::from(kept.len() as f64)),
        ("failed", MetaValue::from(failed.len() as f64)),
        ("historyMoved", MetaValue::from(history_moved)),
    ]
    .into_iter()
    .collect();
    get_logger_safe().info("Change-review undo applied", Some(meta))?;
    let reason = partial.then(|| {
        let mut reason = format!(
            "undone except: {} path(s) someone changed after the run",
            kept.len()
        );
        if !failed.is_empty() {
            reason += &format!(", {} that could not be put back", failed.len());
        }
        if history_left {
            let state = history_state.map_or("", HistoryState::as_str);
            reason += &format!(", and the git history ({state})");
        }
        reason
    });
    Ok(UndoResult {
        review_id,
        status,
        restored,
        deleted,
        kept,
        failed,
        history_moved,
        reason,
        left_over,
    })
}

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static RENAME_REFUSED: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// The tests' stand-in for a rename that fails: a target ending in this is refused.
#[cfg(any(test, feature = "test-hooks"))]
pub fn refuse_renames_to(suffix: Option<&str>) {
    RENAME_REFUSED.set(suffix.map(str::to_owned));
}

fn rename(from: &str, to: &str) -> std::io::Result<()> {
    #[cfg(any(test, feature = "test-hooks"))]
    if RENAME_REFUSED.with_borrow(|r| r.as_ref().is_some_and(|r| to.ends_with(r.as_str()))) {
        return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    }
    fs::rename(from, to)
}
