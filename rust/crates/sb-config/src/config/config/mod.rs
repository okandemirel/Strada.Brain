//! `config/config.ts`: loading and validating the configuration.

mod assemble;
mod capacity;
mod credentials;
mod env_source;
mod loader;
mod mcp_file;
mod overlay;
mod paths;
pub use paths::realpath_sync;

pub use assemble::{validate_config, validate_config_with};
pub use credentials::{get_available_provider_names, get_provider_credential_map};
pub use env_source::load_from_env;
pub use loader::{
    ConfigCache, ConfigError, Host, get_cached_config, load_config, load_config_safe,
    load_dotenv_overlay, load_process_config, process_host, reset_config_cache,
};
pub use paths::{
    MemoryDbPath, resolve_mcp_config_path, resolve_memory_db_path, validate_project_path,
};
