//! `vault/self-vault.ts`: the vault over this system's own source.

use std::collections::BTreeSet;
use std::future::ready;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::vault::vault_interface::{VaultFile, VaultFileKind, VaultSyncResult};
use sb_rt::{date_now, start, yield_now};

use super::discovery::{IndexableFileScan, is_under_unreadable, read_dir};
use super::error::VaultError;
use super::node;
use super::path_policy::{ext_lang, is_path_gone_error, normalize_vault_rel_path};
use super::unity_project_vault::{
    UnityProjectVault, UnityVaultDeps, Variant, Watching, blocked, delete_locked, file_kind,
    first_paths, indexed_paths, needs_no_init, prepare, sync_result, wait_for_init, watcher,
};
use super::vault_core::{error_meta, meta, warn};
use super::watcher::OnBatch;

/// Directory names a walk always skips.
const SELF_IGNORE: [&str; 10] = [
    "node_modules",
    ".git",
    "dist",
    "build",
    "coverage",
    ".strada",
    ".next",
    ".turbo",
    "tmp",
    "temp",
];
/// Credential shapes that are never indexed.
const SENSITIVE_EXTS: [&str; 4] = [".pem", ".key", ".p12", ".cert"];

const SELF_INCLUDE_ROOTS: [&str; 6] = [
    "src",
    "web-portal/src",
    "tests",
    "docs",
    "AGENTS.md",
    "CLAUDE.md",
];

fn is_sensitive(rel_posix: &str, file_name: &str) -> bool {
    let name = sb_js::to_lower_case(file_name);
    let rel = sb_js::to_lower_case(rel_posix);
    name == ".env"
        || name.starts_with(".env.")
        || name == "credentials"
        || name.starts_with("credentials.")
        || SENSITIVE_EXTS.contains(&node::extname(&name))
        // Fixtures that hold made-up secrets on purpose.
        || rel.starts_with("tests/fixtures/secrets/")
        || (rel.starts_with("tests/fixtures/") && name.starts_with("credentials"))
}

/// The walk's rules for one vault-relative path: the watchers, the write hook and file reads
/// come to a reindex without a walk.
fn is_self_indexable(rel_path: &str) -> bool {
    let rel = sb_js::path::posix::normalize(&normalize_vault_rel_path(rel_path));
    SELF_INCLUDE_ROOTS
        .iter()
        .any(|root| rel == *root || rel.strip_prefix(root).is_some_and(|r| r.starts_with('/')))
        && !rel.split('/').any(|s| SELF_IGNORE.contains(&s))
        && !is_sensitive(&rel, node::basename(&rel))
}

fn posix_rel(root: &str, full: &str) -> String {
    node::relative(root, full).replace(node::SEP, "/")
}

/// Records `full` as unread unless the error says it is gone.
fn note_unreadable(root: &str, full: &str, error: &VaultError, unreadable: &mut Vec<String>) {
    if !is_path_gone_error(error) {
        let rel = posix_rel(root, full);
        unreadable.push(if rel.is_empty() { ".".to_owned() } else { rel });
    }
}

fn found(path: String, stats: &std::fs::Metadata, extension_of: &str) -> Option<VaultFile> {
    let lang = ext_lang(&node::lower_extname(extension_of))?;
    Some(VaultFile {
        path,
        blob_hash: String::new(),
        mtime_ms: node::mtime_ms(stats),
        size: stats.len() as f64,
        kind: file_kind(&lang),
        lang,
        indexed_at: 0.0,
    })
}

/// The recursion of the original's `walk` as a list of the open directories.
async fn walk(root: &str, dir: String, out: &mut IndexableFileScan) {
    let mut open = Vec::new();
    let mut enter = Some(dir);
    loop {
        if let Some(dir) = enter.take() {
            match ready(read_dir(&dir)).await {
                Ok(entries) => open.push((dir, entries.into_iter())),
                Err(error) => {
                    note_unreadable(root, &dir, &error, &mut out.unreadable);
                    yield_now().await;
                }
            }
        }
        let Some((dir, entries)) = open.last_mut() else {
            return;
        };
        let Some((name, kind)) = entries.next() else {
            open.pop();
            yield_now().await;
            continue;
        };
        if SELF_IGNORE.contains(&name.as_str()) || kind.is_some_and(|k| k.is_symlink()) {
            continue;
        }
        let full = node::join(&[dir, &name]);
        if kind.is_some_and(|k| k.is_dir()) {
            enter = Some(full);
            continue;
        }
        if !kind.is_some_and(|k| k.is_file()) || ext_lang(&node::lower_extname(&name)).is_none() {
            continue;
        }
        let stats = match ready(node::lstat(&full)).await {
            Ok(stats) => stats,
            Err(error) => {
                note_unreadable(root, &full, &error, &mut out.unreadable);
                continue;
            }
        };
        let rel = posix_rel(root, &full);
        if stats.file_type().is_symlink() || is_sensitive(&rel, &name) {
            continue;
        }
        out.files.extend(found(rel, &stats, &name));
    }
}

