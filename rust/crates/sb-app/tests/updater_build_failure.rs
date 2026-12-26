//! `core/auto-updater-build-failure.test.ts`.

// `string_slice`: the commit ids are ASCII constants.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::string_slice)]

mod updater_common;

use std::cell::RefCell;
use std::rc::Rc;

use sb_app::core::auto_updater::AutoUpdater;
use sb_app::core::update_history::read_update_hold;
use sb_js::json::Value;
use sb_replay::TempDir;
use sb_rt::{pass_virtual_time, use_virtual_time};
use updater_common::*;

const PRE: &str = "cc53b13f48acb5ce98d9b85ca19cf79cfc96b59a";
const BAD: &str = "5836de7887cdc16efe33b5ad5b4b5ba75f553ab5";
const NEWER: &str = "a5bf2b693f86ebc7fe585aa022d2dc33a046f363";
const MERGE: &str = "f00df00df00df00df00df00df00df00df00df00d";
const MINE: &str = "dde79179dde79179dde79179dde79179dde79179";
const HOUR: u64 = 60 * 60 * 1000;
const TIMED_OUT: &str = "Command timed out after 300 s: npm run build\nlast output: vite v8.0.0 building for production...\ntransforming (1200) src/App.tsx";

#[derive(Default)]
struct Opts {
    build_fails: Option<fn(&str) -> bool>,
    /// What `git diff --name-only` says the pull changed.
    changed: Vec<&'static str>,
    /// What the pull does to the files on disk.
    on_pull: Option<Box<dyn Fn()>>,
    /// The pull merges over unpushed local commits: HEAD becomes this, not the remote tip.
    merge_on_pull: Option<&'static str>,
    /// Someone commits to the checkout while the build runs.
    commit_during_build: Option<&'static str>,
    /// `npm run` fails with these words, whatever the head.
    npm_run_says: Option<String>,
}

fn fails_on_bad(sha: &str) -> bool {
    sha == BAD
}

/// A checkout whose `origin/main` the case moves, and whose build fails for chosen SHAs.
#[derive(Clone)]
struct Repo {
    head: Rc<RefCell<String>>,
    remote: Rc<RefCell<String>>,
    calls: Calls,
    opts: Rc<Opts>,
}

impl Repo {
    fn new(opts: Opts) -> Self {
        Self {
            head: Rc::new(RefCell::new(PRE.to_owned())),
            remote: Rc::new(RefCell::new(BAD.to_owned())),
            calls: Calls::default(),
            opts: Rc::new(opts),
        }
    }

    fn failing_on_bad() -> Self {
        Self::new(Opts {
            build_fails: Some(fails_on_bad),
            ..Opts::default()
        })
    }

    fn head(&self) -> String {
        self.head.borrow().clone()
    }

    fn set_head(&self, sha: &str) {
        *self.head.borrow_mut() = sha.to_owned();
    }

    fn set_remote(&self, sha: &str) {
        *self.remote.borrow_mut() = sha.to_owned();
    }

