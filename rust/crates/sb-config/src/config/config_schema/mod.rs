//! `config/config-schema.ts`: the zod schema of the configuration.

pub(crate) mod parse;
mod registry;
mod schema;
mod validate;

pub use registry::{config_schema, mcp_server_entry_schema, mcp_server_schema};
