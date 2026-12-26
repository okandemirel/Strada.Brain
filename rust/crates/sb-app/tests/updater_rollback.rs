//! `core/auto-updater-rollback.test.ts`. The cases about uncommitted work run real `git` in
//! scratch folders, against a bare repository there.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod updater_common;

use std::cell::{Cell, RefCell};
use std::process::Command;
use std::rc::Rc;

use sb_app::core::auto_updater::{
    AutoUpdater, SpawnWithTimeoutOptions, UpdateError, spawn_with_timeout,
};
use sb_app::core::update_history::{read_update_history, read_update_hold};
use sb_js::json::Value;
use sb_proc::host::SystemHost;
use sb_replay::TempDir;
use sb_rt::Task;
use updater_common::*;

const PRE: &str = "1b527dbfbe451abb35ebd81977c14c073340c204";
const POST: &str = "235e5f9f0000000000000000000000000000aaaa";
const MINE: &str = "dde791790000000000000000000000000000bbbb";

type Answer = Task<Result<String, UpdateError>>;

#[derive(Clone, Copy, Default)]
struct GitOpts {
    commit_during_window: bool,
    rebuild_fails: bool,
    reset_fails: bool,
}

/// A git the case can move under the updater's feet, as a real commit does.
#[derive(Clone)]
struct FakeGit {
    head: Rc<RefCell<String>>,
    resets: Rc<RefCell<Vec<String>>>,
    opts: GitOpts,
}

impl FakeGit {
    fn new(opts: GitOpts) -> Self {
        Self {
            head: Rc::new(RefCell::new(PRE.to_owned())),
            resets: Rc::default(),
            opts,
        }
    }

    fn run(&self, call: &Call) -> Answer {
        let sub = call.args.join(" ");
        if call.cmd == "npm" {
            // The build is what fails, and it is also when the outside world gets to commit.
            if sub.starts_with("run build") {
                if *self.head.borrow() == PRE && !self.opts.rebuild_fails {
                    return ok("");
                }
                if self.opts.commit_during_window {
                    *self.head.borrow_mut() = MINE.to_owned();
                }
                return fail("build failed");
            }
            return ok("");
        }
        if call.cmd != "git" {
            return ok("");
        }
        // In place of the original's stubbed `resolveGitUpstream`.
        if sub == "rev-parse --abbrev-ref --symbolic-full-name @{upstream}" {
            return ok("origin/main");
        }
        if sub.starts_with("rev-parse") {
            return ok(self.head.borrow().clone());
        }
        if sub.starts_with("pull") {
            *self.head.borrow_mut() = POST.to_owned();
            return ok("");
        }
        if sub.starts_with("reset --hard") {
            if self.opts.reset_fails {
                return fail("fatal: Unable to create '.git/index.lock': File exists.");
            }
            let to = call.args.get(2).cloned();
            self.resets
                .borrow_mut()
                .push(to.clone().unwrap_or_default());
            if let Some(to) = to {
                *self.head.borrow_mut() = to;
            }
            return ok("");
        }
        if sub.starts_with("remote") {
            return ok("origin");
        }
        if sub.starts_with("rev-list") {
            return ok("1");
        }
        if sub.starts_with("symbolic-ref") || sub.starts_with("branch") {
            return ok("main");
        }
        ok("")
    }
}

struct Faked {
    root: TempDir,
    state: TempDir,
}

fn faked_folders() -> Faked {
    Faked {
        root: TempDir::new().unwrap(),
        state: TempDir::new().unwrap(),
    }
}

/// An updater over `answer`, with nothing else replaced.
fn faked(folders: &Faked, calls: &Calls, answer: impl Fn(&Call) -> Answer + 'static) -> Rig {
    let mut rig = Rig::new(&folders.root.path(), &folders.state.path());
    rig.options.command_runner = Some(runner(calls, answer));
    rig
}

fn on(git: &FakeGit) -> impl Fn(&Call) -> Answer + 'static {
    let git = git.clone();
    move |call| git.run(call)
}

async fn perform(updater: &AutoUpdater) {
    // The build failure is the point.
    let _ = updater.test_perform_git_update().await;
}

fn last(root: &str) -> Value {
    read_update_history(root).pop().unwrap()
}

