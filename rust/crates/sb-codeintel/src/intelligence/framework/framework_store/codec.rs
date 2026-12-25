//! The fingerprint and the stored form of a snapshot.

use std::fmt::Write as _;

use sb_js::json::{self, Object, Value};
use sb_js::{JsError, JsString};
use sha2::{Digest, Sha256};

use super::super::framework_types::{
    ClassInfo, EnumInfo, ExportedFunction, FrameworkApiSnapshot, InterfaceInfo, NameMap,
    PromptInfo, ResourceInfo, StructInfo, ToolInfo,
};
use super::{column, text_of};

fn texts(items: &[JsString]) -> Value {
    Value::Array(items.iter().map(|s| Value::from(s.clone())).collect())
}

fn object(fields: Vec<(&str, Value)>) -> Value {
    let mut o = Object::new();
    for (key, value) in fields {
        o.insert(key, value);
    }
    Value::Object(o)
}

fn list<T>(items: &[T], each: impl Fn(&T) -> Vec<(&'static str, Value)>) -> Value {
    Value::Array(items.iter().map(|i| object(each(i))).collect())
}

/// `Object.fromEntries(map)`.
fn entries(map: &NameMap) -> Value {
    let mut o = Object::new();
    for (key, names) in map {
        o.insert(key.clone(), texts(names));
    }
    Value::Object(o)
}

/// What both the fingerprint and the stored JSON hold, in the order of both.
fn content(s: &FrameworkApiSnapshot) -> Vec<(&'static str, Value)> {
    let text = |t: &JsString| Value::from(t.clone());
    vec![
        ("packageId", Value::from(s.package_id.as_str())),
        ("packageName", text(&s.package_name)),
        ("version", s.version.clone()),
        ("gitHash", s.git_hash.clone()),
        ("namespaces", texts(&s.namespaces)),
        ("baseClasses", entries(&s.base_classes)),
        ("attributes", entries(&s.attributes)),
        (
            "interfaces",
            list(&s.interfaces, |i| {
                vec![
                    ("name", text(&i.name)),
                    ("namespace", text(&i.namespace)),
                    ("methods", texts(&i.methods)),
                ]
            }),
        ),
        (
            "enums",
            list(&s.enums, |e| {
                vec![
                    ("name", text(&e.name)),
                    ("namespace", text(&e.namespace)),
                    ("values", texts(&e.values)),
                ]
            }),
        ),
        (
            "classes",
            list(&s.classes, |c| {
                vec![
                    ("name", text(&c.name)),
                    ("namespace", text(&c.namespace)),
                    ("baseTypes", texts(&c.base_types)),
                    ("isAbstract", Value::Bool(c.is_abstract)),
                ]
            }),
        ),
        (
            "structs",
            list(&s.structs, |c| {
                vec![
                    ("name", text(&c.name)),
                    ("namespace", text(&c.namespace)),
                    ("baseTypes", texts(&c.base_types)),
                ]
            }),
        ),
        (
            "exportedFunctions",
            list(&s.exported_functions, |f| {
                vec![
                    ("name", text(&f.name)),
                    ("module", text(&f.module)),
                    ("signature", text(&f.signature)),
                ]
            }),
        ),
        (
            "tools",
            list(&s.tools, |t| {
                vec![
                    ("name", text(&t.name)),
                    ("description", text(&t.description)),
                    ("inputSchemaKeys", texts(&t.input_schema_keys)),
                ]
            }),
        ),
        (
            "resources",
            list(&s.resources, |r| {
                vec![
                    ("name", text(&r.name)),
                    ("uri", text(&r.uri)),
                    ("description", text(&r.description)),
                ]
            }),
        ),
        (
            "prompts",
            list(&s.prompts, |p| {
                vec![
                    ("name", text(&p.name)),
                    ("description", text(&p.description)),
                ]
            }),
        ),
    ]
}

/// A fingerprint of the API, without the time and place of the extraction.
///
/// # Errors
///
/// A text longer than Node makes.
pub fn compute_snapshot_fingerprint(snapshot: &FrameworkApiSnapshot) -> Result<String, JsError> {
    let mut fields = content(snapshot);
    fields.push(("fileCount", Value::from(snapshot.file_count)));
    let digest = Sha256::digest(json::stringify(&object(fields))?.as_bytes());
    Ok(digest.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    }))
}

/// The snapshot as `snapshot_json` holds it.
///
/// # Errors
///
/// A text longer than Node makes.
pub fn snapshot_json(snapshot: &FrameworkApiSnapshot) -> Result<String, JsError> {
    let mut fields = content(snapshot);
    fields.extend([
        ("extractedAt", Value::from(snapshot.extracted_at)),
        ("sourcePath", Value::from(snapshot.source_path.as_str())),
        ("sourceOrigin", Value::from(snapshot.source_origin.as_str())),
        (
            "sourceLanguage",
            Value::from(snapshot.source_language.as_str()),
        ),
        ("fileCount", Value::from(snapshot.file_count)),
    ]);
    json::stringify(&object(fields))
}

