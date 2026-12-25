//! A stored `memories` row and the entry it stands for.
//!
//! A stored member whose value the typed field cannot hold (another JSON type, `null` where
//! the original keeps it, or no member at all) is kept as it was in `base.read_from` under its
//! name, and written back from there. Whoever assigns such a field removes that member.

use sb_contracts::memory::memory_interface::{
    MemoryEntryBase, MemoryEntryBody, MemoryImportance,
};
use sb_contracts::memory::unified::unified_memory_interface::{
    MemoryTier, UnifiedMemoryEntry, UnifiedState,
};
use sb_js::json::{self, Object, Value};
use sb_js::{JsError, JsString};

/// The arguments of the upsert statement.
#[derive(Debug, PartialEq)]
pub struct EntryRow {
    pub params: [Value; 4],
    pub embedding: Option<Vec<u8>>,
    pub created_at: f64,
    pub updated_at: f64,
}

/// Serializes a vector to the bytes of a `Float32Array`.
pub fn embedding_to_buffer(embedding: &[f64]) -> Vec<u8> {
    embedding
        .iter()
        .flat_map(|n| (*n as f32).to_le_bytes())
        .collect()
}

/// The numbers of a `Float32Array` over `buf`; a last part of under four bytes is left.
pub fn buffer_to_embedding(buf: &[u8]) -> Vec<f64> {
    let (words, _) = buf.as_chunks::<4>();
    words
        .iter()
        .map(|w| f64::from(f32::from_le_bytes(*w)))
        .collect()
}

/// The bytes of a blob column as `sb-sqlite` reads it.
pub fn blob_of(column: Option<&Value>) -> Option<Vec<u8>> {
    let data = column?.as_object()?.get("data")?.as_array()?;
    Some(
        data.iter()
            .map(|n| n.as_number().unwrap_or(0.0) as u8)
            .collect(),
    )
}

fn text(value: &str) -> Value {
    Value::from(value)
}

fn optional(value: Option<f64>) -> Value {
    value.map_or(Value::Undefined, Value::Number)
}

fn optional_text(value: Option<&String>) -> Value {
    value.map_or(Value::Undefined, |s| text(s))
}

fn only_true(value: Option<bool>) -> Value {
    if value == Some(true) {
        Value::Bool(true)
    } else {
        Value::Undefined
    }
}

/// The `value` column of an entry. A member that is `undefined` is left out by `stringify`.
fn value_object(entry: &UnifiedMemoryEntry) -> Object {
    let (base, state) = (&entry.base, &entry.state);
    let mut out = Object::new();
    let mut put = |name: &str, typed: Value| {
        let value = base.read_from.get(name).cloned().unwrap_or(typed);
        out.insert(name, value);
    };
    put(
        "type",
        entry
            .body
            .entry_type()
            .map_or(Value::Undefined, |t| text(t.as_str())),
    );
    put("content", Value::String(base.content.clone()));
    put(
        "tags",
        Value::Array(base.tags.iter().cloned().map(Value::String).collect()),
    );
    put("importance", text(base.importance.as_str()));
    put("archived", Value::Bool(base.archived));
    put("tier", text(state.tier.as_str()));
    put("accessCount", Value::Number(base.access_count));
    put("lastAccessedAt", optional(base.last_accessed_at));
    put("expiresAt", optional(state.expires_at));
    put("hnswIndex", optional(state.hnsw_index));
    // `"version" in entry ? entry.version : 1`
    put("version", Value::Number(state.version.unwrap_or(1.0)));
    put("importanceScore", Value::Number(state.importance_score));
    put("decayedAt", optional(state.decayed_at));
    put("persistentOrigin", only_true(state.persistent_origin));
    put("domain", optional_text(state.domain.as_ref()));
    put("chatId", optional_text(base.chat_id.as_ref()));
    put(
        "embeddingProvenance",
        optional_text(state.embedding_provenance.as_ref()),
    );
    put("userId", optional_text(base.user_id.as_ref()));
    put("projectId", optional_text(base.project_id.as_ref()));
    put("shared", only_true(base.shared));
    out
}

/// The upsert arguments of an entry; `updated_at` is the time of this call.
pub fn entry_row(entry: &UnifiedMemoryEntry) -> Result<EntryRow, JsError> {
    let value = json::stringify(&Value::Object(value_object(entry)))?;
    let metadata = match entry.base.read_from.get("metadata") {
        Some(Value::Null | Value::Undefined) => Value::Object(Object::new()),
        Some(other) => other.clone(),
        None => Value::Object(entry.base.metadata.clone()),
    };
    let metadata = json::stringify(&metadata)?;
    let kind = entry
        .body
        .entry_type()
        .map_or(Value::Null, |t| text(t.as_str()));
    Ok(EntryRow {
        params: [
            text(&entry.base.id),
            kind,
            Value::from(value),
            Value::from(metadata),
        ],
        embedding: entry.base.embedding.as_deref().map(embedding_to_buffer),
        created_at: entry.base.created_at,
        updated_at: sb_rt::date_now(),
    })
}

/// What a column of a loaded row could not be read as.
#[derive(Debug, thiserror::Error)]
pub enum RowError {
    #[error(transparent)]
    Json(#[from] JsError),
    #[error("Cannot read properties of null")]
    NullValue,
}

/// The members of a parsed `value`, read into typed fields, with what does not fit kept aside.
struct Members<'a> {
    parsed: Option<&'a Object>,
    kept: Object,
}

