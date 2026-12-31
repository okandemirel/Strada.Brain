//! `src/core/bootstrap-stages/stage-knowledge-background-vaults.test.ts`: the Unity project
//! vault and the Obsidian vault are registered at boot and indexed in the background.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

#[path = "w10_boot1b_support/vaults.rs"]
mod vaults;
mod w10_boot1b_support;

use std::rc::Rc;

use sb_app::core::bootstrap_stages::stage_knowledge::{
    InitObsidianVaultInput, InitVaultsInput, VaultStartup, init_obsidian_vault_from_bootstrap,
    init_vaults_from_bootstrap,
};
use sb_config::config::config_types::types::integrations::ObsidianConfig;
use sb_contracts::vault::vault_registry::VaultInitStatus;
use sb_net::net::Client;
use sb_retrieval::vault::obsidian_client::NetTransport;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_sqlite::Db;
use vaults::{Spy, Watches, embedding, store, system};
use w10_boot1b_support::{TempDir, run, within};

fn unity_project(dir: &TempDir) -> String {
    for name in ["Assets", "ProjectSettings", "Packages"] {
        std::fs::create_dir_all(dir.join(name)).unwrap();
    }
    std::fs::write(
        dir.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.0f1\n",
    )
    .unwrap();
    std::fs::write(dir.join("Packages/manifest.json"), "{}\n").unwrap();
    dir.path()
}

async fn unity(
    registry: &VaultRegistry,
    project: String,
    spy: &Rc<Spy>,
    watches: &Rc<Watches>,
) -> VaultStartup {
    let input = InitVaultsInput {
        enabled: true,
        debounce_ms: Some(25.0),
        unity_project_path: Some(project),
        vault_registry: registry.clone(),
        embedding: embedding(),
        vector_store: store(None),
        system: system(watches),
        build: spy.unity(),
    };
    within("boot returns", init_vaults_from_bootstrap(input))
        .await
        .unwrap()
        .expect("a startup")
}

fn state(registry: &VaultRegistry, id: &str) -> (VaultInitStatus, Option<String>) {
    let state = registry.init_state(id).unwrap();
    (state.status, state.error)
}

#[test]
fn init_vaults_from_bootstrap_unity_project_vault_returns_while_the_initial_index_is_still_running_and_starts_watching_once_it_finishes()
 {
    run(async {
        let dir = TempDir::new().unwrap();
        let (registry, spy, watches) = (VaultRegistry::new(), Spy::held(), Rc::default());
        let startup = unity(&registry, unity_project(&dir), &spy, &watches).await;

        let id = startup.vault.id().to_string();
        assert!(std::ptr::addr_eq(
            Rc::as_ptr(&registry.get(&id).unwrap()),
            Rc::as_ptr(&startup.vault)
        ));
        assert_eq!(state(&registry, &id), (VaultInitStatus::Indexing, None));
        assert!(spy.watched.borrow().is_empty());

        spy.settle(Ok(()));
        assert!(within("ready", startup.ready.into_future()).await);
        assert_eq!(*spy.watched.borrow(), [Some(25.0)]);
        assert_eq!(state(&registry, &id), (VaultInitStatus::Ready, None));
        registry.dispose_all().await;
    });
}

#[test]
fn init_vaults_from_bootstrap_unity_project_vault_does_not_start_watchers_when_shutdown_disposes_the_vault_mid_index()
 {
    run(async {
        let dir = TempDir::new().unwrap();
        let (registry, spy, watches) = (VaultRegistry::new(), Spy::held(), Rc::default());
        let startup = unity(&registry, unity_project(&dir), &spy, &watches).await;

        let disposed = registry.clone();
        within("dispose_all", async move { disposed.dispose_all().await }).await;
        spy.settle(Ok(()));

        assert!(!within("ready", startup.ready.into_future()).await);
        assert!(spy.watched.borrow().is_empty());
    });
}

#[test]
fn init_vaults_from_bootstrap_unity_project_vault_reports_an_index_failure_through_the_registry_instead_of_throwing_into_boot()
 {
    run(async {
        let dir = TempDir::new().unwrap();
        let (registry, spy, watches) = (VaultRegistry::new(), Spy::held(), Rc::default());
        let startup = unity(&registry, unity_project(&dir), &spy, &watches).await;
        spy.settle(Err("disk went away"));

        assert!(!within("ready", startup.ready.into_future()).await);
        assert!(spy.watched.borrow().is_empty());
        let id = startup.vault.id().to_string();
        assert_eq!(state(&registry, &id).0, VaultInitStatus::Error);
        registry.dispose_all().await;
    });
}

