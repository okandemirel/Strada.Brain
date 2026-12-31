//! The held-out conversations of this unit: messages, documents, the gate, a person's commands
//! and what follows a revival (`fixtures/sb-campaign/W9-CAMT3/make-held-out.py`).

use std::path::PathBuf;

use sb_replay::{Outcome, assert_replay};

use super::{changes_of, settle};

#[test]
fn the_held_out_conversations_do_as_the_original() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W9-CAMT3/held-out.json");
    assert_replay(&path, |case| match settle::run(case) {
        Outcome::Ok(steps) => Outcome::Ok(changes_of(&steps)),
        other => other,
    });
}
