//! `daemon/heartbeat-loop.ts`: each tick takes every active trigger through the gates, and
//! what is due and allowed becomes a task.

mod breakers;
mod budget_gate;
mod events_and_state;
mod fire;
mod gates;
mod jobs;
mod scheduler;

pub use gates::{TriggerFireGate, TriggerFireOutcome};
pub use scheduler::{
    ConsolidationCycle, ConsolidationEngine, DaemonStatus, DeployReadiness, DeployTrigger,
    HeartbeatLoop, HeartbeatParts, IdentityActivity,
};
