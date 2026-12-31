//! The write phase of a commit, the journal an undo reads, and the removal of a lease's
//! worktree with its commits preserved.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_js::{path, slice16};
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_rt::{date_now, start};

use super::super::super::git::params;
use super::super::super::lease_commit_ledger::{
    LeaseCommitLedger, clear_commit_ledger, write_commit_ledger,
};
use super::super::super::lease_commit_list::preserve_lease_commits;
use super::super::super::workspace_change_review::{
    FileStamp, ReviewedChange, UndoAction, hash_file, previous_copy_path,
};
use super::super::manager::{Inner, random_uuid};
use super::super::path_filter::is_already_gone;
use super::super::seeding::{ctime_ms, map_with_concurrency};
use super::decide::{Commit, Outcome, Write, pair_of};
use crate::error::{Error, Result};
use crate::fsx;

pub(in super::super) async fn preserve_commits(
    inner: Rc<Inner>,
    workspace_path: String,
) -> Result<bool> {
    let baseline = inner
        .lease_baselines
        .borrow()
        .get(&workspace_path)
        .and_then(|baseline| baseline.as_ref())
        .map(|baseline| baseline.commit.clone());
    let replayed: HashSet<String> = inner
        .replayed_lease_commits
        .borrow()
        .get(&workspace_path)
        .cloned()
        .unwrap_or_default();
    let kept = start(preserve_lease_commits(
        inner.command_runner.clone(),
        inner.project_root.clone(),
        workspace_path.clone(),
        inner.worktree_timeout_ms,
        baseline,
        replayed,
    ))
    .await;
    inner
        .replayed_lease_commits
        .borrow_mut()
        .remove(&workspace_path);
    inner.lease_baselines.borrow_mut().remove(&workspace_path);
    Ok(kept)
}

pub(in super::super) async fn remove_git_worktree(
    inner: Rc<Inner>,
    workspace_path: String,
) -> Result<()> {
    start(preserve_commits(inner.clone(), workspace_path.clone())).await?;
    start(discard_worktree(inner, workspace_path)).await
}

pub(in super::super) async fn discard_worktree(
    inner: Rc<Inner>,
    workspace_path: String,
) -> Result<()> {
    (inner.command_runner)(params(
        &[
            "-C",
            &inner.project_root,
            "worktree",
            "remove",
            "--force",
            &workspace_path,
        ],
        &inner.project_root,
        inner.worktree_timeout_ms,
    ))
    .await?;
    inner.remove_directory(&workspace_path)
}

/// Exactly what this commit put on disk for one write.
#[derive(Clone, Default)]
struct Published {
    hash: Option<String>,
    stamp: Option<FileStamp>,
}

struct Phase {
    commit: Rc<Commit>,
    write_index_by_rel: LinkedHashMap<String, usize>,
    landed: RefCell<LinkedHashMap<usize, Write>>,
    previous_of: RefCell<LinkedHashMap<usize, String>>,
    published_of: RefCell<LinkedHashMap<usize, Published>>,
    staging_root: String,
    /// Set when a rollback copy is the last one and could not be put anywhere safe.
    staging_holds_the_only_copy: Cell<bool>,
}

/// An `fs/promises` call of this phase, its failure worded as Node words it.
async fn done<T>(result: std::result::Result<T, sb_rt::common::rename::FsError>) -> Result<T> {
    Ok(fsx::io(result).await?)
}

async fn rename(from: &str, to: &str) -> Result<()> {
    let renamed = fsx::allowed("rename", from, to).and_then(|()| sb_log::node_fs::rename(from, to));
    done(renamed.map_err(|e| fsx::error2(&e, "rename", from, to))).await
}

async fn unlink(file: &str) -> io::Result<()> {
    fsx::io(fs::remove_file(file)).await
}

impl Phase {
    fn write_of(&self, index: usize) -> Option<Write> {
        self.commit
            .outcomes
            .borrow()
            .get(index)?
            .as_ref()?
            .write
            .clone()
    }

    fn set_outcome(&self, index: usize, outcome: Outcome) {
        if let Some(slot) = self.commit.outcomes.borrow_mut().get_mut(index) {
            *slot = Some(outcome);
        }
    }