#[test]
fn init_vaults_from_bootstrap_unity_project_vault_indexes_a_real_project_in_the_background_and_a_shutdown_mid_index_leaves_nothing_running()
 {
    run(async {
        let dir = TempDir::new().unwrap();
        let project = unity_project(&dir);
        for i in 0..20 {
            std::fs::write(
                dir.join(&format!("Assets/S{i}.cs")),
                format!("public class S{i} {{}}\n"),
            )
            .unwrap();
        }
        let registry = VaultRegistry::new();
        let watches: Rc<Watches> = Rc::default();
        // The product's vault, unwrapped.
        let input = InitVaultsInput {
            enabled: true,
            debounce_ms: Some(25.0),
            unity_project_path: Some(project),
            vault_registry: registry.clone(),
            embedding: embedding(),
            vector_store: store(None),
            system: system(&watches),
            build: sb_app::core::bootstrap_stages::stage_knowledge::build_unity_vault(),
        };
        // Awaited in place: a polled wait would give the small index time to finish.
        let startup = init_vaults_from_bootstrap(input).await.unwrap().unwrap();
        let disposed = registry.clone();
        within("dispose_all", async move { disposed.dispose_all().await }).await;

        assert!(!within("ready", startup.ready.into_future()).await);
        assert_eq!(watches.0.get(), 0, "a watcher was started");
    });
}

fn obsidian_config(vault_path: String, enabled: bool) -> ObsidianConfig {
    let mut config = w10_boot1b_support::config(&[]).obsidian;
    config.enabled = enabled;
    config.api_url = "http://127.0.0.1:1".to_owned();
    config.api_key = "test".to_owned();
    config.vault_path = vault_path;
    config
}

async fn obsidian(
    registry: &VaultRegistry,
    config: ObsidianConfig,
    spy: &Rc<Spy>,
) -> Option<VaultStartup> {
    let input = InitObsidianVaultInput {
        obsidian: Some(config),
        vault_registry: registry.clone(),
        embedding: embedding(),
        vector_store: store(None),
        db: Db::spawn().unwrap(),
        transport: Rc::new(NetTransport(Rc::new(Client::global()))),
        build: spy.obsidian(),
    };
    within("boot returns", async move {
        init_obsidian_vault_from_bootstrap(input)
    })
    .await
    .unwrap()
}

#[test]
fn init_obsidian_vault_from_bootstrap_returns_while_the_health_check_and_initial_index_are_still_running()
 {
    run(async {
        let dir = TempDir::new().unwrap();
        let (registry, spy) = (VaultRegistry::new(), Spy::held());
        let startup = obsidian(&registry, obsidian_config(dir.path(), true), &spy)
            .await
            .expect("a startup");

        let id = startup.vault.id().to_string();
        assert!(std::ptr::addr_eq(
            Rc::as_ptr(&registry.get(&id).unwrap()),
            Rc::as_ptr(&startup.vault)
        ));
        assert_eq!(state(&registry, &id), (VaultInitStatus::Indexing, None));

        spy.settle(Ok(()));
        assert!(within("ready", startup.ready.into_future()).await);
        assert_eq!(state(&registry, &id), (VaultInitStatus::Ready, None));
        registry.dispose_all().await;
    });
}

#[test]
fn init_obsidian_vault_from_bootstrap_settles_as_not_ready_when_shutdown_disposes_the_vault_mid_index()
 {
    run(async {
        let dir = TempDir::new().unwrap();
        let (registry, spy) = (VaultRegistry::new(), Spy::held());
        let startup = obsidian(&registry, obsidian_config(dir.path(), true), &spy)
            .await
            .unwrap();
        let disposed = registry.clone();
        within("dispose_all", async move { disposed.dispose_all().await }).await;
        spy.settle(Ok(()));
        assert!(!within("ready", startup.ready.into_future()).await);
    });
}

#[test]
fn init_obsidian_vault_from_bootstrap_is_a_no_op_when_obsidian_is_disabled() {
    run(async {
        let dir = TempDir::new().unwrap();
        let (registry, spy) = (VaultRegistry::new(), Spy::open());
        let startup = obsidian(&registry, obsidian_config(dir.path(), false), &spy).await;
        assert!(startup.is_none());
        assert!(registry.registered_ids().is_empty());
        assert_eq!(spy.built.get(), 0);
    });
}
