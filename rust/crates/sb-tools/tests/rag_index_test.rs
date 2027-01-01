//! `src/agents/tools/rag-index.test.ts`
//!
//! The original mocks the path guard and `readFile`; here each case stages the same on a real
//! folder.

#![allow(clippy::unwrap_used)]

mod common;
mod misc_support;

use common::{Log, array, object, text, tool_for};
use misc_support::{Reply, call, context, matches_with, project, write};
use sb_js::json::Value;

fn number(value: f64) -> Value {
    Value::Number(value)
}

struct Run {
    result: Reply,
    calls: Vec<Value>,
    root: String,
}

/// One call on a project holding `files`, over the recorded pipeline.
fn index(files: &[&str], rag: Vec<(&'static str, Value)>, file_path: Option<&str>) -> Run {
    let (_dir, root) = project();
    for file in files {
        write(&root, file, "public class Foo {}");
    }
    let context = context(&root);
    let input = file_path.map_or(Vec::new(), |p| vec![("file_path", text(p))]);
    let rag = object(rag);
    let (result, calls) = sb_rt::run(async move {
        let log = Log::default();
        let tool = tool_for("rag_index", &object(vec![("rag", rag)]), &log);
        let result = call(tool.as_ref(), input, context).await;
        let calls = log.borrow().clone();
        (result, calls)
    })
    .unwrap();
    Run {
        result,
        calls,
        root,
    }
}

fn stats(files: f64, chunks: f64, ms: f64, changed: f64) -> (&'static str, Value) {
    let stats = object(vec![
        ("totalFiles", number(files)),
        ("totalChunks", number(chunks)),
        ("durationMs", number(ms)),
        ("changedFiles", number(changed)),
    ]);
    ("stats", stats)
}

#[test]
fn full_project_indexing_returns_stats() {
    let run = index(&[], vec![stats(42.0, 210.0, 1500.0, 7.0)], None);
    assert_eq!(run.result.is_error, None);
    assert_eq!(
        run.calls,
        [array(vec![text("indexProject"), text(&run.root)])]
    );
    assert!(run.result.content.contains("42 file(s)"));
    assert!(run.result.content.contains("7 changed"));
    assert!(run.result.content.contains("210 chunk(s)"));
    assert!(run.result.content.contains("1.5s"));
}

#[test]
fn single_file_indexing_returns_chunk_count() {
    let run = index(
        &["Assets/Player.cs"],
        vec![("indexed", number(5.0))],
        Some("Assets/Player.cs"),
    );
    assert_eq!(run.result.is_error, None);
    let asked = vec![
        text("indexFile"),
        text(sb_js::path::join(&[&run.root, "Assets/Player.cs"])),
        text("public class Foo {}"),
    ];
    assert_eq!(run.calls, [array(asked)]);
    assert!(run.result.content.contains("5 chunk(s)"));
    assert!(run.result.content.contains("Assets/Player.cs"));
}

#[test]
fn single_file_unchanged_returns_skipped_message() {
    let run = index(
        &["Assets/Unchanged.cs"],
        vec![("indexed", number(0.0))],
        Some("Assets/Unchanged.cs"),
    );
    assert_eq!(run.result.is_error, None);
    assert!(run.result.content.contains("Skipped"));
    assert!(run.result.content.contains("no changes"));
}

#[test]
fn names_the_real_cause_when_a_file_has_no_indexable_extension_audited_2026_09_02() {
    let run = index(
        &["src/foo.ts"],
        vec![("indexed", number(0.0))],
        Some("src/foo.ts"),
    );
    let content = &run.result.content;
    assert_eq!(run.result.is_error, None);
    assert!(matches_with(content, "not indexable", "i"));
    assert!(content.contains(".ts"));
    assert!(content.contains("src/foo.ts"));
    assert!(!matches_with(content, "no changes", "i"));
    assert!(run.calls.is_empty());
}

#[test]
fn says_so_when_a_project_scan_finds_no_indexable_sources_at_all_audited_2026_09_02() {
    let run = index(&[], vec![stats(0.0, 0.0, 100.0, 0.0)], None);
    assert_eq!(run.result.is_error, None);
    assert!(run.result.content.contains("0 file(s)"));
    assert!(matches_with(
        &run.result.content,
        r"no \.cs sources found",
        "i"
    ));
}

#[test]
fn returns_error_on_missing_file() {
    // The folder is there, the file is not.
    let run = index(&["Assets/Other.cs"], vec![], Some("Assets/Missing.cs"));
    assert!(run.result.failed());
    assert!(run.result.content.contains("not found"));
    assert!(run.result.content.contains("Assets/Missing.cs"));
}

#[test]
fn propagates_index_file_errors() {
    let run = index(
        &["Assets/Player.cs"],
        vec![("fail", text("embedding quota exceeded"))],
        Some("Assets/Player.cs"),
    );
    assert!(run.result.failed());
    assert!(run.result.content.contains("failed to index"));
    assert!(run.result.content.contains("embedding quota exceeded"));
}

#[test]
fn propagates_index_project_errors() {
    let run = index(&[], vec![("fail", text("disk full"))], None);
    assert!(run.result.failed());
    assert!(run.result.content.contains("project indexing failed"));
    assert!(run.result.content.contains("disk full"));
}
