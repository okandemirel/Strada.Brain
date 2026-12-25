//! `JSON.stringify(analysis)`: the members in the order the analyzer sets them.

use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_js::json::{Object, Value};

fn object<const N: usize>(members: [(&str, Value); N]) -> Value {
    Value::Object(members.into_iter().collect::<Object>())
}

fn list<T>(items: &[T], one: impl Fn(&T) -> Value) -> Value {
    Value::Array(items.iter().map(one).collect())
}

fn text(text: &str) -> Value {
    Value::from(text)
}

fn texts(items: &[String]) -> Value {
    list(items, |item| text(item))
}

pub(super) fn analysis_value(a: &StradaProjectAnalysis) -> Value {
    object([
        (
            "modules",
            list(&a.modules, |m| {
                object([
                    ("name", text(&m.name)),
                    ("className", text(&m.class_name)),
                    ("filePath", text(&m.file_path)),
                    ("namespace", text(&m.namespace)),
                    ("systems", texts(&m.systems)),
                    ("services", texts(&m.services)),
                    ("dependencies", texts(&m.dependencies)),
                    ("lineNumber", Value::Number(m.line_number)),
                ])
            }),
        ),
        (
            "systems",
            list(&a.systems, |x| {
                object([
                    ("name", text(&x.name)),
                    ("filePath", text(&x.file_path)),
                    ("namespace", text(&x.namespace)),
                    ("baseClass", text(&x.base_class)),
                    ("lineNumber", Value::Number(x.line_number)),
                ])
            }),
        ),
        (
            "components",
            list(&a.components, |x| {
                object([
                    ("name", text(&x.name)),
                    ("filePath", text(&x.file_path)),
                    ("namespace", text(&x.namespace)),
                    ("isReadonly", Value::Bool(x.is_readonly)),
                    ("lineNumber", Value::Number(x.line_number)),
                ])
            }),
        ),
        (
            "services",
            list(&a.services, |x| {
                object([
                    ("interfaceName", text(&x.interface_name)),
                    ("implementationName", text(&x.implementation_name)),
                    ("interfaceFile", text(&x.interface_file)),
                    ("implementationFile", text(&x.implementation_file)),
                    ("namespace", text(&x.namespace)),
                ])
            }),
        ),
        (
            "mediators",
            list(&a.mediators, |x| {
                object([
                    ("name", text(&x.name)),
                    ("viewType", text(&x.view_type)),
                    ("filePath", text(&x.file_path)),
                    ("namespace", text(&x.namespace)),
                    ("lineNumber", Value::Number(x.line_number)),
                ])
            }),
        ),
        (
            "controllers",
            list(&a.controllers, |x| {
                object([
                    ("name", text(&x.name)),
                    ("modelType", text(&x.model_type)),
                    ("filePath", text(&x.file_path)),
                    ("namespace", text(&x.namespace)),
                    ("lineNumber", Value::Number(x.line_number)),
                ])
            }),
        ),
        (
            "events",
            list(&a.events, |x| {
                object([
                    ("eventType", text(&x.event_type)),
                    ("action", text(x.action.as_str())),
                    ("filePath", text(&x.file_path)),
                    ("lineNumber", Value::Number(x.line_number)),
                    ("className", text(&x.class_name)),
                ])
            }),
        ),
        (
            "dependencies",
            list(&a.dependencies, |x| {
                object([
                    ("from", text(&x.from)),
                    ("to", text(&x.to)),
                    ("type", text(x.r#type.as_str())),
                ])
            }),
        ),
        (
            "asmdefs",
            list(&a.asmdefs, |x| {
                object([
                    ("name", text(&x.name)),
                    ("filePath", text(&x.file_path)),
                    ("rootNamespace", text(&x.root_namespace)),
                    ("references", texts(&x.references)),
                ])
            }),
        ),
        (
            "prefabs",
            list(&a.prefabs, |x| {
                object([
                    ("name", text(&x.name)),
                    ("filePath", text(&x.file_path)),
                    ("scriptGuids", texts(&x.script_guids)),
                ])
            }),
        ),
        (
            "scenes",
            list(&a.scenes, |x| {
                object([
                    ("name", text(&x.name)),
                    ("filePath", text(&x.file_path)),
                    ("rootObjectCount", Value::Number(x.root_object_count)),
                ])
            }),
        ),
        ("csFileCount", Value::Number(a.cs_file_count)),
        ("analyzedFileCount", Value::Number(a.analyzed_file_count)),
        (
            "skippedFiles",
            list(&a.skipped_files, |x| {
                object([
                    ("filePath", text(&x.file_path)),
                    ("reason", text(&x.reason)),
                ])
            }),
        ),
        (
            "analyzedAt",
            // `Date.prototype.toJSON`: an invalid date is `null`.
            sb_js::date::to_iso_string(a.analyzed_at).map_or(Value::Null, |at| text(&at)),
        ),
    ])
}
