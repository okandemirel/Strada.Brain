//! `src/security/path-guard-ino-precision.test.ts`. The ids here are whole 64-bit numbers
//! and `stat` has no stand-in: the re-pointed root is what is asserted.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod paths_common;

use std::fs;

use paths_common::*;
use sb_replay::TempDir;
use sb_security::security::path_guard::validate_path;

#[test]
fn re_resolves_a_root_re_pointed_at_another_directory() {
    let base = TempDir::new().unwrap();
    let (first, second) = (base.join("first"), base.join("second"));
    mkdirs(&first);
    mkdirs(&second);
    write(&format!("{first}/a.txt"), "a");
    write(&format!("{second}/b.txt"), "b");
    let root = base.join("project");
    link(&first, &root);
    on_spine(async move {
        assert!(validate_path(&root, "a.txt", PLAIN).await.unwrap().valid);

        fs::remove_file(&root).unwrap();
        link(&second, &root);
        let result = validate_path(&root, "b.txt", PLAIN).await.unwrap();
        assert_eq!(result.error, None);
        assert!(result.valid);
        // And the old root's files are not reachable through the new one.
        let old = validate_path(&root, "../first/a.txt", PLAIN).await.unwrap();
        assert!(!old.valid);
    });
}