#[test]
fn refuses_to_reset_when_the_branch_moved_after_the_pull() {
    run(async {
        let folders = faked_folders();
        let git = FakeGit::new(GitOpts {
            commit_during_window: true,
            ..GitOpts::default()
        });
        let rig = faked(&folders, &Calls::default(), on(&git));
        perform(&rig.build()).await;

        assert!(git.resets.borrow().is_empty());
        assert_eq!(*git.head.borrow(), MINE); // the commit survives
        assert!(rig.said().contains("rollback REFUSED"));
        // `strada status` reads this.
        let event = last(&folders.root.path());
        assert_eq!(field(&event, "kind"), "rollback-refused");
        assert_eq!(field(&event, "to"), MINE);
    });
}

#[test]
fn rebuilds_the_rolled_back_source_after_a_failed_build_cor_4() {
    run(async {
        let folders = faked_folders();
        let git = FakeGit::new(GitOpts::default());
        let calls = Calls::default();
        perform(&faked(&folders, &calls, on(&git)).build()).await;

        let calls = lines(&calls);
        let reset = calls
            .iter()
            .position(|c| *c == format!("git reset --hard {PRE}"))
            .unwrap();
        // dist/ holds whatever the failed build emitted until the old source is built again.
        assert!(calls[reset + 1..].contains(&"npm run build".to_owned()));
    });
}

#[test]
fn still_rolls_back_when_nothing_else_committed() {
    run(async {
        let folders = faked_folders();
        let git = FakeGit::new(GitOpts::default());
        perform(&faked(&folders, &Calls::default(), on(&git)).build()).await;

        assert_eq!(*git.resets.borrow(), [PRE]);
        assert_eq!(*git.head.borrow(), PRE);
        let event = last(&folders.root.path());
        assert_eq!(field(&event, "kind"), "rolled-back");
        assert_eq!(field(&event, "to"), PRE);
    });
}

#[test]
fn records_a_rollback_whose_rebuild_fails_as_failed_not_rolled_back() {
    run(async {
        let folders = faked_folders();
        let git = FakeGit::new(GitOpts {
            rebuild_fails: true,
            ..GitOpts::default()
        });
        perform(&faked(&folders, &Calls::default(), on(&git)).build()).await;

        assert_eq!(*git.resets.borrow(), [PRE]);
        let event = last(&folders.root.path());
        assert_eq!(field(&event, "kind"), "failed");
        assert!(field(&event, "reason").contains("rollback did not complete"));
    });
}

#[test]
fn records_a_reset_that_throws_as_a_failed_rollback() {
    run(async {
        let folders = faked_folders();
        let git = FakeGit::new(GitOpts {
            reset_fails: true,
            ..GitOpts::default()
        });
        perform(&faked(&folders, &Calls::default(), on(&git)).build()).await;

        let event = last(&folders.root.path());
        assert_eq!(field(&event, "kind"), "failed");
        assert!(field(&event, "reason").contains("index.lock"));
    });
}

/// A checkout one commit behind its origin, as the daemon's is after every push.
struct Behind {
    base: TempDir,
    checkout: String,
    seed: String,
    pre: String,
    next: String,
}

/// The operator's own git config (pull.ff, signing, hooks) is not the case's.
fn git_env(base: &str) -> [(String, String); 2] {
    [
        ("GIT_CONFIG_GLOBAL".to_owned(), format!("{base}/gitconfig")),
        ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
    ]
}

fn git_output(base: &str, cwd: &str, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .args(args)
        .current_dir(cwd)
        .envs(git_env(base))
        .output()
        .unwrap()
}

impl Behind {
    fn git(&self, cwd: &str, args: &[&str]) -> String {
        git(&self.base.path(), cwd, args)
    }
}

