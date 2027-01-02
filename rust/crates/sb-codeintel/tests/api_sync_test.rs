//! Port of `intelligence/strada-api-sync.test.ts`, but for the case that changes `HOME`
//! (`api_sync_home_test.rs`).

#![allow(clippy::unwrap_used)]

mod fw_support;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use fw_support::*;
use sb_codeintel::intelligence::strada_api_sync::{Console, git_fallback_clone};
use sb_replay::TempDir;

/// `clone` writes a checkout beside the cache, `rev-parse` checks one. The folder above the
/// cache holds the order to fail and the list of clones.
const GIT: &str = r#"#!/bin/sh
if [ "$1" = "-C" ]; then
  [ "$3" = "rev-parse" ] || exit 1
  if [ -f "$2/.git/no-head" ]; then echo "fatal: Needed a single revision" >&2; exit 128; fi
  echo 0123abcd; exit 0
fi
[ "$1" = "clone" ] || exit 1
dest="$6"
top=$(dirname "$(dirname "$dest")")
echo "$dest" >> "$top/clones"
mkdir -p "$dest/.git"
if [ -f "$top/clone-fails" ]; then echo "network unreachable" >&2; exit 128; fi
printf 'fresh clone' > "$dest/marker"
"#;

/// Gives a folder this modification time.
fn set_folder_time(dir: &str, then: SystemTime) {
    let mut options = std::fs::OpenOptions::new();
    #[cfg(not(windows))]
    options.read(true);
    // A folder is opened for writing only with the flag that names it as one.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.write(true).custom_flags(0x0200_0000);
    }
    options.open(dir).unwrap().set_modified(then).unwrap();
}

struct Silent;

impl Console for Silent {
    fn log(&self, _: &str) {}
    fn error(&self, _: &str) {}
}

struct Cache {
    top: TempDir,
}

impl Cache {
    fn new() -> Self {
        static BIN: OnceLock<TempDir> = OnceLock::new();
        BIN.get_or_init(|| install_git(GIT));
        let top = TempDir::new().unwrap();
        std::fs::create_dir(top.join("cache")).unwrap();
        Self { top }
    }

    fn root(&self) -> String {
        self.top.join("cache").to_string()
    }

    fn fail_clones(&self) {
        write(&self.top.join("clone-fails").to_string(), "");
    }

    fn clone_calls(&self) -> usize {
        std::fs::read_to_string(self.top.join("clones")).map_or(0, |t| t.lines().count())
    }

    fn names(&self) -> Vec<String> {
        std::fs::read_dir(self.root())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }

    fn leftovers(&self) -> Vec<String> {
        let mut names = self.names();
        names.retain(|n| n.contains(".clone-"));
        names
    }

    fn existing_clone(&self, state: &str, age: Duration) -> String {
        let dir = format!("{}/core", self.root());
        write(&format!("{dir}/marker"), "older clone");
        if state != "not-a-repo" {
            std::fs::create_dir_all(format!("{dir}/.git")).unwrap();
        }
        if state == "no-head" {
            write(&format!("{dir}/.git/no-head"), "");
        }
        set_folder_time(&dir, SystemTime::now() - age);
        dir
    }

    fn clone_core(&self) -> Option<String> {
        let root = self.root();
        let found = Rc::new(RefCell::new(None));
        let out = Rc::clone(&found);
        run(async move {
            *out.borrow_mut() = git_fallback_clone(
                "core".to_owned(),
                "https://example.invalid/core.git".to_owned(),
                "Core".to_owned(),
                Some(root),
                Rc::new(Silent),
            )
            .await
            .unwrap();
        });
        found.take()
    }
}

fn marker(dir: &str) -> String {
    std::fs::read_to_string(format!("{dir}/marker")).unwrap()
}

#[test]
fn reuses_a_fresh_valid_clone_without_cloning() {
    let cache = Cache::new();
    let dir = cache.existing_clone("valid", Duration::ZERO);
    assert_eq!(cache.clone_core(), Some(dir));
    assert_eq!(cache.clone_calls(), 0);
}

#[test]
fn replaces_a_leftover_directory_that_is_not_a_checkout() {
    let cache = Cache::new();
    let dir = cache.existing_clone("not-a-repo", Duration::ZERO);
    assert_eq!(cache.clone_core(), Some(dir.clone()));
    assert_eq!(marker(&dir), "fresh clone");
    assert!(cache.leftovers().is_empty());
}

#[test]
fn replaces_a_clone_whose_head_does_not_resolve() {
    let cache = Cache::new();
    let dir = cache.existing_clone("no-head", Duration::ZERO);
    cache.clone_core();
    assert_eq!(cache.clone_calls(), 1);
    assert_eq!(marker(&dir), "fresh clone");
}

#[test]
fn refreshes_a_day_old_clone_and_keeps_serving_it_when_the_refresh_fails() {
    let cache = Cache::new();
    let dir = cache.existing_clone("valid", Duration::from_secs(25 * 60 * 60));
    cache.fail_clones();
    assert_eq!(cache.clone_core(), Some(dir.clone()));
    assert_eq!(cache.clone_calls(), 1);
    assert_eq!(marker(&dir), "older clone");
    assert!(cache.leftovers().is_empty());
}

#[test]
fn leaves_nothing_behind_when_a_first_clone_fails() {
    let cache = Cache::new();
    cache.fail_clones();
    assert_eq!(cache.clone_core(), None);
    assert!(cache.names().is_empty());
}
