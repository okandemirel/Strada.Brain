//! `tree-change-index-tripwire.test.ts`, over the Rust sources: a function that takes the project
//! write lock, publishes a lease or validates a write target also calls the code-index point. The
//! writers that are not ported yet join the list of the routed ones with their units.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

const WRITES: [&str; 2] = ["acquire_project_write_lock", "commit_lease"];
const POINT: [&str; 3] = [
    "index_changed_files",
    "index_published_files",
    "index_run_file_changes",
];
/// Bulk writers that do not update the code index, each with the original's reason.
const UNROUTED: [(&str, &str); 2] = [
    (
        "sb-campaign/src/campaign/campaign_manager/repo.rs#commit_milestone_work",
        "stages and commits what is already in the tree; it changes no file in it",
    ),
    (
        "sb-unity/src/agents/tools/unity/asset_store_cloud.rs#refresh_access_token",
        "locks the folder of the Unity account link file, which is outside every project",
    ),
];

#[derive(Debug, PartialEq)]
struct Writer {
    key: String,
    calls_the_point: bool,
}

/// Comments and string literals blanked, so that only code is searched.
fn code_only(source: &str) -> String {
    let pattern =
        r##"//[^\n]*|/\*[\s\S]*?\*/|r#"[\s\S]*?"#|"(?:\\[\s\S]|[^"\\])*"|'(?:\\.|[^'\\])'"##;
    sb_js::Regex::new(pattern, "g")
        .unwrap()
        .replace(source, " ")
        .unwrap()
}

/// The functions of one source file that write, each up to its closing brace.
fn bulk_writers(file: &str, source: &str) -> Vec<Writer> {
    let code = code_only(source);
    let mut header = sb_js::Regex::new(r"\bfn\s+([A-Za-z0-9_]+)", "").unwrap();
    let mut out = Vec::new();
    let mut rest = code.as_str();
    while let Some(found) = header.exec(rest).unwrap() {
        let name = found.groups[1].clone().unwrap();
        let whole = found.groups[0].clone().unwrap();
        let after = rest.split_once(whole.as_str()).unwrap().1;
        let mut depth = 0_usize;
        let mut body = String::new();
        for c in after.chars() {
            body.push(c);
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                // A declaration without a body.
                ';' if depth == 0 => break,
                _ => {}
            }
        }
        let calls = |name: &str| body.contains(&format!("{name}("));
        let validates = calls("validate_path") && body.contains("write: true");
        if (WRITES.iter().any(|w| calls(w)) && !WRITES.contains(&name.as_str())) || validates {
            out.push(Writer {
                key: format!("{file}#{name}"),
                calls_the_point: POINT.iter().any(|p| calls(p)),
            });
        }
        rest = after;
    }
    out
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn each_function_that_writes_the_project_in_bulk_calls_the_point() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&crates).unwrap() {
        let src = entry.unwrap().path().join("src");
        if src.is_dir() {
            sources(&src, &mut files);
        }
    }
    let mut writers = Vec::new();
    for path in files {
        let name = path
            .strip_prefix(&crates)
            .unwrap()
            .to_string_lossy()
            // The lists here are written with `/`.
            .replace(std::path::MAIN_SEPARATOR, "/");
        // The lock's own crate takes it for no project change.
        if name.starts_with("sb-rt/") {
            continue;
        }
        writers.extend(bulk_writers(
            &name,
            &std::fs::read_to_string(&path).unwrap(),
        ));
    }
    let undo = writers.iter().find(|w| {
        w.key
            .ends_with("workspace_change_review/undo.rs#apply_undo")
    });
    assert!(undo.is_some(), "the scan went blind: {writers:?}");
    let listed = |w: &Writer| UNROUTED.iter().any(|(key, _)| *key == w.key);
    let skipping: Vec<_> = writers
        .iter()
        .filter(|w| !w.calls_the_point && !listed(w))
        .collect();
    assert!(skipping.is_empty(), "{skipping:?}");
    // An entry that no longer writes, or now calls the point, is taken off.
    for (key, _) in UNROUTED {
        assert!(
            writers.iter().any(|w| w.key == key && !w.calls_the_point),
            "stale: {key}"
        );
    }
}

#[test]
fn names_a_new_writer_that_skips_the_point_and_passes_one_that_calls_it() {
    let source = r#"
        pub async fn restore_snapshot(root: String) {
            let lock = acquire_project_write_lock(&root, options).await;
            lock.release();
        }
        pub async fn restore_snapshot_indexed(root: String) {
            let lock = acquire_project_write_lock(&root, options).await;
            lock.release();
            index_changed_files(None, root, Vec::new(), A_RESTORE, 1.0).await;
        }
        impl Publisher {
            // acquire_project_write_lock( in a comment is not a call
            async fn publish(&self) { let r = self.commit_lease().await; let s = "commit_lease("; }
            async fn commit_lease(&self) {}
        }
        async fn print_label(root: String) {
            validate_path(&root, path, Options { write: true }).await;
        }
        async fn print_label_indexed(root: String) {
            validate_path(&root, path, Options { write: true }).await;
            index_run_file_changes(root, touched, 1.0).await;
        }
        async fn read_label(root: String) {
            validate_path(&root, path, Options { write: false }).await;
        }
    "#;
    let found: Vec<(String, bool)> = bulk_writers("x.rs", source)
        .into_iter()
        .map(|w| (w.key, w.calls_the_point))
        .collect();
    let want = [
        ("x.rs#restore_snapshot", false),
        ("x.rs#restore_snapshot_indexed", true),
        ("x.rs#publish", false),
        ("x.rs#print_label", false),
        ("x.rs#print_label_indexed", true),
    ];
    assert_eq!(found, want.map(|(k, c)| (k.to_owned(), c)));
}