// ─── Reading ────────────────────────────────────────────────────────────────
//
// The original hands on whatever the JSON holds. A value of another type than the field's reads
// here as the empty one.

fn text(v: Option<&Value>) -> JsString {
    v.and_then(Value::as_str).cloned().unwrap_or_default()
}

fn read_texts(v: Option<&Value>) -> Vec<JsString> {
    match v {
        Some(Value::Array(items)) => items.iter().map(|i| text(Some(i))).collect(),
        _ => Vec::new(),
    }
}

fn read_list<T>(v: Option<&Value>, each: impl Fn(&Value) -> T) -> Vec<T> {
    match v {
        Some(Value::Array(items)) => items.iter().map(each).collect(),
        _ => Vec::new(),
    }
}

fn read_map(v: Option<&Value>) -> NameMap {
    match v {
        Some(Value::Object(o)) => o
            .iter()
            .map(|(k, v)| (k.clone(), read_texts(Some(v))))
            .collect(),
        _ => Vec::new(),
    }
}

fn kept(v: Option<&Value>) -> Value {
    match v {
        None | Some(Value::Null | Value::Undefined) => Value::Null,
        Some(v) => v.clone(),
    }
}

/// `deserializeSnapshot(row.snapshot_json, row)`.
///
/// # Errors
///
/// `JSON.parse`'s, or the `TypeError` of a stored `null`.
pub fn snapshot_from_json(row: &Object) -> Result<FrameworkApiSnapshot, JsError> {
    let stored = column(row, "snapshot_json");
    let parsed = match stored.as_str() {
        Some(text) => json::parse_js(text)?,
        None => json::parse(&sb_js::template_string(
            &stored,
            &mut sb_js::DepthGuard::new(1000),
        )?)?,
    };
    if parsed == Value::Null {
        return Err(JsError {
            kind: sb_js::ErrorKind::TypeError,
            message: "Cannot read properties of null (reading 'packageName')".to_owned(),
        });
    }
    let field = |name: &str| parsed.get(name);
    let number = |name: &str| match row.get(name) {
        Some(Value::Number(n)) => *n,
        _ => 0.0,
    };
    Ok(FrameworkApiSnapshot {
        package_id: text_of(row, "package_id"),
        package_name: text(field("packageName")),
        version: kept(field("version")),
        git_hash: kept(field("gitHash")),
        namespaces: read_texts(field("namespaces")),
        base_classes: read_map(field("baseClasses")),
        attributes: read_map(field("attributes")),
        interfaces: read_list(field("interfaces"), |i| InterfaceInfo {
            name: text(i.get("name")),
            namespace: text(i.get("namespace")),
            methods: read_texts(i.get("methods")),
        }),
        enums: read_list(field("enums"), |i| EnumInfo {
            name: text(i.get("name")),
            namespace: text(i.get("namespace")),
            values: read_texts(i.get("values")),
        }),
        classes: read_list(field("classes"), |i| ClassInfo {
            name: text(i.get("name")),
            namespace: text(i.get("namespace")),
            base_types: read_texts(i.get("baseTypes")),
            is_abstract: matches!(i.get("isAbstract"), Some(Value::Bool(true))),
        }),
        structs: read_list(field("structs"), |i| StructInfo {
            name: text(i.get("name")),
            namespace: text(i.get("namespace")),
            base_types: read_texts(i.get("baseTypes")),
        }),
        exported_functions: read_list(field("exportedFunctions"), |i| ExportedFunction {
            name: text(i.get("name")),
            module: text(i.get("module")),
            signature: text(i.get("signature")),
        }),
        tools: read_list(field("tools"), |i| ToolInfo {
            name: text(i.get("name")),
            description: text(i.get("description")),
            input_schema_keys: read_texts(i.get("inputSchemaKeys")),
        }),
        resources: read_list(field("resources"), |i| ResourceInfo {
            name: text(i.get("name")),
            uri: text(i.get("uri")),
            description: text(i.get("description")),
        }),
        prompts: read_list(field("prompts"), |i| PromptInfo {
            name: text(i.get("name")),
            description: text(i.get("description")),
        }),
        // A `Date` holds whole milliseconds.
        extracted_at: number("extracted_at").trunc(),
        source_path: text_of(row, "source_path"),
        source_origin: text_of(row, "source_origin"),
        source_language: text_of(row, "source_language"),
        file_count: number("file_count"),
    })
}
