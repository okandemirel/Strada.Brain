//! `core/tool-registry.ts`.

mod builtin_catalog;
mod host;
mod policy;
mod registry;
mod sources;

pub use builtin_catalog::{
    DaemonStatusSource, DegradedSink, IdentityStateSource, ToolRegistryOptions,
    is_dotnet_cli_available,
};
pub use host::{McpRuntimeHandle, StradaMcpLoad, ToolHost, strada_mcp_load};
pub use policy::classify_runtime_tool_metadata;
#[cfg(any(test, feature = "test-hooks"))]
pub use registry::test_edges;
pub use registry::{RegistryError, ToolRegistry};
pub use sources::StradaMcpLoadFailure;

pub use sb_contracts::core::tool_registry_types::{
    ToolCategories, ToolCategory, ToolInventoryEntry, ToolMetadata,
};
pub use sb_contracts::traits::ToolCatalogRegisterOrUpdateMetadata as PartialToolMetadata;
