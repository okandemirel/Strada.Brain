//! `intelligence/strada-drift-validator.ts`: Brain's `STRADA_API` against a Core snapshot. The
//! report shape and the snapshot conversion are in [`super::framework::framework_drift`].

use sb_js::json::Value;
use sb_js::jsre::RegExp;
use sb_js::{JsError, JsString};
use sb_rt::date_now;
use sb_values::agents::context::strada_api_reference::strada_api;

use super::framework::framework_drift::{
    DriftReport, core_snapshot_to_framework, format_framework_drift_report, score_drift,
    validate_framework_drift,
};
use super::framework::framework_types::{
    ClassInfo, DriftChangeSummary, FrameworkApiSnapshot, FrameworkDriftReport, InterfaceInfo,
    NameMap,
};
use super::framework::text::remove_first;

/// `STRADA_API.<path>`.
pub(crate) fn api(path: &[&str]) -> Result<Value, JsError> {
    let mut value = strada_api()?;
    for key in path {
        value = value.get(key).cloned().unwrap_or(Value::Undefined);
    }
    Ok(value)
}

/// The texts of an array or of an object's values.
pub(crate) fn texts(value: &Value) -> Vec<JsString> {
    let text = |v: &Value| v.as_str().cloned();
    match value {
        Value::Array(items) => items.iter().filter_map(text).collect(),
        Value::Object(object) => object.iter().filter_map(|(_, v)| text(v)).collect(),
        _ => Vec::new(),
    }
}

/// `/^\[(\w+)/.exec(value)`, the group.
fn attribute_of(value: &JsString) -> Result<Option<JsString>, JsError> {
    let units = value.units();
    let found = RegExp::from_str(r"^\[(\w+)", "")?.try_exec(units)?;
    Ok(found.and_then(|m| m.group(units, 1).map(|g| JsString::from_units(g.to_vec()))))
}

/// What Brain's static reference says Core has, as a snapshot. It is a subset of Core.
fn strada_api_to_framework_snapshot() -> Result<FrameworkApiSnapshot, JsError> {
    let namespaces = texts(&api(&["namespaces"])?);
    let systems = texts(&api(&["baseClasses", "systems"])?);
    let burst = texts(&api(&["baseClasses", "burstSystemVariants"])?);
    let mut classes: Vec<ClassInfo> = Vec::new();
    let class = |name: &JsString, is_abstract: bool| ClassInfo {
        name: name.clone(),
        is_abstract,
        ..ClassInfo::default()
    };
    for name in systems.iter().chain(&burst) {
        classes.push(class(name, true));
    }
    for name in texts(&api(&["baseClasses", "patterns"])?) {
        classes.push(class(&name, false));
        // Also the variant without type arguments, so that both forms match.
        let stripped = remove_first("<.*>", &name)?;
        if stripped != name && !classes.iter().any(|c| c.name == stripped) {
            classes.push(class(&stripped, false));
        }
    }

    // Attribute classes, so that they take part in the class diff.
    let system_attributes = api(&["systemAttributes"])?;
    let mut attributes: NameMap = Vec::new();
    if let Value::Object(object) = &system_attributes {
        for (key, value) in object.iter() {
            let value = value.as_str().cloned().unwrap_or_default();
            let found = attribute_of(&value)?;
            if let Some(found) = &found {
                let mut name = found.clone();
                name.push_str("Attribute");
                if !classes.iter().any(|c| c.name == name) {
                    classes.push(class(&name, false));
                }
            }
            attributes.push((key.clone(), vec![found.unwrap_or(value)]));
        }
    }

    Ok(FrameworkApiSnapshot {
        package_id: "core".to_owned(),
        package_name: "Strada.Core".into(),
        version: Value::Null,
        git_hash: Value::Null,
        namespaces,
        base_classes: vec![
            ("SystemBase".into(), systems),
            ("BurstSystem".into(), burst),
        ],
        attributes,
        // The key interfaces the old validator checked for.
        interfaces: ["IComponent", "IPoolable", "ITickable", "ILoopRunner"]
            .iter()
            .map(|name| InterfaceInfo {
                name: (*name).into(),
                ..InterfaceInfo::default()
            })
            .collect(),
        enums: Vec::new(),
        classes,
        structs: Vec::new(),
        exported_functions: Vec::new(),
        tools: Vec::new(),
        resources: Vec::new(),
        prompts: Vec::new(),
        extracted_at: date_now(),
        source_path: String::new(),
        source_origin: "local".to_owned(),
        source_language: "csharp".to_owned(),
        file_count: 0.0,
    })
}

/// A Core snapshot against what Brain's reference says Core has. Only what Brain names and Core
/// lacks is scored.
///
/// # Errors
///
/// What reading the reference throws.
pub fn validate_against_brain_reference(
    current: &FrameworkApiSnapshot,
) -> Result<FrameworkDriftReport, JsError> {
    let reference = strada_api_to_framework_snapshot()?;
    let report = validate_framework_drift("core", current, Some(&reference));
    Ok(FrameworkDriftReport {
        total_issues: report.errors.len() + report.warnings.len(),
        infos: Vec::new(),
        drift_score: score_drift(report.errors.len(), report.warnings.len(), 0),
        changelog: DriftChangeSummary {
            added_namespaces: Vec::new(),
            added_classes: Vec::new(),
            added_interfaces: Vec::new(),
            ..report.changelog
        },
        ..report
    })
}

/// The legacy check of a Core extraction.
///
/// # Errors
///
/// What reading the reference throws.
pub fn validate_drift(snapshot: &FrameworkApiSnapshot) -> Result<DriftReport, JsError> {
    let report = validate_against_brain_reference(&core_snapshot_to_framework(snapshot))?;
    Ok(DriftReport {
        total_issues: report.total_issues,
        errors: report.errors,
        warnings: report.warnings,
        infos: report.infos,
        drift_score: report.drift_score,
        validated_at: report.validated_at,
    })
}

/// The legacy report as text: no versions and no changelog.
///
/// # Errors
///
/// None for a report [`validate_drift`] made.
pub fn format_drift_report(report: &DriftReport) -> Result<JsString, JsError> {
    format_framework_drift_report(&FrameworkDriftReport {
        package_id: "core".to_owned(),
        total_issues: report.total_issues,
        errors: report.errors.clone(),
        warnings: report.warnings.clone(),
        infos: report.infos.clone(),
        drift_score: report.drift_score,
        validated_at: report.validated_at,
        previous_version: Value::Null,
        current_version: Value::Null,
        changelog: DriftChangeSummary::default(),
    })
}
