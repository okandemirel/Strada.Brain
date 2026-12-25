//! `learning/seeds/strada-mcp-seeds.ts`.

use super::seed_utils::{SeedInstinct, convention, seed_instincts};
use crate::learning::storage::learning_storage::{LearningStorage, LearningStorageError};

/// The foundational Strada.MCP conventions.
pub const STRADA_MCP_SEEDS: &[SeedInstinct] = &[
    convention(
        "strada_mcp_tool_usage",
        "Use Strada.MCP tools for Unity editor operations instead of manual script execution",
        0.6,
    ),
    convention(
        "strada_mcp_bridge_awareness",
        "Check Strada.MCP bridge connection status before executing Unity runtime operations",
        0.6,
    ),
    convention(
        "strada_mcp_resource_authority",
        "Treat Strada.MCP installed docs/resources as authoritative for tool contracts and bridge behavior",
        0.6,
    ),
];

/// Seeds them. The original is `async` and awaits nothing: the work is done at the call.
pub fn seed_mcp_conventions(storage: &LearningStorage) -> Result<(), LearningStorageError> {
    seed_instincts(storage, STRADA_MCP_SEEDS, "strada-mcp")
}
