//! Between a fixture's values and the crate's types.

use sb_contracts::intelligence::strada_analyzer::{
    ComponentInfo, MediatorInfo, ModuleInfo, SceneInfo, ServiceInfo, StradaProjectAnalysis,
    SystemInfo,
};
use sb_contracts::memory::entry::{
    MemoryEntry, MemoryEntryBase, MemoryEntryBody, MemoryImportance,
};
use sb_contracts::memory::query::{RetrievalMode, RetrievalOptions, RetrievalResult};
use sb_js::JsString;
use sb_js::json::{Object, Value};

pub fn list(items: Vec<Value>) -> Value {
    Value::Array(items)
}

pub fn object<const N: usize>(members: [(&str, Value); N]) -> Value {
    Value::Object(members.into_iter().collect::<Object>())
}

pub fn at<'a>(value: &'a Value, key: &str) -> &'a Value {
    static UNDEFINED: Value = Value::Undefined;
    value.get(key).unwrap_or(&UNDEFINED)
}

pub fn items(value: &Value) -> Vec<Value> {
    value.as_array().map(<[Value]>::to_vec).unwrap_or_default()
}

pub fn js(value: &Value) -> JsString {
    value.as_str().cloned().unwrap_or_default()
}

pub fn text_of(value: &Value) -> String {
    js(value).to_string_lossy()
}

/// `string | undefined` (a fixture's `null` too).
pub fn opt_text(value: &Value) -> Option<String> {
    value.as_str().map(JsString::to_string_lossy)
}

pub fn opt_js(value: &Value) -> Option<JsString> {
    value.as_str().cloned()
}

pub fn num(value: &Value) -> f64 {
    sb_replay::to_number(value)
}

pub fn opt_num(value: &Value) -> Option<f64> {
    (!matches!(value, Value::Null | Value::Undefined)).then(|| num(value))
}

pub fn flag(value: &Value) -> bool {
    value.as_bool() == Some(true)
}

pub fn strings(value: &Value) -> Vec<String> {
    items(value).iter().map(text_of).collect()
}

pub fn or_null<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Null, Into::into)
}

pub fn texts(values: &[JsString]) -> Value {
    list(values.iter().map(|v| v.clone().into()).collect())
}

pub fn analysis(value: &Value) -> StradaProjectAnalysis {
    let each = |key: &str| items(at(value, key)).into_iter();
    let s = |v: &Value, key: &str| text_of(at(v, key));
    StradaProjectAnalysis {
        modules: each("modules")
            .map(|m| ModuleInfo {
                name: s(&m, "name"),
                class_name: String::new(),
                file_path: s(&m, "filePath"),
                namespace: String::new(),
                systems: Vec::new(),
                services: Vec::new(),
                dependencies: Vec::new(),
                line_number: 1.0,
            })
            .collect(),
        systems: each("systems")
            .map(|m| SystemInfo {
                name: s(&m, "name"),
                file_path: s(&m, "filePath"),
                namespace: String::new(),
                base_class: s(&m, "baseClass"),
                line_number: 1.0,
            })
            .collect(),
        components: each("components")
            .map(|m| ComponentInfo {
                name: s(&m, "name"),
                file_path: String::new(),
                namespace: String::new(),
                is_readonly: flag(at(&m, "isReadonly")),
                line_number: 1.0,
            })
            .collect(),
        services: each("services")
            .map(|m| ServiceInfo {
                interface_name: s(&m, "interfaceName"),
                implementation_name: s(&m, "implementationName"),
                interface_file: String::new(),
                implementation_file: String::new(),
                namespace: String::new(),
            })
            .collect(),
        mediators: each("mediators")
            .map(|m| MediatorInfo {
                name: s(&m, "name"),
                view_type: s(&m, "viewType"),
                file_path: String::new(),
                namespace: String::new(),
                line_number: 1.0,
            })
            .collect(),
        controllers: Vec::new(),
        events: Vec::new(),
        dependencies: Vec::new(),
        asmdefs: Vec::new(),
        prefabs: Vec::new(),
        scenes: each("scenes")
            .map(|m| SceneInfo {
                name: s(&m, "name"),
                file_path: s(&m, "filePath"),
                root_object_count: 1.0,
            })
            .collect(),
        cs_file_count: num(at(value, "csFileCount")),
        analyzed_file_count: 0.0,
        skipped_files: Vec::new(),
        analyzed_at: num(at(value, "analyzedAt")),
    }
}

pub fn recall(content: &Value) -> RetrievalResult {
    RetrievalResult {
        entry: MemoryEntry {
            base: MemoryEntryBase {
                id: "m".to_owned(),
                content: js(content),
                created_at: 0.0,
                last_accessed_at: None,
                access_count: 0.0,
                tags: Vec::new(),
                importance: MemoryImportance::Medium,
                archived: false,
                embedding: None,
                metadata: Object::new(),
                chat_id: None,
                user_id: None,
                project_id: None,
                shared: None,
                unified: None,
                read_from: Object::new(),
            },
            body: MemoryEntryBody::Other(None),
        },
        score: 1.0,
        match_reason: None,
        matched_terms: None,
    }
}

pub fn numbers(values: &[f64]) -> Value {
    list(values.iter().map(|&n| n.into()).collect())
}

pub fn retrieval_value(options: &RetrievalOptions) -> Value {
    let mut out = Object::new();
    out.insert("limit", or_null(options.base.limit));
    out.insert("minScore", or_null(options.base.min_score));
    if let Some(scope) = &options.base.scope {
        let mut s = Object::new();
        for (key, value) in [
            ("userId", &scope.user_id),
            ("chatId", &scope.chat_id),
            ("projectId", &scope.project_id),
        ] {
            if let Some(value) = value {
                s.insert(key, value.as_str());
            }
        }
        out.insert("scope", Value::Object(s));
    }
    if let RetrievalMode::Semantic(mode) = &options.mode {
        out.insert("mode", "semantic");
        out.insert("query", mode.query.clone());
        out.insert(
            "embedding",
            mode.embedding.as_deref().map_or(Value::Null, numbers),
        );
    }
    Value::Object(out)
}

/// The log lines written since a mark, as `[level, message, meta]`.
pub fn logs_since(mark: &str) -> Value {
    let ring = sb_log::logger::get_logger().unwrap().ring_buffer();
    let mark = JsString::from(mark);
    let from = ring
        .iter()
        .rposition(|e| e.message == mark)
        .map_or(0, |at| at + 1);
    list(
        ring[from..]
            .iter()
            .map(|e| {
                let meta = e.meta.clone().map_or(Value::Null, |m| {
                    let text = sb_js::json::stringify(&Value::Object(m)).unwrap();
                    sb_js::json::parse(&text).unwrap()
                });
                list(vec![e.level.name().into(), e.message.clone().into(), meta])
            })
            .collect(),
    )
}

pub fn mark() -> String {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let at = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mark = format!("__mark__{at}");
    sb_log::logger::get_logger()
        .unwrap()
        .debug(mark.as_str(), None)
        .unwrap();
    mark
}