impl<'a> Members<'a> {
    fn raw(&self, name: &str) -> Option<&'a Value> {
        self.parsed.and_then(|p| p.get(name))
    }

    fn keep(&mut self, name: &str) {
        let raw = self.raw(name).cloned().unwrap_or(Value::Undefined);
        self.kept.insert(name, raw);
    }

    /// `parsed.name ?? fallback`, read by `fit`.
    fn or<T>(&mut self, name: &str, fallback: T, fit: impl Fn(&Value) -> Option<T>) -> T {
        match self.raw(name) {
            None | Some(Value::Null) => fallback,
            Some(value) => match fit(value) {
                Some(read) => read,
                None => {
                    self.keep(name);
                    fallback
                }
            },
        }
    }

    /// `parsed.name`, kept as it is: a `null` stays a `null`.
    fn optional_text(&mut self, name: &str) -> Option<String> {
        match self.raw(name) {
            None => None,
            Some(Value::String(s)) => Some(s.to_string_lossy()),
            Some(_) => {
                self.keep(name);
                None
            }
        }
    }
}

fn string(value: &Value) -> Option<String> {
    value.as_str().map(JsString::to_string_lossy)
}

fn strings(value: &Value) -> Option<Vec<JsString>> {
    value
        .as_array()?
        .iter()
        .map(|v| v.as_str().cloned())
        .collect()
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.units().is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// The entry of one row of `getAllMemories`. `embedding_provenance` is what the row says: the
/// reader that classifies a row without one does so itself ([`default_provenance`]).
pub fn entry_from_row(row: &Object) -> Result<UnifiedMemoryEntry, RowError> {
    let column = |name: &str| row.get(name).cloned().unwrap_or_default();
    let parsed = match &column("value") {
        Value::String(s) => json::parse_js(s)?,
        other => other.clone(),
    };
    if parsed == Value::Null {
        return Err(RowError::NullValue);
    }
    let embedding = blob_of(row.get("embedding")).map(|b| buffer_to_embedding(&b));
    let id = string(&column("id")).unwrap_or_default();
    let created_at = column("created_at").as_number().unwrap_or(f64::NAN);
    let mut members = Members {
        parsed: parsed.as_object(),
        kept: Object::new(),
    };

    let kind = members.raw("type").and_then(string);
    if kind.is_none() {
        members.keep("type");
    }
    let content = match members.raw("content") {
        Some(Value::String(s)) => s.clone(),
        _ => {
            members.keep("content");
            JsString::from("")
        }
    };
    let tags = members.or("tags", Vec::new(), strings);
    let importance = members.or("importance", "medium".to_owned(), string);
    let archived = members.or("archived", false, Value::as_bool);
    let metadata = match &column("metadata") {
        Value::String(s) => json::parse_js(s)?,
        other => other.clone(),
    };
    let metadata = match &metadata {
        Value::Object(metadata) => metadata.clone(),
        other => {
            members.kept.insert("metadata", other.clone());
            Object::new()
        }
    };
    let tier = members.or("tier", "ephemeral".to_owned(), string);
    let access_count = members.or("accessCount", 0.0, Value::as_number);
    let last_accessed_at = members.or("lastAccessedAt", created_at, Value::as_number);
    let expires_at = match members.raw("expiresAt") {
        Some(value) if truthy(value) => {
            let at = value.as_number();
            if at.is_none() {
                members.keep("expiresAt");
            }
            at
        }
        _ => None,
    };
    let hnsw_index = members.or("hnswIndex", 0.0, Value::as_number);
    let version = match members.raw("version") {
        None | Some(Value::Null) => Some(1.0),
        Some(value) => {
            let version = value.as_number();
            if version.is_none() {
                members.keep("version");
            }
            version
        }
    };

    // The decay pass's own row, when there is one, else the row's own value.
    let decayed = (
        column("decay_score").as_number(),
        column("decay_at").as_number(),
    );
    let (importance_score, decayed_at) = match decayed {
        (Some(score), Some(at)) => (score, Some(at)),
        _ => (
            members.or("importanceScore", 0.5, Value::as_number),
            members.raw("decayedAt").and_then(Value::as_number),
        ),
    };

    let persistent_origin =
        (members.raw("persistentOrigin") == Some(&Value::Bool(true))).then_some(true);
    let domain = members.optional_text("domain");
    let chat_id = members.or("chatId", "default".to_owned(), string);
    let embedding_provenance = members.optional_text("embeddingProvenance");
    let user_id = members.optional_text("userId");
    let project_id = members.optional_text("projectId");
    let shared = (members.raw("shared") == Some(&Value::Bool(true))).then_some(true);

    Ok(UnifiedMemoryEntry {
        base: MemoryEntryBase {
            id,
            content,
            created_at,
            last_accessed_at: Some(last_accessed_at),
            access_count,
            tags,
            importance: MemoryImportance::from(importance.as_str()),
            archived,
            embedding,
            metadata,
            chat_id: Some(chat_id),
            user_id,
            project_id,
            shared,
            unified: None,
            read_from: members.kept,
        },
        state: UnifiedState {
            embedding_provenance,
            domain,
            tier: MemoryTier::from(tier.as_str()),
            expires_at,
            importance_score,
            decayed_at,
            persistent_origin,
            hnsw_index: Some(hnsw_index),
            version,
        },
        body: MemoryEntryBody::Other(kind),
    })
}

/// `parsed.embeddingProvenance ?? inferred`, for the reader of a normal start.
pub fn default_provenance(entry: &mut UnifiedMemoryEntry, inferred: Option<String>) {
    if entry.state.embedding_provenance.is_some() {
        return;
    }
    let read_from = &mut entry.base.read_from;
    if matches!(
        read_from.get("embeddingProvenance"),
        None | Some(Value::Null)
    ) {
        read_from.remove("embeddingProvenance");
        entry.state.embedding_provenance = inferred;
    }
}
