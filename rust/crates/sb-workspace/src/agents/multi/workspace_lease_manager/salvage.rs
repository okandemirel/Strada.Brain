//! Recover work stranded by a crashed predecessor.

use std::rc::Rc;

use sb_js::dir::{Kind, read_dir_sorted};
use sb_js::json::Value;
use sb_js::path;
use sb_log::logger::{Meta, MetaValue, error_value, get_logger_safe};
use sb_rt::start;

use super::super::git::params;
use super::super::lease_code_index::{
    INDEX_WAIT_MS, LEASE_SALVAGE, index_changed_files, published_paths,
};
use super::super::lease_commit_ledger::{clear_commit_ledger, read_commit_ledger};
use super::super::lease_seed_recovery::recover_seed;
use super::super::lease_seed_sidecar::{SeedMap, lease_seed_path, read_lease_seed};
use super::commit::decide::{CommitRequest, commit_lease};
use super::commit::write::preserve_commits;
use super::manager::Inner;
use super::ownership::{lease_claim_path, lease_owner_alive, lease_owner_project};
use crate::error::{Error, Result};
use crate::fsx;
use crate::re::{fixed, test};

fixed!(
    LEASE_NAME,
    r"-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$",
    "i"
);

/// Directories under the lease root at construction time, all orphans. Only this manager's own
/// `<slug>-<uuid>` naming matches.
pub(super) fn list_orphaned_leases(inner: &Inner) -> Vec<String> {
    orphans(inner).unwrap_or_default()
}

fn orphans(inner: &Inner) -> Result<Vec<String>> {
    let entries = read_dir_sorted(&inner.lease_root)
        .map_err(|e| fsx::error(&e, "scandir", &inner.lease_root))?;
    let mut named = Vec::new();
    for entry in entries {
        if entry.kind == Kind::Directory && test(&LEASE_NAME, &entry.name)? {
            named.push(entry.name);
        }
    }
    // The name matches live leases exactly as well as dead ones: owner liveness decides.
    named.retain(|name| !lease_owner_alive(&path::join(&[&inner.lease_root, name])));
    // And only this project's orphans.
    let mut kept = Vec::new();
    for name in named {
        let owner = lease_owner_project(&path::join(&[&inner.lease_root, &name]));
        if let Some(owner) = owner
            && fsx::resolve(&[&owner]) != fsx::resolve(&[&inner.project_root])
        {
            let meta: Meta = [
                ("orphan", MetaValue::from(name.as_str())),
                ("project", MetaValue::from(owner)),
            ]
            .into_iter()
            .collect();
            get_logger_safe().info(
                "Orphaned workspace belongs to another project — left for its own manager",
                Some(meta),
            )?;
            continue;
        }
        kept.push(name);
    }
    Ok(kept)
}

#[derive(Default)]
struct Totals {
    salvaged: usize,
    left_in_place: usize,
    written: usize,
    quarantined: f64,
    unpreserved: f64,
    changed: Vec<String>,
}

fn warn<const N: usize>(message: &str, fields: [(&str, MetaValue); N]) -> Result<()> {
    let meta: Meta = fields.into_iter().collect();
    get_logger_safe().warn(message, Some(meta))?;
    Ok(())
}

fn info<const N: usize>(message: &str, fields: [(&str, MetaValue); N]) -> Result<()> {
    let meta: Meta = fields.into_iter().collect();
    get_logger_safe().info(message, Some(meta))?;
    Ok(())
}

fn first_five(items: &[String]) -> MetaValue {
    MetaValue::from(items.iter().take(5).cloned().collect::<Vec<_>>())
}

fn thrown(error: &Error) -> MetaValue {
    let (name, code) = match error {
        Error::Command(error) => (error.name.clone(), error.code.clone()),
        Error::Fs(error) => (
            "Error".to_owned(),
            Some(error.code.clone()).filter(|code| !code.is_empty()),
        ),
        Error::Js(error) => (format!("{:?}", error.kind), None),
        _ => ("Error".to_owned(), None),
    };
    error_value(
        name,
        error.to_string(),
        None,
        code.map(MetaValue::from),
        None,
    )
}

