//! `intelligence/framework/`.

pub(crate) mod framework_files;
pub(crate) mod process;
pub(crate) mod text;

pub mod framework_drift;
pub mod framework_extractor;
pub mod framework_extractor_csharp;
pub mod framework_extractor_factory;
pub mod framework_extractor_mcp;
pub mod framework_package_configs;
pub mod framework_prompt_generator;
pub mod framework_schema_provider;
pub mod framework_store;
pub mod framework_sync_pipeline;
pub mod framework_types;

pub use framework_store as framework_knowledge_store;
pub use process::terminate;