/// The files of `SELF_INCLUDE_ROOTS`.
async fn discover_files(vault: UnityProjectVault) -> IndexableFileScan {
    let root = vault.0.core.root_path.clone();
    let mut out = IndexableFileScan::default();
    for include in SELF_INCLUDE_ROOTS {
        let abs = node::join(&[&root, include]);
        let stats = match ready(node::lstat(&abs)).await {
            Ok(stats) => stats,
            Err(error) => {
                note_unreadable(&root, &abs, &error, &mut out.unreadable);
                continue;
            }
        };
        if stats.file_type().is_symlink() {
            continue;
        }
        if stats.is_file() {
            let rel = posix_rel(&root, &abs);
            if is_sensitive(&rel, node::basename(&abs)) {
                continue;
            }
            out.files
                .extend(found(rel, &stats, &abs).map(|file| VaultFile {
                    kind: VaultFileKind::Doc,
                    ..file
                }));
        } else {
            walk(&root, abs, &mut out).await;
        }
    }
    if !out.unreadable.is_empty() {
        warn(
            &format!(
                "[vault {}] index walk could not read {} path(s); their indexed files are kept, not pruned",
                vault.0.core.id,
                out.unreadable.len()
            ),
            Some(meta([("unreadable", first_paths(&out.unreadable))])),
        );
    }
    out
}

/// Indexes what was found and drops what is no longer on disk. Gives how many changed and how
/// many failed.
async fn process_files(
    vault: UnityProjectVault,
    scan: IndexableFileScan,
    before: hashlink::LinkedHashSet<String>,
    phase: &'static str,
) -> Result<(usize, usize), AppError> {
    let core = &vault.0.core;
    let mut changed = Vec::new();
    let mut failed = scan.unreadable.len();
    for file in &scan.files {
        // `dispose()` waits for this pass.
        if core.disposed.get() {
            return Ok((changed.len(), failed));
        }
        match start(vault.clone().reindex_file(file.path.clone())).await {
            Ok(true) => changed.push(file.path.clone()),
            Ok(false) => {}
            Err(error) => {
                failed += 1;
                warn(
                    &format!("[vault {}] skipping {} during {phase}", core.id, file.path),
                    Some(meta([("err", error_meta(&error))])),
                );
            }
        }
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
    let count = changed.len();
    if count > 0 {
        core.updates.emit(&core.id, changed);
    }
    Ok((count, failed))
}

/// Every reindex path ends here: a path the walk would skip is dropped, never indexed.
pub(crate) async fn reindex_file_internal(
    vault: UnityProjectVault,
    rel_path: String,
) -> Result<bool, AppError> {
    if !is_self_indexable(&rel_path) {
        return vault
            .0
            .core
            .delete_indexed(&normalize_vault_rel_path(&rel_path));
    }
    start(vault.reindex_as_unity(rel_path)).await
}

pub(crate) async fn init_once(vault: UnityProjectVault) -> Result<(), AppError> {
    if needs_no_init(&vault) {
        return Ok(());
    }
    // `await import('node:fs/promises')`
    yield_now().await;
    prepare(&vault).await?;
    let scan = start(discover_files(vault.clone())).await;
    if vault.0.core.disposed.get() {
        return Ok(());
    }
    let before = indexed_paths(&vault.0.core)?;
    start(process_files(vault.clone(), scan, before, "init")).await?;
    if !vault.0.core.disposed.get() {
        vault.0.initialized.set(true);
    }
    Ok(())
}

pub(crate) async fn sync(vault: UnityProjectVault) -> Result<VaultSyncResult, AppError> {
    // A sync during boot's index waits for it rather than walking the same tree twice.
    let held = vault.clone();
    start(async move { wait_for_init(&held.0.core).await }).await;
    let started = date_now();
    let scan = start(discover_files(vault.clone())).await;
    let before = indexed_paths(&vault.0.core)?;
    let (changed, failed) = start(process_files(vault, scan, before, "sync")).await?;
    Ok(sync_result(changed, failed, started))
}

/// One watcher per root of `SELF_INCLUDE_ROOTS`, not one over the whole repository.
pub(crate) async fn start_watch(
    vault: UnityProjectVault,
    debounce_ms: f64,
) -> Result<(), AppError> {
    if blocked(&vault) {
        return Ok(());
    }
    // `await import('./watcher.js')`
    yield_now().await;
    if blocked(&vault) {
        return Ok(());
    }
    let mut watchers = Vec::new();
    for root in SELF_INCLUDE_ROOTS {
        let abs_root = node::join(&[&vault.0.core.root_path, root]);
        let Ok(stats) = ready(node::lstat(&abs_root)).await else {
            continue;
        };
        if stats.file_type().is_symlink() {
            continue;
        }
        let is_file_root = stats.is_file();
        let held = vault.clone();
        let on_batch: OnBatch = Rc::new(move |paths| {
            let rel_paths = if is_file_root {
                vec![root.to_owned()]
            } else {
                paths
                    .iter()
                    .map(|p| {
                        let child = p.replace(node::SEP, "/");
                        let child = child.trim_start_matches('/');
                        if child.is_empty() {
                            root.to_owned()
                        } else {
                            format!("{root}/{child}")
                        }
                    })
                    .collect()
            };
            Box::pin(super::unity_project_vault::ingest(held.clone(), rel_paths))
        });
        watchers.push(watcher(&vault, abs_root, debounce_ms, on_batch));
    }
    // The probes awaited: a `dispose()` meanwhile must not be followed by watchers nothing
    // will stop.
    if blocked(&vault) {
        return Ok(());
    }
    let watching = Watching(Rc::new(watchers));
    *vault.0.watcher.borrow_mut() = Some(watching.clone());
    start(watching.start()).await;
    Ok(())
}

/// `SelfVault`.
pub struct SelfVault;

impl SelfVault {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(deps: UnityVaultDeps) -> Result<UnityProjectVault, AppError> {
        UnityProjectVault::with_variant(deps, Variant::SelfVault)
    }
}
