//! Replays what `rust/fixtures/sb-learning/W5-LRN1/record.ts` recorded from the original: the
//! same calls on the same database files must give the same values, errors and warnings, and
//! leave the same database. One test, since the logger's ring buffer is the process's.
//!
//! `heldout.json` holds inputs drawn after the port was written. `SB_FIXTURE` names another
//! fixture to replay instead of the two.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::path::{Path, PathBuf};

use common::run_case;
use sb_js::json::Value;
use sb_replay::{Outcome, TempDir, replay};

fn fixtures() -> Vec<PathBuf> {
    let committed =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-learning/W5-LRN1");
    std::env::var_os("SB_FIXTURE").map_or_else(
        || {
            ["scenarios.json", "heldout.json"]
                .map(|f| committed.join(f))
                .to_vec()
        },
        |other| vec![PathBuf::from(other)],
    )
}

#[test]
fn the_recorded_cases_replay_equal() {
    let logs = TempDir::new().unwrap();
    sb_log::logger::create_logger("debug", &logs.join("replay.log")).unwrap();
    for fixture in fixtures() {
        replay_fixture(&fixture);
    }
}

fn replay_fixture(fixture: &Path) {
    let folder = fixture.parent().unwrap().to_owned();
    let mut cases = sb_replay::load(fixture).unwrap();
    for case in &mut cases {
        common::expected(case);
    }
    let report = replay(&cases, |case| {
        let input = &case.input;
        match case.op.as_str() {
            "fingerprint" => common::fingerprint(input),
            "matches" => common::matches(input),
            "steps" => Outcome::Ok(Value::Array(run_case(&folder, input))),
            op => panic!("unknown op {op}"),
        }
    });
    assert!(report.total > 300, "{} cases", report.total);
    assert!(report.failed == 0, "{report}");
}
