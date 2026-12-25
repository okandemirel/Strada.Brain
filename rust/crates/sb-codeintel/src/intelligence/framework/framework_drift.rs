//! `intelligence/framework/framework-drift.ts`, and the legacy Core report shape
//! (`coreSnapshotToFramework` of `strada-drift-validator.ts`).

use std::collections::HashSet;

use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, JsError, JsString, template_string};
use sb_rt::date_now;

use super::framework_types::{
    DriftChangeSummary, DriftIssue, FrameworkApiSnapshot, FrameworkDriftReport,
};

/// Without `previous` this is the first sync: no drift to report.
pub fn validate_framework_drift(
    package_id: &str,
    current: &FrameworkApiSnapshot,
    previous: Option<&FrameworkApiSnapshot>,
) -> FrameworkDriftReport {
    let Some(previous) = previous else {
        return FrameworkDriftReport {
            package_id: package_id.to_owned(),
            total_issues: 0,
            errors: Vec::new(),
            warnings: Vec::new(),
            infos: Vec::new(),
            drift_score: 0.0,
            validated_at: date_now(),
            previous_version: Value::Null,
            current_version: current.version.clone(),
            changelog: build_changelog(None, current),
        };
    };

    let mut issues = Vec::new();
    validate_namespace_drift(previous, current, &mut issues);
    validate_class_drift(previous, current, &mut issues);
    validate_interface_drift(previous, current, &mut issues);
    if current.source_language == "csharp" {
        validate_attribute_drift(previous, current, &mut issues);
    }
    if package_id == "mcp" {
        validate_tool_drift(previous, current, &mut issues);
        validate_resource_drift(previous, current, &mut issues);
    }

    let total_issues = issues.len();
    let of = |severity: &str| -> Vec<DriftIssue> {
        issues
            .iter()
            .filter(|i| i.severity == severity)
            .cloned()
            .collect()
    };
    let (errors, warnings, infos) = (of("error"), of("warning"), of("info"));
    FrameworkDriftReport {
        package_id: package_id.to_owned(),
        total_issues,
        drift_score: score_drift(errors.len(), warnings.len(), infos.len()),
        errors,
        warnings,
        infos,
        validated_at: date_now(),
        previous_version: previous.version.clone(),
        current_version: current.version.clone(),
        changelog: build_changelog(Some(previous), current),
    }
}

/// An error weighs 10, a warning 3 and an info 1, capped at 100.
pub fn score_drift(errors: usize, warnings: usize, infos: usize) -> f64 {
    f64::min(100.0, (errors * 10 + warnings * 3 + infos) as f64)
}

/// `${value ?? fallback}`.
pub(crate) fn or_text(value: &Value, fallback: &str) -> Result<JsString, JsError> {
    Ok(match value {
        Value::Null | Value::Undefined => fallback.into(),
        Value::String(s) => s.clone(),
        other => template_string(other, &mut DepthGuard::new(1000))?
            .as_str()
            .into(),
    })
}

pub(crate) fn join(parts: &[JsString], separator: &str) -> JsString {
    let mut out = JsString::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push_str(separator);
        }
        out.push(part);
    }
    out
}

/// The text of the parts one after another.
pub(crate) fn concat(parts: &[&JsString]) -> JsString {
    let mut out = JsString::new();
    for part in parts {
        out.push(part);
    }
    out
}

fn text(s: &str) -> JsString {
    s.into()
}