    /// Is this write a `.meta` whose asset is also being written?
    fn dependent_meta(&self, write: &Write) -> Result<bool> {
        Ok(super::decide::is_meta(&write.rel)?
            && self.write_index_by_rel.contains_key(&pair_of(&write.rel)?))
    }

    /// Keep the project's previous version where a person can find it.
    async fn preserve_rollback(self: Rc<Self>, rel: String, keep: String) -> Option<String> {
        let quarantine_root = self.commit.quarantine_root.clone()?;
        let to = path::join(&[&quarantine_root, "previous", &rel]);
        let copied: Result<()> = async {
            done(fsx::make_dirs_async(&path::dirname(&to))).await?;
            done(fsx::copy_file(&keep, &to)).await
        }
        .await;
        copied.ok()?;
        self.commit.note_quarantine_root();
        Some(to)
    }

    async fn stage_and_rename(
        &self,
        index: usize,
        write: &Write,
        token: &str,
        staged: &str,
    ) -> Result<()> {
        let Write {
            rel,
            full,
            target,
            target_existed,
        } = write;
        done(fsx::make_dirs_async(&path::dirname(target))).await?;
        done(fsx::make_dirs_async(&self.staging_root)).await?;
        // Stage, then rename: a copy straight onto the destination that fails half-way leaves
        // neither version whole.
        done(fsx::copy_file(full, staged)).await?;
        if *target_existed {
            let keep = path::join(&[&self.staging_root, &format!("{token}.prev")]);
            let backed_up = done(fsx::copy_file(target, &keep)).await.is_ok();
            if backed_up {
                self.previous_of.borrow_mut().insert(index, keep);
            }
            // A pair may have to be put back.
            if !backed_up && self.write_index_by_rel.contains_key(&pair_of(rel)?) {
                return Err(Error::Message(
                    "the project's copy could not be backed up, and this file is half of a pair"
                        .to_owned(),
                ));
            }
        }
        // Hashed from the staged copy, before the rename: it is private to this commit.
        let published_hash = start(hash_file(staged.to_owned())).await;
        rename(staged, target).await?;
        match fsx::io(fs::metadata(target)).await {
            Ok(st) => {
                let stamp = FileStamp {
                    m: fsx::mtime_ms(&st),
                    s: st.len() as f64,
                    c: ctime_ms(&st, target),
                };
                self.published_of.borrow_mut().insert(
                    index,
                    Published {
                        hash: published_hash,
                        stamp: Some(stamp),
                    },
                );
            }
            // The stat is an optimisation for the review; the hash alone still answers.
            Err(_) => {
                if let Some(hash) = published_hash {
                    self.published_of.borrow_mut().insert(
                        index,
                        Published {
                            hash: Some(hash),
                            stamp: None,
                        },
                    );
                }
            }
        }
        Ok(())
    }

    async fn write_one(self: Rc<Self>, index: usize) -> Result<bool> {
        let Some(write) = self.write_of(index) else {
            return Ok(false);
        };
        let token = slice16(&random_uuid()?, 0, Some(8)).into_owned();
        let staged = path::join(&[&self.staging_root, &format!("{token}.part")]);
        let written = self.stage_and_rename(index, &write, &token, &staged).await;
        match written {
            Ok(()) => {
                self.landed.borrow_mut().insert(index, write.clone());
                self.set_outcome(index, Outcome::written(write.rel));
                Ok(true)
            }
            Err(error) => {
                // Nothing staged is not a failure.
                let _ = unlink(&staged).await;
                start(
                    self.commit
                        .clone()
                        .quarantine(write.rel.clone(), write.full),
                )
                .await?;
                self.set_outcome(index, Outcome::failed(&write.rel, &error));
                Ok(false)
            }
        }
    }

