//! A legacy entry as an entry of the AgentDB memory.

use sb_contracts::AppError;
use sb_contracts::memory::memory_interface::{MemoryEntryBody, MemoryImportance, NewMemoryEntry};
use sb_contracts::memory::unified::unified_memory_interface::{
    MemoryTier, NewUnifiedEntry, UnifiedState,
};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};

use super::super::agentdb_adapter::{importance_to_score, is_memory_importance};
use super::super::agentdb_retrieval::js_max;
use super::super::memory_store::js_thrown;
use super::TierAssignment;
use super::legacy_format::{date_parse, date_time, member, type_error};
use crate::memory::text_index::{TermRecord, TextIndex, TextIndexData, extract_terms};

/// `x + 1` of a value read from JSON.
fn add_one(value: &Value) -> Result<f64, AppError> {
    Ok(match value {
        Value::Number(n) => n + 1.0,
        Value::Bool(b) => f64::from(u8::from(*b)) + 1.0,
        Value::Null => 1.0,
        Value::Undefined => f64::NAN,
        Value::String(_) | Value::Array(_) | Value::Object(_) => {
            sb_js::number::to_number(&format!("{}1", super::legacy_format::template(value)?))
        }
    })
}

/// The number the index computes with where the file holds `value`: the original adds 1 to it
/// before anything else.
fn stored_count(value: &Value) -> Result<Value, AppError> {
    Ok(match value {
        Value::Number(_) => value.clone(),
        other => Value::Number(add_one(other)? - 1.0),
    })
}

/// `TextIndex.deserialize(data)`.
pub(super) fn text_index(data: &Value) -> Result<TextIndex, AppError> {
    let df = member(data, "df")?;
    let members: Vec<(JsString, Value)> = match &df {
        Value::Null | Value::Undefined => {
            return Err(type_error("Cannot convert undefined or null to object"));
        }
        Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, v)| (JsString::from(i.to_string()), v.clone()))
            .collect(),
        Value::String(text) => text
            .units()
            .iter()
            .enumerate()
            .map(|(i, unit)| {
                let one = JsString::from_units(vec![*unit]);
                (JsString::from(i.to_string()), Value::String(one))
            })
            .collect(),
        Value::Bool(_) | Value::Number(_) => Vec::new(),
    };
    let mut counts = Object::new();
    for (term, count) in members {
        // `?? 0`
        if !matches!(count, Value::Null) {
            counts.insert(term, stored_count(&count)?);
        }
    }
    let doc_count = stored_count(&member(data, "docCount")?)?
        .as_number()
        .unwrap_or(f64::NAN);
    Ok(TextIndex::deserialize(&TextIndexData {
        df: counts,
        doc_count,
    }))
}

/// `extractTerms(content)`.
fn terms_of(content: &Value) -> Result<Vec<String>, AppError> {
    match content {
        Value::String(text) => Ok(extract_terms(&text.to_string_lossy())),
        Value::Null => Err(type_error(
            "Cannot read properties of null (reading 'toLowerCase')",
        )),
        Value::Undefined => Err(type_error(
            "Cannot read properties of undefined (reading 'toLowerCase')",
        )),
        _ => Err(type_error("text.toLowerCase is not a function")),
    }
}

/// The average weight of the terms as an importance.
fn importance_from_tfidf(vector: &TermRecord) -> f64 {
    if vector.is_empty() {
        return 0.5;
    }
    let sum = vector
        .iter()
        .fold(0.0, |a, (_, w)| a + w.as_number().unwrap_or(f64::NAN));
    let average = sum / vector.len() as f64;
    // `Math.min(Math.max(average * 2, 0.1), 1.0)`, which keep a NaN.
    let low = js_max(average * 2.0, 0.1);
    if low.is_nan() { low } else { low.min(1.0) }
}

fn determine_tier(entry: &Value, assignment: TierAssignment) -> Result<MemoryTier, AppError> {
    match assignment {
        TierAssignment::AllPersistent => return Ok(MemoryTier::Persistent),
        TierAssignment::AllEphemeral => return Ok(MemoryTier::Ephemeral),
        TierAssignment::Age => {}
    }
    // The file store never expired an entry, so none may land on the Ephemeral TTL.
    let created = date_time(&member(entry, "createdAt")?)?;
    let age_days = (sb_rt::date_now() - created) / (1000.0 * 60.0 * 60.0 * 24.0);
    Ok(if age_days < 1.0 {
        MemoryTier::Working
    } else {
        MemoryTier::Persistent
    })
}

/// The members of the object handed to `storeEntry`: a text in its field, anything else kept
/// under its name.
struct Given {
    read_from: Object,
}

