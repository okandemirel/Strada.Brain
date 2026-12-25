//! The independent checks' recorded cases, `check.json`: a case's first letters name its reader.
//! `SB_CHECK` names another file of the same shape.

use std::path::PathBuf;

use sb_replay::{Case, Outcome};

pub fn replay(unit: &str, reader: &str, run: impl FnMut(&Case) -> Outcome) {
    let committed = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-acceptance")
        .join(unit)
        .join("check.json");
    let path = std::env::var_os("SB_CHECK").map_or(committed, PathBuf::from);
    let mut cases = sb_replay::load(&path).unwrap();
    cases.retain(|case| case.name.starts_with(reader));
    assert!(!cases.is_empty(), "no cases for {reader}");
    let report = sb_replay::replay(&cases, run);
    assert_eq!(report.failed, 0, "{report}");
}
