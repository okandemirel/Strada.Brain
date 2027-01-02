//! `fixtures/sb-agent/W12-NULL1/turn-cancel.ts`: the long background run, cancelled at every
//! call past the 40th; part 3 of 3.

#![allow(clippy::unwrap_used, clippy::unimplemented)]

mod common;
mod memory;
mod turns;

use std::path::Path;

use sb_replay::{Outcome, TempDir};
use turns::{turns, without_marks};

#[test]
fn every_later_cancel_point_replays_equal() {
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/turn.log", logs.path())).unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W12-NULL1/turn-cancel-3.json");
    let mut cases = sb_replay::load(&fixture).unwrap();
    for case in &mut cases {
        if let Outcome::Ok(expected) = &case.expect {
            case.expect = Outcome::Ok(without_marks(expected.clone()));
        }
    }
    let report = sb_replay::replay(&cases, |case| {
        let input = case.input.clone();
        Outcome::Ok(
            sb_rt::run(async move {
                sb_rt::use_virtual_time();
                turns(input).await
            })
            .unwrap(),
        )
    });
    assert!(report.failed == 0, "{report}");
}
