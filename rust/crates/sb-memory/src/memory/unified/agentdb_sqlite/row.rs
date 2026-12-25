//! A stored `memories` row and the entry it stands for.
//!
//! A stored member whose value the typed field cannot hold (another JSON type, a text with a
//! lone surrogate, `null` where the original keeps it, or no member at all) is kept as it was in
//! `base.read_from` under its name. It is written back from there, and what compares the member
//! asks [`kept`] first. Whoever assigns such a field removes that member.

use sb_contracts::memory::memory_interface::{MemoryEntryBase, MemoryEntryBody, MemoryImportance};
use sb_contracts::memory::unified::unified_memory_interface::{
    MemoryTier, UnifiedMemoryEntry, UnifiedState,
};
use sb_js::json::{self, Object, Value};
use sb_js::{JsError, JsString};

use super::EntryRef;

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

/// The embedding a row's column stands for. Only a blob has numbers; any other value that is
/// not falsy reads as no numbers.
pub(crate) fn embedding_of(column: Option<&Value>) -> Option<Vec<f64>> {
    match blob_of(column) {
        Some(bytes) => Some(buffer_to_embedding(&bytes)),
        None => column.is_some_and(truthy).then(Vec::new),
    }
}

/// `entry[name]` when the typed field does not hold it.
pub(crate) fn kept<'a>(entry: &'a UnifiedMemoryEntry, name: &str) -> Option<&'a Value> {
    entry.base.read_from.get(name)
}

/// A value as `<`, `>` and `Math.max` read it.
pub(crate) fn numeric(value: &Value) -> f64 {
    match value {
        Value::Null => 0.0,
        Value::Number(n) => *n,
        Value::String(s) => sb_js::number::to_number(&s.to_string_lossy()),
        Value::Bool(b) => f64::from(u8::from(*b)),
        // An array reads as the text of its items: none as "", one as itself.
        Value::Array(items) => match items.as_slice() {
            [] => 0.0,
            [item @ (Value::Null | Value::Number(_) | Value::String(_) | Value::Array(_))] => {
                numeric(item)
            }
            _ => f64::NAN,
        },
        _ => f64::NAN,
    }
}

/// `entry.importanceScore`, as a number.
pub(crate) fn importance_score(entry: &UnifiedMemoryEntry) -> f64 {
    kept(entry, "importanceScore").map_or(entry.state.importance_score, numeric)
}

/// `scores.reduce((sum, e) => sum + e.importanceScore, 0) / scores.length`: from the first score
/// that is no number on, `+` joins texts.
pub(crate) fn average_score(entries: &[EntryRef]) -> f64 {
    let mut sum = 0.0;
    let mut joined: Option<String> = None;
    for entry in entries {
        let entry = entry.borrow();
        let score = kept(&entry, "importanceScore")
            .cloned()
            .unwrap_or(Value::Number(entry.state.importance_score));
        let is_text = matches!(score, Value::String(_) | Value::Array(_) | Value::Object(_));
        if joined.is_none() && !is_text {
            sum += numeric(&score);
            continue;
        }
        // Only an object with a `toString` of its own has no text; its sum is no number either.
        let text = sb_js::template_string(&score, &mut sb_js::DepthGuard::new(1000))
            .unwrap_or_else(|_| "[object Object]".to_owned());
        joined
            .get_or_insert_with(|| sb_js::number::number_to_string(sum))
            .push_str(&text);
    }
    joined.map_or(sum, |text| sb_js::number::to_number(&text)) / entries.len() as f64
}

/// `entry.tier === tier`.
pub(crate) fn has_tier(entry: &UnifiedMemoryEntry, tier: &MemoryTier) -> bool {
    kept(entry, "tier").is_none() && entry.state.tier == *tier
}

/// `entry.embeddingProvenance === other.embeddingProvenance`, for two entries.
pub(crate) fn same_provenance(a: Option<&Value>, b: Option<&Value>) -> bool {
    // Two arrays or objects are never the same one.
    !matches!(a, Some(Value::Array(_) | Value::Object(_))) && a == b
}

