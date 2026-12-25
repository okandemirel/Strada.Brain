//! `learning/types.ts`: instincts, trajectories, verdicts, error patterns and runtime artifacts.
//!
//! Records that a row keeps as JSON have `read_from`: the object they were read from, with its
//! member order and the members no field names. It is empty for a new record. A writer takes
//! each named member's value from its field.

mod artifact;
mod ids;
mod instinct;
mod stats;
mod trajectory;
mod verdict;

pub use crate::config::subsystem_config_types::{
    BayesianConfig, CrossSessionConfig, ScopeFilterMode,
};
pub use artifact::*;
pub use ids::*;
pub use instinct::*;
pub use stats::*;
pub use trajectory::*;
pub use verdict::*;
