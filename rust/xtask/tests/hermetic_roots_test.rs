//! `src/tests/hermetic-roots.test.ts`. The original's cases are about the roots its vitest setup
//! gives the suite; the Rust tests pass an environment map of their own (see the ported-tests
//! list). What reads source is held here.

mod checks_common;
mod common;

use common::World;
use xtask::ratchets::hygiene::home_builders;

#[test]
fn has_no_production_module_that_builds_homedir_strada_itself_instead_of_asking_the_app_home() {
    assert_eq!(
        home_builders(&checks_common::repository()),
        Vec::<String>::new()
    );
}

#[test]
fn a_planted_home_builder_is_found() {
    let world = World::new();
    world.write(
        "rust/crates/sb-x/src/a.rs",
        "join(&[&home_dir(), \".strada\", \"x\"]);\nos::home_dir()?.join(\".strada\");\nformat!(\"{}/.strada\", home_dir());\njoin(&[&home_dir(), \".strada-memory\"]);\njoin(&[home, \".strada\"]);\nPathBuf::from(home_dir()).join(\".strada\");\nformat!(\"{h}/.strada\", h = homedir());\njoin(&[home_dir().as_str(), \".strada\"]);\nhome_dir().join(\"work\").join(\".strada\");\n",
    );
    world.write(
        "rust/crates/sb-testkit/src/tests/helpers/h.rs",
        "home_dir().join(\".strada\")\n",
    );
    world.write(
        "rust/crates/sb-x/tests/t.rs",
        "home_dir().join(\".strada\")\n",
    );
    assert_eq!(
        home_builders(&world.root),
        [
            "rust/crates/sb-testkit/src/tests/helpers/h.rs:1",
            "rust/crates/sb-x/src/a.rs:1",
            "rust/crates/sb-x/src/a.rs:2",
            "rust/crates/sb-x/src/a.rs:3",
            "rust/crates/sb-x/src/a.rs:6",
            "rust/crates/sb-x/src/a.rs:7",
            "rust/crates/sb-x/src/a.rs:8"
        ]
    );
}
