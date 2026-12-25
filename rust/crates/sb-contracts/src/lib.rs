//! The types and trait interfaces every layer shares. Modules follow the TypeScript paths.
// Signatures are the source's, however long.
#![allow(clippy::type_complexity, clippy::too_many_arguments)]

pub mod agent_core;
pub mod agents;
pub mod channels;
pub mod common;
pub mod config;
pub mod core;
pub mod daemon;
pub mod dashboard;
pub mod goals;
pub mod intelligence;
pub mod learning;
pub mod supervisor;
pub mod tasks;
pub mod types;
pub mod utils;
pub mod vault;

// Generated from the TypeScript declarations for files a later unit ports.
pub mod learning_types;
pub mod traits;
pub mod vault_vault_interface;

mod error;
mod str_union;

pub use error::{AppError, CarriedUsage, ContractError, LocalFuture, LostUsagePart};
