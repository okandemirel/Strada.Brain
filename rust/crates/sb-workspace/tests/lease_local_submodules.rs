//! `workspace-local-submodules.test.ts`: a submodule on a local path must still reach the agent's
//! workspace, and what the agent commits in it must reach the project. Real repositories.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/lease_b.rs"]
mod support;

use common::Slashed as _;
use std::rc::Rc;

use common::{TempDir, run};
use support::*;

const CORE: &str = "Packages/Submodules/Strada.Core";
const TOOLS: &str = "Packages/Submodules/LevelTools";
const KIT: &str = "Packages/Kit";

/// Temporary folders that live as long as the case.
#[derive(Default)]
struct Folders(Vec<TempDir>);

impl Folders {
    fn new_one(&mut self) -> String {
        let dir = TempDir::new().unwrap();
        let path = dir.path();
        self.0.push(dir);
        path
    }
}

fn identify(repo: &str) {
    git(repo, &["config", "user.email", "t@t"]);
    git(repo, &["config", "user.name", "t"]);
    git(repo, &["config", "commit.gpgsign", "false"]);
}

fn init(root: &str) {
    git(root, &["init", "-q", "-b", "main"]);
    identify(root);
}

fn commit_everything(root: &str, message: &str) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
}

/// A repository standing in for the framework: real content, on a local path.
fn framework_repo(folders: &mut Folders) -> String {
    let root = folders.new_one();
    write(&root, "Runtime/ModuleConfig.cs", "// framework\n");
    init(&root);
    commit_everything(&root, "framework");
    root
}

/// A project carrying that framework as a local-path submodule, fully committed.
fn project_with_local_submodule(folders: &mut Folders, framework: &str, sub: &str) -> String {
    let root = folders.new_one();
    write(&root, "Assets/Game.cs", "// game\n");
    init(&root);
    commit_everything(&root, "initial");
    git(&root, &["submodule", "add", "-q", framework, sub]);
    identify(&format!("{root}/{sub}"));
    // Committed: there is nothing uncommitted to copy, so the submodule checkout is the only way
    // the framework can reach the workspace.
    commit_everything(&root, "add framework");
    root
}

async fn lease_of(folders: &mut Folders, root: &str) -> Rc<dyn WorkspaceLease> {
    let leases = folders.new_one();
    manager_over(root, &leases)
        .acquire_lease(WorkspaceLeaseRequest::default())
        .await
        .unwrap()
}

fn head(repo: &str) -> String {
    git(repo, &["rev-parse", "HEAD"])
}

#[test]
fn replays_them_into_the_projects_submodule_and_leaves_its_git_pointer_intact() {
    run(async {
        let mut folders = Folders::default();
        let framework = framework_repo(&mut folders);
        let root = project_with_local_submodule(&mut folders, &framework, TOOLS);
        let project_sub = format!("{root}/{TOOLS}");
        let pointer = git(&project_sub, &["rev-parse", "--git-dir"]);

        let lease = lease_of(&mut folders, &root).await;
        assert_eq!(lease.kind(), WorkspaceLeaseKind::GitWorktree);
        let lease_sub = format!("{}/{TOOLS}", lease.path());
        write(
            &lease_sub,
            "Runtime/Fix.cs",
            "// a framework fix made during the sprint\n",
        );
        identify(&lease_sub);
        commit_everything(&lease_sub, "fix(framework): module config null check");
        let lease_head = head(&lease_sub);

        let result = lease.commit().await.unwrap().slashed();
        // Reported under git's own name for the submodule, as .gitmodules spells it.
        let submodules = result.commits_replayed.unwrap().submodules.unwrap();
        assert_eq!(submodules.len(), 1);
        assert_eq!(
            (submodules[0].path.as_str(), submodules[0].replayed),
            (TOOLS, 1.0)
        );
        assert_eq!(submodules[0].note, None);
        assert_eq!(head(&project_sub), lease_head);
        assert!(
            git(&project_sub, &["log", "--oneline", "-1"])
                .contains("fix(framework): module config null check")
        );
        assert!(there(&format!("{project_sub}/Runtime/Fix.cs")));
        // Its `.git` still points at the project's module store, not the worktree's.
        assert_eq!(git(&project_sub, &["rev-parse", "--git-dir"]), pointer);
        // The parent sees the pointer move as an uncommitted change.
        assert!(git_raw(&root, &["status", "--porcelain", "--", TOOLS]).starts_with(" M "));
        lease.release().await.unwrap();
    });
}

