//! `config/config-types.ts`: the shapes of the configuration and its constants.

#[macro_use]
pub mod types;

mod app_config;
pub mod defaults;
mod dump;
pub mod env_names;

pub use app_config::{
    AutoUpdateConfig, Config, ConsensusConfig, ConsensusMode, LearningPipelineV2Config,
    RoutingConfig, RoutingPreset, UpdateChannel, WebConfig,
};
