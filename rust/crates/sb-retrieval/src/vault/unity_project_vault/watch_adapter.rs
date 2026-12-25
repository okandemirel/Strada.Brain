//! The vault's file watcher.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_rt::{all, start};

use super::super::self_vault;
use super::super::vault_core::{error_meta, meta, warn};
use super::super::watcher::{OnBatch, VaultWatcher, VaultWatcherOptions};
use super::{UnityProjectVault, Variant};

pub(crate) const DEFAULT_DEBOUNCE_MS: f64 = 800.0;

/// What the vault holds as its watcher: one, or `SelfVault`'s one per root.
#[derive(Clone)]
pub(crate) struct Watching(pub Rc<Vec<VaultWatcher>>);

impl Watching {
    /// `Promise.all(watchers.map(w => w.start()))`.
    pub(crate) async fn start(self) {
        let started = self
            .0
            .iter()
            .map(|w| {
                let w = w.clone();
                start(async move { w.start().await })
            })
            .collect();
        all(started).await;
    }

    async fn stop(self) {
        let stopped = self
            .0
            .iter()
            .map(|w| {
                let w = w.clone();
                start(async move { w.stop().await })
            })
            .collect();
        all(stopped).await;
    }
}

pub(crate) fn watcher(
    vault: &UnityProjectVault,
    root: String,
    debounce_ms: f64,
    on_batch: OnBatch,
) -> VaultWatcher {
    let options = VaultWatcherOptions {
        root,
        debounce_ms,
        on_batch,
        poll_interval_ms: None,
        max_wait_ms: None,
        ready_timeout_ms: None,
    };
    match &vault.0.watch_backend {
        Some(backend) => VaultWatcher::with_backend(options, backend.clone()),
        None => VaultWatcher::new(options),
    }
}

/// Reindexes a batch: one failing file does not stop the rest.
pub(crate) async fn ingest(vault: UnityProjectVault, paths: Vec<String>) -> Result<(), AppError> {
    let core = &vault.0.core;
    let mut changed = Vec::new();
    for path in paths {
        match start(vault.clone().reindex_file(path.clone())).await {
            Ok(true) => changed.push(path),
            Ok(false) => {}
            Err(error) => warn(
                &format!("[vault {}] reindexFile failed for {path}", core.id),
                Some(meta([("err", error_meta(&error))])),
            ),
        }
    }
    if !changed.is_empty() {
        start(vault.clone().regenerate()).await?;
        core.updates.emit(&core.id, changed);
    }
    Ok(())
}

/// Whether no watcher may be started: there is one, or the vault is disposed.
pub(crate) fn blocked(vault: &UnityProjectVault) -> bool {
    vault.has_watcher() || vault.0.core.disposed.get()
}

pub(super) async fn start_watch(
    vault: UnityProjectVault,
    debounce_ms: f64,
) -> Result<(), AppError> {
    if vault.0.variant == Variant::SelfVault {
        return self_vault::start_watch(vault, debounce_ms).await;
    }
    // After `dispose()` a watcher would never be stopped.
    if blocked(&vault) {
        return Ok(());
    }
    let held = vault.clone();
    let on_batch: OnBatch = Rc::new(move |paths| Box::pin(ingest(held.clone(), paths)));
    let root = vault.0.core.root_path.clone();
    let watching = Watching(Rc::new(vec![watcher(&vault, root, debounce_ms, on_batch)]));
    *vault.0.watcher.borrow_mut() = Some(watching.clone());
    start(watching.start()).await;
    Ok(())
}

pub(super) async fn stop_watch(vault: UnityProjectVault) {
    let watching = vault.0.watcher.borrow().clone();
    if let Some(watching) = watching {
        start(watching.stop()).await;
        *vault.0.watcher.borrow_mut() = None;
    }
}