#[test]
fn does_not_replay_or_copy_back_an_agents_commit_inside_a_strada_framework_submodule() {
    run(async {
        let mut folders = Folders::default();
        let framework = framework_repo(&mut folders);
        let root = project_with_local_submodule(&mut folders, &framework, CORE);
        let project_sub = format!("{root}/{CORE}");
        let project_head = head(&project_sub);

        let lease = lease_of(&mut folders, &root).await;
        let lease_sub = format!("{}/{CORE}", lease.path());
        write(
            &lease_sub,
            "Runtime/Fix.cs",
            "// a framework patch made during the sprint\n",
        );
        identify(&lease_sub);
        commit_everything(&lease_sub, "fix(framework): patch it locally");

        let result = lease.commit().await.unwrap().slashed();

        let submodules = result.commits_replayed.unwrap().submodules.unwrap();
        assert_eq!(submodules.len(), 1);
        assert_eq!(
            (submodules[0].path.as_str(), submodules[0].replayed),
            (CORE, 0.0)
        );
        assert!(
            submodules[0]
                .note
                .as_deref()
                .unwrap()
                .contains("framework package")
        );
        assert_eq!(head(&project_sub), project_head);
        assert!(!there(&format!("{project_sub}/Runtime/Fix.cs")));
        assert_eq!(
            result.refused_framework_package,
            Some(vec![format!("{CORE}/Runtime/Fix.cs")])
        );
        lease.release().await.unwrap();
    });
}

#[test]
fn contains_the_submodules_content() {
    run(async {
        let mut folders = Folders::default();
        let framework = framework_repo(&mut folders);
        let root = project_with_local_submodule(&mut folders, &framework, CORE);

        let lease = lease_of(&mut folders, &root).await;
        assert_eq!(lease.kind(), WorkspaceLeaseKind::GitWorktree);
        assert!(
            there(&format!("{}/{CORE}/Runtime/ModuleConfig.cs", lease.path())),
            "the agent's workspace has no framework"
        );
        lease.release().await.unwrap();
    });
}

fn line_endings_fixed(library: &str) {
    // Clones take their line endings from the machine's git (CRLF on Windows).
    write(library, ".gitattributes", "* -text\n");
    commit_everything(library, "line endings");
}

fn dirty_project(folders: &mut Folders) -> String {
    let library = framework_repo(folders);
    line_endings_fixed(&library);
    let root = project_with_local_submodule(folders, &library, TOOLS);
    write(
        &root,
        &format!("{TOOLS}/Runtime/ModuleConfig.cs"),
        "// the user's work in the library\n",
    );
    root
}

#[test]
fn leaves_git_working_in_the_lease_with_the_users_work_in_the_baseline_commit() {
    run(async {
        let mut folders = Folders::default();
        let root = dirty_project(&mut folders);
        write(&root, "Assets/Game.cs", "// the user's work in the game\n");
        let lease = lease_of(&mut folders, &root).await;
        assert_eq!(lease.kind(), WorkspaceLeaseKind::GitWorktree);
        let in_lease = lease.path();

        assert_eq!(
            text(&format!("{in_lease}/{TOOLS}/Runtime/ModuleConfig.cs")),
            "// the user's work in the library\n"
        );
        git(&in_lease, &["add", "-A"]);
        assert_eq!(
            git_raw(&in_lease, &["show", "HEAD:Assets/Game.cs"]),
            "// the user's work in the game\n"
        );
        // The lease's submodule keeps its own git directory, not the project's pointer.
        let lease_sub = format!("{in_lease}/{TOOLS}");
        assert_eq!(head(&lease_sub), head(&format!("{root}/{TOOLS}")));
        assert_eq!(git(&lease_sub, &["rev-parse", "--show-cdup"]), "");
        lease.release().await.unwrap();
    });
}

// `submodule add` of a clone that is already there leaves its `.git` a directory.
#[test]
fn works_when_the_projects_submodule_keeps_its_git_directory_inside_it() {
    run(async {
        let mut folders = Folders::default();
        let library = framework_repo(&mut folders);
        let root = folders.new_one();
        init(&root);
        git(
            &root,
            &["clone", "-q", &library, &format!("{root}/{TOOLS}")],
        );
        identify(&format!("{root}/{TOOLS}"));
        git(&root, &["submodule", "add", "-q", &library, TOOLS]);
        commit_everything(&root, "library added from a clone");
        write(
            &root,
            &format!("{TOOLS}/Runtime/Mine.cs"),
            "// the user's new file\n",
        );

        let lease = lease_of(&mut folders, &root).await;
        assert_eq!(lease.kind(), WorkspaceLeaseKind::GitWorktree);
        git(&lease.path(), &["add", "-A"]);
        assert!(there(&format!("{}/{TOOLS}/Runtime/Mine.cs", lease.path())));
        lease.release().await.unwrap();
    });
}

