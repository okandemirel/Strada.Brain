//! `JSON.stringify(analysis)`: the members in the order the analyzer sets them, and the
//! reading of such an object back.

use sb_contracts::intelligence::strada_analyzer::{
    AsmdefInfo, ComponentInfo, ControllerInfo, DependencyEdge, DependencyKind, EventAction,
    EventUsage, MediatorInfo, ModuleInfo, PrefabInfo, SceneInfo, ServiceInfo, SkippedFileInfo,
    StradaProjectAnalysis, SystemInfo,
};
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

pub(crate) fn analysis_value(a: &StradaProjectAnalysis) -> Value {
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

fn read_text(v: &Value, name: &str) -> String {
    v.get(name)
        .and_then(Value::as_str)
        .map(sb_js::JsString::to_string_lossy)
        .unwrap_or_default()
}

fn read_number(v: &Value, name: &str) -> f64 {
    v.get(name).and_then(Value::as_number).unwrap_or(0.0)
}

fn read_list<T>(v: &Value, name: &str, one: impl Fn(&Value) -> T) -> Vec<T> {
    v.get(name)
        .and_then(Value::as_array)
        .map(|items| items.iter().map(one).collect())
        .unwrap_or_default()
}

fn read_texts(v: &Value, name: &str) -> Vec<String> {
    read_list(v, name, |item| {
        item.as_str()
            .map(sb_js::JsString::to_string_lossy)
            .unwrap_or_default()
    })
}

/// The object of [`analysis_value`] read back, `analyzedAt` aside. A member that is absent or
/// of another type reads as empty.
pub(crate) fn analysis_from_value(v: &Value) -> StradaProjectAnalysis {
    StradaProjectAnalysis {
        modules: read_list(v, "modules", |m| ModuleInfo {
            name: read_text(m, "name"),
            class_name: read_text(m, "className"),
            file_path: read_text(m, "filePath"),
            namespace: read_text(m, "namespace"),
            systems: read_texts(m, "systems"),
            services: read_texts(m, "services"),
            dependencies: read_texts(m, "dependencies"),
            line_number: read_number(m, "lineNumber"),
        }),
        systems: read_list(v, "systems", |x| SystemInfo {
            name: read_text(x, "name"),
            file_path: read_text(x, "filePath"),
            namespace: read_text(x, "namespace"),
            base_class: read_text(x, "baseClass"),
            line_number: read_number(x, "lineNumber"),
        }),
        components: read_list(v, "components", |x| ComponentInfo {
            name: read_text(x, "name"),
            file_path: read_text(x, "filePath"),
            namespace: read_text(x, "namespace"),
            is_readonly: x.get("isReadonly") == Some(&Value::Bool(true)),
            line_number: read_number(x, "lineNumber"),
        }),
        services: read_list(v, "services", |x| ServiceInfo {
            interface_name: read_text(x, "interfaceName"),
            implementation_name: read_text(x, "implementationName"),
            interface_file: read_text(x, "interfaceFile"),
            implementation_file: read_text(x, "implementationFile"),
            namespace: read_text(x, "namespace"),
        }),
        mediators: read_list(v, "mediators", |x| MediatorInfo {
            name: read_text(x, "name"),
            view_type: read_text(x, "viewType"),
            file_path: read_text(x, "filePath"),
            namespace: read_text(x, "namespace"),
            line_number: read_number(x, "lineNumber"),
        }),
        controllers: read_list(v, "controllers", |x| ControllerInfo {
            name: read_text(x, "name"),
            model_type: read_text(x, "modelType"),
            file_path: read_text(x, "filePath"),
            namespace: read_text(x, "namespace"),
            line_number: read_number(x, "lineNumber"),
        }),
        events: read_list(v, "events", |x| EventUsage {
            event_type: read_text(x, "eventType"),
            action: if read_text(x, "action") == EventAction::Subscribe.as_str() {
                EventAction::Subscribe
            } else {
                EventAction::Publish
            },
            file_path: read_text(x, "filePath"),
            line_number: read_number(x, "lineNumber"),
            class_name: read_text(x, "className"),
        }),
        dependencies: read_list(v, "dependencies", |x| DependencyEdge {
            from: read_text(x, "from"),
            to: read_text(x, "to"),
            r#type: DependencyKind::ALL
                .iter()
                .copied()
                .find(|kind| kind.as_str() == read_text(x, "type"))
                .unwrap_or(DependencyKind::Inherits),
        }),
        asmdefs: read_list(v, "asmdefs", |x| AsmdefInfo {
            name: read_text(x, "name"),
            file_path: read_text(x, "filePath"),
            root_namespace: read_text(x, "rootNamespace"),
            references: read_texts(x, "references"),
        }),
        prefabs: read_list(v, "prefabs", |x| PrefabInfo {
            name: read_text(x, "name"),
            file_path: read_text(x, "filePath"),
            script_guids: read_texts(x, "scriptGuids"),
        }),
        scenes: read_list(v, "scenes", |x| SceneInfo {
            name: read_text(x, "name"),
            file_path: read_text(x, "filePath"),
            root_object_count: read_number(x, "rootObjectCount"),
        }),
        cs_file_count: read_number(v, "csFileCount"),
        analyzed_file_count: read_number(v, "analyzedFileCount"),
        skipped_files: read_list(v, "skippedFiles", |x| SkippedFileInfo {
            file_path: read_text(x, "filePath"),
            reason: read_text(x, "reason"),
        }),
        analyzed_at: f64::NAN,
    }
}
