//! `src/tasks/background-executor.test.ts`, "integrateMilestoneBranches": real repositories
//! and real time, since git runs beside the executor.

#![allow(clippy::unwrap_used)]

mod bg;
mod executor_fakes;

use std::future::Future;
use std::path::Path;
use std::process::{Command, Output};
use std::rc::Rc;

use bg::{Mocks, goal_tree, task_with, test_task};
use executor_fakes::logger;
use hashlink::LinkedHashSet;
use sb_js::json::Value;
use sb_replay::TempDir;
use sb_tasks::tasks::background_executor::BackgroundExecutor;

/// One test on the real clock.
fn real_run(test: impl Future<Output = ()> + 'static) {
    logger();
    sb_rt::run_with(sb_rt::Hooks::default(), test).unwrap();
}

/// A repository in a folder of its own, removed with it.
struct Repo {
    _dir: TempDir,
    /// With every link resolved, as git prints it.
    root: String,
}

fn run_git(root: &str, args: &[&str]) -> Output {
    let mut command = Command::new("git");
    // Under a git hook GIT_DIR and friends would aim the fixture at the real repository.
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    command
        .args(["-C", root])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap()
}

impl Repo {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let root = sb_log::node_fs::canonicalize(dir.path())
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let repo = Self { _dir: dir, root };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.git(&["config", "user.email", "t@example.com"]);
        repo.git(&["config", "user.name", "t"]);
        repo.git(&["config", "commit.gpgsign", "false"]);
        // The bytes of the files are asserted: a global core.autocrlf would change them.
        repo.git(&["config", "core.autocrlf", "false"]);
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        let out = run_git(&self.root, args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(format!("{}/{name}", self.root), text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(format!("{}/{name}", self.root)).unwrap()
    }

    fn exists(&self, name: &str) -> bool {
        Path::new(&self.root).join(name).exists()
    }

    fn is_ancestor(&self, branch: &str) -> bool {
        run_git(&self.root, &["merge-base", "--is-ancestor", branch, "main"])
            .status
            .success()
    }
}

/// `new BackgroundExecutor({ orchestrator, projectPath: root })`.
fn executor_at(mocks: &Mocks, root: &str) -> BackgroundExecutor {
    let mut options = mocks.options();
    options.project_path = Some(root.to_owned());
    BackgroundExecutor::new(options)
}

fn branch_of(line: &Value) -> String {
    line.get("branch")
        .and_then(Value::as_str)
        .map(sb_js::JsString::to_string_lossy)
        .unwrap_or_default()
}

#[test]
fn does_not_merge_without_the_project_write_lock_codex_2026_09_12_s_4() {
    real_run(async {
        let repo = Repo::new();
        repo.write("a.txt", "main\n");
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-qm", "first"]);
        repo.git(&["branch", "milestone/tide-chart"]);
        // A live holder nothing may break: this very process, freshly heartbeated.
        let lock_dir = format!("{}/.strada/locks/project-write.lock", repo.root);
        std::fs::create_dir_all(&lock_dir).unwrap();
        let mut owner = sb_js::json::Object::new();
        owner.insert("pid", f64::from(std::process::id()));
        owner.insert("host", sb_log::node_process::host_name().as_str());
        owner.insert("token", "someone-else");
        owner.insert(
            "at",
            sb_js::date::to_iso_string(sb_rt::date_now())
                .unwrap()
                .as_str(),
        );
        std::fs::write(
            format!("{lock_dir}/owner"),
            sb_js::json::stringify(&Value::Object(owner)).unwrap(),
        )
        .unwrap();

        let executor = executor_at(&Mocks::new(), &repo.root);
        // An empty baseline: the branch appeared during the run (TSK-3).
        executor
            .integrate_milestone_branches_for_tests(&test_task(), Some(&LinkedHashSet::new()))
            .await
            .unwrap();

        assert!(
            !bg::logged(
                "error",
                "Milestone branch integration skipped — the project write lock could not be taken"
            )
            .is_empty()
        );
        // Nothing was merged: the branch is still not an ancestor of main.
        assert!(repo.is_ancestor("milestone/tide-chart"));
    });
}

/// A person resolving a merge (or a rebase) by hand in the checkout.
fn leaves_the_persons_unfinished_operation(operation: &'static str, marker: &'static str) {
    real_run(async move {
        let repo = Repo::new();
        repo.write("notes.txt", "base\n");
        repo.git(&["add", "notes.txt"]);
        repo.git(&["commit", "-q", "-m", "base"]);
        repo.git(&["checkout", "-q", "-b", "their-work"]);
        repo.write("notes.txt", "theirs\n");
        repo.git(&["commit", "-q", "-am", "their work"]);
        repo.git(&["checkout", "-q", "main"]);
        repo.git(&["checkout", "-q", "-b", "milestone/price-list"]);
        repo.write("prices.txt", "delivered\n");
        repo.git(&["add", "prices.txt"]);
        repo.git(&["commit", "-q", "-m", "price list"]);
        repo.git(&["checkout", "-q", "main"]);
        repo.write("notes.txt", "main\n");
        repo.git(&["commit", "-q", "-am", "main work"]);
        // The person starts the operation, hits the conflict and writes their resolution.
        assert!(
            !run_git(&repo.root, &[operation, "their-work"])
                .status
                .success()
        );
        repo.write("notes.txt", "resolved by hand\n");
        repo.git(&["add", "notes.txt"]);
        let head = repo.git(&["rev-parse", "HEAD"]);

        executor_at(&Mocks::new(), &repo.root)
            .integrate_milestone_branches_for_tests(&test_task(), Some(&LinkedHashSet::new()))
            .await
            .unwrap();

        assert!(repo.exists(&format!(".git/{marker}")));
        assert_eq!(repo.read("notes.txt"), "resolved by hand\n");
        assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
        assert!(!repo.exists("prices.txt"));
    });
}

#[test]
fn leaves_the_persons_unfinished_merge_exactly_as_it_was() {
    leaves_the_persons_unfinished_operation("merge", "MERGE_HEAD");
}

#[test]
fn leaves_the_persons_unfinished_rebase_exactly_as_it_was() {
    leaves_the_persons_unfinished_operation("rebase", "REBASE_HEAD");
}

#[test]
fn merges_every_un_merged_milestone_branch_and_leaves_a_conflicting_one_for_the_person_loudly() {
    real_run(async {
        let repo = Repo::new();
        repo.write("shared.txt", "base\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-q", "-m", "base"]);
        // A branch whose work collides with main's (sorts FIRST under for-each-ref).
        repo.git(&["checkout", "-q", "-b", "milestone/conflict"]);
        repo.write("shared.txt", "from conflict\n");
        repo.git(&["commit", "-q", "-am", "conflict work"]);
        repo.git(&["checkout", "-q", "main"]);
        // A cleanly deliverable branch (sorts after the conflicting one).
        repo.git(&["checkout", "-q", "-b", "milestone/dock-lights"]);
        repo.write("dock-lights.txt", "delivered\n");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-q", "-m", "dock lights"]);
        repo.git(&["checkout", "-q", "main"]);
        repo.write("shared.txt", "from main\n");
        repo.git(&["commit", "-q", "-am", "main work"]);

        // Both branches appeared during the run: the baseline taken before it was empty.
        executor_at(&Mocks::new(), &repo.root)
            .integrate_milestone_branches_for_tests(&test_task(), Some(&LinkedHashSet::new()))
            .await
            .unwrap();

        // The deliverable branch is integrated — even though a conflicting sibling was
        // processed before it.
        assert!(repo.is_ancestor("milestone/dock-lights"));
        assert!(repo.exists("dock-lights.txt"));
        assert!(
            bg::logged("info", "Integrated delivered milestone branch")
                .iter()
                .any(|line| branch_of(line) == "milestone/dock-lights")
        );

        // The conflicting branch is NOT silently resolved in main's favour: main keeps its
        // own content, no merge is left half-done, and the person is told.
        assert!(!repo.is_ancestor("milestone/conflict"));
        assert_eq!(repo.read("shared.txt"), "from main\n");
        assert!(!repo.exists(".git/MERGE_HEAD"));
        assert!(
            bg::logged(
                "warn",
                "Milestone branch needs manual integration (conflict)"
            )
            .iter()
            .any(|line| branch_of(line) == "milestone/conflict")
        );
        // Nothing about this run was swallowed into the debug-level "skipped" log.
        assert!(bg::logged("debug", "Milestone integration skipped").is_empty());
    });
}

