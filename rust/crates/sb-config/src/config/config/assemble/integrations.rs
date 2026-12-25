//! The vault, the external MCP servers and Obsidian.

use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::Fields;
use crate::config::config_types::types::integrations::{
    McpServerConfigEntry, ObsidianConfig, VaultConfig, VaultSelfConfig,
};

/// A nested section of the parsed record.
fn section(f: &Fields, key: &str) -> Fields {
    Fields(
        f.0.get(key)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
    )
}

pub(super) fn vault(f: &Fields) -> VaultConfig {
    let vault = section(f, "vault");
    VaultConfig {
        enabled: vault.flag("enabled"),
        write_hook_budget_ms: vault.num("writeHookBudgetMs"),
        debounce_ms: vault.num("debounceMs"),
        self_vault: VaultSelfConfig {
            enabled: section(&vault, "self").flag("enabled"),
        },
    }
}

fn server(entry: &Object) -> McpServerConfigEntry {
    let text = |key: &str| {
        entry
            .get(key)
            .and_then(Value::as_str)
            .cloned()
            .unwrap_or_else(JsString::new)
    };
    McpServerConfigEntry {
        name: text("name"),
        command: text("command"),
        args: entry
            .get("args")
            .and_then(Value::as_array)
            .map(|args| args.iter().filter_map(Value::as_str).cloned().collect())
            .unwrap_or_default(),
        env: entry
            .get("env")
            .and_then(Value::as_object)
            .map(|env| {
                env.iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.clone())))
                    .collect()
            })
            .unwrap_or_default(),
        startup_timeout_ms: entry
            .get("startupTimeoutMs")
            .and_then(Value::as_number)
            .unwrap_or_default(),
        enabled: entry
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or_default(),
    }
}

pub(super) fn mcp_servers(f: &Fields) -> Vec<McpServerConfigEntry> {
    f.0.get("mcpServers")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_object)
                .map(server)
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn obsidian(f: &Fields) -> ObsidianConfig {
    let obsidian = section(f, "obsidian");
    ObsidianConfig {
        enabled: obsidian.flag("enabled"),
        api_url: obsidian.str("apiUrl"),
        api_key: obsidian.str("apiKey"),
        vault_path: obsidian.str("vaultPath"),
        cert_path: obsidian.0.get("certPath").map(|_| obsidian.opt("certPath")),
    }
}
