//! `core/bootstrap-stages.ts` and the directory behind it.

pub mod bootstrap_stages_types;
pub mod device_installer;
pub mod index;
pub mod producer_receipt_text;
pub mod stage_agents;
pub mod stage_daemon;
pub mod stage_finalization;
pub mod stage_goals;
pub mod stage_knowledge;
pub mod stage_providers;
pub mod stage_runtime;
pub mod stage_supervisor;

pub use index::*;
