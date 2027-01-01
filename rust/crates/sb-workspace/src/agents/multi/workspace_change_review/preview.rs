//! What an undo would do. Reads only: the user sees it before anything moves.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::{JsString, path};
use sb_proc::utils::process_runner::{RunOptions, run_process};
use sb_rt::common::path_containment::{NATIVE, is_strictly_inside};
use sb_rt::{all, start};

use super::confinement::resolves_inside_on_disk;
use super::model::{
    ChangeReviewRecord, ChangeReviewStatus, ReviewedChange, UndoAction, hash_file,
    previous_copy_roots,
};
use super::store::read_change_review;
use super::undo::OnBlocked;
use crate::agents::multi::git::params;
use crate::agents::multi::workspace_lease_manager::{
    WorkspaceCommandFuture, WorkspaceCommandResult, WorkspaceCommandRunner,
};
use crate::error::Result;
use crate::fsx;
use sb_log::node_fs;

pub(super) const DEFAULT_GIT_TIMEOUT_MS: f64 = 30_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoEntryState {
    /// Ready to be undone.
    Ready,
    /// Someone changed this path after the run published it.
    ChangedSince,
    /// The path is already back to its pre-run state.
    AlreadyUndone,
    /// The pre-run bytes are not available.
    Unrecoverable,
}

