//! The commit, clone and fallback paths against a real git repository, on every system. Nothing
//! reaches a network: the one clone asked for is of a `file:` address, which the allowed
//! protocols (`https` only) refuse before anything is opened.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use sb_codeintel::intelligence::framework::framework_extractor::ExtractorBase;
use sb_codeintel::intelligence::framework::framework_package_configs::framework_package_config;
use sb_codeintel::intelligence::strada_api_sync::{Console, git_fallback_clone};
use sb_js::json::Value;
use sb_replay::TempDir;

#[derive(Default)]
struct Lines(RefCell<Vec<String>>);

impl Console for Lines {
    fn log(&self, line: &str) {
        self.0.borrow_mut().push(line.to_owned());
    }
    fn error(&self, line: &str) {
        self.0.borrow_mut().push(line.to_owned());
    }
}

/// `git <args>` in `dir`, with none of this machine's settings.
fn git(dir: &str, args: &[&str]) -> String {
    let none = Path::new(dir).join("no-such-config");
    let out = Command::new("git")
        .args(["-c", "core.autocrlf=false", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", &none)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Invented Author")
        .env("GIT_AUTHOR_EMAIL", "author@example.invalid")
        .env("GIT_COMMITTER_NAME", "Invented Author")
        .env("GIT_COMMITTER_EMAIL", "author@example.invalid")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// A repository with one commit; its id.
fn repository(dir: &str) -> String {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q"]);
    std::fs::write(format!("{dir}/marker"), "cached\n").unwrap();
    git(dir, &["add", "marker"]);
    git(dir, &["commit", "-q", "-m", "one"]);
    git(dir, &["rev-parse", "HEAD"])
}

fn hash_of(dir: &str) -> Value {
    ExtractorBase {
        source_path: dir.to_owned(),
        package_config: framework_package_config("core").unwrap(),
        source_origin: "env".to_owned(),
    }
    .detect_git_hash()
}

#[test]
fn the_commit_is_the_one_checked_out() {
    let temp = TempDir::new().unwrap();
    let repo = temp.join("repo");
    let commit = repository(&repo);
    assert_eq!(sb_js::len16(&commit), 40);
    assert_eq!(hash_of(&repo), Value::from(commit.as_str()));
    // No commit yet: nothing to name.
    let empty = temp.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    git(&empty, &["init", "-q"]);
    assert_eq!(hash_of(&empty), Value::Null);
}

/// `git_fallback_clone` of `package` into `cache`, from an address no protocol here allows.
fn fall_back(cache: &str, package: &str) -> (Option<String>, Vec<String>) {
    let lines = Rc::new(Lines::default());
    let found = Rc::new(RefCell::new(None));
    let (said, out, cache) = (lines.clone(), found.clone(), cache.to_owned());
    let package = package.to_owned();
    sb_rt::run(async move {
        *out.borrow_mut() = git_fallback_clone(
            package,
            "file:///strada-invented/core.git".to_owned(),
            "Invented".to_owned(),
            Some(cache),
            said,
        )
        .await
        .unwrap();
    })
    .unwrap();
    (found.take(), lines.0.take())
}

/// Moves a folder's own time two days back.
fn age(dir: &str) {
    let then = SystemTime::now() - Duration::from_secs(48 * 3600);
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

#[test]
fn a_real_clone_is_reused_while_fresh_and_kept_when_the_refresh_fails() {
    let temp = TempDir::new().unwrap();
    let cache = temp.join("cache");
    let core = sb_js::path::join(&[&cache, "core"]);
    let commit = repository(&core);

    let (found, lines) = fall_back(&cache, "core");
    assert_eq!(found.as_deref(), Some(core.as_str()));
    assert_eq!(lines, [format!("  Using cached clone: {core}")]);

    age(&core);
    let (found, lines) = fall_back(&cache, "core");
    assert_eq!(found.as_deref(), Some(core.as_str()));
    // What git says of the refusal is its own and differs between versions.
    assert!(
        lines.last().unwrap().starts_with(&format!(
            "  Git fallback failed for Invented; using the older clone at {core}: "
        )),
        "{lines:?}"
    );
    assert_eq!(git(&core, &["rev-parse", "HEAD"]), commit);
    assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1);
}

#[test]
fn a_cache_with_no_commit_is_not_taken_when_the_clone_fails() {
    let temp = TempDir::new().unwrap();
    let cache = temp.join("cache");
    let core = sb_js::path::join(&[&cache, "core"]);
    std::fs::create_dir_all(&core).unwrap();
    git(&core, &["init", "-q"]);

    let (found, lines) = fall_back(&cache, "core");
    assert_eq!(found, None);
    assert_eq!(lines[0], "  Cloning Invented (shallow)...");
    assert!(
        lines[1].starts_with("  Git fallback failed for Invented: "),
        "{lines:?}"
    );
    assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1);
}
