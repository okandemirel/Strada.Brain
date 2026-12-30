//! `engine/setup.ts`: what a run's prologue loads and assembles.

pub mod deps;
pub mod personalization;
pub mod prompt;
pub mod provider_pin;
pub mod run_context;

pub use deps::{LoopThresholds, SessionInstinctIds, SetupDeps, SetupProfileStore, VaultList};
pub use personalization::{Personalization, load_run_personalization, resolve_persona_content};
pub use prompt::{compute_vault_context, vault_context_budget_tokens};
pub use run_context::setup_agent_core_run;

use sb_contracts::AppError;
use sb_log::{Meta, get_logger};

/// `getLogger().warn(..)`: either half throws where the original would.
fn warn(message: &str, meta: Meta) -> Result<(), AppError> {
    get_logger()
        .map_err(|e| AppError::new(e.to_string()))?
        .warn(message, Some(meta))
        .map_err(|e| AppError::new(e.message))
}
