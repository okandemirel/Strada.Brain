//! The control plane of a run (time, resources, failure accounting, capabilities), its event
//! stream and its provider health. Modules follow the TypeScript paths under `src/`.

pub mod host;
mod math;

pub mod agent_core;
pub mod agents;
