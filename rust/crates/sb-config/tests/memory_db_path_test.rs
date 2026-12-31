//! `src/config/memory-db-path.test.ts`: where the stores live when an operator names a home.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;

use sb_config::config::config::{MemoryDbPath, resolve_memory_db_path};
use sb_log::runtime_paths::Env;
use support::Project;

const CWD: &str = "/work/checkout";

fn resolve(configured: Option<&str>, home: Option<&str>, cwd: &str) -> MemoryDbPath {
    let pairs: Vec<(&str, &str)> = home.map(|h| ("STRADA_HOME", h)).into_iter().collect();
    let env: Env = Project::only(&pairs);
    let host = Project::new().host(Env::new());
    resolve_memory_db_path(configured, &env, cwd, &host)
}

fn at(path: &str) -> MemoryDbPath {
    MemoryDbPath {
        path: path.to_owned(),
        legacy_kept: None,
    }
}

#[test]
fn puts_the_stores_under_an_explicit_home_when_the_working_directory_holds_none() {
    assert_eq!(
        resolve(None, Some("/srv/run-home"), CWD),
        at(&sb_js::path::join(&["/srv/run-home", ".strada-memory"]))
    );
}

#[test]
fn keeps_a_store_the_working_directory_already_holds_and_says_which_it_kept() {
    let p = Project::new();
    fs::create_dir_all(p.path(".strada-memory")).unwrap();
    assert_eq!(
        resolve(None, Some("/srv/run-home"), &p.root),
        MemoryDbPath {
            path: p.path(".strada-memory"),
            legacy_kept: Some(sb_js::path::join(&["/srv/run-home", ".strada-memory"])),
        }
    );
}

#[test]
fn leaves_an_installation_with_no_home_set_exactly_as_it_was() {
    assert_eq!(resolve(None, None, CWD), at(".strada-memory"));
}

#[test]
fn never_overrides_a_path_the_operator_named() {
    for named in ["/var/lib/strada/db", "state/db"] {
        assert_eq!(resolve(Some(named), Some("/srv/run-home"), CWD), at(named));
    }
}
