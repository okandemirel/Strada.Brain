//! The port against cases recorded from the original
//! (`fixtures/sb-retrieval/W4-RET2/record.ts`). One test: the process has one logger.
//! `SB_W4_RET2_CASES` names another recording of the same operations, for held-out inputs.

#![allow(clippy::unwrap_used)]

mod w4_ret2;

use std::path::PathBuf;

use sb_log::create_logger;
use sb_replay::TempDir;

#[test]
fn replays_the_recorded_cases() {
    let logs = TempDir::new().unwrap();
    create_logger("debug", &format!("{}/replay.log", logs.path())).unwrap();
    let fixture = std::env::var_os("SB_W4_RET2_CASES").map_or_else(
        || {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/sb-retrieval/W4-RET2/cases.json")
        },
        PathBuf::from,
    );
    let mut cases = sb_replay::load_here(&fixture).unwrap();
    if cfg!(windows) {
        // A file where the cache's folder should be: the open under it fails with `ENOTDIR` on
        // Unix and `ENOENT` on Windows, of which the cache says nothing.
        cases.retain(|case| case.name != "cache-dir-in-the-way");
        cases
            .iter_mut()
            .filter(|case| case.name == "s-composite")
            .for_each(example_titled_by_its_path);
    }
    assert!(!cases.is_empty());
    let report = sb_replay::replay(&cases, |case| {
        w4_ret2::pure(&case.op, &case.input)
            .unwrap_or_else(|| w4_ret2::world::run(&case.op, &case.input))
    });
    assert!(report.failed == 0, "{}: {report}", fixture.display());
}

/// An example is titled `filePath.split("/").pop()`, and `glob` names a file with `\` on
/// Windows: the original titles it by its whole path there.
fn example_titled_by_its_path(case: &mut sb_replay::Case) {
    let sb_replay::Outcome::Ok(expected) = &case.expect else {
        return;
    };
    let text = sb_js::json::stringify(expected).unwrap();
    let short = "// Doc [Use] (strada.core)";
    assert!(text.contains(short), "{}", case.name);
    let whole = "// Doc [<root>/pkg/strada.core/Samples/Use] (strada.core)";
    let text = text.replace(short, whole);
    case.expect = sb_replay::Outcome::Ok(sb_js::json::parse(&text).unwrap());
}
