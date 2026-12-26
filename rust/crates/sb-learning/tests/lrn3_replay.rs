//! Replays what `pipeline-record.ts` in `rust/fixtures/sb-learning/W5-LRN3/` recorded from the
//! original.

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

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-learning/W5-LRN3")
        .join(name)
}

#[test]
fn the_pipeline_and_the_hooks_match_what_was_recorded() {
    support::check(&fixture("pipeline.json"));
}

#[test]
fn held_out_inputs_of_the_pipeline_and_the_hooks_match() {
    support::check(&fixture("pipeline-heldout.json"));
}
