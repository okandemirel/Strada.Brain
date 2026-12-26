//! How a tool is classified, and what the registry says about it.

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_interface::{ITool, get_tool_metadata};
use sb_contracts::core::tool_registry_types::{ToolCategory, ToolMetadata};
use sb_contracts::traits::ToolCatalogRegisterOrUpdateMetadata as PartialToolMetadata;
use sb_js::json::Value;
use sb_values::common::constants::WRITE_OPERATIONS;
use sb_verify::agents::autonomy::constants::looks_like_write_tool;

use super::registry::ToolRegistry;

/// Registration metadata for a tool Strada did not write (plugin, skill): the tool's own
/// `isReadOnly` when it declares one, else its name and shape.
pub fn classify_runtime_tool_metadata(
    tool: &dyn ITool,
    category: ToolCategory,
) -> Result<PartialToolMetadata, AppError> {
    let intrinsic = get_tool_metadata(tool)?;
    let declared = intrinsic.filter(|_| !tool.read_only_undeclared());
    let is_write = match &declared {
        Some(intrinsic) => !intrinsic.is_read_only,
        None => {
            let name = tool.name();
            WRITE_OPERATIONS.contains(&name.as_str())
                || looks_like_write_tool(&name, Some(&Value::Object(tool.input_schema())))
        }
    };
    Ok(PartialToolMetadata {
        category: Some(category),
        dangerous: Some(is_write),
        requires_confirmation: Some(is_write),
        read_only: Some(!is_write),
        read_only_inferred: Some(declared.is_none()),
        ..empty_metadata()
    })
}

/// `{}`.
pub(super) fn empty_metadata() -> PartialToolMetadata {
    PartialToolMetadata {
        name: None,
        description: None,
        category: None,
        dangerous: None,
        requires_confirmation: None,
        read_only: None,
        read_only_inferred: None,
        dependencies: None,
        control_plane_only: None,
        requires_bridge: None,
        installed: None,
        available: None,
        availability_reason: None,
    }
}

impl ToolRegistry {
    /// Get tool metadata.
    pub fn get_metadata(&self, name: &str) -> Option<ToolMetadata> {
        let map = self.inner.metadata.borrow();
        map.iter()
            .find(|(key, _)| key == name)
            .map(|(_, metadata)| metadata.clone())
    }

    /// The metadata of every tool that registered with some, in the order of the `Map`.
    pub fn get_metadata_map(&self) -> Vec<(String, ToolMetadata)> {
        self.inner.metadata.borrow().clone()
    }

    pub fn get_available_tool_names(&self) -> Vec<String> {
        self.inner
            .tools
            .borrow()
            .iter()
            .filter(|(name, _)| {
                self.get_metadata(name)
                    .is_none_or(|metadata| metadata.available != Some(false))
            })
            .map(|(name, _)| name.clone())
            .collect()
    }
}