    /// A `.meta` after its asset.
    async fn write_dependent(self: Rc<Self>, index: usize, write: Write) -> Result<()> {
        let Some(partner_index) = self.write_index_by_rel.get(&pair_of(&write.rel)?).copied()
        else {
            return Ok(());
        };
        let partner_failed = self
            .commit
            .outcomes
            .borrow()
            .get(partner_index)
            .and_then(Option::as_ref)
            .is_some_and(|partner| partner.failed_rel.is_some());
        if partner_failed {
            start(
                self.commit
                    .clone()
                    .quarantine(write.rel.clone(), write.full),
            )
            .await?;
            self.set_outcome(index, Outcome::conflict(write.rel));
            return Ok(());
        }
        if start(self.clone().write_one(index)).await? {
            return Ok(());
        }
        // The asset landed but its .meta could not follow.
        let Some(asset) = self.landed.borrow().get(&partner_index).cloned() else {
            return Ok(());
        };
        if !asset.target_existed {
            let withdrawn = match unlink(&asset.target).await {
                Ok(()) => true,
                // Only "it is already gone" counts as withdrawn.
                Err(e) => {
                    let code = fsx::error(&e, "unlink", &asset.target).code;
                    is_already_gone(Some(&code))
                }
            };
            start(
                self.commit
                    .clone()
                    .quarantine(asset.rel.clone(), asset.full),
            )
            .await?;
            let why = if withdrawn {
                format!("{} (withdrawn: its .meta could not be written)", asset.rel)
            } else {
                format!(
                    "{} (written and NOT withdrawn: its .meta could not be written and the file could not be removed — the pair is inconsistent in the project)",
                    asset.rel
                )
            };
            self.set_outcome(partner_index, Outcome::failed_as(why, asset.rel));
            return Ok(());
        }
        // The asset overwrote a project file; the previous version is still staged.
        let keep = self.previous_of.borrow().get(&partner_index).cloned();
        let mut restored = false;
        let mut preserved_at = None;
        if let Some(keep) = keep {
            // Stage, then rename, as the write itself does.
            let back = format!("{keep}.restore");
            let put_back: Result<()> = async {
                done(fsx::copy_file(&keep, &back)).await?;
                rename(&back, &asset.target).await
            }
            .await;
            restored = put_back.is_ok();
            // A restore that did not work must not take the only copy down with the staging
            // directory.
            if !restored {
                preserved_at = start(self.clone().preserve_rollback(asset.rel.clone(), keep)).await;
                if preserved_at.is_none() {
                    self.staging_holds_the_only_copy.set(true);
                }
            }
        }
        start(
            self.commit
                .clone()
                .quarantine(asset.rel.clone(), asset.full),
        )
        .await?;
        let why = if restored {
            format!(
                "{} (rolled back: its .meta could not be written, the project keeps its previous version)",
                asset.rel
            )
        } else {
            let kept = match preserved_at {
                Some(at) => format!("; the project's previous version is kept at {at}"),
                None => format!(
                    "; the project's previous version is the staged copy under {}",
                    self.staging_root
                ),
            };
            format!(
                "{} (written, but its .meta could not be written — the pair is inconsistent in the project{kept})",
                asset.rel
            )
        };
        self.set_outcome(partner_index, Outcome::failed_as(why, asset.rel));
        Ok(())
    }
}

