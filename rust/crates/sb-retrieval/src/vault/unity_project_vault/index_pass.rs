//! The walks that bring the whole index up to date with the disk.

use std::collections::BTreeSet;

use hashlink::LinkedHashSet;
use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::Value;
use sb_rt::start;

use super::super::discovery::{IndexableFileScan, is_under_unreadable, scan_indexable_files};
use super::super::vault_core::{meta, reentrancy, warn};
use super::UnityProjectVault;

/// The indexed paths, in the store's order.
pub(crate) fn indexed_paths(
    vault: &super::super::vault_core::VaultCore,
) -> Result<LinkedHashSet<String>, AppError> {
    Ok(vault
        .store
        .list_files(None)?
        .into_iter()
        .map(|f| f.path)
        .collect())
}

pub(crate) fn first_paths(paths: &[String]) -> sb_log::MetaValue {
    Value::Array(
        paths
            .iter()
            .take(10)
            .map(|p| Value::String(JsString::from(p.as_str())))
            .collect(),
    )
    .into()
}

/// The walk an index pass prunes against, with what it could not read named.
async fn scan_files(vault: UnityProjectVault) -> Result<IndexableFileScan, AppError> {
    let root = vault.0.core.root_path.clone();
    let mut scan = start(async move { scan_indexable_files(&root).await }).await;
    if let Some(include) = &vault.0.include_path {
        scan.files.retain(|f| include(&f.path));
    }
    if !scan.unreadable.is_empty() {
        warn(
            &format!(
                "[vault {}] index walk could not read {} path(s); their indexed files are kept, not pruned",
                vault.0.core.id,
                scan.unreadable.len()
            ),
            Some(meta([("unreadable", first_paths(&scan.unreadable))])),
        );
    }
    Ok(scan)
}

/// What a pass did: the changed paths, in order, and how many it could not bring current.
#[derive(Clone)]
pub(crate) struct Pass {
    pub changed: Vec<String>,
    pub failed: usize,
}

/// Which of the pass's two callers it is.
#[derive(Clone, Copy, PartialEq)]
enum Caller {
    /// `fullIndex`: stops when disposed, counts nothing.
    FullIndex,
    ReindexChanged,
}

/// Reindexes what the walk found and drops what is gone. `None` where `dispose()` cut a full
/// index short.
async fn pass(vault: UnityProjectVault, caller: Caller) -> Result<Option<Pass>, AppError> {
    let core = &vault.0.core;
    // What was indexed before the pass, so that deletions are told from what the pass adds.
    let before = indexed_paths(core)?;
    let scan = start(scan_files(vault.clone())).await?;
    let mut changed = Vec::new();
    let mut failed = scan.unreadable.len();
    let during = match caller {
        Caller::FullIndex => "fullIndex",
        Caller::ReindexChanged => "reindexChanged",
    };
    for file in &scan.files {
        if caller == Caller::FullIndex && core.disposed.get() {
            return Ok(None);
        }
        match start(vault.clone().reindex_file(file.path.clone())).await {
            Ok(true) => changed.push(file.path.clone()),
            Ok(false) => {}
            Err(error) => {
                failed += 1;
                warn(
                    &format!("[vault {}] skipping {} during {during}", core.id, file.path),
                    Some(meta([(
                        "error",
                        Value::from(error.message.as_str()).into(),
                    )])),
                );
            }
        }
    }
    if caller == Caller::FullIndex && core.disposed.get() {
        return Ok(None);
    }
    let present: BTreeSet<&str> = scan.files.iter().map(|f| f.path.as_str()).collect();
    for path in &before {
        if present.contains(path.as_str()) || is_under_unreadable(path, &scan.unreadable) {
            continue;
        }
        if start(delete_locked(vault.clone(), path.clone())).await? {
            changed.push(path.clone());
        }
    }
    start(vault.clone().regenerate()).await?;
    if !changed.is_empty() {
        core.updates.emit(&core.id, changed.clone());
    }
    Ok(Some(Pass { changed, failed }))
}

/// `writeLock.run(async () => this.deleteIndexedFileInternal(p))`.
pub(crate) async fn delete_locked(
    vault: UnityProjectVault,
    rel_path: String,
) -> Result<bool, AppError> {
    let held = vault.clone();
    let run = vault
        .0
        .core
        .write_lock
        .run(move || async move { held.0.core.delete_indexed(&rel_path) });
    run.await.map_err(reentrancy)?
}

pub(super) async fn full_index(vault: UnityProjectVault) -> Result<(), AppError> {
    start(pass(vault, Caller::FullIndex)).await.map(|_| ())
}

pub(super) async fn reindex_changed(vault: UnityProjectVault) -> Result<Pass, AppError> {
    let done = start(pass(vault, Caller::ReindexChanged)).await?;
    Ok(done.unwrap_or(Pass {
        changed: Vec::new(),
        failed: 0,
    }))
}
