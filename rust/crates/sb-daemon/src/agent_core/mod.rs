//! `agent-core/`: the daemon's own observe, reason, act loop.

#[allow(clippy::module_inception)]
pub mod agent_core;
pub mod agent_core_types;
pub mod observation_engine;
pub mod observation_types;
pub mod observers;
pub mod priority_scorer;
pub mod reasoning_prompt;

mod log;

// W9-03, owner list: written and never wired.
pub mod agent_notifier;