impl UndoEntryState {
    pub fn as_str(self) -> &'static str {
        match self {
            UndoEntryState::Ready => "ready",
            UndoEntryState::ChangedSince => "changed-since",
            UndoEntryState::AlreadyUndone => "already-undone",
            UndoEntryState::Unrecoverable => "unrecoverable",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct UndoEntryPreview {
    pub path: String,
    pub action: UndoAction,
    pub state: UndoEntryState,
    pub detail: Option<String>,
    /// Bytes the undo would write (a restore) or remove (a delete).
    pub bytes: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryState {
    Ready,
    AlreadyUndone,
    MovedOn,
    Unreadable,
}

impl HistoryState {
    pub fn as_str(self) -> &'static str {
        match self {
            HistoryState::Ready => "ready",
            HistoryState::AlreadyUndone => "already-undone",
            HistoryState::MovedOn => "moved-on",
            HistoryState::Unreadable => "unreadable",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct UndoHistoryPreview {
    pub base: String,
    pub head: String,
    pub commits: usize,
    pub state: HistoryState,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UndoPreview {
    pub review_id: String,
    pub status: ChangeReviewStatus,
    pub label: Option<JsString>,
    pub created_at: f64,
    pub entries: Vec<UndoEntryPreview>,
    pub ready: usize,
    pub changed_since: usize,
    pub unrecoverable: usize,
    pub already_undone: usize,
    pub history: Option<UndoHistoryPreview>,
    /// True when an undo with the default options would put the project back exactly.
    pub complete: bool,
}

#[derive(Clone, Default)]
pub struct UndoOptions {
    pub runner: Option<WorkspaceCommandRunner>,
    pub timeout_ms: Option<f64>,
    /// What to do about paths that are not ready; refuse by default.
    pub on_blocked: Option<OnBlocked>,
    /// How long an undo waits for the project write lock before refusing.
    pub lock_timeout_ms: Option<f64>,
}

/// `runProcess` as a lease's command runner.
pub fn default_runner() -> WorkspaceCommandRunner {
    Rc::new(|options| -> WorkspaceCommandFuture {
        let running = run_process(RunOptions {
            command: options.command,
            args: options.args,
            cwd: options.cwd,
            timeout_ms: options.timeout_ms,
            env: options.env,
            max_output: options.max_output,
            signal: None,
        });
        Box::pin(async move {
            match running.await {
                Ok(run) => Ok(WorkspaceCommandResult {
                    stdout: run.stdout,
                    stderr: run.stderr,
                    exit_code: run.exit_code,
                    timed_out: run.timed_out,
                    duration_ms: run.duration_ms,
                }),
                Err(error) => Err(AppError {
                    name: error.name().to_owned(),
                    code: error.code().map(str::to_owned),
                    ..AppError::new(error.to_string())
                }),
            }
        })
    })
}

/// The size of the file at `file`, where there is one.
pub(super) async fn stat_or_undefined(file: String) -> Option<f64> {
    let stat = fsx::io(std::fs::metadata(node_fs::named(&file)))
        .await
        .ok()?;
    Some(stat.len() as f64)
}

async fn real_path(file: String) -> Option<String> {
    fsx::io(fsx::real_path(&file)).await
}

/// Is the pre-run copy still there, and still the bytes the record describes?
async fn previous_usable(
    record: Rc<ChangeReviewRecord>,
    change: ReviewedChange,
) -> Result<std::result::Result<f64, String>> {
    let Some(previous) = change.previous_path else {
        return Ok(Err(
            "the project's previous version was not preserved when the run published".to_owned(),
        ));
    };
    // The copy is read through any symlink: its real location must be the project's storage.
    let Some(real_previous) = fsx::io(fsx::real_path(&previous)).await else {
        return Ok(Err(format!("the preserved copy is gone ({previous})")));
    };
    let real_roots = all(
        previous_copy_roots(&record.project_root, &record.review_id)?
            .into_iter()
            .map(|dir| start(real_path(dir)))
            .collect(),
    )
    .await;
    if !real_roots
        .iter()
        .flatten()
        .any(|dir| is_strictly_inside(dir, &real_previous, &NATIVE))
    {
        return Ok(Err(
            "the preserved copy resolves outside this project's change storage".to_owned(),
        ));
    }
    let Some(size) = start(stat_or_undefined(previous.clone())).await else {
        return Ok(Err(format!("the preserved copy is gone ({previous})")));
    };
    if let Some(recorded) = change.previous_hash {
        let hash = start(hash_file(previous.clone())).await;
        if hash.as_ref() != Some(&recorded) {
            return Ok(Err(format!(
                "the preserved copy no longer matches what was recorded ({previous})"
            )));
        }
    }
    Ok(Ok(size))
}

/// Whether the bytes at `target` are those of `recorded`; nothing to compare is not.
async fn holds(target: String, present: bool, recorded: Option<String>) -> bool {
    match recorded {
        Some(recorded) if present => start(hash_file(target)).await == Some(recorded),
        _ => false,
    }
}

async fn entry_preview(
    record: Rc<ChangeReviewRecord>,
    change: ReviewedChange,
) -> Result<UndoEntryPreview> {
    let target = path::join(&[&record.project_root, &change.path]);
    let entry =
        |state: UndoEntryState, detail: Option<&str>, bytes: Option<f64>| UndoEntryPreview {
            path: change.path.clone(),
            action: change.action,
            state,
            detail: detail.map(str::to_owned),
            bytes,
        };
    use UndoEntryState::{AlreadyUndone, ChangedSince, Ready, Unrecoverable};
    if let Some(why) = &change.unrecoverable {
        return Ok(entry(Unrecoverable, Some(why), None));
    }
    if !start(resolves_inside_on_disk(
        record.project_root.clone(),
        target.clone(),
    ))
    .await
    {
        return Ok(entry(
            Unrecoverable,
            Some("this path resolves outside the project, so it is never undone"),
            None,
        ));
    }
    let now = start(stat_or_undefined(target.clone())).await;

    // Is what is on disk still the run's own work? The bytes decide, never the stamp.
    let still_ours = || {
        start(holds(
            target.clone(),
            now.is_some(),
            change.published_hash.clone(),
        ))
    };
    let back_to_previous = || {
        start(holds(
            target.clone(),
            now.is_some(),
            change.previous_hash.clone(),
        ))
    };

    if change.action == UndoAction::Delete {
        let Some(size) = now else {
            return Ok(entry(
                AlreadyUndone,
                Some("the file is no longer in the project"),
                None,
            ));
        };
        if still_ours().await {
            return Ok(entry(Ready, None, Some(size)));
        }
        return Ok(entry(
            ChangedSince,
            Some("someone changed this file after the run created it"),
            None,
        ));
    }

    // restore and restore-deleted both need the preserved bytes.
    let usable = start(previous_usable(record.clone(), change.clone())).await?;
    let from_previous = |usable: &std::result::Result<f64, String>| match usable {
        Ok(bytes) => entry(Ready, None, Some(*bytes)),
        Err(why) => entry(Unrecoverable, Some(why), None),
    };

    if change.action == UndoAction::RestoreDeleted {
        if now.is_none() {
            return Ok(from_previous(&usable));
        }
        if back_to_previous().await {
            return Ok(entry(
                AlreadyUndone,
                Some("the file is back in the project with its previous bytes"),
                None,
            ));
        }
        return Ok(entry(
            ChangedSince,
            Some("a different version of this file is in the project now"),
            None,
        ));
    }

    // restore
    if now.is_none() {
        // Putting it back would resurrect a file somebody deleted on purpose.
        return Ok(entry(
            ChangedSince,
            Some("the file was removed after the run published it"),
            None,
        ));
    }
    if still_ours().await {
        return Ok(from_previous(&usable));
    }
    if back_to_previous().await {
        return Ok(entry(
            AlreadyUndone,
            Some("the file already holds its pre-run bytes"),
            None,
        ));
    }
    Ok(entry(
        ChangedSince,
        Some("someone changed this file after the run published it"),
        None,
    ))
}

async fn history_preview(
    record: Rc<ChangeReviewRecord>,
    runner: WorkspaceCommandRunner,
    timeout_ms: f64,
) -> Result<Option<UndoHistoryPreview>> {
    let Some(history) = &record.history else {
        return Ok(None);
    };
    let head = runner(params(
        &["-C", &record.project_root, "rev-parse", "--verify", "HEAD"],
        &record.project_root,
        timeout_ms,
    ))
    .await?;
    let common = |state: HistoryState, detail: Option<String>| {
        Ok(Some(UndoHistoryPreview {
            base: history.base.clone(),
            head: history.head.clone(),
            commits: history.commits.len(),
            state,
            detail,
        }))
    };
    if head.exit_code != 0 {
        return common(
            HistoryState::Unreadable,
            Some("the project's HEAD could not be read".to_owned()),
        );
    }
    let at = sb_js::trim(&head.stdout);
    if at == history.head {
        return common(HistoryState::Ready, None);
    }
    if at == history.base {
        return common(
            HistoryState::AlreadyUndone,
            Some("HEAD is already back at the base commit".to_owned()),
        );
    }
    common(
        HistoryState::MovedOn,
        Some(format!(
            "HEAD is at {}, not the commit this run left ({}) — something committed after the run",
            sb_js::slice16(at, 0, Some(12)),
            sb_js::slice16(&history.head, 0, Some(12))
        )),
    )
}

/// What an undo of `review_id` would do; nothing where there is no such review.
pub async fn preview_undo(
    project_root: String,
    review_id: String,
    opts: UndoOptions,
) -> Result<Option<UndoPreview>> {
    let Some(record) = read_change_review(&project_root, &review_id) else {
        return Ok(None);
    };
    // `return previewRecord(record, opts)`.
    start(preview_record(record, opts)).await.map(Some)
}

pub async fn preview_record(record: ChangeReviewRecord, opts: UndoOptions) -> Result<UndoPreview> {
    let runner = opts.runner.unwrap_or_else(default_runner);
    let timeout_ms = opts.timeout_ms.unwrap_or(DEFAULT_GIT_TIMEOUT_MS);
    let record = Rc::new(record);
    let mut entries = Vec::new();
    for change in &record.changes {
        entries.push(start(entry_preview(record.clone(), change.clone())).await?);
    }
    let history = start(history_preview(record.clone(), runner, timeout_ms)).await?;
    let count = |state: UndoEntryState| entries.iter().filter(|e| e.state == state).count();
    let ready = count(UndoEntryState::Ready);
    let changed_since = count(UndoEntryState::ChangedSince);
    let unrecoverable = count(UndoEntryState::Unrecoverable);
    let already_undone = count(UndoEntryState::AlreadyUndone);
    let complete = changed_since == 0
        && unrecoverable == 0
        && history
            .as_ref()
            .is_none_or(|h| matches!(h.state, HistoryState::Ready | HistoryState::AlreadyUndone));
    Ok(UndoPreview {
        review_id: record.review_id.clone(),
        status: record.status,
        label: record.label.clone(),
        created_at: record.created_at,
        entries,
        ready,
        changed_since,
        unrecoverable,
        already_undone,
        history,
        complete,
    })
}
