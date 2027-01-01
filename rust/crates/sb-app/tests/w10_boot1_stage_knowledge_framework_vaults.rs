//! `src/core/bootstrap-stages/stage-knowledge-framework-vaults.test.ts`: which codebases, under
//! which scope, and where their index lives.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

#[path = "w10_boot1b_support/vaults.rs"]
mod vaults;
mod w10_boot1b_support;

use std::path::Path;
use std::rc::Rc;

use sb_app::core::bootstrap_stages::stage_knowledge::{
    InitFrameworkVaultsInput, VaultStartup, build_unity_vault, init_framework_vaults_from_bootstrap,
};
use sb_config::config::strada_deps::{
    StradaDepInstallSource, StradaDepsStatus, StradaFrameworkCheckout,
};
use sb_retrieval::vault::framework_vault_targets::{
    FrameworkTargetState, FrameworkVaultTarget, framework_vault_targets,
};
use sb_retrieval::vault::vault_registry::VaultRegistry;
use vaults::{Watches, embedding, store, system};
use w10_boot1b_support::{TempDir, run, within};

fn framework_package(root: &str) -> String {
    for folder in ["Runtime", "docs"] {
        std::fs::create_dir_all(format!("{root}/{folder}")).unwrap();
    }
    for (file, text) in [
        (
            "Runtime/Service.cs",
            "namespace Fw { public class Service {} }\n",
        ),
        ("docs/sprint-report.md", "# a run's notes\n"),
        ("README.md", "# Framework\n"),
    ] {
        std::fs::write(format!("{root}/{file}"), text).unwrap();
    }
    root.to_owned()
}

fn files_under(dir: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut folders = vec![Path::new(dir).to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let below = path.strip_prefix(dir).unwrap().to_str().unwrap();
                out.push(below.replace('\\', "/"));
            }
        }
    }
    out.sort();
    out
}

fn build(
    registry: &VaultRegistry,
    targets: Vec<FrameworkVaultTarget>,
    state_root: &str,
    watches: &Rc<Watches>,
) -> Vec<VaultStartup> {
    init_framework_vaults_from_bootstrap(InitFrameworkVaultsInput {
        targets,
        vault_registry: registry.clone(),
        embedding: embedding(),
        create_vector_store: Box::new(|| store(Some(false))),
        debounce_ms: Some(25.0),
        state_root: state_root.to_owned(),
        system: system(watches),
        build: build_unity_vault(),
    })
    .unwrap()
}

async fn all_ready(startups: &[VaultStartup]) -> Vec<bool> {
    let mut ready = Vec::new();
    for startup in startups {
        ready.push(within("ready", startup.ready.clone().into_future()).await);
    }
    ready
}

#[test]
fn init_framework_vaults_from_bootstrap_indexes_the_installed_copy_and_the_upstream_checkout_within_their_scope_keeping_each_index_under_the_app_home()
 {
    run(async {
        let project = TempDir::new().unwrap();
        let beside = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();
        let vendored_core = framework_package(&project.join("Packages/Submodules/Strada.Core"));
        let modules_checkout = framework_package(&beside.join("Strada.Modules"));
        let state_root = home.join("app-home/vaults/framework");
        let deps = StradaDepsStatus {
            core_installed: true,
            core_path: Some(vendored_core.as_str().into()),
            modules_checkout: Some(StradaFrameworkCheckout {
                path: modules_checkout.clone(),
                source: StradaDepInstallSource::SiblingCheckout,
                version: "1.0.0".into(),
                commit: Some("abc1234".to_owned()),
            }),
            ..StradaDepsStatus::default()
        };
        let registry = VaultRegistry::new();
        let watches: Rc<Watches> = Rc::default();

        let startups = build(
            &registry,
            framework_vault_targets(Some(&deps), None),
            &state_root,
            &watches,
        );
        assert_eq!(all_ready(&startups).await, [true, true]);

        let by_name: Vec<_> = registry
            .registered()
            .into_iter()
            .map(|v| (registry.name(&v.id().to_string()).unwrap(), v))
            .collect();
        let mut names: Vec<&str> = by_name.iter().map(|(n, _)| n.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["Strada.Core", "Strada.Modules"]);
        for (_, vault) in &by_name {
            // The scope reached the vault: the run's notes are not the framework.
            let mut paths: Vec<String> = vault
                .list_files()
                .unwrap()
                .into_iter()
                .map(|f| f.path)
                .collect();
            paths.sort();
            assert_eq!(paths, ["README.md", "Runtime/Service.cs"]);
        }

        // Nothing of the index inside either package folder ...
        let package = ["README.md", "Runtime/Service.cs", "docs/sprint-report.md"];
        assert_eq!(files_under(&vendored_core), package);
        assert_eq!(files_under(&modules_checkout), package);
        // ... and one index per package under the app home.
        let indexes: Vec<String> = files_under(&state_root)
            .into_iter()
            .filter(|f| f.ends_with("/index.db"))
            .collect();
        assert_eq!(indexes.len(), 2, "{indexes:?}");
        assert!(indexes.iter().any(|f| f.starts_with("Strada.Core-")));
        assert!(indexes.iter().any(|f| f.starts_with("Strada.Modules-")));
        registry.dispose_all().await;
    });
}

#[test]
fn init_framework_vaults_from_bootstrap_skips_a_root_that_is_not_on_disk_and_a_vault_that_is_already_registered()
 {
    run(async {
        let dir = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();
        let root = framework_package(&dir.join("Strada.Core"));
        let target = |name: &str, root_path: String| FrameworkVaultTarget {
            name: name.to_owned(),
            root_path,
            state: Some(FrameworkTargetState::Available),
            include_path: None,
        };
        let registry = VaultRegistry::new();
        let watches: Rc<Watches> = Rc::default();
        let state_root = home.join("vaults");

        let first = build(
            &registry,
            vec![
                target("Strada.Core", root.clone()),
                target("Strada.Modules", dir.join("missing")),
            ],
            &state_root,
            &watches,
        );
        let again = build(
            &registry,
            vec![target("Strada.Core", root.clone())],
            &state_root,
            &watches,
        );
        all_ready(&first).await;

        assert_eq!(first.len(), 1);
        assert!(again.is_empty());
        assert_eq!(registry.registered_ids().len(), 1);
        assert!(!Path::new(&format!("{root}/.strada")).exists());
        registry.dispose_all().await;
    });
}
