//! Replays one fixture, in order, with a logger to record warnings.

use std::path::Path;

use sb_replay::assert_replay;

use crate::values::{State, run};

pub fn fixture(name: &str) {
    let temp = sb_replay::TempDir::new().unwrap();
    let log = format!("{}/replay.log", temp.path());
    sb_log::create_logger("warn", &log).unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-values")
        .join(name);
    let mut state = State::default();
    assert_replay(&path, |case| run(case, &mut state));
}
