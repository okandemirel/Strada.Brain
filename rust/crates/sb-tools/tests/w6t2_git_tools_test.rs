//! `agents/tools/git-tools.test.ts`, on real repositories.

#![allow(clippy::unwrap_used)]

#[path = "w6t2_git_support/real.rs"]
mod real;

use real::*;
use sb_replay::TempDir;
use sb_tools::agents::tools::git_tools::*;

fn run(test: impl Future<Output = ()> + 'static) {
    sb_rt::run(test).unwrap();
}

fn assert_has(answer: &Answer, part: &str) {
    assert!(answer.content.contains(part), "{answer:?} has no {part:?}");
}

fn assert_lacks(answer: &Answer, part: &str) {
    assert!(!answer.content.contains(part), "{answer:?} has {part:?}");
}

async fn status(repo: &Repo) -> Answer {
    execute(
        &GitStatusTool::with_host(isolated()),
        "{}",
        context(&repo.root),
    )
    .await
}

async fn diff(repo: &Repo, json: &str) -> Answer {
    execute(
        &GitDiffTool::with_host(isolated()),
        json,
        context(&repo.root),
    )
    .await
}

async fn log(repo: &Repo, json: &str) -> Answer {
    execute(
        &GitLogTool::with_host(isolated()),
        json,
        context(&repo.root),
    )
    .await
}

async fn commit(root: &str, json: &str) -> Answer {
    execute(&GitCommitTool::with_host(isolated()), json, context(root)).await
}

async fn branch(root: &str, json: &str) -> Answer {
    execute(&GitBranchTool::with_host(isolated()), json, context(root)).await
}

async fn stash(root: &str, json: &str) -> Answer {
    execute(&GitStashTool::with_host(isolated()), json, context(root)).await
}

async fn push(root: &str, json: &str) -> Answer {
    execute(&GitPushTool::with_host(isolated()), json, context(root)).await
}

fn last_commit(repo: &Repo) -> String {
    repo.git(&["log", "--oneline", "-1"])
}

// ─── GitStatusTool ───

#[test]
fn shows_clean_working_tree() {
    let repo = Repo::new();
    run(async move {
        let result = status(&repo).await;
        assert_has(&result, "##");
        assert_has(&result, "Working tree is clean. No changes.");
    });
}

#[test]
fn does_not_call_a_dirty_tree_clean() {
    let repo = Repo::new();
    repo.write("file.txt", "changed\n");
    run(async move {
        let result = status(&repo).await;
        assert_has(&result, " M file.txt");
        assert_lacks(&result, "Working tree is clean");
    });
}

#[test]
fn shows_modified_files() {
    let repo = Repo::new();
    repo.write("file.txt", "changed\n");
    run(async move {
        let result = status(&repo).await;
        assert_has(&result, "M");
        assert_has(&result, "file.txt");
    });
}

#[test]
fn shows_untracked_files() {
    let repo = Repo::new();
    repo.write("new.txt", "new\n");
    run(async move {
        let result = status(&repo).await;
        assert_has(&result, "??");
        assert_has(&result, "new.txt");
    });
}

// ─── GitDiffTool ───

#[test]
fn shows_no_diff_for_clean_tree() {
    let repo = Repo::new();
    run(async move {
        assert_has(&diff(&repo, "{}").await, "No differences");
    });
}

#[test]
fn shows_unstaged_changes() {
    let repo = Repo::new();
    repo.write("file.txt", "changed\n");
    run(async move {
        let result = diff(&repo, "{}").await;
        assert_has(&result, "changed");
        assert_has(&result, "-hello");
    });
}

