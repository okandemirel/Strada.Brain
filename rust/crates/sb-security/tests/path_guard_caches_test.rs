//! `src/security/path-guard-caches.test.ts`.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod paths_common;

use std::fs;

use paths_common::*;
use sb_replay::TempDir;
use sb_security::security::path_guard::{
    PATH_GUARD_CACHE_MAX_ROOTS, lease_owner_root_of, path_guard_cache_sizes, validate_path,
};

#[test]
fn hold_at_most_the_bound_of_roots_however_many_leases_come_and_go() {
    let base = TempDir::new().unwrap();
    let base_path = base.path();
    on_spine(async move {
        let roots = PATH_GUARD_CACHE_MAX_ROOTS + 60;
        for i in 0..roots {
            let root = format!("{base_path}/task-{i:x}");
            mkdirs(&root);
            write(
                &format!("{root}/.strada-lease-owner.json"),
                &root_record(&base_path),
            );
            // Old enough for the owner cache to keep it.
            sb_rt::use_virtual_time();
            sb_rt::sleep(10_000.0).await;
            let result = validate_path(&root, "Assets/a.cs", ALLOW_MISSING)
                .await
                .unwrap();
            assert!(result.valid);
            assert_eq!(lease_owner_root_of(&root), Some(base_path.clone()));
        }
        let (real_roots, lease_owners) = path_guard_cache_sizes();
        assert!(real_roots <= PATH_GUARD_CACHE_MAX_ROOTS);
        assert!(lease_owners <= PATH_GUARD_CACHE_MAX_ROOTS);
    });
}

#[test]
fn re_resolves_a_root_that_now_names_a_different_directory() {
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
    });
}