fn git(base: &str, cwd: &str, args: &[&str]) -> String {
    let output = git_output(base, cwd, args);
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

const IGNORES_LOCK: &str = ".strada/\n.strada-update.lock\nnode_modules/\n";

fn behind_checkout() -> Behind {
    let base = TempDir::new().unwrap();
    let at = base.path();
    write(&base.join("gitconfig"), "");
    let origin = base.join("origin.git");
    let seed = base.join("seed");
    let checkout = base.join("checkout");
    git(&at, &at, &["init", "-q", "--bare", "-b", "main", &origin]);
    mkdir(&seed);
    git(&at, &seed, &["init", "-q", "-b", "main"]);
    let identify = |repo: &str| {
        git(&at, repo, &["config", "user.name", "Strada Test"]);
        git(&at, repo, &["config", "user.email", "test@example.invalid"]);
    };
    identify(&seed);
    let file = |name: &str, text: &str| write(&format!("{seed}/{name}"), text);
    file(".gitignore", IGNORES_LOCK);
    file("app.ts", "export const version = 1;\n");
    file("README.md", "# app\n");
    file("package.json", r#"{"name":"app","version":"1.0.0"}"#);
    file(
        "package-lock.json",
        r#"{"name":"app","lockfileVersion":3,"packages":{"":{"name":"app"}}}"#,
    );
    git(&at, &seed, &["add", "."]);
    git(&at, &seed, &["commit", "-q", "-m", "one"]);
    git(&at, &seed, &["push", "-q", &origin, "main"]);
    git(&at, &at, &["clone", "-q", &origin, &checkout]);
    identify(&checkout);
    file("app.ts", "export const version = 2;\n");
    git(&at, &seed, &["commit", "-q", "-am", "two"]);
    git(&at, &seed, &["push", "-q", &origin, "main"]);
    let pre = git(&at, &checkout, &["rev-parse", "HEAD"]);
    let next = git(&at, &seed, &["rev-parse", "HEAD"]);
    Behind {
        base,
        checkout,
        seed,
        pre,
        next,
    }
}

type Npm = Box<dyn Fn(&[String]) -> Answer>;
type BeforeGit = Box<dyn Fn(&[String])>;

#[derive(Default)]
struct Hooks {
    npm: Option<Npm>,
    before_git: Option<BeforeGit>,
    unhealthy: Option<Box<dyn Fn()>>,
    stash: bool,
}

struct Real {
    updater: AutoUpdater,
    rig: Rig,
    _state: TempDir,
}

/// An updater whose `git` is the machine's and whose `npm` is the case's.
fn real_updater(repo: &Behind, hooks: Hooks) -> Real {
    let state = TempDir::new().unwrap();
    let mut rig = Rig::new(&repo.checkout, &state.path());
    for (key, value) in git_env(&repo.base.path()) {
        rig.env.insert(key, value);
    }
    if hooks.stash {
        rig.env
            .insert("STRADA_AUTO_UPDATE_STASH".to_owned(), "1".to_owned());
    }
    let env = rig.env.clone();
    let Hooks {
        npm,
        before_git,
        unhealthy,
        ..
    } = hooks;
    rig.options.command_runner = Some(Rc::new(move |cmd, args, timeout_ms, cwd| {
        if cmd == "npm" {
            return npm.as_ref().map_or_else(|| ok(""), |npm| npm(args));
        }
        if cmd == "git"
            && let Some(before) = &before_git
        {
            before(args);
        }
        spawn_with_timeout(
            Rc::new(SystemHost::default()),
            &env,
            cmd,
            args,
            timeout_ms,
            cwd,
            SpawnWithTimeoutOptions::default(),
        )
    }));
    rig.options.source_launcher_refresher = Some(healthy());
    rig.options.health_checker = Some(match unhealthy {
        Some(edit) => Rc::new(move || {
            edit();
            ready(Err(UpdateError::new(
                "boot smoke failed: /health never answered",
            )))
        }),
        None => healthy(),
    });
    rig.options.is_daemon_process = Some(Rc::new(|| false));
    Real {
        updater: rig.build(),
        rig,
        _state: state,
    }
}

async fn rejects(updater: &AutoUpdater) -> String {
    updater.perform_update().await.unwrap_err().to_string()
}

fn build(args: &[String]) -> bool {
    args.first().is_some_and(|a| a == "run") && args.get(1).is_some_and(|a| a == "build")
}

const EDITED_README: &str = "# app\nhalf-done edit\n";
const SYNTAX_ERROR: &str = "npm exited with code 2: src/app.ts(1,1): error TS1005: ';' expected.";

#[test]
fn keeps_an_edit_made_while_the_build_ran_and_says_the_rollback_was_refused() {
    let repo = behind_checkout();
    run(async move {
        let readme = format!("{}/README.md", repo.checkout);
        let at = readme.clone();
        let edited = Rc::new(Cell::new(false));
        let made = real_updater(
            &repo,
            Hooks {
                npm: Some(Box::new(move |args| {
                    if build(args) && !edited.replace(true) {
                        // An agent working in the checkout during the update window.
                        write(&at, EDITED_README);
                        return fail(SYNTAX_ERROR);
                    }
                    ok("")
                })),
                ..Hooks::default()
            },
        );

        assert!(rejects(&made.updater).await.contains("TS1005"));

        assert_eq!(read(&readme), EDITED_README);
        assert_eq!(repo.git(&repo.checkout, &["rev-parse", "HEAD"]), repo.next);
        let said = made.rig.said();
        let refused = said.find("rollback REFUSED").expect("no refusal");
        assert!(
            said.get(refused..).is_some_and(|s| s.contains("README.md")),
            "{said}"
        );
        let event = last(&repo.checkout);
        assert_eq!(field(&event, "kind"), "rollback-refused");
        let hold = read_update_hold(&repo.checkout).unwrap();
        assert_eq!(field(&hold, "target"), repo.next);
        assert_eq!(field(&hold, "rollback"), "refused");
    });
}

#[test]
fn keeps_the_hold_of_a_refused_rollback_until_the_checkout_moves_past_the_failed_commit() {
    let repo = behind_checkout();
    run(async move {
        let (base, checkout, next) = (repo.base.path(), repo.checkout.clone(), repo.next.clone());
        let made = real_updater(
            &repo,
            Hooks {
                npm: Some(Box::new(move |args| {
                    if build(args) && git(&base, &checkout, &["rev-parse", "HEAD"]) == next {
                        write(&format!("{checkout}/README.md"), EDITED_README);
                        return fail(SYNTAX_ERROR);
                    }
                    ok("")
                })),
                ..Hooks::default()
            },
        );
        assert!(rejects(&made.updater).await.contains("TS1005"));
        let up_to_date = async || {
            let result = made.updater.request_immediate_check().await.unwrap();
            assert!(!result.available);
            assert_eq!(result.error, None);
        };

        up_to_date().await;
        let hold = read_update_hold(&repo.checkout).unwrap();
        assert_eq!(field(&hold, "target"), repo.next);
        assert_eq!(field(&hold, "rollback"), "refused");

        // The operator commits the edit and pulls a fix by hand.
        repo.git(&repo.checkout, &["commit", "-q", "-am", "finish the edit"]);
        write(
            &format!("{}/app.ts", repo.seed),
            "export const version = 3;\n",
        );
        repo.git(&repo.seed, &["commit", "-q", "-am", "three"]);
        let origin = repo.git(&repo.checkout, &["remote", "get-url", "origin"]);
        repo.git(&repo.seed, &["push", "-q", &origin, "main"]);
        repo.git(
            &repo.checkout,
            &["pull", "-q", "--no-rebase", "origin", "main"],
        );

        up_to_date().await;
        assert!(read_update_hold(&repo.checkout).is_none());
        made.updater.shutdown();
    });
}

#[test]
fn keeps_an_edit_made_during_the_health_check_to_a_file_the_update_itself_changed() {
    let repo = behind_checkout();
    run(async move {
        let edit = "export const version = 3; // work in progress\n";
        let app = format!("{}/app.ts", repo.checkout);
        let at = app.clone();
        let made = real_updater(
            &repo,
            Hooks {
                unhealthy: Some(Box::new(move || write(&at, edit))),
                ..Hooks::default()
            },
        );

        assert!(
            rejects(&made.updater)
                .await
                .contains("/health never answered")
        );

        assert_eq!(read(&app), edit);
        assert_eq!(repo.git(&repo.checkout, &["rev-parse", "HEAD"]), repo.next);
    });
}

#[test]
fn does_not_reset_after_a_pull_that_never_landed_so_the_edit_the_pull_refused_to_overwrite_survives()
 {
    let repo = behind_checkout();
    run(async move {
        let edit = "export const version = 1; // mine\n";
        let app = format!("{}/app.ts", repo.checkout);
        let at = app.clone();
        let made = real_updater(
            &repo,
            Hooks {
                before_git: Some(Box::new(move |args| {
                    if args[0] == "pull" {
                        write(&at, edit);
                    }
                })),
                ..Hooks::default()
            },
        );

        let message = rejects(&made.updater).await;
        assert!(message.contains("would be overwritten"), "{message}");

        assert_eq!(read(&app), edit);
        assert_eq!(repo.git(&repo.checkout, &["rev-parse", "HEAD"]), repo.pre);
        assert_eq!(field(&last(&repo.checkout), "kind"), "failed");
    });
}

#[test]
fn undoes_the_merge_a_conflicting_pull_left_behind_without_a_reset() {
    let repo = behind_checkout();
    write(
        &format!("{}/app.ts", repo.checkout),
        "export const version = 10;\n",
    );
    repo.git(
        &repo.checkout,
        &["commit", "-q", "-am", "an unpushed local commit"],
    );
    let local = repo.git(&repo.checkout, &["rev-parse", "HEAD"]);
    run(async move {
        let resets = Rc::new(Cell::new(0));
        let seen = resets.clone();
        let made = real_updater(
            &repo,
            Hooks {
                before_git: Some(Box::new(move |args| {
                    if args[0] == "reset" {
                        seen.set(seen.get() + 1);
                    }
                })),
                ..Hooks::default()
            },
        );

        let message = rejects(&made.updater).await;
        assert!(
            message.to_ascii_lowercase().contains("conflict"),
            "{message}"
        );

        assert_eq!(resets.get(), 0);
        let merging = git_output(
            &repo.base.path(),
            &repo.checkout,
            &["rev-parse", "-q", "--verify", "MERGE_HEAD"],
        );
        assert!(!merging.status.success());
        assert_eq!(repo.git(&repo.checkout, &["status", "--porcelain"]), "");
        assert_eq!(repo.git(&repo.checkout, &["rev-parse", "HEAD"]), local);
    });
}

#[test]
fn still_rolls_back_over_the_lockfile_its_own_npm_install_rewrote() {
    let repo = behind_checkout();
    run(async move {
        let lock = format!("{}/package-lock.json", repo.checkout);
        let written = format!("{}\n", read(&lock));
        let (base, checkout, next) = (repo.base.path(), repo.checkout.clone(), repo.next.clone());
        let made = real_updater(
            &repo,
            Hooks {
                npm: Some(Box::new(move |args| {
                    if args[0] == "install" {
                        write(&lock, &written);
                    }
                    if args[0] == "run" && git(&base, &checkout, &["rev-parse", "HEAD"]) == next {
                        return fail("npm exited with code 2: error TS2304");
                    }
                    ok("")
                })),
                ..Hooks::default()
            },
        );

        assert!(rejects(&made.updater).await.contains("TS2304"));

        assert_eq!(repo.git(&repo.checkout, &["rev-parse", "HEAD"]), repo.pre);
        assert_eq!(field(&last(&repo.checkout), "kind"), "rolled-back");
    });
}

/// The stash of a checkout whose `.gitignore` is `gitignore`, by the operator's choice.
fn stashes_and_restores(gitignore: &'static str) {
    let repo = behind_checkout();
    let file = |name: &str| format!("{}/{name}", repo.checkout);
    write(&file(".gitignore"), gitignore);
    write(&file("README.md"), EDITED_README);
    write(&file("notes.md"), "an untracked note\n");
    run(async move {
        let file = |name: &str| format!("{}/{name}", repo.checkout);
        let lock_at_pull: Rc<Cell<Option<bool>>> = Rc::default();
        let (seen, lock) = (lock_at_pull.clone(), file(".strada-update.lock"));
        let made = real_updater(
            &repo,
            Hooks {
                stash: true,
                before_git: Some(Box::new(move |args| {
                    if args[0] == "pull" {
                        seen.set(Some(exists(&lock)));
                    }
                })),
                ..Hooks::default()
            },
        );

        assert!(made.updater.perform_update().await.unwrap());

        assert_eq!(lock_at_pull.get(), Some(true)); // never stashed out from under the update
        assert_eq!(repo.git(&repo.checkout, &["rev-parse", "HEAD"]), repo.next);
        assert_eq!(read(&file("README.md")), EDITED_README);
        assert_eq!(read(&file("notes.md")), "an untracked note\n");
        assert_eq!(read(&file(".gitignore")), gitignore);
        assert_eq!(repo.git(&repo.checkout, &["stash", "list"]), "");
    });
}

#[test]
fn stashes_and_restores_local_changes_when_the_operator_opts_in_and_the_checkout_ignores_the_lock_the_update_holds()
 {
    stashes_and_restores(IGNORES_LOCK);
}

#[test]
fn stashes_and_restores_local_changes_when_the_operator_opts_in_and_the_checkout_does_not_ignore_the_lock_the_update_holds()
 {
    stashes_and_restores(".strada/\nnode_modules/\n");
}

/// A failed update of a git that answers as [`FakeGit`] does but for `npm` calls `broken`
/// refuses; the lines logged.
async fn failed_step(broken: fn(&Call) -> Option<&'static str>) -> Vec<sb_log::logger::LogEntry> {
    let folders = faked_folders();
    let git = FakeGit::new(GitOpts::default());
    let rig = faked(&folders, &Calls::default(), move |call| {
        broken(call).map_or_else(|| git.run(call), fail)
    });
    let updater = rig.build();
    let mark = log_mark();
    perform(&updater).await;
    logged_since(&mark)
}

fn logged<'a>(
    entries: &'a [sb_log::logger::LogEntry],
    message: &str,
) -> &'a sb_log::logger::LogEntry {
    entries.iter().find(|e| e.message == *message).unwrap()
}