/// Commit what every orphaned lease holds, by the commit's own safety rules, and remove it.
pub(super) async fn salvage_orphaned_leases(
    inner: Rc<Inner>,
    orphan_names: Vec<String>,
) -> Result<()> {
    let mut totals = Totals::default();
    for name in &orphan_names {
        let orphan_path = path::join(&[&inner.lease_root, name]);
        if !fsx::exists(&orphan_path) {
            continue; // released concurrently somehow
        }
        // Re-verify ownership at the moment of action.
        if lease_owner_alive(&orphan_path) {
            continue;
        }
        // An inline future, which adds no turn: the `try`.
        let orphan_path = orphan_path.as_str();
        let tried: Result<()> = async {
    // With the seed maps the lease persisted at acquire, salvage is the commit; without them
    // nothing is written into the project.
    let seed = start(recover_seed(
        inner.command_runner.clone(),
        inner.project_root.clone(),
        orphan_path.to_owned(),
        read_lease_seed(orphan_path),
        inner.worktree_timeout_ms,
    ))
    .await?;
    if let Some(ledger) = read_commit_ledger(orphan_path) {
        let message = if seed.is_some() {
            "Orphaned workspace died mid-commit — salvage finishes the planned writes from its seed maps"
        } else {
            "Orphaned workspace died mid-commit and has no seed maps — the planned writes may be half-applied; review the quarantine"
        };
        let started_at = sb_js::date::to_iso_string(ledger.started_at)
            .ok_or_else(|| Error::Message("Invalid time value".to_owned()))?;
        warn(
            message,
            [
                ("orphan", MetaValue::from(name.as_str())),
                ("startedAt", MetaValue::from(started_at)),
                ("planned", MetaValue::from(ledger.planned.len() as f64)),
                ("sample", first_five(&ledger.planned)),
            ],
        )?;
    }
    let quarantine_root = path::join(&[
        &inner.project_root,
        ".strada",
        "lease-conflicts",
        &format!("orphan-{}", sb_js::slice16(name, 0, Some(8))),
    ]);
    inner.lease_baselines.borrow_mut().insert(
        orphan_path.to_owned(),
        seed.as_ref().and_then(|seed| seed.baseline.clone()),
    );
    let seeded = seed.is_some();
    let quarantine_only = !seeded;
    let (lease_seed, source_seed, seed_head) = match seed {
        Some(seed) => (seed.lease_seed, seed.source_seed, seed.seed_head),
        None => (SeedMap::new(), SeedMap::new(), None),
    };
    let result = start(commit_lease(
        inner.clone(),
        CommitRequest {
            source_root: inner.project_root.clone(),
            workspace_path: orphan_path.to_owned(),
            lease_seed: Rc::new(lease_seed),
            source_seed: Rc::new(source_seed),
            seed_head,
            quarantine_root: Some(quarantine_root),
            quarantine_only,
        },
    ))
    .await?;
    info(
        if seeded {
            "Orphaned workspace committed with its seed maps"
        } else {
            "Orphaned workspace quarantined — no seed maps persisted"
        },
        [
            ("orphan", MetaValue::from(name.as_str())),
            ("written", MetaValue::from(result.written.len() as f64)),
            ("conflicts", MetaValue::from(result.conflicts.len() as f64)),
            ("quarantined", MetaValue::from(result.quarantined)),
            ("sample", first_five(&result.written)),
        ],
    )?;
    totals.written += result.written.len();
    totals.changed.extend(published_paths(&result));
    totals.quarantined += result.quarantined;
    let unpreserved = result.conflicts.len() as f64 - result.quarantined;
    totals.unpreserved += unpreserved;
    // Delete the workspace only when everything divergent in it now exists somewhere else.
    if unpreserved > 0.0 || !result.failed.is_empty() {
        totals.left_in_place += 1;
        let quarantined_under = result
            .conflicts_quarantined_under
            .as_deref()
            .map_or(Value::Null, Value::from);
        return warn(
            "Orphaned workspace NOT removed — some of its work could not be preserved",
            [
                ("orphan", MetaValue::from(name.as_str())),
                ("conflicts", MetaValue::from(result.conflicts.len() as f64)),
                ("quarantined", MetaValue::from(result.quarantined)),
                ("unpreserved", MetaValue::from(unpreserved)),
                ("unprocessable", MetaValue::from(result.failed.len() as f64)),
                ("quarantinedUnder", MetaValue::from(quarantined_under)),
                ("path", MetaValue::from(orphan_path)),
            ],
        );
    }
    // The directory holds their last ref.
    if !start(preserve_commits(inner.clone(), orphan_path.to_owned())).await? {
        totals.left_in_place += 1;
        return Ok(());
    }
    inner.remove_directory(orphan_path)?;
    // A crashed seed's claim goes with it.
    fsx::remove_file(&lease_claim_path(orphan_path))?;
    fsx::remove_file(&lease_seed_path(orphan_path))?;
    clear_commit_ledger(orphan_path);
    totals.salvaged += 1;
            Ok(())
        }
        .await;
        if let Err(error) = tried {
            warn(
                "Orphaned workspace could not be salvaged — left in place",
                [
                    ("orphan", MetaValue::from(name.as_str())),
                    ("err", thrown(&error)),
                ],
            )?;
        }
    }
    // Once for every orphan: a stuck provider holds the first lease only so long once.
    start(index_changed_files(
        inner.code_index.clone(),
        inner.project_root.clone(),
        std::mem::take(&mut totals.changed),
        LEASE_SALVAGE,
        INDEX_WAIT_MS,
    ))
    .await;
    // A project that is not a repository has nothing to prune.
    let _ = (inner.command_runner)(params(
        &["worktree", "prune"],
        &inner.project_root,
        30_000.0,
    ))
    .await;
    if totals.salvaged > 0
        || totals.left_in_place > 0
        || totals.written > 0
        || totals.quarantined > 0.0
    {
        info(
            "Salvaged orphaned workspaces from a previous process",
            [
                ("salvaged", MetaValue::from(totals.salvaged as f64)),
                ("leftInPlace", MetaValue::from(totals.left_in_place as f64)),
                ("filesWritten", MetaValue::from(totals.written as f64)),
                ("conflictsQuarantined", MetaValue::from(totals.quarantined)),
                ("conflictsUnpreserved", MetaValue::from(totals.unpreserved)),
            ],
        )?;
    }
    Ok(())
}
