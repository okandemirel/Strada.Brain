//! Port of `intelligence/framework/framework-drift.test.ts`.

#![allow(clippy::unwrap_used)]

mod fw_support;

use fw_support::*;
use sb_codeintel::intelligence::framework::framework_drift::{
    format_framework_drift_report, validate_framework_drift,
};
use sb_codeintel::intelligence::framework::framework_types::*;
use sb_js::json::Value;

fn make() -> FrameworkApiSnapshot {
    empty_snapshot()
}

fn ns_class(name: &str) -> ClassInfo {
    class(name, "NS", &[], false)
}

fn with_classes(names: &[&str]) -> FrameworkApiSnapshot {
    FrameworkApiSnapshot {
        classes: names.iter().map(|n| ns_class(n)).collect(),
        ..make()
    }
}

fn categories(issues: &[DriftIssue]) -> Vec<&str> {
    issues.iter().map(|i| i.category).collect()
}

fn of_category<'a>(issues: &'a [DriftIssue], category: &str) -> Vec<&'a DriftIssue> {
    issues.iter().filter(|i| i.category == category).collect()
}

// ─── First sync ─────────────────────────────────────────────────────────────

#[test]
fn returns_report_with_total_issues_0_and_drift_score_0() {
    let current = FrameworkApiSnapshot {
        classes: vec![class("PlayerController", "Strada", &[], false)],
        namespaces: list(&["Strada"]),
        ..make()
    };
    let report = validate_framework_drift("core", &current, None);
    assert_eq!(report.total_issues, 0);
    assert_eq!(report.drift_score, 0.0);
    assert_eq!(report.errors.len(), 0);
    assert_eq!(report.warnings.len(), 0);
    assert_eq!(report.infos.len(), 0);
}

#[test]
fn changelog_lists_all_current_classes_namespaces_and_interfaces_as_added() {
    let current = FrameworkApiSnapshot {
        classes: vec![ns_class("Foo")],
        namespaces: list(&["NS"]),
        interfaces: vec![interface("IFoo", "NS", &[])],
        ..make()
    };
    let changelog = validate_framework_drift("core", &current, None).changelog;
    assert!(changelog.added_classes.contains(&js("Foo")));
    assert!(changelog.added_namespaces.contains(&js("NS")));
    assert!(changelog.added_interfaces.contains(&js("IFoo")));
    assert_eq!(changelog.removed_classes.len(), 0);
    assert_eq!(changelog.removed_namespaces.len(), 0);
    assert_eq!(changelog.removed_interfaces.len(), 0);
}

#[test]
fn previous_version_is_null_current_version_matches_current_version() {
    let current = FrameworkApiSnapshot {
        version: Value::from("2.5.0"),
        ..make()
    };
    let report = validate_framework_drift("core", &current, None);
    assert_eq!(report.previous_version, Value::Null);
    assert_eq!(report.current_version, Value::from("2.5.0"));
}

// ─── No changes ─────────────────────────────────────────────────────────────

#[test]
fn same_snapshot_twice_produces_total_issues_0_and_drift_score_0() {
    let snap = FrameworkApiSnapshot {
        classes: vec![ns_class("Bar")],
        namespaces: list(&["NS"]),
        interfaces: vec![interface("IBar", "NS", &[])],
        ..make()
    };
    let report = validate_framework_drift("core", &snap, Some(&snap));
    assert_eq!(report.total_issues, 0);
    assert_eq!(report.drift_score, 0.0);
    assert_eq!(report.errors.len(), 0);
    assert_eq!(report.warnings.len(), 0);
    assert_eq!(report.infos.len(), 0);
}

// ─── Class drift ────────────────────────────────────────────────────────────

#[test]
fn removed_class_one_error_with_category_class_and_drift_score_10() {
    let prev = with_classes(&["OldClass"]);
    let curr = with_classes(&[]);
    let report = validate_framework_drift("core", &curr, Some(&prev));
    assert_eq!(categories(&report.errors), ["class"]);
    assert_eq!(report.drift_score, 10.0);
}

#[test]
fn added_class_one_info_with_category_class() {
    let prev = with_classes(&[]);
    let curr = with_classes(&["NewClass"]);
    let report = validate_framework_drift("core", &curr, Some(&prev));
    assert_eq!(categories(&report.infos), ["class"]);
    assert_eq!(report.errors.len(), 0);
}

#[test]
fn class_removed_added_simultaneously_one_error_and_one_info() {
    let prev = with_classes(&["OldClass"]);
    let curr = with_classes(&["NewClass"]);
    let report = validate_framework_drift("core", &curr, Some(&prev));
    assert_eq!(categories(&report.errors), ["class"]);
    assert_eq!(categories(&report.infos), ["class"]);
}

// ─── Interface drift ────────────────────────────────────────────────────────

