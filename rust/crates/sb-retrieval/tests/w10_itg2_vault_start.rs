//! Where a vault's `init` lets go of the loop: `await mkdir(...)` is answered in a later turn, so
//! whatever the caller's turn still holds goes first, and only then is the index opened and the
//! vector store asked what it is.

#![cfg(unix)]
#![allow(clippy::unwrap_used)]

mod w4;

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::vault::vault_interface::{IVault, VaultId};
use sb_js::json::Value;
use sb_retrieval::vault::embedding_adapter::{VectorHit, VectorStore};
use sb_retrieval::vault::obsidian_client::{NetTransport, ObsidianApiConfig};
use sb_retrieval::vault::obsidian_vault::{ObsidianVault, ObsidianVaultDeps};
use sb_retrieval::vault::unity_project_vault::{UnityProjectVault, UnityVaultDeps};
use sb_rt::{run, start, yield_now};
use sb_sqlite::Db;
use w4::vaults::*;

/// A store that keeps whether it was asked if it is semantic.
struct Asked(Rc<Cell<bool>>);

impl VectorStore for Asked {
    fn add(&self, _: Vec<f32>, _: Value) -> Result<f64, AppError> {
        Ok(1.0)
    }

    fn remove(&self, _: f64) -> Result<(), AppError> {
        Ok(())
    }

    fn search(&self, _: Vec<f32>, _: f64) -> Result<Vec<VectorHit>, AppError> {
        Ok(Vec::new())
    }

    fn clear(&self) -> Result<(), AppError> {
        Ok(())
    }

    fn semantic(&self) -> Option<bool> {
        self.0.set(true);
        Some(false)
    }
}

async fn starts_after_this_turn(vault: Rc<dyn IVault>, asked: Rc<Cell<bool>>) {
    let starting = vault.clone();
    let init = start(async move { starting.init().await });
    for _ in 0..50 {
        yield_now().await;
    }
    assert!(!asked.get(), "the index was opened in the caller's turn");
    init.await.unwrap();
    assert!(asked.get());
    vault.dispose().await.unwrap();
}

#[test]
fn a_project_vault_opens_its_index_in_a_later_turn() {
    run(async move {
        let folder = Folder::new();
        let asked = Rc::new(Cell::new(false));
        let vault = UnityProjectVault::new(UnityVaultDeps {
            id: "generic:test".to_owned(),
            root_path: folder.root.clone(),
            embedding: Rc::new(Provider(Embedding::new())),
            vector_store: Rc::new(Asked(asked.clone())),
            include_path: None,
            state_dir: None,
            db: Db::spawn().unwrap(),
            watch_backend: None,
        })
        .unwrap();
        starts_after_this_turn(Rc::new(vault), asked).await;
    })
    .unwrap();
}

#[test]
fn an_obsidian_vault_opens_its_index_in_a_later_turn() {
    run(async move {
        let folder = Folder::new();
        let asked = Rc::new(Cell::new(false));
        let vault = ObsidianVault::new(ObsidianVaultDeps {
            id: VaultId::from("obsidian:test".to_owned()),
            root_path: folder.root.clone(),
            embedding: Rc::new(Provider(Embedding::new())),
            vector_store: Rc::new(Asked(asked.clone())),
            obsidian: ObsidianApiConfig {
                api_url: "http://127.0.0.1:9".to_owned(),
                api_key: "test".to_owned(),
                cert_path: None,
                request_timeout_ms: None,
            },
            db: Db::spawn().unwrap(),
            transport: Rc::new(NetTransport(Rc::new(Api::Offline))),
        })
        .unwrap();
        starts_after_this_turn(Rc::new(vault), asked).await;
    })
    .unwrap();
}
