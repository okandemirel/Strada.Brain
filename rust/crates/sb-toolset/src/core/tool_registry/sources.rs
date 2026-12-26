//! The inventory of the registry and the state of Strada.MCP.

use std::rc::Rc;

use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::tool_registry_types::{ToolCategory, ToolInventoryEntry, ToolMetadata};
use sb_js::JsString;
use sb_nodehost::core::strada_mcp_tool_loader::{McpThrown, StradaMcpRuntimeStatus};
use sb_rt::yield_now;

use super::registry::ToolRegistry;

/// Why Strada.MCP did not load this boot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StradaMcpLoadFailure {
    pub refused: bool,
    pub detail: JsString,
}

impl ToolRegistry {
    /// All registered tools.
    pub fn get_all_tools(&self) -> Vec<Rc<dyn ITool>> {
        self.inner
            .tools
            .borrow()
            .iter()
            .map(|(_, tool)| tool.clone())
            .collect()
    }

    pub fn get_tool_inventory(&self) -> Vec<ToolInventoryEntry> {
        self.get_all_tools()
            .iter()
            .map(|tool| {
                let name = tool.name();
                let meta = self.get_metadata(&name);
                let meta = meta.as_ref();
                let flag = |value: fn(&ToolMetadata) -> Option<bool>, fallback: bool| {
                    Some(meta.and_then(value).unwrap_or(fallback))
                };
                let category = meta.map(|m| m.category);
                ToolInventoryEntry {
                    metadata: ToolMetadata {
                        description: tool.description(),
                        category: category.unwrap_or(ToolCategory::Custom),
                        dangerous: meta.is_some_and(|m| m.dangerous),
                        requires_confirmation: meta.is_some_and(|m| m.requires_confirmation),
                        read_only: meta.is_none_or(|m| m.read_only),
                        read_only_inferred: None,
                        dependencies: meta.and_then(|m| m.dependencies.clone()),
                        control_plane_only: flag(|m| m.control_plane_only, false),
                        requires_bridge: flag(|m| m.requires_bridge, false),
                        installed: flag(|m| m.installed, true),
                        available: flag(|m| m.available, true),
                        availability_reason: meta.and_then(|m| m.availability_reason.clone()),
                        name,
                    },
                    r#type: category.map_or("builtin", ToolCategory::as_str).to_owned(),
                }
            })
            .collect()
    }

    pub fn get_strada_mcp_runtime_status(
        &self,
    ) -> Result<Option<StradaMcpRuntimeStatus>, McpThrown> {
        let runtime = self.inner.mcp_runtime.borrow().clone();
        runtime.map(|runtime| runtime.get_status()).transpose()
    }

    pub fn get_strada_mcp_load_failure(&self) -> Option<StradaMcpLoadFailure> {
        self.inner.load_failure.borrow().clone()
    }

    /// On-demand Unity bridge reconnect; resolves to the resulting connected state.
    pub async fn try_strada_mcp_reconnect(&self, asked: bool) -> Result<bool, McpThrown> {
        let runtime = self.inner.mcp_runtime.borrow().clone();
        match runtime {
            Some(runtime) => runtime.try_lazy_reconnect(asked).await,
            None => {
                yield_now().await;
                Ok(false)
            }
        }
    }
}