#[test]
fn removed_interface_error_with_category_interface() {
    let prev = FrameworkApiSnapshot {
        interfaces: vec![interface("IService", "NS", &["DoWork"])],
        ..make()
    };
    let report = validate_framework_drift("core", &make(), Some(&prev));
    assert_eq!(categories(&report.errors), ["interface"]);
}

#[test]
fn added_interface_info_with_category_interface() {
    let curr = FrameworkApiSnapshot {
        interfaces: vec![interface("INew", "NS", &[])],
        ..make()
    };
    let report = validate_framework_drift("core", &curr, Some(&make()));
    assert_eq!(categories(&report.infos), ["interface"]);
    assert_eq!(report.errors.len(), 0);
}

// ─── Namespace drift ────────────────────────────────────────────────────────

#[test]
fn removed_namespace_warning_with_category_namespace() {
    let prev = FrameworkApiSnapshot {
        namespaces: list(&["Strada.Core"]),
        ..make()
    };
    let report = validate_framework_drift("core", &make(), Some(&prev));
    assert_eq!(categories(&report.warnings), ["namespace"]);
    assert_eq!(report.errors.len(), 0);
}

#[test]
fn added_namespace_info_with_category_namespace() {
    let curr = FrameworkApiSnapshot {
        namespaces: list(&["Strada.New"]),
        ..make()
    };
    let report = validate_framework_drift("core", &curr, Some(&make()));
    assert_eq!(categories(&report.infos), ["namespace"]);
}

// ─── Attribute drift ────────────────────────────────────────────────────────

fn with_attributes(entries: &[(&str, &[&str])], language: &str) -> FrameworkApiSnapshot {
    FrameworkApiSnapshot {
        attributes: name_map(entries),
        source_language: language.to_owned(),
        ..make()
    }
}

#[test]
fn attribute_removed_with_source_language_csharp_warning_with_category_attribute() {
    let prev = with_attributes(&[("Component", &["Strada.Core"])], "csharp");
    let curr = with_attributes(&[], "csharp");
    let report = validate_framework_drift("core", &curr, Some(&prev));
    assert_eq!(of_category(&report.warnings, "attribute").len(), 1);
}

#[test]
fn compares_attribute_names_not_the_map_keys_labels_on_one_side_classes_on_the_other() {
    let reference = with_attributes(
        &[
            ("stradaSystem", &["StradaSystem"]),
            ("executionOrder", &["ExecutionOrder"]),
            ("updatePhase", &["UpdatePhase"]),
        ],
        "csharp",
    );
    let core = FrameworkApiSnapshot {
        attributes: name_map(&[("MovementSystem", &["StradaSystem", "UpdatePhase"])]),
        classes: vec![
            class(
                "StradaSystemAttribute",
                "Strada.Core.Modules",
                &["Attribute"],
                false,
            ),
            class(
                "ExecutionOrderAttribute",
                "Strada.Core.Modules",
                &["Attribute"],
                false,
            ),
        ],
        ..make()
    };
    let report = validate_framework_drift("core", &core, Some(&reference));
    assert!(of_category(&report.warnings, "attribute").is_empty());

    let without = with_attributes(&[("MovementSystem", &["StradaSystem"])], "csharp");
    let report = validate_framework_drift("core", &without, Some(&reference));
    let mut missing: Vec<String> = of_category(&report.warnings, "attribute")
        .iter()
        .map(|w| w.brain_value.as_ref().unwrap().to_string_lossy())
        .collect();
    missing.sort();
    assert_eq!(missing, ["ExecutionOrder", "UpdatePhase"]);
}

#[test]
fn attribute_removed_with_source_language_typescript_not_reported() {
    let prev = with_attributes(&[("Decorator", &["some.module"])], "typescript");
    let curr = with_attributes(&[], "typescript");
    let report = validate_framework_drift("core", &curr, Some(&prev));
    assert_eq!(of_category(&report.warnings, "attribute").len(), 0);
}

// ─── MCP drift ──────────────────────────────────────────────────────────────

fn tool(name: &str, description: &str, keys: &[&str]) -> ToolInfo {
    ToolInfo {
        name: js(name),
        description: js(description),
        input_schema_keys: list(keys),
    }
}

fn package(id: &str) -> FrameworkApiSnapshot {
    FrameworkApiSnapshot {
        package_id: id.to_owned(),
        ..make()
    }
}

#[test]
fn tool_removed_from_mcp_package_error_with_category_mcp_tool() {
    let prev = FrameworkApiSnapshot {
        tools: vec![tool("read_file", "Reads a file", &["path"])],
        ..package("mcp")
    };
    let report = validate_framework_drift("mcp", &package("mcp"), Some(&prev));
    assert_eq!(categories(&report.errors), ["mcp_tool"]);
}

#[test]
fn tool_added_to_mcp_package_info_with_category_mcp_tool() {
    let curr = FrameworkApiSnapshot {
        tools: vec![tool("write_file", "Writes a file", &["path", "content"])],
        ..package("mcp")
    };
    let report = validate_framework_drift("mcp", &curr, Some(&package("mcp")));
    assert_eq!(categories(&report.infos), ["mcp_tool"]);
}

