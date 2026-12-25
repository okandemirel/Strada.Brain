//! `core/tool-registry-types.ts`.

pub use crate::agents::tools::tool_core_interface::ToolCategory;

/// `ToolCategories`: each constant's name and value, in the source's order.
#[allow(non_snake_case)]
pub mod ToolCategories {
    use super::ToolCategory as C;

    pub const FILE: C = C::File;
    pub const CODE: C = C::Code;
    pub const SEARCH: C = C::Search;
    pub const STRADA: C = C::Strada;
    pub const SHELL: C = C::Shell;
    pub const GIT: C = C::Git;
    pub const DOTNET: C = C::Dotnet;
    pub const MEMORY: C = C::Memory;
    pub const BROWSER: C = C::Browser;
    pub const COMPOSITE: C = C::Composite;
    pub const INTROSPECTION: C = C::Introspection;
    pub const CUSTOM: C = C::Custom;

    pub const ENTRIES: [(&str, C); 12] = [
        ("FILE", FILE),
        ("CODE", CODE),
        ("SEARCH", SEARCH),
        ("STRADA", STRADA),
        ("SHELL", SHELL),
        ("GIT", GIT),
        ("DOTNET", DOTNET),
        ("MEMORY", MEMORY),
        ("BROWSER", BROWSER),
        ("COMPOSITE", COMPOSITE),
        ("INTROSPECTION", INTROSPECTION),
        ("CUSTOM", CUSTOM),
    ];
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolMetadata {
    pub name: String,
    pub description: String,
    pub category: ToolCategory,
    pub dangerous: bool,
    pub requires_confirmation: bool,
    pub read_only: bool,
    /// `read_only` was guessed from the name and input shape; READ_ONLY_MODE does not trust it.
    pub read_only_inferred: Option<bool>,
    pub dependencies: Option<Vec<String>>,
    pub control_plane_only: Option<bool>,
    pub requires_bridge: Option<bool>,
    pub installed: Option<bool>,
    pub available: Option<bool>,
    pub availability_reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolInventoryEntry {
    pub metadata: ToolMetadata,
    pub r#type: String,
}
