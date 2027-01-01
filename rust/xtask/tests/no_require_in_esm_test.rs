//! `src/no-require-in-esm.test.ts` over the ESM scripts of the Rust tree. Contract:
//! docs/contracts/esm-no-require.md, rule no-bare-require.

#![allow(clippy::unwrap_used)]

mod checks_common;
mod common;

use common::World;
use xtask::ratchets::hygiene::{bare_requires, esm_scripts};

#[test]
fn every_src_ts_is_free_of_require_outside_comments_and_create_require() {
    let root = checks_common::repository();
    let files = esm_scripts(&root);
    assert!(!files.is_empty(), "no ESM script found under rust/");
    assert_eq!(bare_requires(&root, &files), Vec::<String>::new());
}

#[test]
fn a_planted_bare_require_is_found() {
    let world = World::new();
    world.write(
        "rust/crates/sb-x/node/a.mjs",
        "// require(\"a\")\n * require(\"b\")\nconst r = createRequire(import.meta.url);\nrequire.resolve(\"c\");\nconst d = require(\"d\");\n",
    );
    assert_eq!(
        bare_requires(&world.root, &esm_scripts(&world.root)),
        ["rust/crates/sb-x/node/a.mjs:5"]
    );
}