#[test]
fn tool_removed_from_non_mcp_package_not_reported() {
    let prev = FrameworkApiSnapshot {
        tools: vec![tool("some_tool", "A tool", &[])],
        ..package("core")
    };
    let report = validate_framework_drift("core", &package("core"), Some(&prev));
    assert_eq!(of_category(&report.errors, "mcp_tool").len(), 0);
}

#[test]
fn resource_removed_from_mcp_package_warning_with_category_mcp_resource() {
    let prev = FrameworkApiSnapshot {
        resources: vec![ResourceInfo {
            name: js("docs"),
            uri: js("file:///docs"),
            description: js("Documentation"),
        }],
        ..package("mcp")
    };
    let report = validate_framework_drift("mcp", &package("mcp"), Some(&prev));
    assert_eq!(categories(&report.warnings), ["mcp_resource"]);
}

// ─── Score ──────────────────────────────────────────────────────────────────

#[test]
fn three_removed_classes_drift_score_30() {
    let prev = with_classes(&["A", "B", "C"]);
    let report = validate_framework_drift("core", &with_classes(&[]), Some(&prev));
    assert_eq!(report.drift_score, 30.0);
}

#[test]
fn eleven_removed_classes_drift_score_100_capped_at_100() {
    let prev = FrameworkApiSnapshot {
        classes: (0..11).map(|i| ns_class(&format!("Class{i}"))).collect(),
        ..make()
    };
    let report = validate_framework_drift("core", &with_classes(&[]), Some(&prev));
    assert_eq!(report.drift_score, 100.0);
}

// ─── Changelog ──────────────────────────────────────────────────────────────

#[test]
fn prev_has_class_a_curr_has_class_b_removed_classes_a_added_classes_b() {
    let prev = with_classes(&["A"]);
    let report = validate_framework_drift("core", &with_classes(&["B"]), Some(&prev));
    assert_eq!(report.changelog.removed_classes, list(&["A"]));
    assert_eq!(report.changelog.added_classes, list(&["B"]));
}

#[test]
fn prev_has_interface_x_curr_drops_it_removed_interfaces_x() {
    let prev = FrameworkApiSnapshot {
        interfaces: vec![interface("X", "NS", &[])],
        ..make()
    };
    let report = validate_framework_drift("core", &make(), Some(&prev));
    assert_eq!(report.changelog.removed_interfaces, list(&["X"]));
    assert_eq!(report.changelog.added_interfaces.len(), 0);
}

// ─── formatFrameworkDriftReport ─────────────────────────────────────────────

fn make_report() -> FrameworkDriftReport {
    FrameworkDriftReport {
        package_id: "core".to_owned(),
        total_issues: 0,
        errors: Vec::new(),
        warnings: Vec::new(),
        infos: Vec::new(),
        drift_score: 0.0,
        validated_at: EPOCH_2026,
        previous_version: Value::from("1.0.0"),
        current_version: Value::from("1.1.0"),
        changelog: DriftChangeSummary::default(),
    }
}

fn formatted(report: &FrameworkDriftReport) -> String {
    format_framework_drift_report(report)
        .unwrap()
        .to_string_lossy()
}

fn scored(drift_score: f64) -> String {
    formatted(&FrameworkDriftReport {
        drift_score,
        ..make_report()
    })
}

#[test]
fn report_with_score_0_contains_good() {
    assert!(scored(0.0).contains("GOOD"));
}

#[test]
fn report_with_score_20_contains_moderate() {
    assert!(scored(20.0).contains("MODERATE"));
}

#[test]
fn report_with_score_50_contains_high() {
    assert!(scored(50.0).contains("HIGH"));
}

#[test]
fn first_line_contains_the_package_id() {
    let output = formatted(&FrameworkDriftReport {
        package_id: "my-pkg".to_owned(),
        ..make_report()
    });
    assert!(output.split('\n').next().unwrap().contains("my-pkg"));
}

#[test]
fn added_classes_are_listed_in_output() {
    let output = formatted(&FrameworkDriftReport {
        changelog: DriftChangeSummary {
            added_classes: list(&["FancyClass", "AnotherClass"]),
            ..DriftChangeSummary::default()
        },
        ..make_report()
    });
    assert!(output.contains("FancyClass"));
    assert!(output.contains("AnotherClass"));
}

#[test]
fn errors_section_is_rendered_when_errors_are_present() {
    let output = formatted(&FrameworkDriftReport {
        total_issues: 1,
        errors: vec![DriftIssue {
            severity: "error",
            category: "class",
            message: js("Class \"Gone\" was removed (breaking change)"),
            brain_value: Some(js("Gone")),
            source_value: None,
        }],
        drift_score: 10.0,
        ..make_report()
    });
    assert!(output.contains("ERRORS:"));
    assert!(output.contains("[class]"));
    assert!(output.contains("Gone"));
}
