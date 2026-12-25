//! Replays what `rust/fixtures/sb-learning/W5-LRN1/record.ts` recorded from the original: the
//! same calls on the same database files must give the same values, errors and warnings, and
//! leave the same database. One test, since the logger's ring buffer is the process's.
//!
//! `SB_FIXTURE` names another fixture than the committed one (a held-out run).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::path::{Path, PathBuf};

use common::run_case;
use sb_js::json::Value;
use sb_replay::{Outcome, TempDir, replay};

fn fixture() -> PathBuf {
    std::env::var_os("SB_FIXTURE").map_or_else(
        || {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/sb-learning/W5-LRN1/scenarios.json")
        },
        PathBuf::from,
    )
}

#[test]
fn the_recorded_cases_replay_equal() {
    let logs = TempDir::new().unwrap();
    sb_log::logger::create_logger("debug", &logs.join("replay.log")).unwrap();
    let fixture = fixture();
    let folder = fixture.parent().unwrap().to_owned();
    let mut cases = sb_replay::load(&fixture).unwrap();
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