    fn answer(
        &self,
        call: &Call,
    ) -> sb_rt::Task<Result<String, sb_app::core::auto_updater::UpdateError>> {
        let sub = call.args.join(" ");
        if call.cmd == "npm"
            && sub.starts_with("run")
            && let Some(words) = &self.opts.npm_run_says
        {
            return fail(words);
        }
        if call.cmd == "npm" && sub.starts_with("run build") {
            if self
                .opts
                .build_fails
                .is_some_and(|fails| fails(&self.head()))
            {
                if let Some(sha) = self.opts.commit_during_build {
                    self.set_head(sha);
                }
                return fail(TIMED_OUT);
            }
            return ok("");
        }
        if call.cmd != "git" {
            return ok("");
        }
        if sub == "rev-parse --abbrev-ref --symbolic-full-name @{upstream}" {
            return ok("origin/main\n");
        }
        if sub == "rev-parse HEAD" {
            return ok(format!("{}\n", self.head()));
        }
        if sub == "rev-parse origin/main" {
            return ok(format!("{}\n", self.remote.borrow()));
        }
        if sub.starts_with("rev-list --count") {
            let head = self.head();
            let level =
                head == *self.remote.borrow() || Some(head.as_str()) == self.opts.merge_on_pull;
            return ok(if level { "0\n" } else { "1\n" });
        }
        if sub == "show origin/main:package.json" {
            return ok(r#"{"version":"4.2.940"}"#);
        }
        if sub.starts_with("pull") {
            let head = self
                .opts
                .merge_on_pull
                .map_or_else(|| self.remote.borrow().clone(), str::to_owned);
            self.set_head(&head);
            if let Some(on_pull) = &self.opts.on_pull {
                on_pull();
            }
            return ok("");
        }
        if sub.starts_with("reset --hard") {
            if let Some(sha) = call.args.get(2) {
                self.set_head(sha);
            }
            return ok("");
        }
        if sub.starts_with("diff --name-only") {
            return ok(self.opts.changed.join("\n"));
        }
        ok("")
    }
}

/// An install root with a `.git`, and a state root.
struct Folders {
    root: Rc<TempDir>,
    state: TempDir,
}

fn folders() -> Folders {
    let root = Rc::new(TempDir::new().unwrap());
    mkdir(&root.join(".git"));
    Folders {
        root,
        state: TempDir::new().unwrap(),
    }
}

fn rig(folders: &Folders, repo: &Repo) -> Rig {
    let mut rig = Rig::new(&folders.root.path(), &folders.state.path());
    let answering = repo.clone();
    rig.options.command_runner = Some(runner(&repo.calls, move |call| answering.answer(call)));
    rig.options.source_launcher_refresher = Some(healthy());
    rig.options.health_checker = Some(healthy());
    rig.options.is_daemon_process = Some(Rc::new(|| false));
    rig
}

async fn rejects(updater: &AutoUpdater, with: &str) {
    let message = updater.perform_update().await.unwrap_err().to_string();
    assert!(message.contains(with), "{message}");
}

fn pending(updater: &AutoUpdater) -> Value {
    updater.pending_version()
}

fn attempted(updater: &AutoUpdater) -> bool {
    pending(updater).as_str().is_some_and(|v| *v == "4.2.940")
}

/// A `package-lock.json` (lockfileVersion 3) for `version` with these dependencies.
fn lockfile(deps: &[(&str, &str)], version: &str) -> String {
    let mut packages = format!(r#""":{{"name":"strada-brain","version":"{version}"}}"#);
    for (name, v) in deps {
        packages.push_str(&format!(r#","node_modules/{name}":{{"version":"{v}"}}"#));
    }
    // Another platform's binary: in the lockfile, never installed here.
    packages.push_str(r#","node_modules/@esbuild/win32-x64":{"version":"0.25.0","optional":true}"#);
    format!(
        r#"{{"name":"strada-brain","version":"{version}","lockfileVersion":3,"packages":{{{packages}}}}}"#
    )
}

const LEFT_PAD: [(&str, &str); 1] = [("left-pad", "1.3.0")];

/// A tree whose `npm install` completed for its lockfile.
fn installed(dir: &str, deps: &[(&str, &str)]) {
    write(
        &format!("{dir}/package-lock.json"),
        &lockfile(deps, "4.2.939"),
    );
    let listed: Vec<String> = deps
        .iter()
        .map(|(name, v)| format!(r#""node_modules/{name}":{{"version":"{v}"}}"#))
        .collect();
    write(
        &format!("{dir}/node_modules/.package-lock.json"),
        &format!(
            r#"{{"name":"strada-brain","version":"4.2.939","lockfileVersion":3,"packages":{{{}}}}}"#,
            listed.join(",")
        ),
    );
}

fn with_portal(root: &str) -> String {
    let portal = sb_js::path::join(&[root, "web-portal"]);
    write(&format!("{portal}/package.json"), "{}");
    portal
}

fn installs(repo: &Repo) -> Vec<String> {
    cwds_of(&repo.calls.borrow(), "npm install")
}

#[test]
fn defaults_to_well_above_the_5_minutes_the_september_builds_overran() {
    run(async {
        let folders = folders();
        let repo = Repo::new(Opts::default());
        rig(&folders, &repo).build().perform_update().await.unwrap();
        let calls = repo.calls.borrow();
        let build = calls.iter().find(|c| c.line() == "npm run build").unwrap();
        assert!(build.timeout_ms >= 15.0 * 60_000.0);
    });
}

#[test]
fn takes_the_operators_auto_update_build_timeout_min_for_the_install_and_build_steps() {
    run(async {
        let folders = folders();
        let repo = Repo::new(Opts::default());
        let mut rig = rig(&folders, &repo);
        rig.config.build_timeout_min = Some(25.0);
        rig.build().perform_update().await.unwrap();
        let steps: Vec<f64> = repo
            .calls
            .borrow()
            .iter()
            .filter(|c| c.line() == "npm run build" || c.line() == "npm install")
            .map(|c| c.timeout_ms)
            .collect();
        assert!(!steps.is_empty());
        assert!(steps.iter().all(|t| *t == 25.0 * 60_000.0));
    });
}

#[test]
fn skips_both_installs_when_both_trees_hold_what_their_lockfiles_ask_for() {
    run(async {
        let folders = folders();
        let root = folders.root.path();
        installed(&root, &LEFT_PAD);
        installed(&with_portal(&root), &LEFT_PAD);
        let repo = Repo::new(Opts::default());
        assert!(rig(&folders, &repo).build().perform_update().await.unwrap());
        assert!(installs(&repo).is_empty());
        assert!(lines(&repo.calls).contains(&"npm run build".to_owned()));
    });
}

#[test]
fn does_not_reinstall_the_root_for_a_version_bump_that_changes_no_dependency() {
    run(async {
        let folders = folders();
        let root = folders.root.path();
        installed(&root, &LEFT_PAD);
        installed(&with_portal(&root), &LEFT_PAD);
        let at = root.clone();
        let repo = Repo::new(Opts {
            changed: vec!["package.json", "package-lock.json"],
            on_pull: Some(Box::new(move || {
                write(
                    &format!("{at}/package.json"),
                    r#"{"name":"strada-brain","version":"4.2.940"}"#,
                );
                write(
                    &format!("{at}/package-lock.json"),
                    &lockfile(&LEFT_PAD, "4.2.940"),
                );
            })),
            ..Opts::default()
        });
        rig(&folders, &repo).build().perform_update().await.unwrap();
        assert!(installs(&repo).is_empty());
    });
}

#[test]
fn installs_the_portal_when_its_node_modules_lag_its_lockfile_though_this_pull_did_not_touch_it() {
    run(async {
        let folders = folders();
        let root = folders.root.path();
        installed(&root, &LEFT_PAD);
        let portal = with_portal(&root);
        installed(&portal, &[("react", "19.0.0")]);
        write(
            &format!("{portal}/package-lock.json"),
            &lockfile(&[("react", "19.1.0")], "4.2.939"),
        );
        let repo = Repo::new(Opts::default());
        rig(&folders, &repo).build().perform_update().await.unwrap();
        assert_eq!(installs(&repo), [portal]);
    });
}

#[test]
fn installs_the_roots_dependencies_when_the_pull_changed_one() {
    run(async {
        let folders = folders();
        let root = folders.root.path();
        installed(&root, &LEFT_PAD);
        installed(&with_portal(&root), &LEFT_PAD);
        let at = root.clone();
        let repo = Repo::new(Opts {
            changed: vec!["package-lock.json"],
            on_pull: Some(Box::new(move || {
                write(
                    &format!("{at}/package-lock.json"),
                    &lockfile(&[("left-pad", "1.4.0")], "4.2.939"),
                );
            })),
            ..Opts::default()
        });
        rig(&folders, &repo).build().perform_update().await.unwrap();
        assert_eq!(installs(&repo), [root]);
    });
}

#[test]
fn installs_the_root_when_package_json_names_a_dependency_node_modules_does_not_have() {
    run(async {
        let folders = folders();
        let root = folders.root.path();
        installed(&root, &LEFT_PAD);
        installed(&with_portal(&root), &LEFT_PAD);
        write(
            &format!("{root}/package.json"),
            r#"{"dependencies":{"left-pad":"^1.3.0","zod":"^4.0.0"}}"#,
        );
        let repo = Repo::new(Opts::default());
        rig(&folders, &repo).build().perform_update().await.unwrap();
        assert_eq!(installs(&repo), [root]);
    });
}

#[test]
fn installs_the_portal_when_web_portal_node_modules_holds_only_the_tmp_a_failed_tsc_b_leaves() {
    run(async {
        let folders = folders();
        let root = folders.root.path();
        installed(&root, &LEFT_PAD);
        let portal = with_portal(&root);
        mkdir(&format!("{portal}/node_modules/.tmp"));
        let repo = Repo::new(Opts::default());
        rig(&folders, &repo).build().perform_update().await.unwrap();
        assert_eq!(installs(&repo), [portal]);
    });
}

#[test]
fn a_rollback_reinstalls_the_trees_the_update_reinstalled() {
    run(async {
        let folders = folders();
        let root = folders.root.path();
        installed(&root, &LEFT_PAD);
        let portal = with_portal(&root);
        installed(&portal, &LEFT_PAD);
        let at = portal.clone();
        let repo = Repo::new(Opts {
            changed: vec!["web-portal/package-lock.json"],
            on_pull: Some(Box::new(move || {
                write(
                    &format!("{at}/package-lock.json"),
                    &lockfile(&[("left-pad", "1.4.0")], "4.2.939"),
                );
            })),
            build_fails: Some(fails_on_bad),
            ..Opts::default()
        });
        rejects(&rig(&folders, &repo).build(), "timed out").await;
        let calls = repo.calls.borrow();
        let reset = calls
            .iter()
            .position(|c| c.line() == format!("git reset --hard {PRE}"))
            .unwrap();
        assert_eq!(cwds_of(&calls[reset..], "npm install"), [portal]);
    });
}

#[test]
fn the_scheduled_check_does_not_attempt_the_same_failed_commit_again() {
    run(async {
        let folders = folders();
        let repo = Repo::failing_on_bad();
        let rig = rig(&folders, &repo);
        let updater = rig.build();
        rejects(&updater, "timed out").await;
        assert_eq!(repo.head(), PRE);

        updater.test_run_update_check().await;
        assert_eq!(pending(&updater), Value::Null);
        assert!(!updater.is_idle_monitoring());
        assert!(rig.said().contains(&BAD[..8]));
        updater.shutdown();
    });
}

#[test]
fn a_webhook_triggered_check_is_held_back_too_and_says_so_in_its_result() {
    run(async {
        let folders = folders();
        let repo = Repo::failing_on_bad();
        let updater = rig(&folders, &repo).build();
        rejects(&updater, "timed out").await;
        repo.set_remote(NEWER);

        let result = updater.request_immediate_check().await.unwrap();
        assert!(result.available);
        let held = result.held_back.unwrap();
        assert!(
            held.contains(&format!("{} failed at npm run build", &BAD[..8])),
            "{held}"
        );
        assert_eq!(pending(&updater), Value::Null);
        assert!(!updater.is_idle_monitoring());
        updater.shutdown();
    });
}

#[test]
fn the_failed_commit_stays_held_after_the_backoff_runs_out_same_code_same_failure() {
    run(async {
        use_virtual_time();
        let folders = folders();
        let repo = Repo::failing_on_bad();
        let updater = rig(&folders, &repo).build();
        rejects(&updater, "timed out").await;

        pass_virtual_time(3 * 24 * HOUR);
        updater.test_run_update_check().await;
        assert_eq!(pending(&updater), Value::Null);
        updater.shutdown();
    });
}

#[test]
fn a_newer_commit_waits_out_the_backoff_after_a_failure_then_is_attempted() {
    run(async {
        use_virtual_time();
        let folders = folders();
        let repo = Repo::failing_on_bad();
        let updater = rig(&folders, &repo).build();
        rejects(&updater, "timed out").await;
        repo.set_remote(NEWER);

        pass_virtual_time(HOUR);
        updater.test_run_update_check().await;
        assert_eq!(pending(&updater), Value::Null);

        pass_virtual_time(6 * HOUR);
        updater.test_run_update_check().await;
        assert!(attempted(&updater));
        updater.shutdown();
    });
}

#[test]
fn the_backoff_grows_with_consecutive_failures() {
    run(async {
        use_virtual_time();
        let folders = folders();
        let repo = Repo::new(Opts {
            build_fails: Some(|_| true),
            ..Opts::default()
        });
        let updater = rig(&folders, &repo).build();
        rejects(&updater, "timed out").await;
        pass_virtual_time(7 * HOUR);
        repo.set_remote(NEWER);
        rejects(&updater, "timed out").await;
        repo.set_remote(&"d".repeat(40));

        // One interval was enough after the first failure; not after the second.
        pass_virtual_time(7 * HOUR);
        updater.test_run_update_check().await;
        assert_eq!(pending(&updater), Value::Null);
        pass_virtual_time(6 * HOUR);
        updater.test_run_update_check().await;
        assert!(attempted(&updater));
        updater.shutdown();
    });
}

#[test]
fn a_successful_update_clears_what_the_failures_held_back() {
    run(async {
        use_virtual_time();
        let folders = folders();
        let repo = Repo::failing_on_bad();
        let updater = rig(&folders, &repo).build();
        rejects(&updater, "timed out").await;
        repo.set_remote(NEWER);
        // An operator's `strada update` is not held back.
        assert!(updater.perform_update().await.unwrap());
        repo.set_remote(&"e".repeat(40));

        updater.test_run_update_check().await;
        assert!(attempted(&updater));
        updater.shutdown();
    });
}

#[test]
fn the_failure_notice_names_the_commit_the_step_and_the_cause_and_does_not_promise_a_retry_every_check()
 {
    run(async {
        use_virtual_time();
        let folders = folders();
        let repo = Repo::failing_on_bad();
        let rig = rig(&folders, &repo);
        let updater = rig.build();
        updater.test_start_idle_monitoring();
        advance(30_000).await;

        let notice = rig
            .notices
            .borrow()
            .iter()
            .find(|n| n.contains("npm run build"))
            .cloned()
            .unwrap_or_default();
        assert!(notice.contains(&BAD[..8]), "{notice}");
        assert!(notice.contains("transforming (1200) src/App.tsx"));
        assert!(!notice.contains("Will retry next check"));
        updater.shutdown();
    });
}

#[test]
fn holds_back_the_remote_commit_not_the_merge_a_pull_over_local_commits_made() {
    run(async {
        use_virtual_time();
        let folders = folders();
        let repo = Repo::new(Opts {
            merge_on_pull: Some(MERGE),
            build_fails: Some(|sha| sha == MERGE),
            ..Opts::default()
        });
        let updater = rig(&folders, &repo).build();
        rejects(&updater, "timed out").await;

        pass_virtual_time(7 * HOUR);
        updater.test_run_update_check().await;
        assert_eq!(pending(&updater), Value::Null);
        updater.shutdown();
    });
}

#[test]
fn forgets_the_hold_once_the_checkout_has_caught_up_some_other_way() {
    run(async {
        let folders = folders();
        let root = folders.root.path();
        let repo = Repo::failing_on_bad();
        let updater = rig(&folders, &repo).build();
        rejects(&updater, "timed out").await;
        assert!(read_update_hold(&root).is_some());

        repo.set_head(BAD); // pulled and built by hand
        updater.test_run_update_check().await;
        assert!(read_update_hold(&root).is_none());
        updater.shutdown();
    });
}

#[test]
fn does_not_say_the_update_was_rolled_back_when_the_rollback_was_refused() {
    run(async {
        use_virtual_time();
        let folders = folders();
        let repo = Repo::new(Opts {
            build_fails: Some(fails_on_bad),
            commit_during_build: Some(MINE),
            ..Opts::default()
        });
        let rig = rig(&folders, &repo);
        let updater = rig.build();
        updater.test_start_idle_monitoring();
        advance(30_000).await;

        let start = format!("Update to {}", &BAD[..8]);
        let notice = rig
            .notices
            .borrow()
            .iter()
            .find(|n| n.starts_with(&start))
            .cloned()
            .unwrap_or_default();
        assert!(notice.contains("npm run build"), "{notice}");
        assert!(!notice.contains("and was rolled back"));
        assert!(notice.contains("NOT rolled back"));
        updater.shutdown();
    });
}

#[test]
fn does_not_claim_a_hold_it_could_not_write() {
    run_logged(async {
        let folders = folders();
        write(&folders.root.join(".strada"), "not a directory");
        let repo = Repo::failing_on_bad();
        let updater = rig(&folders, &repo).build();
        let mark = log_mark();

        rejects(&updater, "timed out").await;
        let logged = logged_since(&mark);
        assert!(!messages(&logged, "warn").contains(&"Auto-update held back".to_owned()));
        assert!(
            messages(&logged, "error")
                .iter()
                .any(|m| m.starts_with("Auto-update hold could not be written"))
        );
    });
}

#[test]
fn is_logged_with_what_the_check_saw_rolled_back_and_held_back() {
    run_logged(async {
        let folders = folders();
        let root = folders.root.path();
        let repo = Repo::new(Opts::default());
        let mut rig = rig(&folders, &repo);
        rig.options.health_checker = Some(unhealthy(
            "boot smoke failed: /health never answered within 120 s",
        ));
        let updater = rig.build();
        let mark = log_mark();

        rejects(&updater, "/health never answered").await;

        let logged = logged_since(&mark);
        let failed = logged
            .iter()
            .find(|e| e.message == *"Auto-update step failed")
            .unwrap();
        assert_eq!(meta_text(failed, "step"), "the post-update health check");
        assert!(meta_text(failed, "detail").contains("/health never answered within 120 s"));
        assert_eq!(repo.head(), PRE);
        let hold = read_update_hold(&root).unwrap();
        assert_eq!(field(&hold, "target"), BAD);
        assert_eq!(field(&hold, "step"), "the post-update health check");
        assert_eq!(field(&hold, "rollback"), "rolled-back");
    });
}

#[test]
fn drops_a_pending_update_saved_before_a_restart_when_the_checkout_already_has_it() {
    run(async {
        let folders = folders();
        let pending_path = folders.root.join(".strada/pending-update");
        write(&pending_path, "4.2.930");
        let repo = Repo::new(Opts::default());
        repo.set_remote(PRE);
        let rig = rig(&folders, &repo);
        let updater = rig.build();

        updater.init().await.unwrap();
        for _ in 0..100 {
            if pending(&updater) == Value::Null {
                break;
            }
            advance(10).await;
        }
        assert_eq!(pending(&updater), Value::Null);
        assert!(!rig.said().contains("Resuming"));
        assert!(!updater.is_idle_monitoring());
        assert!(!exists(&pending_path));
        updater.shutdown();
    });
}

#[test]
fn a_checkout_updated_by_hand_after_the_check_is_neither_rebuilt_nor_reported_as_updated() {
    run(async {
        use_virtual_time();
        let folders = folders();
        let repo = Repo::new(Opts::default());
        let rig = rig(&folders, &repo);
        let updater = rig.build();
        updater.test_run_update_check().await;
        assert!(attempted(&updater));

        repo.set_head(BAD); // the operator pulled by hand
        let before = repo.calls.borrow().len();
        advance(30_000).await;

        let after = lines(&repo.calls).split_off(before);
        assert!(!after.iter().any(|line| line.starts_with("git pull")));
        assert!(!after.contains(&"npm run build".to_owned()));
        assert!(!rig.said().contains("Updated to"));
        assert_eq!(pending(&updater), Value::Null);
        updater.shutdown();
    });
}

#[test]
fn the_success_notice_names_the_version_the_update_installed() {
    run(async {
        use_virtual_time();
        let folders = folders();
        let package = folders.root.join("package.json");
        write(&package, r#"{"name":"strada-brain","version":"4.2.930"}"#);
        let at = package.clone();
        let repo = Repo::new(Opts {
            // origin moved again between the check and the pull
            on_pull: Some(Box::new(move || {
                write(&at, r#"{"name":"strada-brain","version":"4.2.941"}"#);
            })),
            ..Opts::default()
        });
        let rig = rig(&folders, &repo);
        let updater = rig.build();
        updater.set_pending_version("4.2.930"); // resumed from disk
        updater.test_start_idle_monitoring();
        advance(30_000).await;

        let notice = rig
            .notices
            .borrow()
            .iter()
            .find(|n| n.starts_with("Updated to"))
            .cloned()
            .unwrap_or_default();
        assert!(
            notice.starts_with("Updated to 4.2.941.") || notice.starts_with("Updated to 4.2.941 "),
            "{notice}"
        );
        updater.shutdown();
    });
}

#[test]
fn keeps_the_compilers_error_after_a_long_run_of_npm_warnings() {
    run_logged(async {
        let folders = folders();
        let noise = "npm warn deprecated some-package@1.0.0: this package is no longer supported\n"
            .repeat(30);
        let repo = Repo::new(Opts {
            npm_run_says: Some(format!(
                "npm exited with code 2: {noise}src/x.ts(1,1): error TS2304: Cannot find name 'y'."
            )),
            ..Opts::default()
        });
        let updater = rig(&folders, &repo).build();
        let mark = log_mark();

        rejects(&updater, "TS2304").await;
        let logged = logged_since(&mark);
        let failed = logged
            .iter()
            .find(|e| e.message == *"Auto-update step failed")
            .unwrap();
        assert!(meta_text(failed, "detail").contains("npm exited with code 2"));
        assert!(meta_text(failed, "detail").contains("TS2304"));
    });
}
