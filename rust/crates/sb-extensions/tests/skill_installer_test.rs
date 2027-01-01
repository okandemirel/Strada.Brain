//! `src/skills/skill-installer.test.ts`. The original mocks `execFileNoThrow`, `node:fs` and the
//! skill config; here git is a [`Host`] that answers from a script and does the clone's work on a
//! real disk in a sandbox, and a failing call is made to fail by what stands at the path.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::Path;
use std::rc::Rc;

use common::Sandbox;
use sb_extensions::skills::World;
use sb_extensions::skills::skill_installer::{
    InstallResult, install_skill_from_repo, is_valid_repo_url, is_valid_skill_name,
};
use sb_js::json::{self, Value};
use sb_proc::host::{Child, ChildEvent, ExitStatus, Host, Listener, ProcError, SpawnSpec};

/// What one command does before it ends, and how it ends.
struct Reply {
    exit_code: i64,
    stdout: &'static str,
    stderr: &'static str,
    /// `false`: the command runs until it is killed.
    ends: bool,
    work: Box<dyn FnOnce()>,
}

fn reply(exit_code: i64, stdout: &'static str, stderr: &'static str) -> Reply {
    Reply {
        exit_code,
        stdout,
        stderr,
        ends: true,
        work: Box::new(|| {}),
    }
}

fn doing(exit_code: i64, work: impl FnOnce() + 'static) -> Reply {
    Reply {
        work: Box::new(work),
        ..reply(exit_code, "", "")
    }
}

struct Call {
    file: String,
    args: Vec<String>,
    /// What the command's environment holds beyond, or instead of, `process.env`.
    extra_env: Vec<(String, String)>,
}

struct Git {
    env: Vec<(String, String)>,
    replies: RefCell<VecDeque<Reply>>,
    calls: RefCell<Vec<Call>>,
    /// The time each killed command had run.
    killed_after: Rc<RefCell<Vec<f64>>>,
}

struct Running {
    listener: Listener,
    ended: Cell<bool>,
    started: f64,
    killed_after: Rc<RefCell<Vec<f64>>>,
}

fn end(listener: &Listener, status: &ExitStatus) {
    listener(ChildEvent::StdoutEnd);
    listener(ChildEvent::StderrEnd);
    listener(ChildEvent::Exit(status.clone()));
    listener(ChildEvent::Close(status.clone()));
}

impl Child for Running {
    fn pid(&self) -> Option<i32> {
        Some(1)
    }
    fn kill(&self, signal: &str) -> bool {
        if self.ended.replace(true) {
            return false;
        }
        self.killed_after
            .borrow_mut()
            .push(sb_rt::date_now() - self.started);
        let (listener, signal) = (self.listener.clone(), signal.to_owned());
        sb_rt::set_timeout(0.0, move || {
            end(
                &listener,
                &ExitStatus {
                    code: None,
                    signal: Some(signal),
                },
            );
        });
        true
    }
}

impl Host for Git {
    fn platform(&self) -> String {
        "linux".to_owned()
    }
    fn env(&self) -> Vec<(String, String)> {
        self.env.clone()
    }
    fn exec_path(&self) -> String {
        String::new()
    }
    fn exists(&self, path: &str) -> bool {
        Path::new(path).exists()
    }
    fn now(&self) -> f64 {
        sb_rt::date_now()
    }
    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        let extra_env = spec
            .env
            .clone()
            .unwrap_or_default()
            .into_iter()
            .filter(|pair| !self.env.contains(pair))
            .collect();
        let started = sb_rt::date_now();
        self.calls.borrow_mut().push(Call {
            file: spec.file,
            args: spec.args,
            extra_env,
        });
        // A command the script does not name fails.
        let next = self.replies.borrow_mut().pop_front();
        let next = next.unwrap_or_else(|| reply(1, "", ""));
        (next.work)();
        let running = Rc::new(Running {
            listener: listener.clone(),
            ended: Cell::new(false),
            started,
            killed_after: self.killed_after.clone(),
        });
        if next.ends {
            let ended = running.clone();
            let (stdout, stderr, code) = (next.stdout, next.stderr, next.exit_code);
            sb_rt::set_timeout(0.0, move || {
                ended.ended.set(true);
                if !stdout.is_empty() {
                    listener(ChildEvent::Stdout(stdout.as_bytes().to_vec()));
                }
                if !stderr.is_empty() {
                    listener(ChildEvent::Stderr(stderr.as_bytes().to_vec()));
                }
                end(
                    &listener,
                    &ExitStatus {
                        code: Some(code),
                        signal: None,
                    },
                );
            });
        }
        Ok(running)
    }
    fn kill(&self, _pid: f64, _signal: &str) -> bool {
        false
    }
}

struct Install {
    sandbox: Sandbox,
    git: Rc<Git>,
    world: World,
}

impl Install {
    fn new() -> Self {
        let sandbox = Sandbox::new(&json::parse("[]").unwrap());
        let git = Rc::new(Git {
            env: sandbox.world.env.entries(),
            replies: RefCell::default(),
            calls: RefCell::default(),
            killed_after: Rc::default(),
        });
        let world = World {
            host: git.clone(),
            ..sandbox.world.clone()
        };
        Install {
            sandbox,
            git,
            world,
        }
    }