#[test]
fn keeps_the_compilers_error_text_when_the_build_fails() {
    run_logged(async {
        let entries = failed_step(|call| {
            (call.cmd == "npm" && call.args[0] == "run").then_some(
                "npm exited with code 2: src/x.ts(1,1): error TS2304: Cannot find name 'y'.",
            )
        })
        .await;
        let failed = logged(&entries, "Auto-update step failed");
        assert_eq!(meta_text(failed, "step"), "npm run build");
        assert!(meta_text(failed, "detail").contains("TS2304"));
    });
}

#[test]
fn blames_npm_install_not_the_build_when_the_dependencies_fail() {
    run_logged(async {
        let entries = failed_step(|call| {
            (call.cmd == "npm" && call.args[0] == "install")
                .then_some("Command timed out: npm install")
        })
        .await;
        assert_eq!(
            meta_text(logged(&entries, "Auto-update step failed"), "step"),
            "npm install"
        );
        assert_eq!(
            meta_text(logged(&entries, "Auto-update rolling back"), "reason"),
            "npm install failed"
        );
    });
}

struct Dirty {
    stashes: Vec<String>,
    pulls: Vec<String>,
    history: Vec<String>,
}

/// One update over a checkout whose `git status` says `status`.
fn update_with_status(status: &'static str, stash: bool, check: impl FnOnce(Dirty) + 'static) {
    run(async move {
        let folders = faked_folders();
        let git = FakeGit::new(GitOpts::default());
        let calls = Calls::default();
        let mut rig = faked(&folders, &calls, move |call| {
            if call.cmd == "git" && call.args[0] == "status" {
                return ok(status);
            }
            git.run(call)
        });
        if stash {
            rig.env
                .insert("STRADA_AUTO_UPDATE_STASH".to_owned(), "1".to_owned());
        }
        perform(&rig.build()).await;
        let starting = |prefix: &str| {
            lines(&calls)
                .into_iter()
                .filter(|l| l.starts_with(prefix))
                .collect()
        };
        check(Dirty {
            stashes: starting("git stash"),
            pulls: starting("git pull"),
            history: read_update_history(&folders.root.path())
                .iter()
                .map(|e| field(e, "kind"))
                .collect(),
        });
    });
}

#[test]
fn does_not_stash_when_the_only_untracked_path_is_strada_update_lock() {
    update_with_status("?? .strada-update.lock\n", false, |dirty| {
        assert!(dirty.stashes.is_empty());
    });
}

#[test]
fn a_dirty_tree_defers_the_update_by_default_no_stash_no_pull_unattended_safety_2026_09_10() {
    update_with_status(" M src/a.ts\n?? .strada-update.lock\n", false, |dirty| {
        assert!(dirty.stashes.is_empty());
        assert!(dirty.pulls.is_empty());
        assert_eq!(dirty.history, ["deferred"]);
    });
}

#[test]
fn stashes_real_changes_only_when_the_operator_opts_in_strada_auto_update_stash_1_and_leaves_the_lock_out_of_the_stash()
 {
    update_with_status(" M src/a.ts\n?? .strada-update.lock\n", true, |dirty| {
        assert!(dirty.stashes[0].contains("push -u"));
        assert!(dirty.stashes[0].contains(":(exclude).strada-update.lock"));
    });
}

#[test]
fn passes_no_rebase() {
    update_with_status("", false, |dirty| {
        assert!(dirty.pulls[0].contains("--no-rebase"));
    });
}