/// The report's lines, joined.
///
/// # Errors
///
/// The `TypeError` of a version that cannot become a text.
pub fn format_framework_drift_report(report: &FrameworkDriftReport) -> Result<JsString, JsError> {
    let label = if report.drift_score <= 10.0 {
        "GOOD"
    } else if report.drift_score <= 30.0 {
        "MODERATE"
    } else {
        "HIGH"
    };

    let previous = or_text(&report.previous_version, "none")?;
    let current = or_text(&report.current_version, "unknown")?;
    let mut lines: Vec<JsString> = vec![
        format!("Framework Drift Report: {}", report.package_id)
            .as_str()
            .into(),
        text(&"\u{2501}".repeat(40)),
        JsString::new(),
        concat(&[&text("Version: "), &previous, &text(" \u{2192} "), &current]),
        text(&format!(
            "Drift Score: {}/100 ({label})",
            sb_js::number::number_to_string(report.drift_score)
        )),
        text(&format!(
            "Total Issues: {} ({}E / {}W / {}I)",
            report.total_issues,
            report.errors.len(),
            report.warnings.len(),
            report.infos.len()
        )),
    ];

    if !report.changelog.added_classes.is_empty() {
        lines.push(JsString::new());
        lines.push(concat(&[
            &text("Added classes: "),
            &join(&report.changelog.added_classes, ", "),
        ]));
    }
    if !report.changelog.removed_classes.is_empty() {
        lines.push(concat(&[
            &text("Removed classes: "),
            &join(&report.changelog.removed_classes, ", "),
        ]));
    }
    for (heading, issues) in [("ERRORS:", &report.errors), ("WARNINGS:", &report.warnings)] {
        if !issues.is_empty() {
            lines.push(JsString::new());
            lines.push(text(heading));
            for issue in issues {
                lines.push(concat(&[
                    &text(&format!("  [{}] ", issue.category)),
                    &issue.message,
                ]));
            }
        }
    }
    Ok(join(&lines, "\n"))
}

/// The names of a `Set`, in the order they entered it.
pub(crate) fn unique<'a>(
    names: impl IntoIterator<Item = &'a JsString>,
) -> (Vec<&'a JsString>, HashSet<&'a JsString>) {
    let mut seen = HashSet::new();
    let order = names.into_iter().filter(|n| seen.insert(*n)).collect();
    (order, seen)
}

fn issue(
    severity: &'static str,
    category: &'static str,
    parts: &[&str],
    name: &JsString,
    from_brain: bool,
) -> DriftIssue {
    let [before, after] = [parts[0], parts[1]];
    DriftIssue {
        severity,
        category,
        message: concat(&[&text(before), name, &text(after)]),
        brain_value: from_brain.then(|| name.clone()),
        source_value: (!from_brain).then(|| name.clone()),
    }
}

/// The issue of each name of `from` that `in_` does not hold.
fn missing<'a>(
    from: impl IntoIterator<Item = &'a JsString>,
    in_: impl IntoIterator<Item = &'a JsString>,
    issues: &mut Vec<DriftIssue>,
    make: impl Fn(&JsString) -> DriftIssue,
) {
    let (order, _) = unique(from);
    let (_, other) = unique(in_);
    issues.extend(order.into_iter().filter(|n| !other.contains(n)).map(make));
}

fn validate_namespace_drift(
    prev: &FrameworkApiSnapshot,
    curr: &FrameworkApiSnapshot,
    issues: &mut Vec<DriftIssue>,
) {
    missing(&prev.namespaces, &curr.namespaces, issues, |ns| {
        issue(
            "warning",
            "namespace",
            &["Namespace \"", "\" was removed"],
            ns,
            false,
        )
    });
    missing(&curr.namespaces, &prev.namespaces, issues, |ns| {
        issue(
            "info",
            "namespace",
            &["Namespace \"", "\" was added"],
            ns,
            false,
        )
    });
}

fn validate_class_drift(
    prev: &FrameworkApiSnapshot,
    curr: &FrameworkApiSnapshot,
    issues: &mut Vec<DriftIssue>,
) {
    let before = || prev.classes.iter().map(|c| &c.name);
    let after = || curr.classes.iter().map(|c| &c.name);
    missing(before(), after(), issues, |n| {
        issue(
            "error",
            "class",
            &["Class \"", "\" was removed (breaking change)"],
            n,
            true,
        )
    });
    missing(after(), before(), issues, |n| {
        issue("info", "class", &["Class \"", "\" was added"], n, false)
    });
}

fn validate_interface_drift(
    prev: &FrameworkApiSnapshot,
    curr: &FrameworkApiSnapshot,
    issues: &mut Vec<DriftIssue>,
) {
    let before = || prev.interfaces.iter().map(|c| &c.name);
    let after = || curr.interfaces.iter().map(|c| &c.name);
    missing(before(), after(), issues, |n| {
        issue(
            "error",
            "interface",
            &["Interface \"", "\" was removed (breaking change)"],
            n,
            true,
        )
    });
    missing(after(), before(), issues, |n| {
        issue(
            "info",
            "interface",
            &["Interface \"", "\" was added"],
            n,
            false,
        )
    });
}