    /// `<app home>/skills/<name>`.
    fn dir(&self, name: &str) -> String {
        sb_js::path::join(&[&self.sandbox.t, "home/skills", name])
    }

    fn config(&self) -> String {
        format!("{}/home/skills.json", self.sandbox.t)
    }

    fn script(&self, replies: Vec<Reply>) {
        self.git.replies.borrow_mut().extend(replies);
    }

    fn version(&self) -> Reply {
        reply(0, "git version 2.40.0", "")
    }

    /// A clone that leaves these files.
    fn clone_leaving(&self, name: &str, exit_code: i64, files: &'static [&'static str]) -> Reply {
        let dir = self.dir(name);
        doing(exit_code, move || {
            std::fs::create_dir_all(&dir).unwrap();
            for file in files {
                std::fs::write(format!("{dir}/{file}"), "x").unwrap();
            }
        })
    }

    fn install(&self, name: &str, url: &str) -> InstallResult {
        let (world, name, url) = (self.world.clone(), name.to_owned(), url.to_owned());
        sb_rt::run(async move { install_skill_from_repo(world, name, url).await.unwrap() }).unwrap()
    }
}

const URL: &str = "https://github.com/x/y";

fn error(result: &InstallResult) -> String {
    assert!(!result.success);
    result.error.as_ref().unwrap().to_string_lossy()
}

fn exists(path: &str) -> bool {
    Path::new(path).exists()
}

#[test]
fn accepts_valid_alphanumeric_names() {
    for name in ["gmail", "my-skill", "skill_v2", "my.skill.v1", "A-Z_test"] {
        assert!(is_valid_skill_name(name), "{name}");
    }
}

#[test]
fn rejects_empty_string() {
    assert!(!is_valid_skill_name(""));
}

#[test]
fn rejects_names_with_special_characters() {
    for name in [
        "my skill",
        "skill@name",
        "skill/name",
        "skill\\name",
        "$(whoami)",
    ] {
        assert!(!is_valid_skill_name(name), "{name}");
    }
}

#[test]
fn rejects_dot_only_names() {
    for name in [".", "..", "..."] {
        assert!(!is_valid_skill_name(name), "{name}");
    }
}

#[test]
fn accepts_names_with_dots_that_are_not_dot_only() {
    assert!(is_valid_skill_name(".hidden"));
    assert!(is_valid_skill_name("a.b"));
}

#[test]
fn accepts_valid_https_urls() {
    assert!(is_valid_repo_url("https://github.com/user/repo"));
    assert!(is_valid_repo_url("https://gitlab.com/user/repo.git"));
}

#[test]
fn rejects_http_urls() {
    assert!(!is_valid_repo_url("http://github.com/user/repo"));
}

#[test]
fn rejects_ssh_urls() {
    assert!(!is_valid_repo_url("ssh://git@github.com/user/repo"));
}

#[test]
fn rejects_git_protocol() {
    assert!(!is_valid_repo_url("git://github.com/user/repo"));
}

#[test]
fn rejects_file_protocol() {
    assert!(!is_valid_repo_url("file:///tmp/evil"));
}

#[test]
fn rejects_ext_protocol() {
    assert!(!is_valid_repo_url("ext::sh -c evil"));
}

#[test]
fn rejects_invalid_non_url_strings() {
    assert!(!is_valid_repo_url("not-a-url"));
    assert!(!is_valid_repo_url(""));
}

#[test]
fn rejects_invalid_skill_name() {
    let result = Install::new().install("bad name!", URL);
    assert!(error(&result).contains("Invalid skill name"));
}

#[test]
fn rejects_non_https_repo_url() {
    let result = Install::new().install("my-skill", "ssh://git@github.com/x/y");
    assert!(error(&result).contains("Only HTTPS"));
}

#[test]
fn returns_error_when_git_is_not_available() {
    let i = Install::new();
    i.script(vec![reply(127, "", "command not found: git")]);
    assert!(error(&i.install("my-skill", URL)).contains("git is not installed"));
}

#[test]
fn returns_error_when_skill_directory_already_exists() {
    let i = Install::new();
    std::fs::create_dir_all(i.dir("my-skill")).unwrap();
    i.script(vec![i.version()]);
    assert!(error(&i.install("my-skill", URL)).contains("already installed"));
}

/// `my-skill.` is a name of its own to Node; the system alone looks for `my-skill`.
#[cfg(windows)]
#[test]
fn a_skill_directory_is_looked_for_under_the_name_node_gives_it() {
    let i = Install::new();
    let dir = i.dir("my-skill.");
    sb_log::node_fs::make_dirs(std::path::Path::new(&dir)).unwrap();
    i.script(vec![i.version()]);
    assert!(error(&i.install("my-skill.", URL)).contains("already installed"));
}

