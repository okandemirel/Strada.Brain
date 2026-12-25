//! `agents/tools/vault-sync-tool.ts`.

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;
use sb_js::json::Object;
use sb_js::number::number_to_string;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::start;

use super::js::{fail, join, ok, schema, to_js_string, truthy};
use super::vault_not_found::vault_not_found;
use super::vault_status_tool::resolve_untyped;

/// `VaultSyncTool`.
pub struct VaultSyncTool {
    registry: VaultRegistry,
}

impl VaultSyncTool {
    pub fn new(registry: VaultRegistry) -> Self {
        Self { registry }
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for VaultSyncTool {
    fn name(&self) -> String {
        "vault_sync".to_owned()
    }

    fn description(&self) -> String {
        "Reindex changed files in a vault.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"vaultId":{"type":"string","description":"Vault ID to sync"}},"required":["vaultId"]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let Some(vault_id) = input.get("vaultId").filter(|id| truthy(Some(*id))) else {
            return Ok(fail("Missing required parameter: vaultId"));
        };
        let Some(vault) = resolve_untyped(&self.registry, vault_id)? else {
            return Ok(fail(vault_not_found(
                &to_js_string(vault_id)?,
                &self.registry.registered_ids(),
            )));
        };
        let synced = start(async move { vault.sync().await }).await?;
        // "0 file(s) reindexed" alone read as "index is current" while the paths
        // whose reindex failed kept serving their old rows (vault-intelligence#6).
        let head = join(&[&JsString::from("sync "), &to_js_string(vault_id)?]);
        let changed = number_to_string(synced.changed);
        let took = number_to_string(synced.duration_ms);
        if synced.failed > 0.0 {
            let rest = format!(
                ": {changed} file(s) reindexed, {} path(s) failed to reindex in {took}ms; \
                 those keep their previous index content (the daemon log names each one)",
                number_to_string(synced.failed)
            );
            return Ok(fail(join(&[&head, &rest.as_str().into()])));
        }
        let rest = format!(": {changed} file(s) reindexed in {took}ms");
        Ok(ok(join(&[&head, &rest.as_str().into()])))
    }
}

impl ITool for VaultSyncTool {}
