//! `fixtures/sb-agent/W8-AG2/held.ts`: a second set of recordings, chosen apart from the first.

#![allow(clippy::unwrap_used, clippy::unimplemented)]

mod common;
mod held;
mod memory;
mod turns;

use std::path::Path;

use sb_replay::{Outcome, TempDir};
use turns::without_marks;

// The recorded log lines are read from one ring per process: one test runs all the cases.
#[test]
fn the_held_out_recordings_replay_equal() {
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/held.log", logs.path())).unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-agent/W8-AG2/held.json");
    let mut cases = sb_replay::load_here(&fixture).unwrap();
    for case in &mut cases {
        if let Outcome::Ok(expected) = &case.expect {
            case.expect = Outcome::Ok(without_marks(expected.clone()));
        }
    }
    let report = sb_replay::replay(&cases, |case| {
        let (op, input) = (case.op.clone(), case.input.clone());
        let ran = sb_rt::run(async move {
            sb_rt::use_virtual_time();
            match op.as_str() {
                "gates" => held::gates(input).await,
                "awaits" => held::awaits::awaits(input).await,
                _ => {
                    // The recording's pinned clock stands still in a wait this one counts.
                    let out = turns::turns(input).await;
                    let out = sb_js::json::stringify(&out).unwrap();
                    let since = r"(?<=Time since last mutation: )\d+(?=ms)";
                    let out = turns::replace_all(&out.as_str().into(), since, "0");
                    sb_js::json::parse(&out.to_string_lossy()).unwrap()
                }
            }
        });
        Outcome::Ok(ran.unwrap())
    });
    assert!(report.failed == 0, "{report}");
}
