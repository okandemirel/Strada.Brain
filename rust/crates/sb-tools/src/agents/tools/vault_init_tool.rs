//! `agents/tools/vault-init-tool.ts`.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;
use sb_js::json::Object;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::start;

use super::js::{fail, ok, schema, trimmed};
use super::vault_not_found::vault_not_found;
use super::vault_shared::{if_there, text_of};

/// `VaultInitTool`.
pub struct VaultInitTool {
    registry: VaultRegistry,
}

impl VaultInitTool {
    pub fn new(registry: VaultRegistry) -> Self {
        Self { registry }
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for VaultInitTool {
    fn name(&self) -> String {
        "vault_init".to_owned()
    }

    fn description(&self) -> String {
        "Initialize an existing vault by ID, or register and initialize a vault from a project root path.".to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(
            r#"{"type":"object","properties":{"vaultId":{"type":"string","description":"Existing vault ID to initialize"},"rootPath":{"type":"string","description":"Project or vault root path to register and initialize"},"path":{"type":"string","description":"Alias for rootPath"}},"required":[]}"#,
        )
    }

    async fn execute(
        &self,
        input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let trim = |text: Option<&JsString>| text.map_or_else(|| "".into(), trimmed);
        let vault_id = trim(text_of(&input, "vaultId"));
        let root_path = match text_of(&input, "rootPath") {
            Some(root) => trimmed(root),
            None => trim(text_of(&input, "path")),
        };
        if vault_id.is_empty() && root_path.is_empty() {
            return Ok(fail("Missing required parameter: vaultId or rootPath"));
        }

        let vault = if vault_id.is_empty() {
            let registry = self.registry.clone();
            let root = root_path.to_string_lossy();
            match start(async move { registry.create_and_register(&root).await }).await {
                Ok(vault) => Some(vault),
                Err(error) => {
                    return Ok(fail(
                        format!("vault init failed: {}", error.message).as_str(),
                    ));
                }
            }
        } else {
            self.registry.resolve_requested(&vault_id.to_string_lossy())
        };

        let Some(vault) = vault else {
            return Ok(fail(vault_not_found(
                &vault_id,
                &self.registry.registered_ids(),
            )));
        };
        // Tracked like bootstrap's vaults: untracked, the agent's vault hint read a
        // partial count instead of "still indexing" and the portal showed no state.
        let starting = Rc::clone(&vault);
        let init = start(async move { starting.init().await });
        self.registry.track_init(&vault, init.clone());
        init.await?;
        let watched = Rc::clone(&vault);
        let watch = start(async move {
            match watched.start_watch(None) {
                Some(call) => Some(call.await),
                None => None,
            }
        });
        if let Some(watching) = if_there(watch).await {
            watching?;
        }
        Ok(ok(format!("vault {} initialized", vault.id()).as_str()))
    }
}

impl ITool for VaultInitTool {}
