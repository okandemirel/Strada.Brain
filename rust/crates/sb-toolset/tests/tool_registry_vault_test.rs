//! `core/tool-registry.vault.test.ts`.

#![allow(clippy::unwrap_used)]

mod common;

use common::Rig;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_toolset::core::tool_registry::ToolRegistryOptions;

#[test]
fn registers_vault_and_obsidian_tools_before_initialize_resolves() {
    let world = Rig::new("vault");
    let registry = world.registry();
    let config = world.config();
    sb_rt::run(async move {
        let options = ToolRegistryOptions {
            vault_registry: Some(VaultRegistry::new()),
            ..ToolRegistryOptions::default()
        };
        registry.initialize(&config, options).await.unwrap();

        for name in [
            "vault_init",
            "vault_sync",
            "vault_status",
            "vault_search",
            "vault_graph_explore",
            "vault_write_note",
            "obsidian_search",
            "obsidian_append",
        ] {
            assert!(registry.has(name), "{name}");
        }
    })
    .unwrap();
}
