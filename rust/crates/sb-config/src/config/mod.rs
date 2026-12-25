//! `config/*.ts`: the schema, the types and the loader of the configuration.

pub mod bind_host;
pub mod campaign_settings;
#[allow(clippy::module_inception)]
pub mod config;
pub mod config_catalog;
pub mod config_schema;
pub mod config_types;
pub mod model_selection_settings;
pub mod package_checkout;
pub mod retired_settings;
pub mod scope_gate_mode;
pub mod strada_deps;
