//! Replays what `rust/fixtures/sb-learning/W5-LRN4/record.ts` recorded from the original: the
//! same calls on the same fake world must be seen by the collaborators in the same order, emit
//! the same events, log the same lines and give the same results. One test, since the logger's
//! ring buffer is the process's.
//!
//! `heldout.json` holds inputs drawn after the port was written. `SB_FIXTURE` names another
//! fixture to replay instead.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn4_support;

use std::path::{Path, PathBuf};

use sb_replay::{Outcome, TempDir, replay};

#[test]
fn the_recorded_cases_replay_equal() {
    let logs = TempDir::new().unwrap();
    sb_log::logger::create_logger("debug", &logs.join("replay.log")).unwrap();
    let committed =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-learning/W5-LRN4");
    let fixtures: Vec<(PathBuf, usize)> = std::env::var_os("SB_FIXTURE").map_or_else(
        || {
            ["scenarios.json", "heldout.json"]
                .map(|f| (committed.join(f), 700))
                .to_vec()
        },
        |other| vec![(PathBuf::from(other), 0)],
    );
    for (fixture, more_than) in fixtures {
        let cases = sb_replay::load(&fixture).unwrap();
        let report = replay(&cases, |case| {
            assert_eq!(case.op, "world");
            Outcome::Ok(lrn4_support::run(&case.input))
        });
        assert!(report.total > more_than, "{} cases", report.total);
        assert!(report.failed == 0, "{report}");
    }
}
