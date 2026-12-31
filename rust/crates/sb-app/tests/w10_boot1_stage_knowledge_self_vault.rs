//! `src/core/bootstrap-stages/stage-knowledge-self-vault.test.ts`: SelfVault is registered at
//! boot and indexed in the background.

#![allow(clippy::unwrap_used)]

#[path = "w10_boot1b_support/vaults.rs"]
mod vaults;
mod w10_boot1b_support;

use std::rc::Rc;

use sb_app::core::bootstrap_stages::stage_knowledge::{
    InitSelfVaultInput, VaultStartup, init_self_vault_from_bootstrap,
};
use sb_contracts::vault::vault_registry::VaultInitStatus;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use vaults::{Spy, Watches, embedding, store, system};
use w10_boot1b_support::{TempDir, run, within};

const ID: &str = "self:strada-brain";

fn startup(
    registry: &VaultRegistry,
    dir: &TempDir,
    spy: &Rc<Spy>,
    self_enabled: Option<bool>,
) -> Option<VaultStartup> {
    let watches: Rc<Watches> = Rc::default();
    init_self_vault_from_bootstrap(InitSelfVaultInput {
        self_enabled,
        debounce_ms: Some(25.0),
        vault_registry: registry.clone(),
        embedding: embedding(),
        vector_store: store(None),
        repo_root: dir.path(),
        system: system(&watches),
        build: spy.own_source(),
    })
    .unwrap()
}

fn status(registry: &VaultRegistry) -> VaultInitStatus {
    registry.init_state(ID).unwrap().status
}

#[test]
fn init_self_vault_from_bootstrap_returns_while_the_initial_index_is_still_running_and_starts_watching_once_it_finishes()
 {
    run(async {
        let dir = TempDir::new().unwrap();
        let (registry, spy) = (VaultRegistry::new(), Spy::held());
        let startup = startup(&registry, &dir, &spy, None).expect("a startup");

        assert!(std::ptr::addr_eq(
            Rc::as_ptr(&registry.get(ID).unwrap()),
            Rc::as_ptr(&startup.vault)
        ));
        assert_eq!(status(&registry), VaultInitStatus::Indexing);
        assert!(spy.watched.borrow().is_empty());

        spy.settle(Ok(()));
        assert!(within("ready", startup.ready.into_future()).await);
        assert_eq!(*spy.watched.borrow(), [Some(25.0)]);
        assert_eq!(status(&registry), VaultInitStatus::Ready);
        registry.dispose_all().await;
    });
}

#[test]
fn init_self_vault_from_bootstrap_reports_an_index_failure_through_the_registry_instead_of_throwing_into_boot()
 {
    run(async {
        let dir = TempDir::new().unwrap();
        let (registry, spy) = (VaultRegistry::new(), Spy::held());
        let startup = startup(&registry, &dir, &spy, None).unwrap();
        spy.settle(Err("disk went away"));

        assert!(!within("ready", startup.ready.into_future()).await);
        assert!(spy.watched.borrow().is_empty());
        assert_eq!(status(&registry), VaultInitStatus::Error);
        registry.dispose_all().await;
    });
}

#[test]
fn init_self_vault_from_bootstrap_does_not_start_watchers_when_shutdown_disposes_the_vault_mid_index()
 {
    run(async {
        let dir = TempDir::new().unwrap();
        let (registry, spy) = (VaultRegistry::new(), Spy::held());
        let startup = startup(&registry, &dir, &spy, None).unwrap();
        let disposed = registry.clone();
        within("dispose_all", async move { disposed.dispose_all().await }).await;
        spy.settle(Ok(()));

        assert!(!within("ready", startup.ready.into_future()).await);
        assert!(spy.watched.borrow().is_empty());
    });
}

#[test]
fn init_self_vault_from_bootstrap_skips_the_vault_entirely_when_self_enabled_is_false() {
    run(async {
        let dir = TempDir::new().unwrap();
        let (registry, spy) = (VaultRegistry::new(), Spy::open());
        assert!(startup(&registry, &dir, &spy, Some(false)).is_none());
        assert!(registry.registered_ids().is_empty());
        assert_eq!(spy.built.get(), 0);
    });
}
