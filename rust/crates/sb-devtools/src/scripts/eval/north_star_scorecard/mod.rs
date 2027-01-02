//! `scripts/eval/north-star-scorecard.mjs`: the north star's ten rungs and the proof run's
//! criteria, measured from the databases and a project tree. Each rung comes out pass, fail or
//! "not measured: <cause>". Everything is only read.

pub use super::shared::{daemon_log, js, sqlite_ro};

pub mod cli;
pub mod criteria;
pub mod csharp_census;
pub mod db_readers;
pub mod later_rungs;
pub mod platform;
pub mod rungs;
pub mod unity_readers;
pub mod vault_classifier;
pub mod verdict;

/// Requirement kinds that are disclosed and never gate (`scope-types.ts`).
pub const UNGATED_KINDS: [&str; 2] = ["aspiration", "judgement"];
