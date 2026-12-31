//! The daemon core: what decides, on a schedule or an event, that work is due, and submits it.

pub mod agent_core;
pub mod croner;
pub mod daemon;
