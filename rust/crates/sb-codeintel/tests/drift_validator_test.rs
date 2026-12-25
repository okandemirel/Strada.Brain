//! Port of `intelligence/strada-drift-validator.test.ts`.

#![allow(clippy::unwrap_used)]

mod fw_support;

use fw_support::*;
use sb_codeintel::intelligence::framework::framework_types::*;
use sb_codeintel::intelligence::strada_drift_validator::validate_drift;
use sb_js::json::Value;
use sb_values::agents::context::strada_api_reference::strada_api;

fn section(path: &[&str]) -> Value {
    let mut value = strada_api().unwrap();
    for key in path {
        value = value.get(key).unwrap().clone();
    }
    value
}

/// `Object.entries` of an object, or the items of an array under their indexes.
fn entries(value: &Value) -> Vec<(String, String)> {
    let text = |v: &Value| v.as_str().unwrap().to_string_lossy();
    match value {
        Value::Array(items) => items.iter().map(|v| (String::new(), text(v))).collect(),
        Value::Object(object) => object
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), text(v)))
            .collect(),
        other => panic!("neither: {other:?}"),
    }
}

fn values(path: &[&str]) -> Vec<String> {
    entries(&section(path)).into_iter().map(|e| e.1).collect()
}

fn namespace(name: &str) -> String {
    section(&["namespaces", name])
        .as_str()
        .unwrap()
        .to_string_lossy()
}

fn all_namespaces() -> Vec<sb_js::JsString> {
    let mut seen: Vec<String> = Vec::new();
    for name in values(&["namespaces"]) {
        if !seen.contains(&name) {
            seen.push(name);
        }
    }
    seen.iter().map(|n| js(n)).collect()
}

/// `/^\[(\w+)/`, the group.
fn attribute_word(value: &str) -> Option<String> {
    let word: String = value
        .strip_prefix('[')?
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    (!word.is_empty()).then_some(word)
}

fn snapshot(
    attributes: NameMap,
    interfaces: Vec<InterfaceInfo>,
    classes: Vec<ClassInfo>,
) -> FrameworkApiSnapshot {
    FrameworkApiSnapshot {
        version: Value::Null,
        namespaces: all_namespaces(),
        attributes,
        interfaces,
        classes,
        source_path: "/tmp/Strada.Core".to_owned(),
        file_count: 1.0,
        ..empty_snapshot()
    }
}

#[test]
fn accepts_the_tracked_strada_core_surfaces_without_reporting_drift() {
    let patterns = values(&["baseClasses", "patterns"]);
    let attribute_classes = [
        "StradaSystemAttribute",
        "ExecutionOrderAttribute",
        "UpdatePhaseAttribute",
        "RunBeforeAttribute",
        "RunAfterAttribute",
        "RequiresSystemAttribute",
        "SystemCategoryAttribute",
        "SystemDescriptionAttribute",
    ];
    let attributes = entries(&section(&["systemAttributes"]))
        .into_iter()
        .map(|(key, value)| {
            let name = attribute_word(&value).unwrap_or(value);
            (js(&key), vec![js(&name)])
        })
        .collect();

    let mut classes = vec![
        class("SystemBase", &namespace("systems"), &[], true),
        class(
            "JobSystemBase",
            &namespace("systems"),
            &["SystemBase"],
            true,
        ),
    ];
    for name in values(&["baseClasses", "burstSystemVariants"]) {
        classes.push(class(
            &name,
            &namespace("systems"),
            &["JobSystemBase"],
            true,
        ));
    }
    for name in &patterns {
        classes.push(class(name, &namespace("patterns"), &[], false));
    }
    for name in attribute_classes {
        classes.push(class(name, &namespace("modules"), &[], false));
    }

    let report = validate_drift(&snapshot(
        attributes,
        vec![
            interface("IComponent", &namespace("ecs"), &[]),
            interface("IPoolable", &namespace("pooling"), &[]),
            interface("ITickable", &namespace("patternsInterfaces"), &[]),
            interface("ILoopRunner", &namespace("core"), &[]),
        ],
        classes,
    ))
    .unwrap();

    assert_eq!(report.errors, []);
    assert_eq!(report.warnings, []);
    assert_eq!(report.infos, []);
    assert_eq!(report.drift_score, 0.0);
}

/// Shaped as the extractor shapes Core: attributes keyed by the class that carries them,
/// attribute classes among the classes.
fn aligned_snapshot() -> FrameworkApiSnapshot {
    let mut names = values(&["baseClasses", "systems"]);
    names.extend(values(&["baseClasses", "burstSystemVariants"]));
    names.extend(values(&["baseClasses", "patterns"]));
    names.extend(
        values(&["systemAttributes"])
            .iter()
            .map(|attr| format!("{}Attribute", attribute_word(attr).unwrap())),
    );
    snapshot(
        name_map(&[("MovementSystem", &["StradaSystem", "ExecutionOrder"])]),
        ["IComponent", "IPoolable", "ITickable", "ILoopRunner"]
            .iter()
            .map(|name| interface(name, "", &[]))
            .collect(),
        names.iter().map(|n| class(n, "", &[], false)).collect(),
    )
}

#[test]
fn reports_nothing_for_a_core_that_has_everything_brain_names() {
    let report = validate_drift(&aligned_snapshot()).unwrap();

    let both: Vec<_> = report.errors.iter().chain(&report.warnings).collect();
    assert!(both.is_empty(), "{both:?}");
    assert_eq!(report.drift_score, 0.0);
}

#[test]
fn a_type_core_has_and_brain_does_not_mention_is_not_drift() {
    let mut snapshot = aligned_snapshot();
    snapshot.namespaces.push(js("Strada.Core.Play"));
    snapshot
        .classes
        .push(class("SessionCatalog", "Strada.Core.Play", &[], false));
    snapshot
        .interfaces
        .push(interface("IActiveSession", "Strada.Core.Play", &[]));

    let report = validate_drift(&snapshot).unwrap();

    assert_eq!(report.infos, []);
    assert_eq!(report.drift_score, 0.0);
}

#[test]
fn a_type_brain_names_and_core_lacks_still_scores() {
    let mut snapshot = aligned_snapshot();
    snapshot
        .classes
        .retain(|c| c.name != js("TickableController"));

    let report = validate_drift(&snapshot).unwrap();

    let named: Vec<_> = report
        .errors
        .iter()
        .map(|e| e.brain_value.clone().unwrap())
        .collect();
    assert_eq!(named, list(&["TickableController"]));
    assert_eq!(report.drift_score, 10.0);
}
