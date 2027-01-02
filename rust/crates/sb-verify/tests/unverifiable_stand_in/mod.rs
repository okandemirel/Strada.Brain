//! What stands in for the loop and `file_write` in this crate: a write is made on the disk, and
//! what it reports is recorded with the signature and the target path the loop records.

use std::path::Path;

use sb_contracts::agents::agent_state::{StepResult, step_input_signature, step_target_path};
use sb_js::json::{Object, Value};

/// `file_write` on the disk, reporting a failure as the tool does.
fn write(root: &str, path: &str, content: &str) -> (String, bool) {
    let target = Path::new(root).join(path);
    let written = std::fs::create_dir_all(target.parent().unwrap())
        .and_then(|()| std::fs::write(&target, content));
    match written {
        Ok(()) => (format!("File written: {path}"), false),
        Err(error) => {
            let code = match error.kind() {
                std::io::ErrorKind::AlreadyExists => "EEXIST",
                std::io::ErrorKind::NotADirectory => "ENOTDIR",
                std::io::ErrorKind::IsADirectory => "EISDIR",
                _ => "EIO",
            };
            (format!("Error: could not write file ({code})"), true)
        }
    }
}

/// A call as the cases hand it over: tool, path, what it reported, what `file_write` writes.
type Made<'a> = (&'a str, &'a str, Option<(&'a str, bool)>, &'a str);

pub fn steps(calls: &[Made], root: &str) -> Vec<StepResult> {
    let mut steps = Vec::new();
    for (index, &(tool, path, reported, file_content)) in calls.iter().enumerate() {
        let (content, is_error) = match reported {
            Some((content, is_error)) => (content.to_owned(), is_error),
            None => match tool {
                "file_write" => write(root, path, file_content),
                "dotnet_test" => (
                    "Passed! - Failed: 0, Passed: 3, Skipped: 0, Total: 3".to_owned(),
                    false,
                ),
                "shell_exec" => (
                    "$ npm test\n> vitest run\n Test Files  1 passed (1)\n      Tests  3 passed (3)"
                        .to_owned(),
                    false,
                ),
                _ => (format!("Read {path}"), false),
            },
        };
        let mut input = Object::new();
        match tool {
            "shell_exec" => input.insert("command", path),
            "file_write" => {
                input.insert("path", path);
                input.insert("content", file_content)
            }
            _ => input.insert("path", path),
        };
        let mut recorded =
            super::review_common::step(tool, !is_error, &content, 2_000.0 + index as f64);
        recorded.target_path = step_target_path(Some(&input));
        recorded.command = (tool == "shell_exec").then(|| super::review_common::js(path));
        recorded.input_signature = Some(step_input_signature(Some(&Value::Object(input))).unwrap());
        steps.push(recorded);
    }
    steps
}
