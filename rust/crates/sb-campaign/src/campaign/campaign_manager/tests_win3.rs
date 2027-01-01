//! W10-WIN3: what Node and libuv give of a file, a link and a program where Windows' `std` gives
//! something else.

#![allow(clippy::unwrap_used)]

use std::time::{Duration, UNIX_EPOCH};

use super::gdd_repository::read_link;

#[test]
fn a_link_reads_as_it_was_made() {
    let temp = sb_replay::TempDir::new().unwrap();
    let root = sb_log::node_fs::canonicalize(temp.path()).unwrap();
    let at = |name: &str| sb_js::path::join(&[root.to_str().unwrap(), name]);
    std::fs::write(at("GDD.md"), "x").unwrap();
    for (link, to) in [
        ("here", "GDD.md".to_owned()),
        ("full", at("GDD.md")),
        ("dead", at("gone")),
    ] {
        sb_log::node_fs::symlink(&to, &at(link)).unwrap();
        assert_eq!(read_link(&at(link)).unwrap(), to);
    }
}

/// The number is Node's `statSync(f).mtimeMs`; seconds and nanoseconds added first round to
/// another one.
#[test]
fn a_modification_time_rounds_as_node_rounds_it() {
    let temp = sb_replay::TempDir::new().unwrap();
    let file = std::fs::File::create(temp.join("f")).unwrap();
    let at = UNIX_EPOCH + Duration::new(1_767_283_200, 4_938_900);
    file.set_modified(at).unwrap();
    let found = file.metadata().unwrap();
    assert_eq!(super::delivery::mtime_ms(&found), 1_767_283_200_004.939);
}

/// libuv looks for a program in the child's folder before its `PATH`; `std` never looks there.
#[cfg(windows)]
#[test]
fn a_git_in_the_folder_of_the_call_is_the_one_that_runs() {
    use super::git_run::{GitCall, git_sync};
    let temp = sb_replay::TempDir::new().unwrap();
    let root = std::env::var("SystemRoot").unwrap();
    std::fs::copy(
        format!(r"{root}\System32\hostname.exe"),
        temp.join("git.exe"),
    )
    .unwrap();
    let folder = temp.path();
    let said = git_sync(
        &[],
        &GitCall {
            cwd: Some(&folder),
            timeout_ms: 20_000,
            ..GitCall::default()
        },
    )
    .unwrap();
    assert!(!said.trim().is_empty() && !said.contains("usage"), "{said}");
}
