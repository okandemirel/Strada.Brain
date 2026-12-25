//! Cases recorded from the original (`rust/fixtures/sb-providers/W3-PRV5/record.ts`), run on
//! the port: the source registry and its signals, provider knowledge, the two model feeds, the
//! served-model catalog and its file, the profile database and the model intelligence service.

mod common;
#[path = "common/replay_w3_prv5.rs"]
mod runner;

#[test]
fn the_recorded_cases_replay_equal() {
    runner::run_fixture("cases.json");
}

/// Inputs drawn after the port was written (`SB_SEED=77310219`).
#[test]
fn the_held_out_cases_replay_equal() {
    runner::run_fixture("heldout.json");
}

/// Run by the replay as a child process with `MEMORY_DB_PATH` set.
#[test]
#[ignore = "run by the replay, with its environment"]
fn the_path_of_the_environment() {
    let path = sb_providers::agents::providers::provider_model_catalog_store::resolve_provider_model_catalog_path(None);
    println!("PATH={path}");
}
