//! The supervisor of a plan run, and delegation to sub-agents.

pub mod agents;
pub mod supervisor;

// The embedding cases of the agent manager share the harness of its integration tests.
#[cfg(test)]
extern crate self as sb_orchestrate;
