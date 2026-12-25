//! `core/strada-mcp-tool-loader.ts`. Where the original imports Strada.MCP into its own process,
//! the modules live in the Node helper and are reached through the traits here.

mod adapter;
mod availability;
mod bridge;
mod loader;
mod path_guard;
mod registration;
mod types;

pub(crate) use adapter::truthy;
pub use adapter::{coerce_declared_types, file_based_alternative};
pub use availability::StradaMcpRuntimeStatus;
pub use availability::{Availability, MetadataMap};
pub use bridge::{BootstrapParts, StradaMcpRuntime};
pub use loader::{
    Bootstrapped, Built, ImportedStradaMcp, LoadError, RuntimeConfig, StradaModules, find_install,
    load_installed_strada_mcp_runtime, module_candidates,
};
pub use path_guard::resolve_allowed_paths;
pub use registration::{
    RegisteredMetadata, StradaMcpRegistrationResult, ToolRegistryLike, register_strada_mcp_tools,
};
pub use types::*;

pub use super::strada_mcp_project_boundary::{
    Escape, canonical_path, path_key, path_key_on, project_path_escape,
};
