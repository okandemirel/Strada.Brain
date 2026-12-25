//! `src/agents/tools/code-quality.test.ts`

#![allow(clippy::unwrap_used)]

mod common;
mod misc_support;

use common::text;
use misc_support::{Reply, call, context, matches, project, write};
use sb_contracts::agents::tools::tool_core_interface::IToolBase;
use sb_js::json::Value;
use sb_tools::agents::tools::code_quality::CodeQualityTool;

fn check(root: &str, input: Vec<(&'static str, Value)>) -> Reply {
    let context = context(root);
    sb_rt::run(async move { call(&CodeQualityTool, input, context).await }).unwrap()
}

fn file(path: &str) -> Vec<(&'static str, Value)> {
    vec![("mode", text("file")), ("path", text(path))]
}

#[test]
fn has_correct_tool_metadata() {
    assert_eq!(CodeQualityTool.name(), "code_quality");
    assert!(CodeQualityTool.description().contains("anti-pattern"));
    let schema = Value::Object(CodeQualityTool.input_schema());
    assert!(common::items(&schema, "required").contains(&text("mode")));
}

#[test]
fn analyzes_a_single_clean_file() {
    let (_dir, root) = project();
    let code = "
namespace Game.Core
{
    public class CleanService : ICleanService
    {
        private readonly ILogger _logger;
        public CleanService(ILogger logger) { _logger = logger; }
        public void Run() { }
    }
}";
    write(&root, "CleanService.cs", code);
    let result = check(&root, file("CleanService.cs"));
    assert!(!result.failed());
    assert!(result.content.contains("Score:"));
    assert!(result.content.contains("CleanService.cs"));
}

#[test]
fn detects_issues_in_a_problematic_file() {
    let (_dir, root) = project();
    let code = "
public struct BadComp : IComponent {
    public string Name;
}";
    write(&root, "BadComp.cs", code);
    let result = check(&root, file("BadComp.cs"));
    assert!(!result.failed());
    assert!(result.content.contains("[ERROR]"));
    assert!(result.content.contains("reference type"));
}

#[test]
fn analyzes_entire_project() {
    let (_dir, root) = project();
    write(&root, "A.cs", "public class A { public void Do() { } }");
    write(&root, "B.cs", "public class B { public void Run() { } }");
    let result = check(&root, vec![("mode", text("project"))]);
    assert!(!result.failed());
    assert!(result.content.contains("Overall Score:"));
    assert!(result.content.contains("Files Analyzed:"));
}

#[test]
fn reports_an_oversized_file_as_not_analyzed_instead_of_a_perfect_score_audited_2026_09_02() {
    let (_dir, root) = project();
    // Over the 1MB parser limit; no numeric literals so the raw-text rules stay quiet.
    let mut code = String::from("public class Big\n{\n");
    for i in 0..40 {
        code.push_str(&format!(
            "    public void M{i}(string a, string b, string c, string d, string e, string f, string g) {{ Log(a); }}\n"
        ));
    }
    code.push_str("}\n");
    let filler = "// generated filler with no numeric literal\n";
    let mut length = sb_js::len16(&code);
    while length <= 1024 * 1024 {
        code.push_str(filler);
        length += sb_js::len16(filler);
    }
    write(&root, "Big.cs", code);

    let result = check(&root, file("Big.cs"));
    assert!(result.failed());
    assert!(result.content.contains("Not analyzed"));
    assert!(result.content.contains("Big.cs"));
    assert!(matches(&result.content, "1MB|1048576"));
    assert!(!result.content.contains("Score:"));
    assert!(!result.content.contains("looks clean"));

    let whole = check(&root, vec![("mode", text("project"))]);
    assert!(whole.content.contains("Files Skipped (not analyzed): 1"));
    assert!(!whole.content.contains("100/100"));
}

#[test]
fn returns_error_for_missing_file() {
    let (_dir, root) = project();
    let result = check(&root, file("nonexistent.cs"));
    assert!(result.failed());
    assert!(result.content.contains("Failed"));
}

#[test]
fn returns_error_for_invalid_mode() {
    let (_dir, root) = project();
    let result = check(&root, vec![("mode", text("invalid"))]);
    assert!(result.failed());
    assert!(result.content.contains("Unknown mode"));
}

#[test]
fn requires_path_for_file_mode() {
    let (_dir, root) = project();
    let result = check(&root, vec![("mode", text("file"))]);
    assert!(result.failed());
    assert!(result.content.contains("requires a 'path'"));
}
