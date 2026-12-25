//! `agent-core/control/capability-bindings.ts`: which substrate a tool depends on, and how the
//! registry is seeded at boot.

use sb_js::to_upper_case;

use super::capability_registry::{CapabilityRegistry, CapabilityStatus};

pub const CAPABILITY_IN_PROCESS: &str = "in-process";
pub const CAPABILITY_MCP_STRADA: &str = "mcp:strada";
pub const CAPABILITY_DOTNET: &str = "dotnet-cli";
pub const CAPABILITY_NETWORK: &str = "network";

/// What of a tool's metadata the binding reads.
#[derive(Clone, Copy, Debug, Default)]
pub struct ToolCapabilityMeta<'a> {
    pub requires_bridge: Option<bool>,
    pub category: Option<&'a str>,
}

pub fn capability_for_tool(meta: Option<&ToolCapabilityMeta<'_>>) -> &'static str {
    if meta.and_then(|m| m.requires_bridge) == Some(true) {
        return CAPABILITY_MCP_STRADA;
    }
    // The category values are lowercase; upper-casing takes both spellings.
    match to_upper_case(meta.and_then(|m| m.category).unwrap_or("")).as_str() {
        "DOTNET" => CAPABILITY_DOTNET,
        "BROWSER" => CAPABILITY_NETWORK,
        _ => CAPABILITY_IN_PROCESS,
    }
}

/// Health signals known at boot.
#[derive(Clone, Copy, Debug, Default)]
pub struct CapabilitySeedSignals {
    /// Whether the MCP/Unity bridge is connected.
    pub mcp_connected: Option<bool>,
}

/// The known substrates with their initial status: everything but a disconnected bridge is
/// `live`, and that one is `unknown`, never `down`.
pub fn seed_capabilities(registry: &CapabilityRegistry, signals: CapabilitySeedSignals) {
    registry.register(CAPABILITY_IN_PROCESS, CapabilityStatus::Live);
    registry.register(CAPABILITY_NETWORK, CapabilityStatus::Live);
    registry.register(CAPABILITY_DOTNET, CapabilityStatus::Live);
    let mcp = if signals.mcp_connected == Some(true) {
        CapabilityStatus::Live
    } else {
        CapabilityStatus::Unknown
    };
    registry.register(CAPABILITY_MCP_STRADA, mcp);
}
