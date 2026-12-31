//! `src/agents/write-judge.test.ts`. The cases over `ChatWorkStore` and `TaskStorage` are not
//! here: those are not this crate's.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sb_js::json::{Object, Value, parse};
use sb_replay::TempDir;
use sb_rt::Owned;
use sb_security::security::dm_policy::{HistoryKind, history_shell_command};
use sb_verify::agents::write_judge::{
    BULK_CHANGED_FILES, Finding, FindingKind, JudgeContext, Judged, Ledger, Operation, Target,
    TrustKind, TrustSize, VerdictKind, judge_write, owned_content, rule_on,
};

fn folder() -> TempDir {
    TempDir::new().expect("tmp")
}

/// `path.join`.
fn join(root: &str, path: &str) -> String {
    let mut joined = PathBuf::from(root);
    joined.extend(path.split('/'));
    joined.to_string_lossy().into_owned()
}

fn put(root: &str, path: &str, content: &str) {
    let abs = join(root, path);
    fs::create_dir_all(Path::new(&abs).parent().expect("parent")).expect("mkdir");
    fs::write(abs, content).expect("write");
}

fn commit(root: &str, paths: &[&str]) {
    let git = |args: &[&str]| {
        let mut command = Command::new("git");
        command
            .args([
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "user.name=t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        assert!(command.status().expect("git").success(), "git {args:?}");
    };
    for path in paths {
        put(root, path, "before\n");
    }
    git(&["init", "-q"]);
    let mut add = vec!["add"];
    add.extend(paths);
    git(&add);
    git(&["commit", "-qm", "seed"]);
}

fn op(tool: &str, input: &str) -> Operation {
    let parsed = parse(input).expect("json");
    let Value::Object(object) = &parsed else {
        panic!("not an object: {input}");
    };
    Operation {
        tool: tool.to_owned(),
        input: Value::Object(object.clone()),
    }
}

/// An operation whose one field is a path of this machine.
fn write_to(path: &str) -> Operation {
    let mut input = Object::new();
    input.insert("path", path);
    input.insert("content", "x");
    Operation {
        tool: "file_write".to_owned(),
        input: Value::Object(input),
    }
}

fn judge_in(root: &str, operation: Operation, ledger: Ledger, source: &str) -> Judged {
    let context = JudgeContext {
        root: root.to_owned(),
        source_root: source.to_owned(),
    };
    sb_rt::run(async move {
        judge_write(vec![operation], context, Owned::new(ledger))
            .await
            .expect("judged")
    })
    .expect("runtime")
}

fn judge(root: &str, operation: Operation) -> Judged {
    judge_in(root, operation, Ledger::default(), root)
}

fn kinds(judged: &Judged) -> Vec<&'static str> {
    judged.findings.iter().map(|f| f.kind.as_str()).collect()
}

#[test]
fn what_each_write_tool_is() {
    let cases: &[(&str, &str, &[&str])] = &[
        ("git_commit", r#"{"message":"notes"}"#, &[]),
        ("git_stash", r#"{"action":"pop"}"#, &[]),
        ("git_stash", r#"{"action":"clear"}"#, &["history"]),
        ("git_branch", r#"{"action":"checkout","name":"x"}"#, &[]),
        (
            "git_branch",
            r#"{"action":"delete","name":"x"}"#,
            &["history"],
        ),
        ("git_push", "{}", &["push"]),
        ("git_reset", "{}", &["history"]),
        ("vault_init", "{}", &[]),
        ("vault_sync", "{}", &[]),
        (
            "obsidian_append",
            r#"{"path":"kept.txt","content":"x"}"#,
            &[],
        ),
        ("strada_create_component", r#"{"name":"X"}"#, &[]),
        ("unity_generate_sprite", r#"{"name":"coin"}"#, &[]),
        ("unity_play", "{}", &[]),
        ("rag_index", "{}", &[]),
        ("rag_index", r#"{"file_path":"loose.txt"}"#, &[]),
        ("code_quality", r#"{"mode":"file","path":"loose.txt"}"#, &[]),
        (
            "unity_ui_action",
            r#"{"target":"/Canvas/PlayButton","action":"click"}"#,
            &[],
        ),
        (
            "unity_camera_manage",
            r#"{"target":"Main Camera","action":"set"}"#,
            &[],
        ),
        (
            "unity_bind_sprite",
            r#"{"target":"loose.txt"}"#,
            &["unkept-overwrite"],
        ),
        (
            "unity_bind_sprite",
            r#"{"target":"../elsewhere.prefab"}"#,
            &["outside-project"],
        ),
        ("some_writer", r#"{"target":"/"}"#, &["outside-project"]),
        (
            "some_writer",
            r#"{"target":"/Canvas/PlayButton"}"#,
            &["unrecognised"],
        ),
        (
            "browser_automation",
            r#"{"action":"navigate","url":"https://example.invalid"}"#,
            &[],
        ),
        (
            "browser_automation",
            r##"{"action":"click","selector":"#send"}"##,
            &["outward"],
        ),
        ("unity_cloud_deploy", "{}", &["outward"]),
        (
            "project_apply_patch",
            r#"{"patchId":"p1"}"#,
            &["unrecognised"],
        ),
        (
            "unity_delete_gameobject",
            r#"{"name":"x"}"#,
            &["unrecognised"],
        ),
        (
            "unity_delete_asset",
            r#"{"assetPath":"loose.txt"}"#,
            &["unkept-delete"],
        ),
        (
            "some_writer",
            r#"{"file_path":"loose.txt"}"#,
            &["unkept-overwrite"],
        ),
        ("some_writer", r#"{"path":"new.txt"}"#, &[]),
        (
            "vault_write_note",
            r#"{"path":"loose.txt","content":"x"}"#,
            &["unkept-overwrite"],
        ),
        (
            "file_delete_directory",
            r#"{"path":"sub"}"#,
            &["directory-delete"],
        ),
        (
            "unity_delete_folder",
            r#"{"path":"sub"}"#,
            &["directory-delete"],
        ),
    ];
    for (tool, input, expected) in cases {
        let root = folder();
        put(&root.path(), "loose.txt", "before\n");
        put(&root.path(), "sub/a.txt", "before\n");

        let judged = judge(&root.path(), op(tool, input));
        assert_eq!(kinds(&judged), *expected, "{tool} {input}");
    }
}

#[test]
fn the_shell() {
    let push = Some("push");
    let history = Some("history");
    for (command, kind) in [
        ("git push", push),
        ("git -C sub push origin HEAD", push),
        ("dotnet build && git push", push),
        ("sh -c 'git push'", push),
        ("env A=1 git rebase main", history),
        ("git commit --amend --no-edit", history),
        ("git branch -D old", history),
        ("git tag --delete v1", history),
        ("git update-ref -d refs/heads/x", history),
        ("git reflog expire --all", history),
        ("git branch -f main HEAD~3", history),
        ("git branch -M main", history),
        ("git branch --force main HEAD~3", history),
        ("git tag -f v1", history),
        ("git checkout -B main HEAD~3", history),
        ("git switch -C main HEAD~3", history),
        ("git switch --force-create main HEAD~3", history),
        ("git worktree remove --force ../copy", history),
        ("git branch -m renamed", None),
        ("git checkout -b new", None),
        ("git switch -c new", None),
        ("git worktree remove ../copy", None),
        ("git branch new", None),
        ("git commit -m 'git push'", None),
        ("git log --oneline", None),
        ("echo push", None),
    ] {
        let found = history_shell_command(command, Some("linux")).expect("read");
        let found = found.map(|h| match h.kind {
            HistoryKind::Push => "push",
            HistoryKind::History => "history",
        });
        assert_eq!(found, kind, "{command}");
    }
}

#[test]
fn a_kept_copy_is_the_bytes_committed_at_head() {
    let root = folder();
    let root = root.path();
    commit(&root, &["a.txt"]);
    let delete = || op("file_delete", r#"{"path":"a.txt"}"#);
    assert!(kinds(&judge(&root, delete())).is_empty());
    put(&root, "a.txt", "not committed\n");
    assert_eq!(kinds(&judge(&root, delete())), ["unkept-delete"]);
}

#[test]
fn a_kept_copy_covers_the_meta_that_leaves_with_a_unity_asset() {
    let root = folder();
    let root = root.path();
    commit(&root, &["Assets/a.png"]);
    put(&root, "Assets/a.png.meta", "before\n");

    let judged = judge(&root, op("file_delete", r#"{"path":"Assets/a.png"}"#));
    assert_eq!(kinds(&judged), ["unkept-delete"]);
}

#[test]
fn does_not_count_what_was_in_a_file_before_the_task_edited_it() {
    let root = folder();
    let root = root.path();
    put(&root, "loose.txt", "before\n");
    let edit = judge(&root, op("file_edit", r#"{"path":"loose.txt"}"#));

    assert!(edit.owned.is_empty());
}

#[test]
fn asks_about_a_write_through_the_real_checkouts_path_in_a_lease_only_if_outside_both() {
    let source = folder();
    let lease = folder();
    put(&lease.path(), "a.txt", "before\n");
    let through = write_to(&join(&source.path(), "a.txt"));

    let judged = judge_in(&lease.path(), through, Ledger::default(), &source.path());
    assert!(kinds(&judged).is_empty(), "{judged:?}");
    let other = folder();
    let outside = write_to(&join(&other.path(), "a.txt"));
    let judged = judge_in(&lease.path(), outside, Ledger::default(), &source.path());
    assert_eq!(kinds(&judged), ["outside-project"]);
}

#[test]
fn asks_past_the_limit_and_not_about_a_call_that_changes_nothing_more() {
    let root = folder();
    let lease = folder();
    put(&lease.path(), "one-more.txt", "before\n");
    let ledger = Ledger {
        changed: (0..BULK_CHANGED_FILES).map(|i| format!("n{i}")).collect(),
        ..Ledger::default()
    };
    let in_lease = |operation: Operation, with: &Ledger| {
        judge_in(&lease.path(), operation, with.clone(), &root.path())
    };
    let edit = || op("file_edit", r#"{"path":"one-more.txt"}"#);

    assert_eq!(kinds(&in_lease(edit(), &ledger)), ["large-change"]);
    let answered = Ledger {
        windows: 1,
        ..ledger.clone()
    };
    assert!(kinds(&in_lease(edit(), &answered)).is_empty());
    let commit = op("git_commit", r#"{"message":"notes"}"#);
    assert!(kinds(&in_lease(commit, &ledger)).is_empty());
}

fn judged(kind: FindingKind, count: usize, totals: Option<(usize, usize)>) -> Judged {
    let (files, deleted) = totals.unwrap_or((count, count));
    Judged {
        findings: vec![Finding {
            kind,
            reason: kind.as_str().to_owned(),
            paths: (0..count).map(|i| format!("f{i}")).collect(),
        }],
        totals: TrustSize { files, deleted },
        ..Judged::default()
    }
}

const DELETE: FindingKind = FindingKind::Trust(TrustKind::UnkeptDelete);
const LARGE: FindingKind = FindingKind::Trust(TrustKind::LargeChange);

fn rule(judged: &Judged, streak: usize, closed: Option<&str>, used: usize) -> VerdictKind {
    let ledger = Ledger {
        trusted: vec![(TrustKind::UnkeptDelete, used)],
        ..Ledger::default()
    };
    rule_on(judged, closed, &ledger, |_| streak).verdict
}

#[test]
fn after_yes_answers_more_files_with_some_already() {
    for (streak, count, used, verdict) in [
        (2, 1, 0, VerdictKind::Ask),
        (3, 3, 0, VerdictKind::Approve),
        (3, 4, 0, VerdictKind::Ask),
        (3, 1, 3, VerdictKind::Ask),
        (10, 10, 0, VerdictKind::Approve),
        (10, 11, 0, VerdictKind::Ask),
    ] {
        assert_eq!(
            rule(&judged(DELETE, count, None), streak, None, used),
            verdict,
            "after {streak}, {count} more with {used} already"
        );
    }
}

#[test]
fn covers_a_large_change_up_to_its_totals() {
    for (totals, streak, verdict) in [
        ((150, 40), 3, VerdictKind::Approve),
        ((151, 0), 3, VerdictKind::Ask),
        ((400, 120), 10, VerdictKind::Approve),
        ((100, 121), 10, VerdictKind::Ask),
    ] {
        assert_eq!(
            rule(&judged(LARGE, 1, Some(totals)), streak, None, 0),
            verdict,
            "{totals:?}"
        );
    }
}

#[test]
fn never_covers_what_cannot_be_earned_and_denies_once_a_question_got_no_yes() {
    let push = judged(FindingKind::Push, 0, None);
    assert_eq!(rule(&push, 100, None, 0), VerdictKind::Ask);
    assert_eq!(rule(&push, 100, Some("refused"), 0), VerdictKind::Deny);
    assert_eq!(
        rule(&judged(DELETE, 1, None), 3, Some("unanswered"), 0),
        VerdictKind::Approve
    );
}

#[test]
fn owned_content_lists_paths_as_an_objects_keys() {
    let root = folder();
    let root = root.path();
    let owned = ["b", "10", "2", "__proto__", "a", "b", "gone"]
        .map(|path| Target {
            path: path.to_owned(),
            file: join(&root, path),
        })
        .to_vec();
    for path in ["b", "10", "2", "__proto__", "a"] {
        put(&root, path, "left by the task\n");
    }
    let judged = Judged {
        owned,
        ..Judged::default()
    };
    let own = sb_rt::run(owned_content(judged)).expect("runtime");
    let paths: Vec<&str> = own.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["2", "10", "b", "a"]);
}
