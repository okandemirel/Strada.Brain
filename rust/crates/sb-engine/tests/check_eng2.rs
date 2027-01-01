//! The independent check of W7-ENG2. `check.ts` records whole runs with what `run.ts` leaves out:
//! a profile store, vaults, a pinned provider, a lease, epochs, dollar limits, long histories;
//! `review.ts` records the shell and visibility reviews. `SB_HELD_OUT_ENG2` names a folder with
//! further recordings.
#![allow(clippy::unwrap_used)]

mod eng2_review_support;
mod eng2_run_support;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// Replays the fixture `name` and the held-out one, each on a thread of its own.
fn replay_all(name: &str, replay: fn(&Path)) {
    // One at a time: a run's trace reads the process's log ring.
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-engine/W7-ENG2");
    let held_out = std::env::var_os("SB_HELD_OUT_ENG2")
        .map(|folder| PathBuf::from(folder).join(name))
        .filter(|path| sb_replay::exists(path));
    for path in [Some(fixtures.join(name)), held_out].into_iter().flatten() {
        std::thread::spawn(move || replay(&path)).join().unwrap();
    }
}

#[test]
fn runs_with_the_rest_of_the_setup_replay() {
    replay_all("check.json", eng2_run_support::replay);
}

#[test]
fn runs_with_personas_and_stored_instincts_replay() {
    replay_all("check-with-taught.json", eng2_run_support::replay);
}

#[test]
fn the_two_reviews_replay() {
    replay_all("review.json", eng2_review_support::replay);
}
