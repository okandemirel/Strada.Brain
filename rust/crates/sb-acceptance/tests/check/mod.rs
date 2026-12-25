//! The independent check's recorded cases, `check.json`: a case's first letter names its reader.

use std::path::Path;

use sb_replay::{Case, Outcome};

pub fn replay(reader: &str, run: impl FnMut(&Case) -> Outcome) {
    let path = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-acceptance/W6-ACC1/check.json"
    ));
    let mut cases = sb_replay::load(path).unwrap();
    cases.retain(|case| case.name.starts_with(reader));
    assert!(!cases.is_empty(), "no cases for {reader}");
    let report = sb_replay::replay(&cases, run);
    assert_eq!(report.failed, 0, "{report}");
}
