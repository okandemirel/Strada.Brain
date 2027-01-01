//! Replays one fixture, in order, with a logger to record warnings.

use std::path::Path;

use sb_js::json;
use sb_replay::{Outcome, load_here, replay};

use crate::values::{State, run};

pub fn fixture(name: &str) {
    let temp = sb_replay::TempDir::new().unwrap();
    let log = format!("{}/replay.log", temp.path());
    sb_log::create_logger("warn", &log).unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-values")
        .join(name);
    let mut state = State::default();
    let mut cases = load_here(&path).unwrap();
    assert!(!cases.is_empty());
    // `getWindowsInstallBinDir` joins with the host's separator, and the recording is of a
    // system that writes `/`. Listed in `sb-proc/RECORD-W10-WIN1.md`.
    let joined = |op: &str| cfg!(windows) && op == "guidance";
    for case in cases.iter_mut().filter(|case| joined(&case.op)) {
        case.expect = slashed(&case.expect);
    }
    let report = replay(&cases, |case| {
        let got = run(case, &mut state);
        if joined(&case.op) { slashed(&got) } else { got }
    });
    assert!(report.failed == 0, "{}\n{report}", path.display());
}

/// The answer with every `\` in its texts written `/`.
fn slashed(outcome: &Outcome) -> Outcome {
    match outcome {
        Outcome::Ok(value) => {
            let text = json::stringify(value).unwrap().replace("\\\\", "/");
            Outcome::Ok(json::parse(&text).unwrap())
        }
        thrown => thrown.clone(),
    }
}
