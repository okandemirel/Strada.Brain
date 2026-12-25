//! `agents/context/strada-knowledge.ts`: the seed knowledge and the sections of the system
//! prompt that are built from the run.

pub mod prompt_sections;
pub mod prompts;

pub use prompt_sections::deps::{DepsContextOptions, build_deps_context};
pub use prompt_sections::identity::{build_crash_notification_section, build_identity_section};
pub use prompt_sections::project::{
    ProjectWorldMemorySection, build_analysis_summary, build_project_context,
    build_project_world_memory_section,
};
pub use prompt_sections::vault::{
    ContractVault, ProjectVault, RenderHit, VaultAvailability, VaultProjectContextInput,
    VaultResults, build_tool_usage_hints, build_vault_project_context, focus_files_from_message,
    render_vault_context,
};
pub use prompts::r#static::{
    CAPABILITY_MANIFEST, STRADA_AGENT_PREAMBLE, STRADA_STATIC_FRAMEWORK_KNOWLEDGE,
    build_capability_manifest, strada_system_prompt,
};
