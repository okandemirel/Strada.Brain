//! `kept-lease.test.ts`. The two cases that commit a shed lease need the lease manager (W4-WS2).

#![allow(clippy::unwrap_used)]

mod common;

use common::*;
use sb_workspace::agents::multi::kept_lease::*;

struct Fixture {
    temp: TempDir,
    lease: String,
}

impl Fixture {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let lease = temp.join("task-1");
        put(&lease, "Library/Artifacts/blob", "cache");
        put(&lease, "Assets/Scripts/Work.cs", "class Work {}");
        Fixture { temp, lease }
    }

    fn shed(&self, root: &str, names: Option<&[&str]>) -> ShedResult {
        let names: Option<Vec<String>> = names.map(|n| n.iter().map(|&s| s.to_owned()).collect());
        let lease = KeptLease {
            path: self.lease.clone(),
            lease_root: root.to_owned(),
        };
        shed_kept_lease(&lease, names.as_deref()).unwrap()
    }
}

#[test]
fn drops_the_engine_cache_and_keeps_the_unpublished_work() {
    let f = Fixture::new();
    let shed = f.shed(&f.temp.path(), Some(&["Library", "Temp"]));
    assert_eq!(shed.removed, ["Library"]);
    assert!(!exists(&f.lease, "Library"));
    assert!(exists(&f.lease, "Assets/Scripts/Work.cs"));
}

#[test]
fn drops_what_the_default_copy_exclude_list_names_when_none_is_given() {
    let f = Fixture::new();
    let shed = f.shed(&f.temp.path(), None);
    assert!(shed.removed.iter().any(|n| n == "Library"));
}

#[test]
fn drops_nothing_while_a_unity_editor_may_hold_the_lease_open() {
    let f = Fixture::new();
    put(&f.lease, "Temp/UnityLockfile", "");
    let shed = f.shed(&f.temp.path(), Some(&["Library", "Temp"]));
    assert!(shed.removed.is_empty());
    assert!(shed.skipped.unwrap().contains("UnityLockfile"));
    assert!(exists(&f.lease, "Library/Artifacts/blob"));
}

#[test]
fn never_follows_a_symlink_out_of_the_lease() {
    let f = Fixture::new();
    let outside = f.temp.join("outside");
    put(&outside, "keep.txt", "not the lease's");
    std::fs::remove_dir_all(format!("{}/Library", f.lease)).unwrap();
    link(&outside, &format!("{}/Library", f.lease));
    assert!(
        f.shed(&f.temp.path(), Some(&["Library"]))
            .removed
            .is_empty()
    );
    assert!(exists(&outside, "keep.txt"));
}

#[test]
fn ignores_a_name_that_is_not_a_single_path_segment() {
    let f = Fixture::new();
    let names = ["../task-1/Assets", "..", "Assets/Scripts"];
    assert!(f.shed(&f.temp.path(), Some(&names)).removed.is_empty());
    assert!(exists(&f.lease, "Assets/Scripts/Work.cs"));
}

#[test]
fn touches_nothing_outside_its_lease_root() {
    let f = Fixture::new();
    let shed = f.shed(&f.temp.join("elsewhere"), Some(&["Library"]));
    assert!(shed.removed.is_empty());
    assert!(exists(&f.lease, "Library"));
}
