//! `src/path-containment-ratchet.test.ts` over the Rust tree. Contract:
//! docs/contracts/path-containment.md, rule no-hand-rolled-containment.

#![allow(clippy::unwrap_used)]

mod checks_common;
mod common;

use common::World;
use xtask::ratchets::path_containment::{self, BASELINE, PRODUCER};

fn measured() -> Vec<(String, usize)> {
    path_containment::measure(&checks_common::repository())
}

#[test]
fn no_file_outside_the_baseline_hand_rolls_a_containment_check() {
    assert!(checks_common::repository().join(PRODUCER).is_file());
    assert_eq!(
        path_containment::fresh(&measured(), BASELINE),
        Vec::<String>::new(),
        "new hand-rolled containment: use {PRODUCER}"
    );
}

#[test]
fn no_baselined_file_gained_one() {
    assert_eq!(
        path_containment::grown(&measured(), BASELINE),
        Vec::<String>::new(),
        "use {PRODUCER} instead of adding a copy"
    );
}

#[test]
fn the_baseline_is_lowered_as_soon_as_a_file_is_migrated() {
    assert_eq!(
        path_containment::stale(&measured(), BASELINE),
        Vec::<String>::new(),
        "lower these lines in BASELINE (delete at zero) so the ratchet holds"
    );
}

#[test]
fn every_idiom_is_found_when_planted_and_comments_and_the_producer_are_not() {
    let planted = [
        r#"rel.starts_with("..")"#,
        r#"rel.starts_with(&format!("..{SEP}"))"#,
        r#"x.starts_with(&format!("{root}/"))"#,
        r#"x.starts_with(&format!("{}{SEP}", root))"#,
        r#"x.starts_with(&format!("{root}{SEP}"))"#,
        r#"x.starts_with(&[root, SEP].concat())"#,
        r#"if root.ends_with(SEP) { root } else { root + SEP }"#,
        r#"x.starts_with(&format!("{}{}", root, MAIN_SEPARATOR))"#,
        r#"x.starts_with(&(root + SEP))"#,
        r#"parts.next() != Some("..")"#,
        r#"step.split('/').any(|s| s == "..")"#,
        r#"x.starts_with(&format!("{root}{}", path::SEP))"#,
        r#"path.components().any(|c| c == Component::ParentDir)"#,
    ];
    let world = World::new();
    for (i, line) in planted.iter().enumerate() {
        world.write(
            &format!("rust/crates/sb-x/src/f{i:02}.rs"),
            &format!("fn f() {{ {line}; }}\n"),
        );
    }
    world.write(
        "rust/crates/sb-x/src/c.rs",
        "// x.starts_with(\"..\")\n * starts_with(\"..\")\n",
    );
    world.write("rust/crates/sb-x/src/r.rs", "x.starts_with(r\"..\\\")\n");
    world.write(
        "rust/crates/sb-testkit/src/tests/helpers/h.rs",
        "x.starts_with(\"..\")\n",
    );
    world.write(PRODUCER, "x.starts_with(\"..\")\n");
    world.write("rust/crates/sb-x/tests/t.rs", "x.starts_with(\"..\")\n");
    let found = path_containment::measure(&world.root);
    let files: Vec<&str> = found.iter().map(|(f, _)| f.as_str()).collect();
    let want: Vec<String> = (0..planted.len())
        .map(|i| format!("rust/crates/sb-x/src/f{i:02}.rs"))
        .chain(["rust/crates/sb-x/src/r.rs".to_owned()])
        .collect();
    assert_eq!(files, want);
    assert_eq!(path_containment::fresh(&found, &[]).len(), want.len());
    assert_eq!(
        path_containment::grown(&found, &[("rust/crates/sb-x/src/f00.rs", 0)]),
        ["rust/crates/sb-x/src/f00.rs: 0 -> 1"]
    );
    assert_eq!(
        path_containment::stale(&found, &[("rust/crates/sb-x/src/f00.rs", 2)]),
        ["rust/crates/sb-x/src/f00.rs: baseline 2, now 1"]
    );
}
