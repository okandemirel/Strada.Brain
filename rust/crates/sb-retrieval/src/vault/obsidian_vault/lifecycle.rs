//! `init`, `dispose`.

use sb_contracts::AppError;
use sb_rt::{set_immediate, start};

use super::super::node;
use super::super::unity_project_vault::wait_for_init;
use super::super::vault_core::{info, warn};
use super::{ObsidianVault, index_engine};

/// `init()`: a call while an index pass runs joins it.
pub(super) async fn init(vault: ObsidianVault) -> Result<(), AppError> {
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

async fn init_once(vault: ObsidianVault) -> Result<(), AppError> {
    let core = &vault.0.core;
    if core.disposed.get() {
        return Ok(());
    }
    let dir = node::join(&[&core.root_path, ".strada/vault/codebase"]);
    let made = node::make_dirs(&dir);
    // `mkdir` is answered in a later turn of the loop: what started this vault goes on first.
    set_immediate().await;
    made?;
    core.store.migrate()?;
    // Say once whether vectors are built, and re-embed a lexically built index when a semantic
    // store arrives.
    let semantic = core.adapter.is_semantic();
    let reconciled = core.store.reconcile_embedding_mode(semantic)?;
    if !semantic {
        info(&format!(
            "[obsidian-vault {}] vector store is non-semantic: notes are indexed lexically only (FTS/BM25); no embeddings are computed or stored",
            core.id
        ));
    } else if reconciled.previous.as_deref() == Some("lexical") {
        info(&format!(
            "[obsidian-vault {}] embedding mode changed lexical -> semantic: reset the stored hash of {} note(s) so every chunk is embedded on this index pass",
            core.id,
            sb_js::number::number_to_string(reconciled.reset_files)
        ));
    }

    let healthy = start(vault.0.client.clone().health_check()).await;
    if !healthy {
        // The original puts the client object into the text.
        warn(
            &format!(
                "[obsidian-vault {}] Obsidian API unreachable at [object Object]",
                core.id
            ),
            None,
        );
    }
    // The health check can take the full request timeout.
    if core.disposed.get() {
        return Ok(());
    }
    start(index_engine::full_index(vault.clone())).await
}

/// Stops a running index pass at its next note before the store closes.
pub(super) async fn dispose(vault: ObsidianVault) -> Result<(), AppError> {
    let core = vault.0.core.clone();
    core.disposed.set(true);
    let held = core.clone();
    start(async move { wait_for_init(&held).await }).await;
    core.store.close()?;
    start(vault.0.client.close()).await;
    Ok(())
}
