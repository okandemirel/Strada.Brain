//! A chunk as the stores' JSON files hold it. A chunk that was read keeps the object it came
//! from: its member order, the members no field names, and any value a field could not take. A
//! new chunk is written in the order `chunker.ts` builds its literal; a producer whose literal
//! has another order sets `read_from`.

use sb_contracts::rag::docs::doc_rag_interface::FrameworkDocFields;
use sb_contracts::rag::types::{
    AccessModifier, BaseChunk, Chunk, ChunkBody, ChunkKind, CodeFields, DocFields, GenericFields,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};

use crate::rag::error::StoreError;

fn string(object: &Object, key: &str) -> Option<JsString> {
    match object.get(key) {
        Some(Value::String(text)) => Some(text.clone()),
        _ => None,
    }
}

fn text(object: &Object, key: &str) -> String {
    string(object, key)
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

fn number(object: &Object, key: &str) -> Option<f64> {
    match object.get(key) {
        Some(Value::Number(n)) => Some(*n),
        _ => None,
    }
}

fn strings(object: &Object, key: &str) -> Option<Vec<JsString>> {
    match object.get(key) {
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .filter_map(|item| match item {
                    Value::String(s) => Some(s.clone()),
                    _ => None,
                })
                .collect(),
        ),
        _ => None,
    }
}

/// Under this name `read_from` holds a stored value that is no object, to be written back.
const NOT_AN_OBJECT: &str = "\u{0}value";

/// The chunk a stored value is. A value that is no object has no members.
pub fn chunk_from_value(value: &Value) -> Chunk {
    let object = value
        .as_object()
        .filter(|o| !o.is_empty())
        .cloned()
        .unwrap_or_else(|| {
            let mut held = Object::new();
            held.insert(NOT_AN_OBJECT, value.clone());
            held
        });
    let base = BaseChunk {
        id: text(&object, "id"),
        content: string(&object, "content").unwrap_or_default(),
        content_hash: text(&object, "contentHash"),
        file_content_hash: string(&object, "fileContentHash").map(|s| s.to_string_lossy()),
        file_path: text(&object, "filePath"),
        indexed_at: number(&object, "indexedAt").unwrap_or(f64::NAN),
        embedding: match object.get("embedding") {
            Some(Value::Array(items)) => Some(
                items
                    .iter()
                    .map(|item| match item {
                        Value::Number(n) => *n,
                        _ => f64::NAN,
                    })
                    .collect(),
            ),
            _ => None,
        },
        read_from: Object::new(),
    };
    let kind = ChunkKind::from(text(&object, "kind").as_str());
    let body = match kind {
        ChunkKind::Doc(_) => ChunkBody::Doc(DocFields {
            kind,
            title: string(&object, "title"),
            section: string(&object, "section"),
            hierarchy: strings(&object, "hierarchy"),
        }),
        ChunkKind::Generic => ChunkBody::Generic(GenericFields {
            metadata: object
                .get("metadata")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
        }),
        _ => ChunkBody::Code(CodeFields {
            kind,
            start_line: number(&object, "startLine").unwrap_or(f64::NAN),
            end_line: number(&object, "endLine").unwrap_or(f64::NAN),
            symbol: string(&object, "symbol"),
            parent_symbol: string(&object, "parentSymbol"),
            namespace: string(&object, "namespace"),
            language: text(&object, "language"),
            access_modifier: string(&object, "accessModifier")
                .map(|s| AccessModifier::from(s.to_string_lossy().as_str())),
            type_parameters: strings(&object, "typeParameters"),
        }),
    };
    Chunk {
        base: BaseChunk {
            read_from: object,
            ..base
        },
        body,
    }
}