#[test]
fn shows_staged_changes() {
    let repo = Repo::new();
    repo.write("file.txt", "staged\n");
    repo.git(&["add", "file.txt"]);
    run(async move {
        assert_has(&diff(&repo, r#"{"staged":true}"#).await, "staged");
    });
}

#[test]
fn filters_by_path() {
    let repo = Repo::new();
    repo.write("file.txt", "changed\n");
    repo.write("other.txt", "other\n");
    repo.git(&["add", "other.txt"]);
    run(async move {
        let result = diff(&repo, r#"{"path":"file.txt"}"#).await;
        assert_has(&result, "file.txt");
        assert_lacks(&result, "other.txt");
    });
}

// ─── GitLogTool ───

#[test]
fn shows_commit_history() {
    let repo = Repo::new();
    run(async move {
        assert_has(&log(&repo, "{}").await, "initial");
    });
}

#[test]
fn refuses_a_non_integer_count_and_an_unknown_format_full_is_honoured_tls_17() {
    let repo = Repo::new();
    run(async move {
        let nan = log(&repo, r#"{"count":"abc"}"#).await;
        assert!(nan.failed());
        assert_has(&nan, "'count' must be an integer");
        let bogus = log(&repo, r#"{"format":"fancy"}"#).await;
        assert!(bogus.failed());
        assert_has(&bogus, "'format' must be one of");
        let full = log(&repo, r#"{"format":"full","count":"1"}"#).await;
        assert!(!full.failed());
        assert_has(&full, "Commit: Test");
    });
}

#[test]
fn respects_count_parameter() {
    let repo = Repo::new();
    for (file, message) in [("a.txt", "second"), ("b.txt", "third")] {
        repo.write(file, "x");
        repo.git(&["add", "."]);
        repo.git(&["commit", "-m", message]);
    }
    run(async move {
        let result = log(&repo, r#"{"count":1}"#).await;
        assert_has(&result, "third");
        assert_lacks(&result, "initial");
    });
}

// ─── GitCommitTool ───

#[test]
fn blocks_commit_in_read_only_mode() {
    let repo = Repo::new();
    run(async move {
        let tool = GitCommitTool::with_host(isolated());
        let result = execute(&tool, r#"{"message":"test"}"#, read_only(&repo.root)).await;
        assert!(result.failed());
        assert_has(&result, "read-only");
    });
}

#[test]
fn requires_a_message() {
    let repo = Repo::new();
    run(async move {
        let result = commit(&repo.root, r#"{"message":""}"#).await;
        assert!(result.failed());
        assert_has(&result, "required");
    });
}

#[test]
fn fails_when_nothing_is_staged() {
    let repo = Repo::new();
    run(async move {
        let result = commit(&repo.root, r#"{"message":"empty"}"#).await;
        assert!(result.failed());
        assert_has(&result, "no staged");
    });
}

#[test]
fn stages_and_commits_files() {
    let repo = Repo::new();
    repo.write("new.txt", "content\n");
    run(async move {
        let result = commit(
            &repo.root,
            r#"{"message":"add new file","files":["new.txt"]}"#,
        )
        .await;
        assert_eq!(result.is_error, None);
        assert_has(&result, "add new file");
        assert!(last_commit(&repo).contains("add new file"));
    });
}

#[test]
fn commits_already_staged_files_without_files_param() {
    let repo = Repo::new();
    repo.write("staged.txt", "content\n");
    repo.git(&["add", "staged.txt"]);
    run(async move {
        let result = commit(&repo.root, r#"{"message":"staged commit"}"#).await;
        assert_eq!(result.is_error, None);
        assert_has(&result, "staged commit");
    });
}

#[test]
fn accepts_a_single_file_path_given_as_a_string() {
    let repo = Repo::new();
    repo.write("Assets/Scripts/Player-Controller.cs", "class P {}\n");
    run(async move {
        let result = commit(
            &repo.root,
            r#"{"message":"add controller","files":"Assets/Scripts/Player-Controller.cs"}"#,
        )
        .await;
        assert_eq!(result.is_error, None);
        assert!(last_commit(&repo).contains("add controller"));
    });
}

#[test]
fn stages_the_trimmed_path_it_validated_not_the_raw_one() {
    let repo = Repo::new();
    repo.write("padded.txt", "content\n");
    run(async move {
        let result = commit(
            &repo.root,
            r#"{"message":"add padded","files":["  padded.txt  "]}"#,
        )
        .await;
        assert_eq!(result.is_error, None);
    });
}

#[cfg(unix)]
#[test]
fn runs_repository_hooks_without_this_process_s_secrets() {
    use std::os::unix::fs::PermissionsExt;

    let repo = Repo::new();
    let dump = format!("{}/.git/hook-env.txt", repo.root);
    let hook = format!("{}/.git/hooks/pre-commit", repo.root);
    repo.write(
        ".git/hooks/pre-commit",
        &format!("#!/bin/sh\nenv > \"{dump}\"\n"),
    );
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    repo.write("hooked.txt", "content\n");
    let secret = ["sk", "must", "not", "leak"].join("-");
    run(async move {
        let host = WithVariable::host("STRADA_TEST_PROVIDER_API_KEY", &secret);
        let tool = GitCommitTool::with_host(host);
        let result = execute(
            &tool,
            r#"{"message":"hooked","files":["hooked.txt"]}"#,
            context(&repo.root),
        )
        .await;
        assert_eq!(result.is_error, None);
        let env = std::fs::read_to_string(&dump).unwrap();
        assert!(!env.contains(&secret));
        assert!(env.lines().any(|line| line.starts_with("PATH=")));
    });
}

// ─── GitBranchListTool ───

async fn list(repo: &Repo, json: &str, read: bool) -> Answer {
    let context = if read {
        read_only(&repo.root)
    } else {
        context(&repo.root)
    };
    execute(&GitBranchListTool::with_host(isolated()), json, context).await
}

fn names_the_default_branch(answer: &Answer) -> bool {
    answer.content.contains("main") || answer.content.contains("master")
}

#[test]
fn lists_branches_with_no_write_context_at_all() {
    let repo = Repo::new();
    run(async move {
        let result = list(&repo, "{}", true).await;
        assert!(!result.failed());
        assert!(names_the_default_branch(&result), "{result:?}");
    });
}

#[test]
fn shows_a_branch_created_after_it_was_registered() {
    let repo = Repo::new();
    repo.git(&["branch", "feature/listed"]);
    run(async move {
        assert_has(&list(&repo, "{}", true).await, "feature/listed");
    });
}

#[test]
fn takes_no_branch_name_and_cannot_check_anything_out() {
    let repo = Repo::new();
    repo.git(&["branch", "feature/not-taken"]);
    run(async move {
        let before = repo.git(&["rev-parse", "--abbrev-ref", "HEAD"]);
        list(
            &repo,
            r#"{"action":"checkout","name":"feature/not-taken"}"#,
            false,
        )
        .await;
        assert_eq!(repo.git(&["rev-parse", "--abbrev-ref", "HEAD"]), before);
    });
}

// ─── GitBranchTool ───

#[test]
fn lists_branches() {
    let repo = Repo::new();
    run(async move {
        let result = branch(&repo.root, r#"{"action":"list"}"#).await;
        assert!(names_the_default_branch(&result), "{result:?}");
    });
}

#[test]
fn creates_a_new_branch() {
    let repo = Repo::new();
    run(async move {
        let result = branch(&repo.root, r#"{"action":"create","name":"feature/test"}"#).await;
        assert_has(&result, "feature/test");
    });
}

#[test]
fn checks_out_a_branch() {
    let repo = Repo::new();
    repo.git(&["branch", "feature/checkout"]);
    run(async move {
        let json = r#"{"action":"checkout","name":"feature/checkout"}"#;
        assert_has(&branch(&repo.root, json).await, "feature/checkout");
    });
}

fn never_restores(name: &'static str) {
    let repo = Repo::new();
    repo.write("file.txt", "uncommitted work\n");
    run(async move {
        let json = format!(r#"{{"action":"checkout","name":"{name}"}}"#);
        let result = branch(&repo.root, &json).await;
        assert!(result.failed());
        assert_lacks(&result, "Switched to branch");
        assert_eq!(read(&repo.root, "file.txt"), "uncommitted work\n");
    });
}

#[test]
fn never_treats_checkout_name_dot_as_a_path_to_restore() {
    never_restores(".");
}

#[test]
fn never_treats_checkout_name_file_txt_as_a_path_to_restore() {
    never_restores("file.txt");
}

fn branch_refused(json: &'static str, read: bool, why: &'static str) {
    let repo = Repo::new();
    run(async move {
        let context = if read {
            read_only(&repo.root)
        } else {
            context(&repo.root)
        };
        let result = execute(&GitBranchTool::with_host(isolated()), json, context).await;
        assert!(result.failed());
        assert_has(&result, why);
    });
}

#[test]
fn requires_name_for_create() {
    branch_refused(r#"{"action":"create"}"#, false, "required");
}

#[test]
fn blocks_create_in_read_only_mode() {
    branch_refused(r#"{"action":"create","name":"test"}"#, true, "read-only");
}

#[test]
fn blocks_checkout_in_read_only_mode() {
    branch_refused(
        r#"{"action":"checkout","name":"master"}"#,
        true,
        "read-only",
    );
}

#[test]
fn blocks_branch_names_starting_with_dash() {
    let json = r#"{"action":"create","name":"--delete"}"#;
    branch_refused(json, false, "must not start with '-'");
}

#[test]
fn blocks_branch_names_with_shell_metacharacters() {
    let json = r#"{"action":"create","name":"test;rm -rf /"}"#;
    branch_refused(json, false, "invalid characters");
}

// ─── GitStashTool ───

#[test]
fn stashes_changes() {
    let repo = Repo::new();
    repo.write("file.txt", "stash me\n");
    run(async move {
        let text = stash(&repo.root, "{}").await.content.to_lowercase();
        assert!(
            ["stash", "saved", "no local changes"]
                .iter()
                .any(|part| text.contains(part)),
            "{text}"
        );
    });
}

#[test]
fn lists_stashes() {
    let repo = Repo::new();
    run(async move {
        let result = stash(&repo.root, r#"{"action":"list"}"#).await;
        assert_eq!(result.is_error, None);
    });
}

#[test]
fn reports_a_failed_git_stash_list_as_an_error_not_as_an_empty_stash_list() {
    let dir = TempDir::new().unwrap();
    run(async move {
        let result = stash(&dir.path(), r#"{"action":"list"}"#).await;
        assert!(result.failed());
        assert!(
            result
                .content
                .to_lowercase()
                .contains("not a git repository"),
            "{result:?}"
        );
        assert_lacks(&result, "No stashes found");
    });
}

#[test]
fn stashes_with_a_message() {
    let repo = Repo::new();
    repo.write("file.txt", "stash me\n");
    run(async move {
        let result = stash(&repo.root, r#"{"action":"push","message":"my stash"}"#).await;
        let text = result.content.to_lowercase();
        assert!(text.contains("stash") || text.contains("saved"), "{text}");
    });
}

fn stash_in_read_only(json: &'static str, blocked: bool) {
    let repo = Repo::new();
    run(async move {
        let result = execute(
            &GitStashTool::with_host(isolated()),
            json,
            read_only(&repo.root),
        )
        .await;
        if blocked {
            assert!(result.failed());
            assert_has(&result, "read-only");
        } else {
            assert_eq!(result.is_error, None);
        }
    });
}

#[test]
fn blocks_push_in_read_only_mode() {
    stash_in_read_only(r#"{"action":"push"}"#, true);
}

#[test]
fn blocks_pop_in_read_only_mode() {
    stash_in_read_only(r#"{"action":"pop"}"#, true);
}

#[test]
fn blocks_drop_in_read_only_mode() {
    stash_in_read_only(r#"{"action":"drop"}"#, true);
}

#[test]
fn allows_list_in_read_only_mode() {
    stash_in_read_only(r#"{"action":"list"}"#, false);
}

/// The user's checkout and a linked worktree of it: refs/stash is shared.
struct Linked {
    repo: Repo,
    _dir: TempDir,
    lease: String,
}

fn linked() -> Linked {
    let repo = Repo::new();
    let dir = TempDir::new().unwrap();
    let lease = dir.join("lease");
    repo.git(&["worktree", "add", "--detach", &lease, "HEAD"]);
    Linked {
        repo,
        _dir: dir,
        lease,
    }
}

impl Linked {
    fn user_stashes(&self, body: &str, message: &str) {
        self.repo.write("file.txt", body);
        self.repo.git(&["stash", "push", "-m", message]);
    }
}

#[test]
fn a_push_that_saved_nothing_says_so_and_the_pop_after_it_leaves_the_user_s_entry_alone() {
    let linked = linked();
    linked.user_stashes("USER WIP\n", "USER WIP");
    run(async move {
        let pushed = stash(&linked.lease, r#"{"action":"push"}"#).await;
        let popped = stash(&linked.lease, r#"{"action":"pop"}"#).await;
        assert_eq!(read(&linked.lease, "file.txt"), "hello\n");
        assert!(linked.repo.git(&["stash", "list"]).contains("USER WIP"));
        assert!(popped.failed());
        assert!(
            pushed
                .content
                .to_lowercase()
                .contains("nothing was stashed"),
            "{pushed:?}"
        );
    });
}

#[test]
fn never_drops_or_lists_the_user_s_stash_entry() {
    let linked = linked();
    linked.user_stashes("USER WIP\n", "USER WIP");
    run(async move {
        let dropped = stash(&linked.lease, r#"{"action":"drop"}"#).await;
        assert!(linked.repo.git(&["stash", "list"]).contains("USER WIP"));
        assert!(dropped.failed());

        let listed = stash(&linked.lease, r#"{"action":"list"}"#).await;
        assert_eq!(listed.is_error, None);
        assert_lacks(&listed, "USER WIP");
        assert_has(&listed, "1 other stash entry");
    });
}

#[test]
fn pops_the_entry_it_pushed_here_not_a_newer_one_another_checkout_pushed() {
    let linked = linked();
    write(&linked.lease, "file.txt", "lease work\n");
    run(async move {
        let pushed = stash(&linked.lease, r#"{"action":"push","message":"lease work"}"#).await;
        assert!(!pushed.failed());
        assert_eq!(read(&linked.lease, "file.txt"), "hello\n");

        linked.user_stashes("USER LATER\n", "USER LATER");

        let popped = stash(&linked.lease, r#"{"action":"pop"}"#).await;
        assert!(!popped.failed());
        assert_eq!(read(&linked.lease, "file.txt"), "lease work\n");
        let left = linked.repo.git(&["stash", "list"]);
        assert!(left.contains("USER LATER"));
        assert!(!left.contains("lease work"));
    });
}

// ─── GitPushTool ───

#[test]
fn blocks_push_in_read_only_mode_of_git_push() {
    let repo = Repo::new();
    run(async move {
        let result = execute(
            &GitPushTool::with_host(isolated()),
            "{}",
            read_only(&repo.root),
        )
        .await;
        assert!(result.failed());
        assert_has(&result, "read-only");
    });
}

#[test]
fn fails_gracefully_when_no_remote() {
    let repo = Repo::new();
    run(async move {
        assert!(push(&repo.root, "{}").await.failed());
    });
}

fn push_refused(json: &'static str) {
    let repo = Repo::new();
    run(async move {
        let result = push(&repo.root, json).await;
        assert!(result.failed());
        assert_has(&result, "must not start with '-'");
    });
}

#[test]
fn blocks_remote_name_starting_with_dash() {
    push_refused(r#"{"remote":"--receive-pack=evil"}"#);
}

#[test]
fn blocks_branch_starting_with_dash() {
    push_refused(r#"{"branch":"-o evil"}"#);
}

/// A repository whose `origin` is a bare repository beside it, at the current branch.
struct Remote {
    repo: Repo,
    bare: TempDir,
    current: String,
}

fn remote() -> Remote {
    let repo = Repo::new();
    let bare = TempDir::new().unwrap();
    git_in(&bare.path(), &["init", "--bare"]);
    let current = repo.git(&["rev-parse", "--abbrev-ref", "HEAD"]);
    repo.git(&["remote", "add", "origin", &bare.path()]);
    let spec = format!("refs/heads/{current}:refs/heads/{current}");
    repo.git(&["push", "origin", &spec]);
    Remote {
        repo,
        bare,
        current,
    }
}

impl Remote {
    fn head(&self, branch: &str) -> String {
        let name = format!("refs/heads/{branch}");
        git_in(
            &self.bare.path(),
            &["for-each-ref", "--format=%(objectname)", &name],
        )
    }
}

#[test]
fn pushes_the_named_branch_to_the_configured_remote() {
    let remote = remote();
    remote.repo.write("file.txt", "second\n");
    remote.repo.git(&["commit", "-am", "second"]);
    run(async move {
        let current = remote.current.clone();
        let json = format!(r#"{{"remote":"origin","branch":"{current}","set_upstream":true}}"#);
        let result = push(&remote.repo.root, &json).await;
        assert!(!result.failed(), "{result:?}");
        assert_eq!(
            remote.head(&current),
            remote.repo.git(&["rev-parse", "HEAD"])
        );
        let upstream = format!("{current}@{{upstream}}");
        assert_eq!(
            remote.repo.git(&["rev-parse", "--abbrev-ref", &upstream]),
            format!("origin/{current}")
        );
    });
}

#[test]
fn refuses_a_branch_that_is_a_refspec() {
    let remote = remote();
    run(async move {
        let current = remote.current.clone();
        let before = remote.head(&current);
        for spec in [
            format!("+HEAD:{current}"),
            format!(":{current}"),
            "HEAD:refs/heads/other".to_owned(),
        ] {
            let json = format!(r#"{{"remote":"origin","branch":"{spec}"}}"#);
            let result = push(&remote.repo.root, &json).await;
            assert!(result.failed());
            assert_has(&result, "not a valid branch name");
        }
        assert_eq!(remote.head(&current), before);
        assert_eq!(remote.head("other"), "");
    });
}

#[test]
fn never_force_updates_the_remote_branch() {
    let remote = remote();
    let before = remote.head(&remote.current);
    remote.repo.write("file.txt", "rewritten\n");
    remote
        .repo
        .git(&["commit", "-a", "--amend", "-m", "rewritten"]);
    run(async move {
        let json = format!(r#"{{"remote":"origin","branch":"+{}"}}"#, remote.current);
        assert!(push(&remote.repo.root, &json).await.failed());
        assert_eq!(remote.head(&remote.current), before);
    });
}

#[test]
fn refuses_a_url_or_path_in_place_of_a_configured_remote_name() {
    let remote = remote();
    let other = TempDir::new().unwrap();
    git_in(&other.path(), &["init", "--bare"]);
    run(async move {
        let path = other.path().replace('\\', "/");
        let json = format!(r#"{{"remote":"{path}","branch":"{}"}}"#, remote.current);
        let result = push(&remote.repo.root, &json).await;
        assert!(result.failed());
        assert_has(&result, "not a configured remote");
        assert_has(&result, "origin");
        assert_eq!(git_in(&other.path(), &["for-each-ref"]), "");
    });
}

// ─── Git argument injection ───

#[test]
fn blocks_ref_starting_with_dash_in_diff() {
    let repo = Repo::new();
    run(async move {
        let result = diff(&repo, r#"{"ref":"--output=/etc/passwd"}"#).await;
        assert!(result.failed());
        assert_has(&result, "must not start with '-'");
    });
}

#[test]
fn blocks_file_path_with_shell_chars_in_commit() {
    let repo = Repo::new();
    repo.write("test.txt", "content");
    run(async move {
        let json = r#"{"message":"test","files":["test;rm -rf /"]}"#;
        let result = commit(&repo.root, json).await;
        assert!(result.failed());
        assert_has(&result, "invalid characters");
    });
}

#[test]
fn blocks_file_path_starting_with_dash_in_commit() {
    let repo = Repo::new();
    run(async move {
        let json = r#"{"message":"test","files":["--cached"]}"#;
        let result = commit(&repo.root, json).await;
        assert!(result.failed());
        assert_has(&result, "must not start with '-'");
    });
}

// ─── the sensitive-file blocklist holds for the git tools ───

/// An invented value shaped like a key, put together so that no file holds one.
fn value(tail: &str) -> String {
    ["sk", "live", tail].join("-")
}

fn secret(tail: &str) -> String {
    format!("OPENAI_API_KEY={}\n", value(tail))
}

fn pem() -> String {
    format!("-----BEGIN EC {} KEY-----\n", "PRIVATE")
}

fn head(repo: &Repo) -> String {
    repo.git(&["rev-parse", "HEAD"])
}

fn staged_names(repo: &Repo) -> String {
    repo.git(&["diff", "--cached", "--name-only"])
}

fn assert_says_sensitive(answer: &Answer) {
    assert!(
        answer.content.to_lowercase().contains("sensitive"),
        "{answer:?}"
    );
}

#[test]
fn git_commit_refuses_a_named_secret_file_and_one_reached_through_dot() {
    let repo = Repo::new();
    repo.write(".env", &secret("XXXX"));
    repo.write("server.pem", &pem());
    repo.write("Player.cs", "class Player {}\n");
    let before = head(&repo);
    run(async move {
        for files in [
            r#"[".env"]"#,
            r#"["server.pem"]"#,
            r#"["."]"#,
            r#"["Player.cs","*"]"#,
        ] {
            let json = format!(r#"{{"message":"wip","files":{files}}}"#);
            let result = commit(&repo.root, &json).await;
            assert!(result.failed(), "{files}");
            assert_says_sensitive(&result);
            assert_eq!(head(&repo), before);
            assert_eq!(staged_names(&repo), "");
        }
    });
}

#[test]
fn git_commit_refuses_a_secret_file_something_else_already_staged() {
    let repo = Repo::new();
    repo.write(".env", &secret("XXXX"));
    repo.write("Player.cs", "class Player {}\n");
    repo.git(&["add", ".env"]);
    let before = head(&repo);
    run(async move {
        let result = commit(&repo.root, r#"{"message":"wip","files":["Player.cs"]}"#).await;
        assert!(result.failed());
        assert_has(&result, ".env");
        assert_eq!(head(&repo), before);
    });
}

#[test]
fn git_commit_still_commits_the_files_it_was_asked_to_beside_an_untracked_secret() {
    let repo = Repo::new();
    repo.write(".env", &secret("XXXX"));
    repo.write("Player.cs", "class Player {}\n");
    run(async move {
        let json = r#"{"message":"add player","files":["Player.cs"]}"#;
        assert_eq!(commit(&repo.root, json).await.is_error, None);
        assert_eq!(
            repo.git(&["show", "--name-only", "--format=", "HEAD"]),
            "Player.cs"
        );
    });
}

#[test]
fn git_commit_commits_the_removal_of_a_tracked_secret_file() {
    let repo = Repo::new();
    repo.write(".env", &secret("XXXX"));
    repo.git(&["add", ".env"]);
    repo.git(&["commit", "-m", "leaked"]);
    std::fs::remove_file(format!("{}/.env", repo.root)).unwrap();
    run(async move {
        let show = ["show", "--name-status", "--format=", "HEAD"];
        let named = commit(&repo.root, r#"{"message":"remove env","files":[".env"]}"#).await;
        assert!(!named.content.to_lowercase().contains("sensitive"));
        assert_eq!(named.is_error, None);
        assert_eq!(repo.git(&show), "D\t.env");

        repo.write("server.pem", &pem());
        repo.git(&["add", "server.pem"]);
        repo.git(&["commit", "-m", "leaked pem"]);
        repo.git(&["rm", "--cached", "server.pem"]);
        let staged = commit(&repo.root, r#"{"message":"untrack pem"}"#).await;
        assert_eq!(staged.is_error, None);
        assert_eq!(repo.git(&show), "D\tserver.pem");
    });
}

#[test]
fn git_diff_never_prints_a_secret_file_named_by_ref_or_as_a_blob_range() {
    let repo = Repo::new();
    for (tail, message) in [("ONE", "env one"), ("TWO", "env two")] {
        repo.write(".env", &secret(tail));
        repo.git(&["add", ".env"]);
        repo.git(&["commit", "-m", message]);
    }
    repo.write(".env", &secret("THREE"));
    repo.write("file.txt", "changed\n");
    run(async move {
        let printed = value("");
        let named = diff(&repo, r#"{"path":".env"}"#).await;
        assert!(named.failed());
        assert_lacks(&named, &printed);

        let all = diff(&repo, "{}").await;
        assert_has(&all, "+changed");
        assert_lacks(&all, &printed);
        assert_has(&all, ".env");

        let by_ref = diff(&repo, r#"{"ref":"HEAD~2"}"#).await;
        assert_has(&by_ref, "+changed");
        assert_lacks(&by_ref, &printed);

        let blobs = diff(&repo, r#"{"ref":"HEAD~1:.env..HEAD:.env"}"#).await;
        assert!(blobs.failed());
        assert_lacks(&blobs, &printed);

        let dir = diff(&repo, r#"{"path":"."}"#).await;
        assert_has(&dir, "+changed");
        assert_lacks(&dir, &printed);

        repo.git(&["add", ".env", "file.txt"]);
        let staged = diff(&repo, r#"{"staged":true}"#).await;
        assert_has(&staged, "+changed");
        assert_lacks(&staged, &printed);
    });
}

#[test]
fn git_diff_refuses_a_blob_pair_or_a_subtree_whatever_names_the_listing_would_show() {
    let repo = Repo::new();
    repo.write(".env", &secret("ONE"));
    repo.write(".ssh/config", &format!("IdentityFile {}\n", value("SSH")));
    repo.git(&["add", ".env", ".ssh"]);
    repo.git(&["commit", "-m", "secrets"]);
    // `git mktree` of no input: the tree without entries.
    let empty_tree = repo.git(&["mktree"]);
    let env_blob = repo.git(&["rev-parse", "HEAD:.env"]);
    let file_blob = repo.git(&["rev-parse", "HEAD:file.txt"]);
    run(async move {
        for reference in [
            "HEAD:.env..HEAD:file.txt".to_owned(),
            format!("{empty_tree}..HEAD:.ssh"),
            format!("{env_blob}..{file_blob}"),
            "HEAD^{tree}".to_owned(),
        ] {
            let result = diff(&repo, &format!(r#"{{"ref":"{reference}"}}"#)).await;
            assert_lacks(&result, &value(""));
            assert!(result.failed(), "{reference}");
        }

        repo.write("file.txt", "changed\n");
        repo.git(&["add", "file.txt"]);
        repo.git(&["commit", "-m", "change"]);
        let range = diff(&repo, r#"{"ref":"HEAD~1..HEAD"}"#).await;
        assert_eq!(range.is_error, None);
        assert_has(&range, "+changed");
    });
}

// ─── git path arguments accept the Windows separator (TLS-15) ───

#[test]
fn a_backslash_in_a_path_is_a_separator_not_an_invalid_character_in_a_ref_it_is_still_refused() {
    let repo = Repo::new();
    run(async move {
        let path = r#"{"path":"Assets\\Scripts\\Player.cs"}"#;
        let diffed = diff(&repo, path).await;
        let logged = log(&repo, path).await;
        let json = r#"{"message":"m","files":["Assets\\Player.cs"]}"#;
        let committed = commit(&repo.root, json).await;
        for result in [&diffed, &logged, &committed] {
            assert_lacks(result, "invalid characters");
        }
        let reference = diff(&repo, r#"{"ref":"HEAD\\x"}"#).await;
        assert_has(&reference, "invalid characters");
    });
}

// ─── a cancelled run stops git commit and git push ───

fn cancelled(root: &str) -> sb_contracts::agents::tools::tool_core_interface::ToolContext {
    let controller = sb_rt::AbortController::new();
    controller.abort(sb_rt::AbortReason::Aborted);
    let mut context = context(root);
    context.signal = Some(controller.signal().clone());
    context
}

#[test]
fn does_not_commit() {
    let repo = Repo::new();
    repo.write("file.txt", "changed\n");
    let before = head(&repo);
    run(async move {
        let json = r#"{"message":"late","files":["file.txt"]}"#;
        let result = execute(
            &GitCommitTool::with_host(isolated()),
            json,
            cancelled(&repo.root),
        )
        .await;
        assert!(result.failed());
        assert_eq!(head(&repo), before);
    });
}

#[test]
fn does_not_push() {
    let repo = Repo::new();
    let bare = TempDir::new().unwrap();
    git_in(&bare.path(), &["init", "--bare"]);
    repo.git(&["remote", "add", "origin", &bare.path()]);
    let current = repo.git(&["branch", "--show-current"]);
    run(async move {
        let json = format!(r#"{{"branch":"{current}"}}"#);
        let result = execute(
            &GitPushTool::with_host(isolated()),
            &json,
            cancelled(&repo.root),
        )
        .await;
        assert!(result.failed());
        assert_eq!(git_in(&bare.path(), &["for-each-ref"]), "");
    });
}
