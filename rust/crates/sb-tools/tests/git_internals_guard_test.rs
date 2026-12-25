//! `agents/tools/git-internals-guard.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::Value;
use sb_tools::agents::tools::file_edit::FileEditTool;
use sb_tools::agents::tools::file_manage::{
    FileDeleteDirectoryTool, FileDeleteTool, FileRenameTool,
};
use sb_tools::agents::tools::file_write::FileWriteTool;
use support::*;

fn repo() -> TempDir {
    let root = TempDir::new("git-internals-");
    mkdir(&root.join(&[".git", "hooks"]));
    write(&root.join(&[".git", "HEAD"]), "ref: refs/heads/main\n");
    write(&root.join(&[".git", "index"]), "index");
    write(&root.join(&["notes.txt"]), "notes\n");
    root
}

/// Calls `tool` in `root` and gives `(is_error, content)`.
fn run_tool(
    root: &TempDir,
    tool: impl ITool + 'static,
    members: Vec<(&'static str, Value)>,
) -> (Option<bool>, String) {
    let project = root.0.clone();
    sb_rt::run(async move {
        let result = call(&tool, &members, &context(&project)).await;
        (result.is_error, content(&result))
    })
    .unwrap()
}

fn file_write(root: &TempDir, path: &str, body: &str) -> (Option<bool>, String) {
    run_tool(
        root,
        FileWriteTool,
        vec![("path", text(path)), ("content", text(body))],
    )
}

#[test]
fn file_write_into_git_hooks_is_refused_and_nothing_is_created() {
    let root = repo();
    let (is_error, said) = file_write(&root, ".git/hooks/pre-commit", "#!/bin/sh\n");
    assert_eq!(is_error, Some(true));
    assert!(said.contains(".git/"));
    assert!(!exists(&root.join(&[".git", "hooks", "pre-commit"])));
}

#[cfg(unix)]
#[test]
fn file_write_through_a_symlinked_directory_into_git_is_refused() {
    let root = repo();
    std::os::unix::fs::symlink(root.join(&[".git", "hooks"]), root.join(&["hooks-link"])).unwrap();
    let (is_error, _) = file_write(&root, "hooks-link/post-checkout", "#!/bin/sh\n");
    assert_eq!(is_error, Some(true));
    assert!(!exists(&root.join(&[".git", "hooks", "post-checkout"])));
}

#[test]
fn file_write_of_a_nested_repository_s_git_entry_is_refused() {
    let root = repo();
    let (is_error, _) = file_write(&root, "Packages/Sub/.git", "gitdir: /elsewhere\n");
    assert_eq!(is_error, Some(true));
    assert!(!exists(&root.join(&["Packages", "Sub", ".git"])));
}

#[test]
fn file_edit_of_git_head_is_refused_and_the_file_is_unchanged() {
    let root = repo();
    let (is_error, _) = run_tool(
        &root,
        FileEditTool,
        vec![
            ("path", text(".git/HEAD")),
            ("old_string", text("refs/heads/main")),
            ("new_string", text("refs/heads/other")),
        ],
    );
    assert_eq!(is_error, Some(true));
    assert_eq!(
        read(&root.join(&[".git", "HEAD"])),
        "ref: refs/heads/main\n"
    );
}

#[test]
fn file_delete_of_git_index_is_refused() {
    let root = repo();
    let (is_error, _) = run_tool(
        &root,
        FileDeleteTool,
        vec![("path", text(".git/index")), ("force", Value::Bool(true))],
    );
    assert_eq!(is_error, Some(true));
    assert!(exists(&root.join(&[".git", "index"])));
}

#[test]
fn file_rename_into_or_out_of_git_is_refused() {
    let root = repo();
    let rename = |old: &str, new: &str| {
        run_tool(
            &root,
            FileRenameTool,
            vec![("old_path", text(old)), ("new_path", text(new))],
        )
    };
    let (into, _) = rename("notes.txt", ".git/hooks/pre-push");
    assert_eq!(into, Some(true));
    assert!(exists(&root.join(&["notes.txt"])));

    let (out, _) = rename(".git/HEAD", "HEAD.bak");
    assert_eq!(out, Some(true));
    assert!(exists(&root.join(&[".git", "HEAD"])));
}

#[test]
fn file_delete_directory_of_git_is_refused() {
    let root = repo();
    let (is_error, _) = run_tool(&root, FileDeleteDirectoryTool, vec![("path", text(".git"))]);
    assert_eq!(is_error, Some(true));
    assert!(exists(&root.join(&[".git", "HEAD"])));
}

#[test]
fn names_that_only_start_with_git_are_still_ordinary_files() {
    let root = repo();
    let (ignore, _) = file_write(&root, ".gitignore", "Library/\n");
    assert_ne!(ignore, Some(true));
    let (workflow, _) = file_write(&root, ".github/workflows/ci.yml", "on: push\n");
    assert_ne!(workflow, Some(true));
}
