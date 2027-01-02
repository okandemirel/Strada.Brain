//! Branches of the settle that the W9-CAM3 cases did not go through
//! (`fixtures/sb-campaign/W12-CAMP1/record-branches.ts`), replayed as those are.

use super::*;

#[test]
fn the_branches_no_case_went_through_do_as_the_original() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W12-CAMP1/branches.json");
    assert_replay(&path, |case| match settle::run(case) {
        Outcome::Ok(steps) => Outcome::Ok(held_out::changes_of(&steps)),
        other => other,
    });
}
