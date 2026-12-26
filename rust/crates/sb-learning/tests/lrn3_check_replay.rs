//! Replays what `check-record.ts` in `rust/fixtures/sb-learning/W5-LRN3/` recorded from the
//! original: people judging runs, windows of several sessions, whole lives of a rule, episodes of
//! recovery, creation under a cap, and failures waiting for their repair.

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::disallowed_methods,
    clippy::panic,
    clippy::string_slice
)]

#[path = "common/records.rs"]
mod records;

#[path = "lrn3_replay_support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};

#[test]
fn the_checks_cases_match_what_was_recorded() {
    // `SB_CHECK_FIXTURE` names a recording made with SB_SEED, outside the repository.
    let path = std::env::var_os("SB_CHECK_FIXTURE").map_or_else(
        || {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/sb-learning/W5-LRN3/check-pipeline.json")
        },
        PathBuf::from,
    );
    support::check(&path);
}
