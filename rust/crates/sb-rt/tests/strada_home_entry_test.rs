//! `src/common/strada-home-entry.test.ts`. No logger is created here, so the notice goes to
//! standard error, which each case reads from a child of this test's own binary.

#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::fs;
use std::process::Command;

use sb_js::path::join;
use sb_replay::TempDir;
use sb_rt::common::strada_home_entry::resolve_strada_home_entry_in;

const CHILD: &str = "SB_HOME_ENTRY";

struct World {
    _root: TempDir,
    home: String,
    app_home: String,
}

fn world() -> World {
    let root = TempDir::new().unwrap();
    let (home, app_home) = (root.join("home"), root.join("app-home"));
    fs::create_dir(&home).unwrap();
    World {
        _root: root,
        home,
        app_home,
    }
}

/// Resolves each entry in a child and returns what it got and the warnings it printed.
fn resolve(home: &str, app_home: &str, entries: &[&str]) -> (Vec<String>, Vec<String>) {
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "the_child_resolves", "--nocapture"])
        .env(CHILD, [&[home, app_home], entries].concat().join("\n"))
        .output()
        .unwrap();
    assert!(child.status.success());
    let lines = |bytes: &[u8], start: &str| {
        String::from_utf8_lossy(bytes)
            .lines()
            .filter_map(|line| line.split_once(start).map(|(_, rest)| rest.to_owned()))
            .collect::<Vec<_>>()
    };
    let warned = lines(&child.stderr, "Using ");
    (lines(&child.stdout, "entry "), warned)
}

#[test]
fn the_child_resolves() {
    let Ok(given) = std::env::var(CHILD) else {
        return;
    };
    let mut given = given.split('\n');
    let home = given.next().unwrap();
    let env = HashMap::from([
        ("HOME".to_owned(), home.to_owned()),
        ("STRADA_HOME".to_owned(), given.next().unwrap().to_owned()),
    ]);
    for entry in given {
        println!(
            "\nentry {}",
            resolve_strada_home_entry_in(&env, home, &[entry])
        );
    }
}

#[test]
fn puts_an_entry_under_the_app_home_strada_home_not_homedir_strada() {
    let w = world();
    let (got, warned) = resolve(&w.home, &w.app_home, &["skills", "unity-asset-store.json"]);
    assert_eq!(
        got,
        [
            join(&[&w.app_home, "skills"]),
            join(&[&w.app_home, "unity-asset-store.json"])
        ]
    );
    assert!(warned.is_empty());
}

#[test]
fn keeps_using_an_entry_only_strada_holds_and_names_both_paths_once() {
    let w = world();
    let legacy = join(&[&w.home, ".strada", "skills"]);
    fs::create_dir_all(&legacy).unwrap();
    let (got, warned) = resolve(&w.home, &w.app_home, &["skills", "skills"]);
    assert_eq!(got, [legacy.clone(), legacy.clone()]);
    assert_eq!(warned.len(), 1);
    assert!(warned[0].contains(&legacy));
    assert!(warned[0].contains(&join(&[&w.app_home, "skills"])));
}

#[test]
fn takes_the_app_homes_entry_once_there_is_one() {
    let w = world();
    fs::create_dir_all(join(&[&w.home, ".strada", "skills"])).unwrap();
    fs::create_dir_all(join(&[&w.app_home, "skills"])).unwrap();
    let (got, warned) = resolve(&w.home, &w.app_home, &["skills"]);
    assert_eq!(got, [join(&[&w.app_home, "skills"])]);
    assert!(warned.is_empty());
}

#[test]
fn says_nothing_when_the_app_home_is_strada_itself() {
    let w = world();
    let own = join(&[&w.home, ".strada"]);
    fs::create_dir_all(join(&[&own, "skills"])).unwrap();
    let (got, warned) = resolve(&w.home, &own, &["skills"]);
    assert_eq!(got, [join(&[&own, "skills"])]);
    assert!(warned.is_empty());
}

/// As the original, not run by the administrator, whom no mode keeps out.
#[cfg(unix)]
#[test]
fn hands_back_a_strada_entry_it_cannot_inspect_so_the_callers_own_read_fails_closed() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let w = world();
    if fs::metadata(&w.home).unwrap().uid() == 0 {
        return;
    }
    let legacy_dir = join(&[&w.home, ".strada"]);
    fs::create_dir(&legacy_dir).unwrap();
    fs::write(format!("{legacy_dir}/skills.json"), "{}").unwrap();
    fs::set_permissions(&legacy_dir, fs::Permissions::from_mode(0o000)).unwrap();
    let (got, _) = resolve(&w.home, &w.app_home, &["skills.json"]);
    fs::set_permissions(&legacy_dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(got, [format!("{legacy_dir}/skills.json")]);
}