#[test]
fn keeps_an_embedded_repository_a_repository_in_the_lease() {
    run(async {
        let mut folders = Folders::default();
        let root = folders.new_one();
        write(&root, "Assets/Game.cs", "// game\n");
        init(&root);
        commit_everything(&root, "initial");
        let library = framework_repo(&mut folders);
        git(
            &root,
            &["clone", "-q", &library, &format!("{root}/Packages/Tool")],
        );

        let lease = lease_of(&mut folders, &root).await;
        let tool = format!("{}/Packages/Tool", lease.path());
        assert_eq!(git(&tool, &["rev-parse", "--show-cdup"]), "");
        lease.release().await.unwrap();
    });
}

// `submodule add` without a commit: the lease's HEAD has no gitlink there.
fn project_with_fresh_submodule(folders: &mut Folders) -> String {
    let library = framework_repo(folders);
    write(&library, "Runtime/Dropped.cs", "// dropped by the user\n");
    line_endings_fixed(&library);
    let root = folders.new_one();
    write(&root, "Game.cs", "// game\n");
    init(&root);
    commit_everything(&root, "initial");
    git(&root, &["submodule", "add", "-q", &library, KIT]);
    identify(&format!("{root}/{KIT}"));
    write(
        &root,
        &format!("{KIT}/Runtime/ModuleConfig.cs"),
        "// the user's work in the kit\n",
    );
    rm(&format!("{root}/{KIT}/Runtime/Dropped.cs"));
    root
}

#[test]
fn a_freshly_added_submodule_is_a_checkout_of_its_own_in_the_lease() {
    run(async {
        let mut folders = Folders::default();
        let root = project_with_fresh_submodule(&mut folders);
        let lease = lease_of(&mut folders, &root).await;
        assert_eq!(lease.kind(), WorkspaceLeaseKind::GitWorktree);
        let lease_sub = format!("{}/{KIT}", lease.path());
        let project_sub = format!("{root}/{KIT}");

        assert_eq!(git(&lease_sub, &["rev-parse", "--show-cdup"]), "");
        assert_eq!(head(&lease_sub), head(&project_sub));
        assert_eq!(
            git_raw(&lease_sub, &["status", "--porcelain"]),
            git_raw(&project_sub, &["status", "--porcelain"])
        );
        // Nothing in the lease can push into the user's checkout.
        assert_eq!(git(&lease_sub, &["remote"]), "");
        lease.release().await.unwrap();
    });
}

#[test]
fn a_freshly_added_submodule_stays_a_submodule_when_the_worker_commits_in_it() {
    run(async {
        let mut folders = Folders::default();
        let root = project_with_fresh_submodule(&mut folders);
        let gitlink = git_raw(&root, &["ls-files", "-s", "--", KIT]);
        assert!(gitlink.starts_with("160000 "));
        let lease = lease_of(&mut folders, &root).await;
        let lease_sub = format!("{}/{KIT}", lease.path());
        write(
            &lease_sub,
            "Runtime/Fix.cs",
            "// a fix made during the run\n",
        );
        identify(&lease_sub);
        git(&lease_sub, &["add", "Runtime/Fix.cs"]);
        git(&lease_sub, &["commit", "-qm", "fix(kit): null check"]);

        let result = lease.commit().await.unwrap().slashed();

        let submodules = result.commits_replayed.unwrap().submodules.unwrap();
        assert_eq!(submodules.len(), 1);
        assert_eq!(
            (submodules[0].path.as_str(), submodules[0].replayed),
            (KIT, 1.0)
        );
        assert_eq!(git_raw(&root, &["ls-files", "-s", "--", KIT]), gitlink);
        assert_eq!(git_raw(&root, &["ls-tree", "-r", "HEAD", "--", KIT]), "");
        assert!(git(&root, &["submodule", "status"]).contains(KIT));
        let project_sub = format!("{root}/{KIT}");
        assert!(git(&project_sub, &["log", "--oneline", "-1"]).contains("fix(kit): null check"));
        assert_eq!(
            text(&format!("{project_sub}/Runtime/Fix.cs")),
            "// a fix made during the run\n"
        );
        lease.release().await.unwrap();
    });
}

#[test]
fn a_freshly_added_submodule_is_leased_as_a_copy_when_its_checkout_cannot_be_made() {
    run(async {
        let mut folders = Folders::default();
        let root = project_with_fresh_submodule(&mut folders);
        let no_clone: WorkspaceCommandRunner = Rc::new(|spec: WorkspaceCommandParams| {
            if has(&spec.args, "clone") {
                answer(1, "", "fatal: could not clone")
            } else {
                spawn_sync(&spec)
            }
        });
        let leases = folders.new_one();
        let lease = manager_running(&root, &leases, no_clone)
            .acquire_lease(WorkspaceLeaseRequest::default())
            .await
            .unwrap();

        assert_eq!(lease.kind(), WorkspaceLeaseKind::TempCopy);
        assert_eq!(
            text(&format!("{}/{KIT}/Runtime/ModuleConfig.cs", lease.path())),
            "// the user's work in the kit\n"
        );
        lease.release().await.unwrap();
    });
}
