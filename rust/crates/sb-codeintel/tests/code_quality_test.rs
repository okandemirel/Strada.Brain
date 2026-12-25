//! `intelligence/code-quality.test.ts`.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::rc::Rc;
use std::sync::Once;

use sb_codeintel::intelligence::code_quality::*;
use sb_js::JsString;
use sb_replay::TempDir;

fn analyze(code: &str, name: &str) -> FileQualityReport {
    analyze_file(&JsString::from(code), name).unwrap()
}

fn issue(code: &str, name: &str, rule: &str) -> Option<QualityIssue> {
    analyze(code, name)
        .issues
        .into_iter()
        .find(|i| i.rule == rule)
}

#[test]
fn returns_100_score_for_clean_simple_class() {
    let code = r#"
namespace Game.Core
{
    public class SimpleService : ISimpleService
    {
        private readonly ILogger _logger;

        public SimpleService(ILogger logger)
        {
            _logger = logger;
        }

        public void Execute()
        {
            _logger.Info("Executing");
        }
    }
}"#;
    let report = analyze(code, "SimpleService.cs");
    assert!(report.score >= 90);
    assert!(
        report
            .issues
            .iter()
            .all(|i| i.severity != IssueSeverity::Error)
    );
}

#[test]
fn detects_god_class_with_too_many_methods() {
    let methods: String = (0..25)
        .map(|i| format!("    public void Method{i}() {{ }}\n"))
        .collect();
    let code = format!("public class GodClass {{\n{methods}}}");
    let found = issue(&code, "GodClass.cs", "god-class-methods").unwrap();
    assert_eq!(found.severity, IssueSeverity::Warning);
}

#[test]
fn detects_god_class_with_too_many_fields() {
    let fields: String = (0..20)
        .map(|i| format!("    private int _field{i};\n"))
        .collect();
    let code = format!("public class BloatedClass {{\n{fields}}}");
    assert!(issue(&code, "BloatedClass.cs", "god-class-fields").is_some());
}

#[test]
fn detects_too_many_constructor_dependencies() {
    let code = "
public class Overloaded {
    public Overloaded(IServiceA a, IServiceB b, IServiceC c, IServiceD d, IServiceE e, IServiceF f, IServiceG g) { }
}";
    let found = issue(code, "Overloaded.cs", "too-many-dependencies").unwrap();
    assert_eq!(found.severity, IssueSeverity::Warning);
}

#[test]
fn detects_empty_catch_block() {
    let code = "
public class A {
    public void Do() {
        try { } catch { }
    }
}";
    let found = issue(code, "A.cs", "empty-catch").unwrap();
    assert_eq!(found.severity, IssueSeverity::Warning);
}

#[test]
fn detects_ecs_component_with_reference_type_field() {
    let code = "
public struct BadComponent : IComponent {
    public string Name;
    public float Value;
}";
    let found = issue(code, "BadComponent.cs", "component-reference-type").unwrap();
    assert_eq!(found.severity, IssueSeverity::Error);
    assert_eq!(found.category.name(), "strada-specific");
}

#[test]
fn detects_system_without_entity_query() {
    let code = "
public class EmptySystem : SystemBase {
    public override void OnUpdate(float dt) {
    }
}";
    assert!(issue(code, "EmptySystem.cs", "system-no-query").is_some());
}

#[test]
fn does_not_flag_system_that_uses_entity_query() {
    let code = "
public class GoodSystem : SystemBase {
    private EntityQuery _query;
    public override void OnCreate() {
        _query = World.CreateQuery().With<Health>().Build();
    }
    public override void OnUpdate(float dt) { }
}";
    assert!(issue(code, "GoodSystem.cs", "system-no-query").is_none());
}

#[test]
fn detects_service_without_interface() {
    let code = "
public class PlayerService {
    public void DoStuff() { }
}";
    assert!(issue(code, "PlayerService.cs", "service-no-interface").is_some());
}

#[test]
fn does_not_flag_service_with_interface() {
    let code = "
public class PlayerService : IPlayerService {
    public void DoStuff() { }
}";
    assert!(issue(code, "PlayerService.cs", "service-no-interface").is_none());
}

#[test]
fn detects_private_field_without_underscore_prefix() {
    let code = "
public class A {
    private int count;
}";
    assert!(issue(code, "A.cs", "private-field-prefix").is_some());
}

#[test]
fn does_not_flag_private_field_with_underscore() {
    let code = "
public class A {
    private int _count;
}";
    assert!(issue(code, "A.cs", "private-field-prefix").is_none());
}

#[test]
fn detects_multiple_classes_in_one_file() {
    let code = "
public class First { }
public class Second { }
";
    assert!(issue(code, "Multi.cs", "multiple-classes-per-file").is_some());
}