/// `name.replace(/<.*$/su, "").replace(/Attribute$/u, "")`.
fn attribute_name(name: &JsString) -> JsString {
    let units = name.units();
    let cut = units
        .iter()
        .position(|&u| u == u16::from(b'<'))
        .unwrap_or(units.len());
    let mut kept = &units[..cut];
    let suffix: Vec<u16> = "Attribute".encode_utf16().collect();
    if let Some(stripped) = kept.strip_suffix(suffix.as_slice()) {
        kept = stripped;
    }
    JsString::from_units(kept.to_vec())
}

/// `/Attribute(?:<.*)?$/su`.
fn declares_attribute(name: &JsString) -> bool {
    let units = name.units();
    let word: Vec<u16> = "Attribute".encode_utf16().collect();
    let generic: Vec<u16> = "Attribute<".encode_utf16().collect();
    units.ends_with(&word) || units.windows(generic.len()).any(|w| w == generic)
}

fn validate_attribute_drift(
    prev: &FrameworkApiSnapshot,
    curr: &FrameworkApiSnapshot,
    issues: &mut Vec<DriftIssue>,
) {
    let applied = |s: &FrameworkApiSnapshot| -> Vec<JsString> {
        s.attributes
            .iter()
            .flat_map(|(_, names)| names)
            .map(attribute_name)
            .collect()
    };
    let mut present: HashSet<JsString> = applied(curr).into_iter().collect();
    for class in &curr.classes {
        if declares_attribute(&class.name) {
            present.insert(attribute_name(&class.name));
        }
    }
    let before = applied(prev);
    for name in unique(&before).0 {
        if !present.contains(name) {
            issues.push(issue(
                "warning",
                "attribute",
                &["Attribute [", "] is no longer declared or applied"],
                name,
                true,
            ));
        }
    }
}

fn validate_tool_drift(
    prev: &FrameworkApiSnapshot,
    curr: &FrameworkApiSnapshot,
    issues: &mut Vec<DriftIssue>,
) {
    let before = || prev.tools.iter().map(|t| &t.name);
    let after = || curr.tools.iter().map(|t| &t.name);
    missing(before(), after(), issues, |n| {
        issue(
            "error",
            "mcp_tool",
            &["MCP tool \"", "\" was removed"],
            n,
            true,
        )
    });
    missing(after(), before(), issues, |n| {
        issue(
            "info",
            "mcp_tool",
            &["MCP tool \"", "\" was added"],
            n,
            false,
        )
    });
}

fn validate_resource_drift(
    prev: &FrameworkApiSnapshot,
    curr: &FrameworkApiSnapshot,
    issues: &mut Vec<DriftIssue>,
) {
    missing(
        prev.resources.iter().map(|r| &r.name),
        curr.resources.iter().map(|r| &r.name),
        issues,
        |n| {
            issue(
                "warning",
                "mcp_resource",
                &["MCP resource \"", "\" was removed"],
                n,
                true,
            )
        },
    );
}

fn build_changelog(
    prev: Option<&FrameworkApiSnapshot>,
    curr: &FrameworkApiSnapshot,
) -> DriftChangeSummary {
    let classes = |s: &FrameworkApiSnapshot| s.classes.iter().map(|c| c.name.clone()).collect();
    let interfaces =
        |s: &FrameworkApiSnapshot| s.interfaces.iter().map(|c| c.name.clone()).collect();
    let Some(prev) = prev else {
        return DriftChangeSummary {
            added_namespaces: curr.namespaces.clone(),
            added_classes: classes(curr),
            added_interfaces: interfaces(curr),
            ..DriftChangeSummary::default()
        };
    };
    let difference = |from: Vec<JsString>, other: Vec<JsString>| -> Vec<JsString> {
        let (order, _) = unique(&from);
        let (_, held) = unique(&other);
        order
            .into_iter()
            .filter(|n| !held.contains(n))
            .cloned()
            .collect()
    };
    DriftChangeSummary {
        added_namespaces: difference(curr.namespaces.clone(), prev.namespaces.clone()),
        removed_namespaces: difference(prev.namespaces.clone(), curr.namespaces.clone()),
        added_classes: difference(classes(curr), classes(prev)),
        removed_classes: difference(classes(prev), classes(curr)),
        added_interfaces: difference(interfaces(curr), interfaces(prev)),
        removed_interfaces: difference(interfaces(prev), interfaces(curr)),
    }
}