type Members = Vec<(&'static str, Option<Value>)>;

fn optional(value: Option<&JsString>) -> Option<Value> {
    value.map(|s| Value::String(s.clone()))
}

fn owned(value: &str) -> Option<Value> {
    Some(Value::String(value.into()))
}

fn list(value: Option<&Vec<JsString>>) -> Option<Value> {
    value.map(|items| Value::Array(items.iter().cloned().map(Value::String).collect()))
}

fn doc_members(doc: &DocFields, out: &mut Members) {
    out.push(("kind", owned(doc.kind.as_str())));
    out.push(("title", optional(doc.title.as_ref())));
    out.push(("section", optional(doc.section.as_ref())));
    out.push(("hierarchy", list(doc.hierarchy.as_ref())));
}

/// Every member a field names, in the order a new chunk is written in.
fn members(chunk: &Chunk) -> Members {
    let base = &chunk.base;
    let mut out: Members = vec![
        ("id", owned(&base.id)),
        ("filePath", owned(&base.file_path)),
        ("content", Some(Value::String(base.content.clone()))),
    ];
    match &chunk.body {
        ChunkBody::Code(code) => {
            out.push(("startLine", Some(Value::Number(code.start_line))));
            out.push(("endLine", Some(Value::Number(code.end_line))));
            out.push(("kind", owned(code.kind.as_str())));
            out.push(("parentSymbol", optional(code.parent_symbol.as_ref())));
            out.push(("symbol", optional(code.symbol.as_ref())));
            out.push(("namespace", optional(code.namespace.as_ref())));
        }
        ChunkBody::Doc(doc) => doc_members(doc, &mut out),
        ChunkBody::FrameworkDoc(FrameworkDocFields {
            doc,
            package_name,
            package_version,
            doc_source,
        }) => {
            doc_members(doc, &mut out);
            out.push(("packageName", owned(package_name)));
            out.push(("packageVersion", owned(package_version)));
            out.push(("docSource", owned(doc_source.as_str())));
        }
        ChunkBody::Generic(generic) => {
            out.push(("kind", owned("generic")));
            out.push(("metadata", Some(Value::Object(generic.metadata.clone()))));
        }
    }
    out.push(("contentHash", owned(&base.content_hash)));
    out.push(("indexedAt", Some(Value::Number(base.indexed_at))));
    if let ChunkBody::Code(code) = &chunk.body {
        out.push(("language", owned(&code.language)));
        out.push((
            "accessModifier",
            code.access_modifier
                .as_ref()
                .map(|m| Value::String(m.as_str().into())),
        ));
        out.push(("typeParameters", list(code.type_parameters.as_ref())));
    }
    out.push((
        "embedding",
        base.embedding
            .as_ref()
            .map(|v| Value::Array(v.iter().map(|&n| Value::Number(n)).collect())),
    ));
    out.push((
        "fileContentHash",
        base.file_content_hash.as_deref().and_then(owned),
    ));
    out
}

/// The object `JSON.stringify` writes for a chunk.
pub fn chunk_to_value(chunk: &Chunk) -> Value {
    if let Some(value) = chunk.base.read_from.get(NOT_AN_OBJECT) {
        return value.clone();
    }
    if chunk.base.read_from.is_empty() {
        let mut object = Object::new();
        for (key, value) in members(chunk) {
            if let Some(value) = value {
                object.insert(key, value);
            }
        }
        return Value::Object(object);
    }
    // What reading `read_from` alone would give: a field that still says so is left as it was
    // stored, whatever that was.
    let mut object = chunk.base.read_from.clone();
    let stored = members(&chunk_from_value(&Value::Object(object.clone())));
    for (key, value) in members(chunk) {
        let same = stored
            .iter()
            .any(|(k, v)| *k == key && same_value(v.as_ref(), value.as_ref()));
        if same {
            continue;
        }
        match value {
            Some(value) => {
                object.insert(key, value);
            }
            None => {
                object.remove(key);
            }
        }
    }
    Value::Object(object)
}

/// Equality in which NaN is itself.
fn same_value(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (Some(Value::Number(a)), Some(Value::Number(b))) => a == b || (a.is_nan() && b.is_nan()),
        (a, b) => a == b,
    }
}

/// `chunk.<key>.length` of a string member: what was read from a file may hold anything
/// there. A member that is missing or null throws, another value has no length.
pub fn length_of(chunk: &Chunk, key: &str) -> Result<f64, StoreError> {
    let read = &chunk.base.read_from;
    let undefined = Value::Undefined;
    let stored = match read.get(NOT_AN_OBJECT) {
        Some(Value::Null) => {
            return Err(StoreError::Type(format!(
                "Cannot read properties of null (reading '{key}')"
            )));
        }
        Some(_) => Some(&undefined),
        None if read.is_empty() => None,
        None => Some(read.get(key).unwrap_or(&undefined)),
    };
    match stored {
        Some(Value::Undefined) => Err(StoreError::Type(
            "Cannot read properties of undefined (reading 'length')".to_owned(),
        )),
        Some(Value::Null) => Err(StoreError::Type(
            "Cannot read properties of null (reading 'length')".to_owned(),
        )),
        Some(Value::String(text)) => Ok(text.len() as f64),
        Some(Value::Array(items)) => Ok(items.len() as f64),
        Some(_) => Ok(f64::NAN),
        None if key == "content" => Ok(chunk.base.content.len() as f64),
        None => Ok(sb_js::len16(&chunk.base.file_path) as f64),
    }
}