#[test]
fn returns_error_and_cleans_up_on_git_clone_failure() {
    let i = Install::new();
    let mut failed = i.clone_leaving("my-skill", 128, &["partial"]);
    failed.stderr = "fatal: repository not found";
    i.script(vec![i.version(), failed]);
    assert!(error(&i.install("my-skill", URL)).contains("Git clone failed"));
    assert_eq!(i.git.calls.borrow().len(), 2);
    assert!(!exists(&i.dir("my-skill")));
}

#[test]
fn successfully_clones_validates_skill_md_and_enables_the_skill() {
    let i = Install::new();
    i.script(vec![
        i.version(),
        i.clone_leaving("my-skill", 0, &["SKILL.md"]),
    ]);
    let result = i.install("my-skill", URL);
    assert!(result.success, "{:?}", result.error);
    assert_eq!(result.target_dir, Some(i.dir("my-skill")));
    let config = json::parse(&std::fs::read_to_string(i.config()).unwrap()).unwrap();
    let enabled = config
        .get("entries")
        .and_then(|e| e.get("my-skill"))
        .and_then(|e| e.get("enabled"));
    assert_eq!(enabled, Some(&Value::Bool(true)));
}

#[test]
fn fails_removes_the_clone_and_enables_nothing_when_the_repo_has_no_skill_md() {
    let i = Install::new();
    i.script(vec![
        i.version(),
        i.clone_leaving("my-skill", 0, &["README.md"]),
    ]);
    let message = error(&i.install("my-skill", URL));
    assert!(message.contains("SKILL.md"));
    assert!(message.contains("not a skill"));
    assert!(!exists(&i.config()));
    assert!(!exists(&i.dir("my-skill")));
}

/// A `skills.json` that cannot be parsed refuses the enable write.
fn unreadable_config(i: &Install) {
    std::fs::create_dir_all(format!("{}/home", i.sandbox.t)).unwrap();
    std::fs::write(i.config(), "x").unwrap();
}

#[test]
fn reports_failure_and_removes_the_clone_when_the_skill_cannot_be_enabled() {
    let i = Install::new();
    unreadable_config(&i);
    i.script(vec![
        i.version(),
        i.clone_leaving("my-skill", 0, &["SKILL.md"]),
    ]);
    let message = error(&i.install("my-skill", URL));
    assert!(message.contains("could not be read"), "{message}");
    assert!(message.contains("nothing was installed"), "{message}");
    assert!(!exists(&i.dir("my-skill")));
}

// Unix only: below a file, Windows says `ENOENT`, which `rm` with `force` takes for removed.
#[cfg(not(windows))]
#[test]
fn says_the_clone_is_still_there_when_it_cannot_be_removed_after_the_enable_failed() {
    let i = Install::new();
    unreadable_config(&i);
    // The pin's `rev-parse` runs between the clone and the removal: there the folder of the
    // managed skills becomes a file, so that removing what was under it fails (ENOTDIR).
    let skills = format!("{}/home/skills", i.sandbox.t);
    let blocked = doing(128, move || {
        std::fs::remove_dir_all(&skills).unwrap();
        std::fs::write(&skills, "x").unwrap();
    });
    i.script(vec![
        i.version(),
        i.clone_leaving("my-skill", 0, &["SKILL.md"]),
        blocked,
    ]);
    let message = error(&i.install("my-skill", URL));
    let kept = format!("could not be removed: {}", i.dir("my-skill"));
    assert!(message.contains(&kept), "{message}");
    assert!(!message.contains("nothing was installed"), "{message}");
}

#[test]
fn passes_correct_arguments_to_git_clone() {
    // The time stands still but for the timers, so the clone's timeout is measured exactly.
    let i = Install::new();
    let mut hangs = reply(0, "", "");
    hangs.ends = false;
    i.script(vec![i.version(), hangs]);
    let (world, url) = (i.world.clone(), "https://github.com/owner/repo".to_owned());
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        install_skill_from_repo(world, "test-skill".to_owned(), url)
            .await
            .unwrap()
    })
    .unwrap();
    let calls = i.git.calls.borrow();
    let clone = &calls[1];
    assert_eq!(clone.file, "git");
    assert_eq!(
        clone.args,
        [
            "clone",
            "--depth",
            "1",
            "--",
            "https://github.com/owner/repo",
            &i.dir("test-skill"),
        ]
    );
    assert_eq!(*i.git.killed_after.borrow(), [60_000.0]);
    assert_eq!(
        clone.extra_env,
        [("GIT_ALLOW_PROTOCOL".to_owned(), "https".to_owned())]
    );
}

#[test]
fn does_not_throw_if_cleanup_after_failed_clone_also_fails() {
    let i = Install::new();
    // The clone leaves a file where the folder of the managed skills goes: removing the target
    // under it fails (ENOTDIR).
    let skills = format!("{}/home/skills", i.sandbox.t);
    let failed = doing(1, move || {
        std::fs::create_dir_all(Path::new(&skills).parent().unwrap()).unwrap();
        std::fs::write(&skills, "x").unwrap();
    });
    i.script(vec![i.version(), failed]);
    let result = i.install("my-skill", URL);
    assert!(!result.success);
}
