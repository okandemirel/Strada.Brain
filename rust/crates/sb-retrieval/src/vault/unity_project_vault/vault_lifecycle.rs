//! `init`, `sync`, `dispose`.

use std::future::ready;

use sb_contracts::AppError;
use sb_contracts::vault::vault_interface::VaultSyncResult;
use sb_rt::{date_now, set_immediate, start};

use super::super::node;
use super::super::self_vault;
use super::super::vault_core::{VaultCore, info};
use super::{UnityProjectVault, Variant, index_pass};

/// `init()`: a call while an index pass runs joins it.
pub(super) async fn init(vault: UnityProjectVault) -> Result<(), AppError> {
    let core = &vault.0.core;
    let running = core.init_in_flight.borrow().clone();
    if let Some(running) = running {
        return running.await;
    }
    let run = start(init_once(vault.clone()));
    *core.init_in_flight.borrow_mut() = Some(run.clone());
    let outcome = run.await;
    *core.init_in_flight.borrow_mut() = None;
    outcome
}

/// Says once per init whether vectors are built at all, and forces a re-embed when an index
/// built lexically meets a semantic store.
pub(super) fn reconcile_embedding_mode(vault: &UnityProjectVault) -> Result<(), AppError> {
    let core = &vault.0.core;
    let semantic = core.adapter.is_semantic();
    let reconciled = core.store.reconcile_embedding_mode(semantic)?;
    if !semantic {
        info(&format!(
            "[vault {}] vector store is non-semantic: chunks are indexed lexically only (FTS/BM25); no embeddings are computed or stored",
            core.id
        ));
    } else if reconciled.previous.as_deref() == Some("lexical") {
        info(&format!(
            "[vault {}] embedding mode changed lexical -> semantic: reset the stored hash of {} file(s) so every chunk is embedded on this index pass",
            core.id,
            sb_js::number::number_to_string(reconciled.reset_files)
        ));
    }
    Ok(())
}

/// Whether there is nothing to do: disposed, or a watcher already owns freshness.
pub(crate) fn needs_no_init(vault: &UnityProjectVault) -> bool {
    vault.0.core.disposed.get() || (vault.0.initialized.get() && vault.has_watcher())
}

/// `await mkdir(join(stateDir, 'codebase'), { recursive: true }); store.migrate()`.
pub(crate) async fn prepare(vault: &UnityProjectVault) -> Result<(), AppError> {
    let dir = node::join(&[&vault.0.state_dir, "codebase"]);
    let made = ready(node::make_dirs(&dir)).await;
    // Answered by a later turn of the event loop, after what the caller does next.
    set_immediate().await;
    made?;
    vault.0.core.store.migrate()?;
    reconcile_embedding_mode(vault)
}

async fn init_once(vault: UnityProjectVault) -> Result<(), AppError> {
    if vault.0.variant == Variant::SelfVault {
        return self_vault::init_once(vault).await;
    }
    if needs_no_init(&vault) {
        return Ok(());
    }
    prepare(&vault).await?;
    start(index_pass::full_index(vault.clone())).await?;
    // A pass cut short by `dispose()` did not index the tree.
    if !vault.0.core.disposed.get() {
        vault.0.initialized.set(true);
    }
    Ok(())
}

/// Resolves once an in-flight `init()` has settled; never fails.
pub(crate) async fn wait_for_init(core: &VaultCore) {
    let running = core.init_in_flight.borrow().clone();
    match running {
        Some(running) => {
            let _ = running.await;
        }
        None => ready(()).await,
    }
}

async fn wait_for_init_owned(vault: UnityProjectVault) {
    wait_for_init(&vault.0.core).await;
}

pub(super) async fn sync(vault: UnityProjectVault) -> Result<VaultSyncResult, AppError> {
    if vault.0.variant == Variant::SelfVault {
        return self_vault::sync(vault).await;
    }
    start(wait_for_init_owned(vault.clone())).await;
    let started = date_now();
    let pass = start(index_pass::reindex_changed(vault)).await?;
    Ok(sync_result(pass.changed.len(), pass.failed, started))
}

pub(crate) fn sync_result(changed: usize, failed: usize, started: f64) -> VaultSyncResult {
    VaultSyncResult {
        changed: changed as f64,
        failed: failed as f64,
        duration_ms: date_now() - started,
        canvas: None,
    }
}

pub(super) async fn dispose(vault: UnityProjectVault) -> Result<(), AppError> {
    vault.0.core.disposed.set(true);
    start(wait_for_init_owned(vault.clone())).await;
    start(vault.clone().stop_watch()).await;
    Ok(vault.0.core.store.close()?)
}
