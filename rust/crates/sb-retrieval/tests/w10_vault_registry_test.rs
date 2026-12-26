//! `tests/vault/vault-registry.test.ts`: the case no earlier test asserts whole.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod w4;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::vault::vault_interface::IVault;
use sb_contracts::{AppError, LocalFuture};
use sb_retrieval::vault::vault_registry::{VaultFactory, VaultRegistry};
use sb_rt::run;
use w4::vaults::*;

struct Factory {
    allowed: String,
    calls: Rc<RefCell<Vec<String>>>,
}

impl VaultFactory for Factory {
    fn create_vault(
        &self,
        root_path: String,
    ) -> LocalFuture<'static, Result<Rc<dyn IVault>, AppError>> {
        self.calls.borrow_mut().push(root_path.clone());
        let mut deps = unity_deps(
            &Folder::new(),
            "created",
            &Embedding::new(),
            &Vectors::new(true),
        );
        deps.root_path = root_path;
        let vault = sb_retrieval::vault::unity_project_vault::UnityProjectVault::new(deps);
        Box::pin(async move { vault.map(|v| Rc::new(v) as Rc<dyn IVault>) })
    }

    fn allowed_root_paths(&self) -> Option<Vec<String>> {
        Some(vec![self.allowed.clone()])
    }
}

#[test]
fn validates_runtime_created_vault_roots_against_the_allowed_roots() {
    let allowed = Folder::new();
    let outside = Folder::new();
    run(async move {
        let registry = VaultRegistry::new();
        let calls = Rc::new(RefCell::new(Vec::new()));
        registry.set_factory(Rc::new(Factory {
            allowed: allowed.root.clone(),
            calls: calls.clone(),
        }));
        let refused = async |root: &str| match registry.create_and_register(root).await {
            Ok(vault) => panic!("made a vault at {}", vault.root_path()),
            Err(error) => error.message.to_lowercase(),
        };
        assert!(refused("relative/path").await.contains("absolute"));
        assert!(
            refused(&outside.root)
                .await
                .contains("allowed project roots")
        );
        registry.create_and_register(&allowed.root).await.unwrap();
        // `Folder` names itself by its real path.
        assert_eq!(*calls.borrow(), std::slice::from_ref(&allowed.root));
        assert!(registry.get("created").is_some());
        registry.dispose_all().await;
    })
    .unwrap();
}
