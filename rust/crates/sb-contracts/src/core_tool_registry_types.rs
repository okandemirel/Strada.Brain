//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub enum ToolCategory {
    File,
    Code,
    Search,
    Strada,
    Shell,
    Git,
    Dotnet,
    Memory,
    Browser,
    Composite,
    Introspection,
    Custom,
}

#[derive(Clone)]
pub struct ToolMetadata {
    pub name: String,
    pub description: String,
    pub category: crate::core_tool_registry_types::ToolCategory,
    pub dangerous: bool,
    pub requires_confirmation: bool,
    pub read_only: bool,
    pub read_only_inferred: Option<bool>,
    pub dependencies: Option<Vec<String>>,
    pub control_plane_only: Option<bool>,
    pub requires_bridge: Option<bool>,
    pub installed: Option<bool>,
    pub available: Option<bool>,
    pub availability_reason: Option<String>,
}
