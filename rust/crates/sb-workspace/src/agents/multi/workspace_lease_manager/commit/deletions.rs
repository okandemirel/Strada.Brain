//! The files the worker removed: left in place, unless each is the system's own.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::rc::Rc;

use sb_js::{path, slice16};
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_rt::start;

use super::super::super::system_owned_path::system_owned_deletion_reason;
use super::super::super::workspace_change_review::hash_file;
use super::super::seed_snapshot::stamp_unchanged;
use super::super::seeding::{ctime_ms, map_with_concurrency};
use super::decide::{Commit, is_meta, path_exists};
use crate::error::Result;
use crate::fsx;

impl Commit {
    /// Preserve the project's copy before it goes; false means it was not preserved.
    async fn preserve(self: Rc<Self>, rel: String) -> bool {
        let Some(root) = &self.quarantine_root else {
            return true;
        };
        let copied: Result<()> = async {
            let target = path::join(&[root, "deleted", &rel]);
            fsx::io(fsx::make_dirs_async(&path::dirname(&target))).await?;
            fsx::io(fsx::copy_file(
                &path::join(&[&self.source_root, &rel]),
                &target,
            ))
            .await?;
            Ok(())
        }
        .await;
        if copied.is_ok() {
            self.note_quarantine_root();
        }
        copied.is_ok()
    }

    /// Is the project's copy still the one the worker decided about?
    async fn unchanged_since_seed(self: Rc<Self>, rel: String) -> bool {
        let stamp = self.source_seed.get(&rel);
        if stamp.is_some_and(|s| s.absent) {
            return false; // it appeared while we were seeding: not ours to delete
        }
        let Some(stamp) = stamp.filter(|s| !s.s.is_nan()) else {
            return true; // nothing recorded
        };
        let file = path::join(&[&self.source_root, &rel]);
        let Ok(now) = fsx::io(fs::metadata(&file)).await else {
            return false;
        };
        if !stamp_unchanged(
            Some(stamp),
            fsx::mtime_ms(&now),
            now.len() as f64,
            Some(ctime_ms(&now, &file)),
        ) {
            return false;
        }
        // A stamp taken inside the tick of the file's last write cannot see a same-length save.
        match &stamp.h {
            None => true,
            Some(seen) => start(hash_file(file)).await.as_ref() == Some(seen),
        }
    }
}

/// `removed` and `deleted`.
pub(super) async fn decide_deletions(commit: Rc<Commit>) -> Result<(Vec<String>, Vec<String>)> {
    let seed_rels: Rc<Vec<String>> = Rc::new(commit.lease_seed.keys().cloned().collect());
    let flags = Rc::new(RefCell::new(vec![false; seed_rels.len()]));
    let (shared, rels, marks) = (commit.clone(), seed_rels.clone(), flags.clone());
    let worker = move |index: usize| {
        let (commit, marks) = (shared.clone(), marks.clone());
        let rel = rels.get(index).cloned().unwrap_or_default();
        start(async move {
            let in_lease = path::join(&[&commit.workspace_path, &rel]);
            if start(path_exists(in_lease)).await {
                return Ok(());
            }
            let in_source = path::join(&[&commit.source_root, &rel]);
            if !start(path_exists(in_source)).await {
                return Ok(());
            }
            if let Some(mark) = marks.borrow_mut().get_mut(index) {
                *mark = true;
            }
            Ok(())
        })
    };
    start(map_with_concurrency(seed_rels.len(), Rc::new(worker))).await?;

    let mut removed = Vec::new();
    let mut deleted = Vec::new();
    let candidates: Vec<String> = seed_rels
        .iter()
        .zip(flags.borrow().iter())
        .filter(|(_, gone)| **gone)
        .map(|(rel, _)| rel.clone())
        .collect();
    let candidate_set: HashSet<&String> = candidates.iter().collect();
    // Assets before their `.meta`, so a pair is decided as a pair.
    let mut ordered = Vec::with_capacity(candidates.len());
    for rel in &candidates {
        ordered.push((is_meta(rel)?, rel));
    }
    ordered.sort_by_key(|(meta, _)| *meta);
    let mut decided: HashSet<String> = HashSet::new();
    for (meta, rel) in ordered {
        if decided.contains(rel) {
            continue;
        }
        let partner = if meta {
            slice16(rel, 0, Some(-5)).into_owned()
        } else {
            format!("{rel}.meta")
        };
        let mut members = vec![rel.clone()];
        if candidate_set.contains(&partner) {
            members.push(partner);
        }
        decided.extend(members.iter().cloned());

        // Whose files are these? Every member must be the system's own.
        let mut reasons = HashMap::new();
        let mut owned = true;
        for member in &members {
            let reason = if commit.quarantine_only {
                None
            } else {
                start(system_owned_deletion_reason(
                    commit.inner.command_runner.clone(),
                    commit.source_root.clone(),
                    member.clone(),
                ))
                .await?
            };
            let Some(reason) = reason else {
                owned = false;
                break;
            };
            reasons.insert(member.clone(), reason);
        }
        if !owned {
            removed.append(&mut members);
            continue;
        }

        // The project's copy must still be the one the worker deleted, for every member.
        let mut unchanged = true;
        for member in &members {
            if !start(commit.clone().unchanged_since_seed(member.clone())).await {
                unchanged = false;
                break;
            }
        }
        if !unchanged {
            removed.append(&mut members);
            continue;
        }

        // Both members are preserved before either is removed.
        let mut preserved_all = true;
        for member in &members {
            if !start(commit.clone().preserve(member.clone())).await {
                preserved_all = false;
                break;
            }
        }
        if !preserved_all {
            removed.append(&mut members);
            continue;
        }

        let mut gone = Vec::new();
        for member in &members {
            let file = path::join(&[&commit.source_root, member]);
            if fsx::io(fsx::remove_file(&file)).await.is_err() {
                break;
            }
            gone.push(member);
        }
        if gone.len() == members.len() {
            for member in &members {
                let reason = reasons
                    .get(member)
                    .map_or("the system's own file", String::as_str);
                deleted.push(format!("{member} — {reason}"));
            }
            continue;
        }
        // A pair that could not go whole goes back whole, from the copies just preserved.
        for member in gone {
            let Some(root) = &commit.quarantine_root else {
                continue;
            };
            let copied = fsx::io(fsx::copy_file(
                &path::join(&[root, "deleted", member]),
                &path::join(&[&commit.source_root, member]),
            ))
            .await;
            if copied.is_err() {
                let meta: Meta = [
                    ("sourceRoot", MetaValue::from(commit.source_root.as_str())),
                    ("rel", MetaValue::from(member.as_str())),
                    ("quarantine", MetaValue::from(root.as_str())),
                ]
                .into_iter()
                .collect();
                get_logger_safe().error(
                    "A half-deleted pair could not be restored — its copy is in quarantine",
                    Some(meta),
                )?;
            }
        }
        removed.append(&mut members);
    }
    Ok((removed, deleted))
}
