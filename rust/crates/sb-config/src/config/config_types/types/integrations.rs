//! External MCP servers, the codebase vault and Obsidian.

use sb_js::JsString;

/// One external MCP server Strada starts. `env` is the only environment it receives beyond a
/// default-deny allowlist. The text comes from a JSON file, so it is kept in UTF-16 units.
#[derive(Clone, Debug, PartialEq)]
pub struct McpServerConfigEntry {
    pub name: JsString,
    pub command: JsString,
    pub args: Vec<JsString>,
    /// In the order a JavaScript object lists them.
    pub env: Vec<(JsString, JsString)>,
    pub startup_timeout_ms: f64,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VaultSelfConfig {
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VaultConfig {
    pub enabled: bool,
    pub write_hook_budget_ms: f64,
    pub debounce_ms: f64,
    pub self_vault: VaultSelfConfig,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ObsidianConfig {
    pub enabled: bool,
    pub api_url: String,
    pub api_key: String,
    pub vault_path: String,
    /// The outer `None` is a record without the key at all, which the dump keeps apart from
    /// a key that holds `undefined`.
    pub cert_path: Option<Option<String>>,
}
