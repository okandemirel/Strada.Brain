//! W6-ACC5 replayed from the TypeScript original: batch plan, scene hygiene, campaign and build
//! status, and the delivery package with its database.

mod slashed;
mod w6e;

use std::path::Path;

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-acceptance/W6-ACC5")
        .join(name)
}

#[test]
fn recorded_cases_replay_equal() {
    let mut world = w6e::World::new();
    sb_replay::assert_replay(&fixture("cases.json"), |case| world.run(case));
}

/// Drawn after the port was written: `SB_SEED=90417` of `record.ts`.
#[test]
fn held_out_cases_replay_equal() {
    let mut world = w6e::World::new();
    sb_replay::assert_replay(&fixture("heldout.json"), |case| world.run(case));
}