/// `entry.embeddingProvenance`; `None` is `undefined`.
pub(crate) fn provenance_of(entry: &UnifiedMemoryEntry) -> Option<Value> {
    kept(entry, "embeddingProvenance")
        .cloned()
        .or_else(|| entry.state.embedding_provenance.as_deref().map(text))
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
    let kind = kept(entry, "type").cloned().unwrap_or_else(|| {
        entry
            .body
            .entry_type()
            .map_or(Value::Null, |t| text(t.as_str()))
    });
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
    #[error("Cannot read properties of null (reading 'type')")]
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
            Some(value) => {
                let read = fit(value);
                if read.is_none() || is_broken(value) {
                    self.keep(name);
                }
                read.unwrap_or(fallback)
            }
        }
    }

    /// `parsed.name`, kept as it is: a `null` stays a `null`.
    fn optional_text(&mut self, name: &str) -> Option<String> {
        match self.raw(name) {
            None => None,
            Some(value) => {
                let read = string(value);
                if read.is_none() || is_broken(value) {
                    self.keep(name);
                }
                read
            }
        }
    }
}

/// A text a `String` cannot hold: it has a lone surrogate.
fn is_broken(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|s| String::from_utf16(s.units()).is_err())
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

pub(crate) fn truthy(value: &Value) -> bool {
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
    let embedding = embedding_of(row.get("embedding"));
    let id = string(&column("id")).unwrap_or_default();
    let created_at = column("created_at").as_number().unwrap_or(f64::NAN);
    let mut members = Members {
        parsed: parsed.as_object(),
        kept: Object::new(),
    };

    let kind = members.raw("type").and_then(string);
    if kind.is_none() || members.raw("type").is_some_and(is_broken) {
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

/// The entry `undo` makes of a row. It carries no provenance, expiry, decay time or index
/// place.
pub(crate) fn restored_entry(id: &str, row: &Object) -> Result<UnifiedMemoryEntry, RowError> {
    let column = |name: &str| match row.get(name) {
        Some(Value::String(s)) => json::parse_js(s),
        Some(Value::Null) | None => json::parse("{}"),
        Some(other) => Ok(other.clone()),
    };
    let parsed = column("value")?;
    let metadata = column("metadata")?;
    if parsed == Value::Null {
        return Err(RowError::NullValue);
    }
    let created_at = row
        .get("created_at")
        .and_then(Value::as_number)
        .unwrap_or(f64::NAN);
    let mut members = Members {
        parsed: parsed.as_object(),
        kept: Object::new(),
    };
    let kind = members.or("type", "note".to_owned(), string);
    let content = match members.raw("content") {
        Some(Value::String(s)) => s.clone(),
        raw => {
            if raw.is_some_and(|v| *v != Value::Null) {
                members.keep("content");
            }
            JsString::from("")
        }
    };
    let tier = members.or("tier", "ephemeral".to_owned(), string);
    let domain = members.optional_text("domain");
    let importance = members.or("importance", "medium".to_owned(), string);
    let importance_score = members.or("importanceScore", 0.5, Value::as_number);
    let last_accessed_at = members.or("lastAccessedAt", created_at, Value::as_number);
    let access_count = members.or("accessCount", 0.0, Value::as_number);
    let tags = members.or("tags", Vec::new(), strings);
    let archived = members.or("archived", false, Value::as_bool);
    let chat_id = members.or("chatId", "default".to_owned(), string);
    // Only a text is taken over.
    let mut owner = |name: &str| match members.raw(name) {
        Some(Value::String(_)) => members.optional_text(name),
        _ => None,
    };
    let (user_id, project_id) = (owner("userId"), owner("projectId"));
    let shared = (members.raw("shared") == Some(&Value::Bool(true))).then_some(true);
    let version = members.or("version", 1.0, Value::as_number);
    let metadata = match &metadata {
        Value::Object(metadata) => metadata.clone(),
        other => {
            members.kept.insert("metadata", other.clone());
            Object::new()
        }
    };
    Ok(UnifiedMemoryEntry {
        base: MemoryEntryBase {
            id: id.to_owned(),
            content,
            created_at,
            last_accessed_at: Some(last_accessed_at),
            access_count,
            tags,
            importance: MemoryImportance::from(importance.as_str()),
            archived,
            embedding: Some(embedding_of(row.get("embedding")).unwrap_or_default()),
            metadata,
            chat_id: Some(chat_id),
            user_id,
            project_id,
            shared,
            unified: None,
            read_from: members.kept,
        },
        state: UnifiedState {
            embedding_provenance: None,
            domain,
            tier: MemoryTier::from(tier.as_str()),
            expires_at: None,
            importance_score,
            decayed_at: None,
            persistent_origin: None,
            hnsw_index: None,
            version: Some(version),
        },
        body: MemoryEntryBody::Other(Some(kind)),
    })
}
