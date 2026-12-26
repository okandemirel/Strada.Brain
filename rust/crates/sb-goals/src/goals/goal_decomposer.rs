//! `goals/goal-decomposer.ts`, under its own names; the parts are in [`super::decompose`].

pub use super::decompose::decomposer::{DecomposeError, DecomposeOptions, GoalDecomposer};
pub use super::decompose::llm_call::{GoalDecompositionProviderError, is_provider_outage_error};
pub use super::decompose::prompt::{DecompositionContext, build_proactive_prompt};
pub use super::decompose::reply::{REASONING_CARRY_CHARS, extract_reasoning};