impl Given {
    /// A member that may be absent; `null` is absent where the store reads it with `??`.
    fn text(&mut self, name: &str, value: Value) -> Option<String> {
        match &value {
            Value::Undefined | Value::Null => None,
            Value::String(text) => {
                if String::from_utf16(text.units()).is_err() {
                    self.read_from.insert(name, Value::String(text.clone()));
                }
                Some(text.to_string_lossy())
            }
            other => {
                self.read_from.insert(name, other.clone());
                None
            }
        }
    }
}

fn state(tier: MemoryTier, importance_score: f64) -> UnifiedState {
    UnifiedState {
        embedding_provenance: None,
        domain: None,
        tier,
        expires_at: None,
        importance_score,
        decayed_at: None,
        persistent_origin: None,
        hnsw_index: None,
        version: None,
    }
}

/// The entry `migrateSingleEntry` stores.
pub(super) fn legacy_entry(
    legacy: &Value,
    index: &TextIndex,
    assignment: TierAssignment,
) -> Result<NewUnifiedEntry, AppError> {
    let of = |name: &str| member(legacy, name);
    let tier = determine_tier(legacy, assignment)?;
    let content = of("content")?;
    let vector = index.compute_tfidf(&terms_of(&content)?);
    let derived = importance_from_tfidf(&vector);

    let stored = of("importance")?;
    let recorded = if is_memory_importance(&stored) {
        stored
            .as_str()
            .map(|s| MemoryImportance::from(s.to_string_lossy().as_str()))
    } else {
        None
    };
    let created_at = date_parse(&of("createdAt")?)?;
    let importance_score = recorded
        .as_ref()
        .and_then(importance_to_score)
        .unwrap_or(derived);
    let importance = recorded.unwrap_or(if derived > 0.7 {
        MemoryImportance::High
    } else if derived > 0.4 {
        MemoryImportance::Medium
    } else {
        MemoryImportance::Low
    });

    let mut given = Given {
        read_from: Object::new(),
    };
    let given_type = of("type")?;
    let kind = match &given_type {
        Value::String(text) if String::from_utf16(text.units()).is_ok() => {
            Some(text.to_string_lossy())
        }
        other => {
            given.read_from.insert("type", other.clone());
            None
        }
    };
    let chat_id = given.text("chatId", of("chatId")?);
    let user_id = given.text("userId", of("userId")?);
    let project_id = given.text("projectId", of("projectId")?);
    let tags = of("tags")?;
    let tags = match tags
        .as_array()
        .and_then(|a| a.iter().map(|t| t.as_str().cloned()).collect())
    {
        Some(tags) => tags,
        None => {
            given.read_from.insert("tags", tags);
            Vec::new()
        }
    };
    // Kept for backward compatibility; the store does not write it.
    given.read_from.insert("termVector", Value::Object(vector));

    Ok(NewUnifiedEntry {
        entry: NewMemoryEntry {
            content: content.as_str().cloned().unwrap_or_default(),
            last_accessed_at: None,
            tags,
            importance,
            archived: of("archived")? == Value::Bool(true),
            embedding: None,
            metadata: Object::new(),
            chat_id,
            user_id,
            project_id,
            shared: (of("shared")? == Value::Bool(true)).then_some(true),
            body: MemoryEntryBody::Other(kind),
            read_from: given.read_from,
        },
        state: state(tier, importance_score),
        created_at: created_at.is_finite().then_some(created_at),
    })
}

/// The entry the analysis cache is stored as. A project analysis is global, so it is written
/// shared. It has no `importanceScore`, `archived` or `metadata`.
pub(super) fn analysis_entry(
    analysis: &Value,
    source_path: &str,
) -> Result<NewUnifiedEntry, AppError> {
    let mut read_from = Object::new();
    let content = match analysis {
        Value::Undefined => {
            read_from.insert("content", Value::Undefined);
            JsString::from("")
        }
        other => JsString::from(json::stringify(other).map_err(js_thrown)?),
    };
    for absent in ["importanceScore", "archived", "metadata"] {
        read_from.insert(absent, Value::Undefined);
    }
    read_from.insert("projectPath", source_path);
    read_from.insert("category", "structure");
    read_from.insert("analysisVersion", "1.0");
    Ok(NewUnifiedEntry {
        entry: NewMemoryEntry {
            content,
            last_accessed_at: None,
            tags: vec!["migrated-analysis".into(), "project-analysis".into()],
            importance: MemoryImportance::High,
            archived: false,
            embedding: None,
            metadata: Object::new(),
            chat_id: None,
            user_id: None,
            project_id: None,
            shared: Some(true),
            body: MemoryEntryBody::Other(Some("analysis".to_owned())),
            read_from,
        },
        state: state(MemoryTier::Persistent, f64::NAN),
        created_at: None,
    })
}