#[test]
fn computes_metrics_accurately() {
    let code = "
public class MetricTest {
    private int _a;
    private string _b;
    public void M1() { }
    public void M2(int x, int y) { }
    public MetricTest(IService svc) { }
}";
    let metrics = analyze(code, "MetricTest.cs").metrics;
    assert_eq!(metrics.class_count, 1);
    assert_eq!(metrics.method_count, 2);
    assert_eq!(metrics.field_count, 2);
    assert_eq!(metrics.dependency_count, 1);
}

/// Over 1MB of one god class with many long methods and no numeric literals.
fn oversized() -> String {
    let body = "        Log(a + b + c + d + e + f + g);\n".repeat(70);
    let methods: String = (0..40)
        .map(|i| {
            format!("    public void Method{i}(string a, string b, string c, string d, string e, string f, string g)\n    {{\n{body}    }}\n")
        })
        .collect();
    let mut code = format!("public class GeneratedGodService\n{{\n{methods}}}\n");
    // ASCII: characters are the units.
    while code.chars().count() <= 1024 * 1024 {
        code.push_str("// generated filler line that carries no numeric literal\n");
    }
    code
}

#[test]
fn analyze_file_refuses_to_score_a_file_the_parser_did_not_read() {
    let code = oversized();
    let error = analyze_file(&JsString::from(code.as_str()), "Big.cs").unwrap_err();
    let QualityError::NotAnalyzed { file_path, .. } = &error else {
        panic!("{error}");
    };
    assert_eq!(file_path, "Big.cs");
    let message = error.to_string();
    assert!(message.contains("1MB") || message.contains("1048576"));
    assert!(message.contains("not analyzed"));
}

fn project(files: &[(&str, &str)]) -> ProjectQualityReport {
    static LOGGER: Once = Once::new();
    LOGGER.call_once(|| {
        let file = std::env::temp_dir().join(format!("sb-cq-{}.log", std::process::id()));
        sb_log::create_logger("error", &file.to_string_lossy()).unwrap();
    });
    let dir = TempDir::new().unwrap();
    for (name, content) in files {
        fs::write(format!("{}/{name}", dir.path()), content).unwrap();
    }
    let path = dir.path();
    let report = sb_rt::run(async move { analyze_project(&path).await.map(Rc::new).ok() });
    Rc::into_inner(report.unwrap().unwrap()).unwrap()
}

#[test]
fn analyze_project_names_the_skipped_files_and_does_not_invent_a_100_score() {
    let report = project(&[("Big.cs", &oversized())]);
    assert_eq!(report.summary.total_files, 0);
    assert_eq!(report.summary.skipped_files.len(), 1);
    let skipped = &report.summary.skipped_files[0];
    assert_eq!(skipped.file_path, "Big.cs");
    assert!(skipped.reason.contains("1MB") || skipped.reason.contains("1048576"));
    assert_eq!(report.overall_score, None);

    let text = format_quality_report(&report).to_string_lossy();
    assert!(!text.contains("100/100"));
    assert!(text.contains("not measured"));
    assert!(text.contains("Files Skipped (not analyzed): 1"));
    assert!(text.contains("Big.cs"));
}

#[test]
fn analyze_project_still_scores_the_survivors() {
    let report = project(&[
        ("Big.cs", &oversized()),
        ("Small.cs", "public class Small { public void Run() { } }"),
    ]);
    assert_eq!(report.summary.total_files, 1);
    let skipped: Vec<&str> = report
        .summary
        .skipped_files
        .iter()
        .map(|s| s.file_path.as_str())
        .collect();
    assert_eq!(skipped, ["Big.cs"]);
    assert!(report.overall_score.is_some());
    let text = format_quality_report(&report).to_string_lossy();
    assert!(text.contains("Files Analyzed: 1"));
    assert!(text.contains("Files Skipped (not analyzed): 1"));
}

#[test]
fn formats_a_summary_correctly() {
    let report = ProjectQualityReport {
        overall_score: Some(85.0),
        file_reports: Vec::new(),
        summary: QualitySummary {
            total_files: 10,
            total_issues: 5,
            error_count: 1,
            warning_count: 2,
            info_count: 2,
            category_breakdown: vec![
                (IssueCategory::AntiPattern, 3),
                (IssueCategory::StradaSpecific, 2),
            ],
            worst_files: vec![WorstFile {
                file_path: "Bad.cs".to_owned(),
                score: 50,
            }],
            skipped_files: Vec::new(),
        },
        top_issues: vec![QualityIssue {
            severity: IssueSeverity::Error,
            category: IssueCategory::StradaSpecific,
            rule: "component-reference-type",
            message: JsString::from("Component has ref field"),
            file_path: "Bad.cs".to_owned(),
            line: 5,
            suggestion: Some(JsString::from("Use value types")),
        }],
    };
    let output = format_quality_report(&report).to_string_lossy();
    for part in [
        "85/100",
        "10",
        "1 errors",
        "Bad.cs",
        "Component has ref field",
        "Use value types",
    ] {
        assert!(output.contains(part), "{part}");
    }
}