/// Write what was decided, and describe how to take it back.
pub(super) async fn write_phase(
    commit: Rc<Commit>,
    review_id: String,
    records_review: bool,
) -> Result<Vec<ReviewedChange>> {
    // The ledger names every write this commit is about to make.
    let writes: Vec<(usize, String)> = commit
        .outcomes
        .borrow()
        .iter()
        .enumerate()
        .filter_map(|(i, o)| Some((i, o.as_ref()?.write.as_ref()?.rel.clone())))
        .collect();
    write_commit_ledger(
        &commit.workspace_path,
        &LeaseCommitLedger {
            started_at: date_now(),
            source_root: commit.source_root.clone(),
            planned: writes.iter().map(|(_, rel)| rel.clone()).collect(),
        },
    );
    let mut write_index_by_rel = LinkedHashMap::new();
    for (index, rel) in writes {
        match write_index_by_rel.get_mut(&rel) {
            Some(slot) => *slot = index,
            None => {
                write_index_by_rel.insert(rel, index);
            }
        }
    }
    // Same volume as the project, so the rename is atomic.
    let staging_root = path::join(&[
        &commit.source_root,
        ".strada",
        "lease-staging",
        &slice16(&random_uuid()?, 0, Some(8)),
    ]);
    let phase = Rc::new(Phase {
        commit: commit.clone(),
        write_index_by_rel,
        landed: RefCell::default(),
        previous_of: RefCell::default(),
        published_of: RefCell::default(),
        staging_root,
        staging_holds_the_only_copy: Cell::new(false),
    });
    let count = commit.outcomes.borrow().len();
    let first = phase.clone();
    let worker = move |index: usize| {
        let phase = first.clone();
        start(async move {
            let Some(write) = phase.write_of(index) else {
                return Ok(());
            };
            if phase.dependent_meta(&write)? {
                return Ok(());
            }
            start(phase.write_one(index)).await?;
            Ok(())
        })
    };
    start(map_with_concurrency(count, Rc::new(worker))).await?;
    let second = phase.clone();
    let worker = move |index: usize| {
        let phase = second.clone();
        start(async move {
            let Some(write) = phase.write_of(index) else {
                return Ok(());
            };
            if !phase.dependent_meta(&write)? {
                return Ok(());
            }
            // An inline future, which adds no turn: the rest of the worker.
            phase.write_dependent(index, write).await
        })
    };
    start(map_with_concurrency(count, Rc::new(worker))).await?;

    // The undo journal, taken while the staged copies are still alive.
    let mut review_changes = Vec::new();
    if records_review {
        let landed: Vec<(usize, Write)> = phase
            .landed
            .borrow()
            .iter()
            .map(|(i, w)| (*i, w.clone()))
            .collect();
        for (index, write) in landed {
            // A write the pair rule rolled back is not a change to the project.
            let still_written = commit
                .outcomes
                .borrow()
                .get(index)
                .and_then(Option::as_ref)
                .is_some_and(|o| o.written.is_some());
            if !still_written {
                continue;
            }
            let published = phase
                .published_of
                .borrow()
                .get(&index)
                .cloned()
                .unwrap_or_default();
            let action = if write.target_existed {
                UndoAction::Restore
            } else {
                UndoAction::Delete
            };
            let mut change = ReviewedChange::new(write.rel.clone(), action);
            change.published_hash = published.hash;
            change.published_stamp = published.stamp;
            // The project did not have this file: undoing means removing it.
            if !write.target_existed {
                review_changes.push(change);
                continue;
            }
            let prev = phase.previous_of.borrow().get(&index).cloned();
            let mut preserved = None;
            if let Some(prev) = prev {
                let kept: Result<(String, f64, Option<String>)> = async {
                    let to =
                        previous_copy_path(&commit.inner.project_root, &review_id, &write.rel)?;
                    done(fsx::make_dirs_async(&path::dirname(&to))).await?;
                    done(fsx::copy_file(&prev, &to)).await?;
                    let st = fsx::io(fs::metadata(&to))
                        .await
                        .map_err(|e| fsx::error(&e, "stat", &to))?;
                    let hash = start(hash_file(to.clone())).await;
                    Ok((to, st.len() as f64, hash))
                }
                .await;
                // Reported as unrecoverable below, never silently.
                preserved = kept.ok();
            }
            match preserved {
                Some((to, bytes, hash)) => {
                    change.previous_path = Some(to);
                    change.previous_bytes = Some(bytes);
                    change.previous_hash = hash;
                    change.bytes_before_hash = true;
                }
                None => {
                    change.unrecoverable = Some(
                        "the project's previous version could not be preserved when this run published, so it cannot be put back"
                            .to_owned(),
                    );
                }
            }
            review_changes.push(change);
        }
    }

    // The staged copies have served their purpose, unless one is the only copy left.
    if phase.staging_holds_the_only_copy.get() {
        let meta: Meta = [("stagingRoot", MetaValue::from(phase.staging_root.as_str()))]
            .into_iter()
            .collect();
        get_logger_safe().error(
            "Lease staging KEPT — it holds the only copy of a version that could not be put back",
            Some(meta),
        )?;
    } else {
        // Best effort.
        let _ = fsx::io(fsx::remove_tree(&phase.staging_root)).await;
        // Another commit is still staging.
        let _ = fsx::io(fs::remove_dir(path::dirname(&phase.staging_root))).await;
    }
    clear_commit_ledger(&commit.workspace_path);
    Ok(review_changes)
}
