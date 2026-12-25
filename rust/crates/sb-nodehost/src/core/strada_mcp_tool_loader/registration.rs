//! `registerStradaMcpTools`.

use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::ToolCategory;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;

use super::adapter::StradaMcpToolAdapter;
use super::bridge::StradaMcpRuntime;
use super::types::{McpRawTool, McpThrown};

const STRADA_MCP_PACKAGE_NAME: &str = "strada-mcp";

/// The `Partial<ToolMetadata>` a tool is registered with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredMetadata {
    pub category: ToolCategory,
    pub dangerous: Option<bool>,
    pub requires_confirmation: Option<bool>,
    pub read_only: Option<bool>,
    pub dependencies: Vec<String>,
    pub requires_bridge: Option<bool>,
    pub available: Option<bool>,
    pub availability_reason: Option<JsString>,
}

/// The registry the tools go into.
pub trait ToolRegistryLike {
    fn has(&self, name: &str) -> bool;
    fn register(&self, tool: Rc<dyn ITool>, metadata: RegisteredMetadata);
}

/// The outcome of loading Strada.MCP's tools into the registry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StradaMcpRegistrationResult {
    pub registered: usize,
    pub skipped: usize,
    /// MCP tools that lost their name to a built-in, in registration order.
    pub shadowed: Vec<String>,
}

fn map_category(category: Option<&str>) -> ToolCategory {
    match category {
        Some("file") => ToolCategory::File,
        Some("search") => ToolCategory::Search,
        Some("git") => ToolCategory::Git,
        Some("dotnet") => ToolCategory::Dotnet,
        Some("strada") => ToolCategory::Strada,
        Some("analysis") => ToolCategory::Code,
        _ => ToolCategory::Custom,
    }
}

pub fn register_strada_mcp_tools(
    registry: &dyn ToolRegistryLike,
    tools: &[Rc<dyn McpRawTool>],
    runtime: Option<&Rc<StradaMcpRuntime>>,
) -> Result<StradaMcpRegistrationResult, McpThrown> {
    let mut result = StradaMcpRegistrationResult::default();
    for tool in tools {
        let name = tool.name();
        if registry.has(&name) {
            result.shadowed.push(name);
            continue;
        }
        // A tool that declares how long it may run gets that budget.
        let metadata = tool.metadata();
        metadata.reading("timeoutMs")?;
        let adapter = Rc::new(StradaMcpToolAdapter::new(
            tool.clone(),
            runtime.cloned(),
            metadata.timeout_ms.clone(),
        ));
        let availability = match runtime {
            Some(runtime) => Some(runtime.get_tool_availability(&metadata)?),
            None => None,
        };
        registry.register(
            adapter,
            RegisteredMetadata {
                category: map_category(metadata.category.as_deref()),
                dangerous: metadata.dangerous,
                requires_confirmation: match metadata.dangerous {
                    Some(true) => Some(metadata.read_only != Some(true)),
                    other => other,
                },
                read_only: metadata.read_only,
                dependencies: vec![STRADA_MCP_PACKAGE_NAME.to_owned()],
                requires_bridge: metadata.requires_bridge,
                available: availability.as_ref().and_then(|a| a.available),
                availability_reason: availability.and_then(|a| a.availability_reason),
            },
        );
        if let Some(runtime) = runtime {
            runtime.register_tool(&name, &metadata);
        }
        result.registered += 1;
    }
    result.skipped = result.shadowed.len();
    Ok(result)
}
