//! `tests/vault/stage-knowledge-vault.test.ts`.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

#[path = "w10_boot1b_support/vaults.rs"]
mod vaults;
mod w10_boot1b_support;

use std::path::{Path, PathBuf};
use std::rc::Rc;

use sb_app::core::bootstrap_stages::stage_knowledge::{
    InitObsidianVaultInput, InitSelfVaultInput, InitVaultsInput,
    init_obsidian_vault_from_bootstrap, init_self_vault_from_bootstrap, init_vaults_from_bootstrap,
};
use sb_net::net::Client;
use sb_retrieval::vault::obsidian_client::NetTransport;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_sqlite::Db;
use vaults::{Spy, Watches, embedding, store, system};
use w10_boot1b_support::{TempDir, config, run, within};

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn vaults_input(
    enabled: bool,
    registry: &VaultRegistry,
    project: Option<String>,
    spy: &Rc<Spy>,
) -> InitVaultsInput {
    let watches: Rc<Watches> = Rc::default();
    InitVaultsInput {
        enabled,
        debounce_ms: Some(100.0),
        unity_project_path: project,
        vault_registry: registry.clone(),
        embedding: embedding(),
        vector_store: store(None),
        system: system(&watches),
        build: spy.unity(),
    }
}

#[test]
fn stage_knowledge_vault_init_registers_a_unity_project_vault_when_enabled_project_detected() {
    run(async {
        let dir = TempDir::new().unwrap();
        let fixture =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures/unity-mini");
        copy_tree(&fixture, Path::new(&dir.path()));
        let (registry, spy) = (VaultRegistry::new(), Spy::open());

        let input = vaults_input(true, &registry, Some(dir.path()), &spy);
        let startup = within("boot returns", init_vaults_from_bootstrap(input))
            .await
            .unwrap()
            .expect("a startup");

        assert!(within("ready", startup.ready.into_future()).await);
        assert!(!startup.vault.list_files().unwrap().is_empty());
        let id = startup.vault.id().to_string();
        assert_eq!(registry.registered_ids().len(), 1);
        assert!(registry.init_state(&id).is_some(), "the init is tracked");
        assert_eq!(spy.built.get(), 1);
        assert_eq!(*spy.watched.borrow(), [Some(100.0)]);
        startup.vault.dispose().await.unwrap();
    });
}

#[test]
fn stage_knowledge_vault_init_is_a_no_op_when_disabled() {
    run(async {
        let (registry, spy) = (VaultRegistry::new(), Spy::open());
        let input = vaults_input(false, &registry, None, &spy);
        assert!(init_vaults_from_bootstrap(input).await.unwrap().is_none());
        assert!(registry.registered_ids().is_empty());
        assert_eq!(spy.built.get(), 0);
    });
}

#[test]
fn stage_knowledge_vault_init_starts_self_vault_watcher_when_self_vault_is_enabled() {
    run(async {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.ts"), "export const a = 1;").unwrap();
        let (registry, spy) = (VaultRegistry::new(), Spy::open());
        let watches: Rc<Watches> = Rc::default();

        let startup = init_self_vault_from_bootstrap(InitSelfVaultInput {
            self_enabled: Some(true),
            debounce_ms: None,
            vault_registry: registry.clone(),
            embedding: embedding(),
            vector_store: store(None),
            repo_root: dir.path(),
            system: system(&watches),
            build: spy.own_source(),
        })
        .unwrap()
        .expect("a startup");

        assert!(within("ready", startup.ready.into_future()).await);
        assert_eq!(registry.registered_ids().len(), 1);
        assert!(registry.init_state("self:strada-brain").is_some());
        assert_eq!(spy.watched.borrow().len(), 1);
        startup.vault.dispose().await.unwrap();
    });
}

#[test]
fn stage_knowledge_vault_init_registers_obsidian_vault_from_obsidian_config() {
    run(async {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.join("Note.md"), "# Note").unwrap();
        let (registry, spy) = (VaultRegistry::new(), Spy::open());
        // Nothing listens on the discard port: the API is offline.
        let mut obsidian = config(&[]).obsidian;
        obsidian.enabled = true;
        obsidian.api_url = "http://127.0.0.1:9".to_owned();
        obsidian.api_key = "test".to_owned();
        obsidian.vault_path = dir.path();

        let startup = init_obsidian_vault_from_bootstrap(InitObsidianVaultInput {
            obsidian: Some(obsidian),
            vault_registry: registry.clone(),
            embedding: embedding(),
            vector_store: store(None),
            db: Db::spawn().unwrap(),
            transport: Rc::new(NetTransport(Rc::new(Client::global()))),
            build: spy.obsidian(),
        })
        .unwrap()
        .expect("a startup");

        // Registered before the (background) health check and index finish.
        assert!(within("ready", startup.ready.into_future()).await);
        let paths: Vec<String> = startup
            .vault
            .list_files()
            .unwrap()
            .into_iter()
            .map(|f| f.path)
            .collect();
        assert_eq!(paths, ["Note.md"]);
        assert_eq!(registry.registered_ids().len(), 1);
        assert!(
            registry
                .init_state(&startup.vault.id().to_string())
                .is_some()
        );
        startup.vault.dispose().await.unwrap();
    });
}
