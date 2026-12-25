//! `agents/tools/file-write.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_js::json::{Object, Value};
use sb_security::agents::tools::file_write::write_file_inside_root;
use sb_tools::agents::tools::file_write::FileWriteTool;
use support::*;

fn temp() -> TempDir {
    TempDir::new("file-write-test-")
}

fn run_write(members: Vec<(&'static str, Value)>, ctx: ToolContext) -> ToolExecutionResult {
    sb_rt::run(async move { call(&FileWriteTool, &members, &ctx).await }).unwrap()
}

fn file_write(project: &str, path: &str, body: &str) -> ToolExecutionResult {
    run_write(
        vec![("path", text(path)), ("content", text(body))],
        context(project),
    )
}

#[test]
fn writes_a_file_and_returns_a_success_message() {
    let dir = temp();
    let result = file_write(&dir.0, "output.txt", "Hello, World!\nSecond line.");
    assert_eq!(result.is_error, None);
    assert!(has(&result, "File written"));
    assert!(has(&result, "output.txt"));
    assert_eq!(
        read(&dir.join(&["output.txt"])),
        "Hello, World!\nSecond line."
    );
}

#[test]
fn returns_error_in_read_only_mode() {
    let dir = temp();
    let result = run_write(
        vec![("path", text("blocked.txt")), ("content", text("data"))],
        read_only(&dir.0),
    );
    assert_eq!(result.is_error, Some(true));
    assert!(has(&result, "read-only"));
}

#[test]
fn returns_error_when_content_exceeds_256kb() {
    let dir = temp();
    let result = file_write(&dir.0, "huge.txt", &"x".repeat(256 * 1024 + 1));
    assert_eq!(result.is_error, Some(true));
    assert!(has(&result, "too large"));
}

#[test]
fn creates_parent_directories_for_nested_paths() {
    let dir = temp();
    mkdir(&dir.join(&["assets", "scripts"]));
    let result = file_write(&dir.0, "assets/scripts/player.txt", "nested content");
    assert_eq!(result.is_error, None);
    assert!(has(&result, "File written"));

    let full = dir.join(&["assets", "scripts", "player.txt"]);
    assert!(exists(&full));
    assert_eq!(read(&full), "nested content");
}

#[test]
fn returns_error_when_path_is_empty() {
    let dir = temp();
    let result = file_write(&dir.0, "", "data");
    assert_eq!(result.is_error, Some(true));
    assert!(has(&result, "required"));
}

#[test]
fn reports_the_correct_byte_count_in_the_success_message() {
    let dir = temp();
    let body = "abc\ndef";
    #[allow(clippy::disallowed_methods)] // Bytes.
    let expected = body.len();
    let result = file_write(&dir.0, "bytes-check.txt", body);
    assert_eq!(result.is_error, None);
    assert!(has(&result, &format!("{expected} bytes")));

    let written = std::fs::read(dir.join(&["bytes-check.txt"])).unwrap();
    assert_eq!(written.len(), expected);
}

/// The `code` and the words of a contained write, `None` when it landed.
fn contained(root: &str, target: &str, body: &str) -> Option<(Option<String>, String)> {
    let (root, target, body) = (root.to_owned(), target.to_owned(), body.to_owned());
    sb_rt::run(async move {
        write_file_inside_root(&root, &target, &body, false)
            .await
            .err()
            .map(|e| (e.code().map(str::to_owned), e.to_string()))
    })
    .unwrap()
}

#[cfg(unix)]
#[test]
fn refuses_to_write_through_a_symlink_at_the_target_path_eloop_leaving_the_target_untouched() {
    let root = TempDir::new("strada-toc-");
    let outside = root.join(&["outside.txt"]);
    write(&outside, "original");

    let project = root.join(&["project"]);
    mkdir(&project);
    let link = join(&project, &["Assets.cs"]);
    std::os::unix::fs::symlink(&outside, &link).unwrap();

    let refused = contained(&project, &link, "class X {}").unwrap();
    assert_eq!(refused.0.as_deref(), Some("ELOOP"));
    assert_eq!(read(&outside), "original");

    // A plain (non-symlink) target inside the root still writes fine.
    let ok = join(&project, &["Ok.cs"]);
    assert_eq!(contained(&project, &ok, "class Ok {}"), None);
    assert_eq!(read(&ok), "class Ok {}");
}

#[test]
fn refuses_when_the_parent_directory_is_swapped_to_a_real_directory_outside_the_root() {
    let root = TempDir::new("strada-toc2-");
    mkdir(&root.join(&["outside-dir"]));
    let project = root.join(&["project"]);
    mkdir(&join(&project, &["sub"]));

    // The path LOOKS inside the project but its parent resolves outside.
    let target = root.join(&["project", "sub", "..", "..", "outside-dir", "x.txt"]);
    let refused = contained(&join(&project, &["sub"]), &target, "no").unwrap();
    assert!(
        refused.1.contains("escaped the project root"),
        "{}",
        refused.1
    );
}

const ORIGINAL: &str = "public class Lantern { public int Oil; }\n";

/// A call that names no usable content leaves `Lantern.cs` as it was.
fn refuses(members: Vec<(&'static str, Value)>) {
    let dir = temp();
    write(&dir.join(&["Lantern.cs"]), ORIGINAL);
    let result = run_write(members, context(&dir.0));
    assert_eq!(result.is_error, Some(true));
    assert_eq!(read(&dir.join(&["Lantern.cs"])), ORIGINAL);
}

#[test]
fn refuses_no_content_and_leaves_the_file_as_it_was() {
    refuses(vec![("path", text("Lantern.cs"))]);
}

#[test]
fn refuses_content_under_another_name_and_leaves_the_file_as_it_was() {
    refuses(vec![
        ("path", text("Lantern.cs")),
        ("contents", text("new text")),
    ]);
}

#[test]
fn refuses_null_content_and_leaves_the_file_as_it_was() {
    refuses(vec![("path", text("Lantern.cs")), ("content", Value::Null)]);
}

#[test]
fn refuses_an_object_as_content_and_leaves_the_file_as_it_was() {
    let mut object = Object::new();
    object.insert("text", text("new text"));
    refuses(vec![
        ("path", text("Lantern.cs")),
        ("content", Value::Object(object)),
    ]);
}

#[test]
fn refuses_a_list_as_content_and_leaves_the_file_as_it_was() {
    refuses(vec![
        ("path", text("Lantern.cs")),
        ("content", Value::Array(vec![text("new text")])),
    ]);
}

#[test]
fn refuses_no_path_and_leaves_the_file_as_it_was() {
    refuses(vec![("content", text("new text"))]);
}

#[test]
fn still_empties_a_file_when_an_empty_string_is_passed() {
    let dir = temp();
    write(&dir.join(&["Emptied.cs"]), ORIGINAL);
    let result = file_write(&dir.0, "Emptied.cs", "");
    assert_eq!(result.is_error, None);
    assert_eq!(read(&dir.join(&["Emptied.cs"])), "");
}
