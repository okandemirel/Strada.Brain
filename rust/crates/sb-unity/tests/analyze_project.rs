//! `agents/tools/strada/analyze-project.test.ts`. The original mocks `StradaAnalyzer`; here the
//! real one runs. That it is built on the context's project path shows in what the memory fake is
//! handed; it is made to reject with a path its glob refuses (a NUL), which reaches the same
//! `catch`.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

use sb_js::json::Value;
use sb_replay::TempDir;
use sb_unity::agents::tools::strada::analyze_project::AnalyzeProjectTool;

use common::memory::Memory;

/// The analyzer refuses to run without a logger.
fn logger() {
    static DIR: OnceLock<TempDir> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = TempDir::new().unwrap();
        sb_log::create_logger("info", &dir.join("log.txt")).unwrap();
        dir
    });
}

#[test]
fn returns_formatted_analysis() {
    logger();
    let root = TempDir::new().unwrap();
    common::put(&root.path(), "Assets/One.cs", "public class One {}");
    let calls = Rc::new(RefCell::new(Vec::new()));
    let memory = Memory {
        calls: calls.clone(),
        down: false,
    };
    let tool = AnalyzeProjectTool::new(Some(Rc::new(memory)));
    let result = common::execute(tool, "{}", common::context(&root.path())).unwrap();
    assert_eq!(result.is_error, None);
    let content = common::content(&result);
    assert!(content.contains("Strada Project Analysis"), "{content}");
    assert!(content.contains("C# Files: 1"), "{content}");
    assert_eq!(
        *calls.borrow(),
        [Value::Array(vec![
            Value::from("cache"),
            Value::from(root.path().as_str()),
            Value::Number(1.0),
            Value::Null,
        ])]
    );
}

#[test]
fn returns_error_when_analysis_fails() {
    logger();
    let project = "/nul\0in-the-path";
    let result = common::execute(
        AnalyzeProjectTool::default(),
        "{}",
        common::context(project),
    )
    .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert!(common::content(&result).contains("could not analyze"));
    // The analyzer itself was reached: it had started on this project.
    assert!(sb_log::get_log_ring_buffer().iter().any(|e| {
        e.message.to_string_lossy() == "Starting Strada project analysis"
            && e.meta
                .as_ref()
                .and_then(|m| m.get("projectPath"))
                .and_then(Value::as_str)
                .is_some_and(|p| p.to_string_lossy() == project)
    }));
}