// ─── JSON ───────────────────────────────────────────────────────────────────

fn list(items: &[JsString]) -> Value {
    Value::Array(items.iter().map(|s| Value::from(s.clone())).collect())
}

/// The issues, with the property that holds what the source says named `source_key`.
fn issues_json(issues: &[DriftIssue], source_key: &str) -> Value {
    Value::Array(
        issues
            .iter()
            .map(|i| {
                let mut o = Object::new();
                o.insert("severity", i.severity);
                o.insert("category", i.category);
                o.insert("message", i.message.clone());
                if let Some(v) = &i.brain_value {
                    o.insert("brainValue", v.clone());
                }
                if let Some(v) = &i.source_value {
                    o.insert(source_key, v.clone());
                }
                Value::Object(o)
            })
            .collect(),
    )
}

pub(crate) fn iso(t: f64) -> Value {
    sb_js::date::to_iso_string(t).map_or(Value::Null, |s| Value::from(s.as_str()))
}

/// The report as `JSON.stringify` sees it.
pub fn drift_report_json(report: &FrameworkDriftReport) -> Value {
    let c = &report.changelog;
    let mut changelog = Object::new();
    changelog.insert("addedNamespaces", list(&c.added_namespaces));
    changelog.insert("removedNamespaces", list(&c.removed_namespaces));
    changelog.insert("addedClasses", list(&c.added_classes));
    changelog.insert("removedClasses", list(&c.removed_classes));
    changelog.insert("addedInterfaces", list(&c.added_interfaces));
    changelog.insert("removedInterfaces", list(&c.removed_interfaces));
    let mut o = Object::new();
    o.insert("packageId", report.package_id.as_str());
    o.insert("totalIssues", report.total_issues as f64);
    o.insert("errors", issues_json(&report.errors, "sourceValue"));
    o.insert("warnings", issues_json(&report.warnings, "sourceValue"));
    o.insert("infos", issues_json(&report.infos, "sourceValue"));
    o.insert("driftScore", report.drift_score);
    o.insert("validatedAt", iso(report.validated_at));
    o.insert("previousVersion", report.previous_version.clone());
    o.insert("currentVersion", report.current_version.clone());
    o.insert("changelog", Value::Object(changelog));
    Value::Object(o)
}

// ─── The legacy Core report ─────────────────────────────────────────────────

/// `DriftReport` of the legacy Core check: no package, no versions, no changelog, and what the
/// source says is `coreValue`.
#[derive(Clone, Debug, PartialEq)]
pub struct DriftReport {
    pub total_issues: usize,
    pub errors: Vec<DriftIssue>,
    pub warnings: Vec<DriftIssue>,
    pub infos: Vec<DriftIssue>,
    pub drift_score: f64,
    pub validated_at: f64,
}

/// An extraction as the legacy Core check knew it: no version and no git hash.
pub(crate) fn core_snapshot_to_framework(snapshot: &FrameworkApiSnapshot) -> FrameworkApiSnapshot {
    FrameworkApiSnapshot {
        package_id: "core".to_owned(),
        package_name: "Strada.Core".into(),
        version: Value::Null,
        git_hash: Value::Null,
        exported_functions: Vec::new(),
        tools: Vec::new(),
        resources: Vec::new(),
        prompts: Vec::new(),
        source_origin: "local".to_owned(),
        source_language: "csharp".to_owned(),
        ..snapshot.clone()
    }
}

/// The report as `JSON.stringify` sees it; the source value of an issue is `coreValue`.
pub fn legacy_report_json(report: &DriftReport) -> Value {
    let mut o = Object::new();
    o.insert("totalIssues", report.total_issues as f64);
    o.insert("errors", issues_json(&report.errors, "coreValue"));
    o.insert("warnings", issues_json(&report.warnings, "coreValue"));
    o.insert("infos", issues_json(&report.infos, "coreValue"));
    o.insert("driftScore", report.drift_score);
    o.insert("validatedAt", iso(report.validated_at));
    Value::Object(o)
}
