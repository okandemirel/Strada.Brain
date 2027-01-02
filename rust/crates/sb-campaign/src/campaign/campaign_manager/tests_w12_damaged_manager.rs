//! What the manager does with a campaign whose stored ladder is damaged while a sprint runs
//! (`fixtures/sb-campaign/W12-CAMP1/record-damaged-manager.ts`).

use super::*;

#[test]
fn a_damaged_ladder_is_acted_on_as_the_original_acts_on_it() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W12-CAMP1/damaged-manager.json");
    assert_replay(&path, |case| match settle::run(case) {
        Outcome::Ok(steps) => Outcome::Ok(held_out::changes_of(&steps)),
        other => other,
    });
}
