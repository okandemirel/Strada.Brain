//! `agents/tools/vault-status-tool.ts`.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::vault::vault_interface::IVault;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::start;

use super::js::{join_with, ok, schema, to_js_string, truthy, type_error};
use super::vault_not_found::vault_not_found;

/// `registry.resolve(requested)` for a `vaultId` nothing has checked the type of. Text goes to
/// the registry. Anything else matches no id and no kind, may still pick one vault by the
/// printed form of a prefix or suffix, and fails where a name is lower-cased.
pub(super) fn resolve_untyped(
    registry: &VaultRegistry,
    requested: &Value,
) -> Result<Option<Rc<dyn IVault>>, AppError> {
    if let Value::String(id) = requested {
        return Ok(registry.resolve_requested(&id.to_string_lossy()));
    }
    let all = registry.registered();
    if !all.is_empty() {
        let printed = to_js_string(requested)?.to_string_lossy();
        let only = |wanted: &dyn Fn(&str) -> bool| {
            let mut found = all.iter().filter(|v| wanted(&v.id()));
            let first = found.next();
            found.next().is_none().then_some(first).flatten().cloned()
        };
        let prefix = format!("{printed}:");
        let suffix = format!(":{printed}");
        let by_prefix = only(&|id| id.starts_with(&prefix));
        if let Some(vault) = by_prefix.or_else(|| only(&|id| id.ends_with(&suffix))) {
            return Ok(Some(vault));
        }
    }
    Err(type_error("requested.toLowerCase is not a function"))
}

/// `VaultStatusTool`.
pub struct VaultStatusTool {
    registry: VaultRegistry,
}

impl VaultStatusTool {
    pub fn new(registry: VaultRegistry) -> Self {
        Self { registry }
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for VaultStatusTool {
    fn name(&self) -> String {
        "vault_status".to_owned()
    }

    fn description(&self) -> String {
        "Show vault stats.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"vaultId":{"type":"string","description":"Vault ID (optional; omit for all vaults)"}},"required":[]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let vault_id = input.get("vaultId").filter(|id| truthy(Some(*id)));
        let vaults: Vec<Rc<dyn IVault>> = match vault_id {
            Some(id) => resolve_untyped(&self.registry, id)?.into_iter().collect(),
            None => self.registry.registered(),
        };
        if vaults.is_empty() {
            return Ok(match vault_id {
                Some(id) => ok(vault_not_found(
                    &to_js_string(id)?,
                    &self.registry.registered_ids(),
                )),
                None => ok("no vaults registered"),
            });
        }
        let mut lines: Vec<JsString> = Vec::new();
        for vault in vaults {
            let asked = vault.clone();
            let stats = start(async move { asked.stats().await }).await?;
            lines.push(
                format!(
                    "{}: {} files, {} chunks, {}B",
                    vault.id(),
                    number_to_string(stats.file_count),
                    number_to_string(stats.chunk_count),
                    number_to_string(stats.db_bytes)
                )
                .as_str()
                .into(),
            );
        }
        Ok(ok(join_with(&lines, "\n")))
    }
}

impl ITool for VaultStatusTool {}