/// A repository with the person's own work in progress on `feature/foo`, cleanly mergeable
/// and not ours.
fn repo_with_unrelated_feature_branch() -> Rc<Repo> {
    let repo = Repo::new();
    repo.write("a.txt", "main\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "first"]);
    repo.git(&["checkout", "-q", "-b", "feature/foo"]);
    repo.write("foo.txt", "wip\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "person's wip"]);
    repo.git(&["checkout", "-q", "main"]);
    Rc::new(repo)
}

fn new_branch(repo: &Repo, name: &str) {
    repo.git(&["checkout", "-q", "-b", name]);
    repo.write(
        &format!("{}.txt", name.replacen('/', "-", 1)),
        "delivered\n",
    );
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", name]);
    repo.git(&["checkout", "-q", "main"]);
}

#[test]
fn a_pre_existing_unrelated_feature_foo_stays_unmerged_only_the_runs_own_branch_is_integrated() {
    real_run(async {
        let repo = repo_with_unrelated_feature_branch();
        let executor = executor_at(&Mocks::new(), &repo.root);
        let baseline = executor
            .snapshot_integration_baseline_for_tests()
            .await
            .unwrap();
        assert_eq!(baseline.iter().collect::<Vec<_>>(), ["feature/foo"]);
        new_branch(&repo, "milestone/tide-chart"); // what the run created
        executor
            .integrate_milestone_branches_for_tests(&test_task(), Some(&baseline))
            .await
            .unwrap();
        assert!(repo.is_ancestor("milestone/tide-chart"));
        assert!(!repo.is_ancestor("feature/foo"));
        assert!(!repo.exists("foo.txt"));

        // A later delivery does not pick it up either.
        let later: LinkedHashSet<String> = ["feature/foo", "milestone/tide-chart"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        executor
            .integrate_milestone_branches_for_tests(&test_task(), Some(&later))
            .await
            .unwrap();
        assert!(!repo.is_ancestor("feature/foo"));
    });
}

#[test]
fn with_nothing_recorded_integration_is_skipped_entirely_no_lock_no_merge() {
    real_run(async {
        let repo = repo_with_unrelated_feature_branch();
        let executor = executor_at(&Mocks::new(), &repo.root);
        new_branch(&repo, "milestone/rope-store");
        executor
            .integrate_milestone_branches_for_tests(&test_task(), None)
            .await
            .unwrap();
        assert!(!repo.is_ancestor("milestone/rope-store"));
        assert!(!repo.is_ancestor("feature/foo"));
        assert!(!repo.exists(".strada/locks"));
    });
}

#[test]
fn a_successful_supervisor_run_integrates_the_branch_it_created_and_leaves_the_persons_alone() {
    real_run(async {
        let repo = repo_with_unrelated_feature_branch();
        let mocks = Mocks::new();
        {
            let repo = repo.clone();
            mocks.admit.answer_with(move |_| {
                new_branch(&repo, "milestone/agent-run"); // an agent's branch, minted during the run
                std::future::ready(Ok(bg::supervised(bg::supervisor_result("delivered", 1.0))))
            });
        }
        let executor = executor_at(&mocks, &repo.root);
        let manager = bg::manager();
        executor.set_task_manager(manager.clone());

        let _ = bg::enqueue(&executor, task_with(|t| t.goal_tree = Some(goal_tree())));
        bg::wait_for("complete", || manager.count("complete") > 0).await;
        assert!(repo.is_ancestor("milestone/agent-run"));
        assert!(!repo.is_ancestor("feature/foo"));
        executor.clone().shutdown().await.unwrap();
    });
}

#[test]
fn integration_never_blocks_the_event_loop_with_synchronous_git() {
    // The whole executor and the git calls it goes through: every git is started with
    // `exec_file`, never waited for in place.
    let git = include_str!("../../sb-workspace/src/tasks/background_executor_git.rs");
    let module = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tasks/background_executor");
    let mut sources: Vec<String> = std::fs::read_dir(module)
        .unwrap()
        .map(|file| std::fs::read_to_string(file.unwrap().path()).unwrap())
        .collect();
    assert!(
        sources
            .iter()
            .any(|s| s.contains("merge_delivered_branch("))
    );
    sources.push(git.to_owned());
    for source in &sources {
        for synchronous in [
            "std::process",
            "Command::new",
            "exec_file_sync",
            "spawn_sync",
        ] {
            assert!(!source.contains(synchronous), "{synchronous}");
        }
    }
    assert!(git.contains("exec_file("));
}
