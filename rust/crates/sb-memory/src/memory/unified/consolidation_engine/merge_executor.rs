//! Merging a cluster into its summary, and undoing a merge.

use std::collections::HashSet;
use std::rc::Rc;

use sb_contracts::memory::memory_interface::{MemoryEntryBase, MemoryEntryBody, MemoryImportance};
use sb_contracts::memory::unified::unified_memory_interface::{UnifiedMemoryEntry, UnifiedState};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::Level;
use sb_rt::start;
use sb_sqlite::Param;

use super::ownership::has_semantic_vector;
use super::{
    ConsolidationError, MemoryConsolidationEngine, OwnedRow, ownership_key, summary_ownership,
};
use crate::memory::text_index::extract_terms;
use crate::memory::unified::agentdb_sqlite::{
    EntryRef, embedding_of, embedding_to_buffer, entry_ref, importance_score, kept, provenance_of,
    restored_entry, same_provenance, transaction,
};
use crate::memory::unified::agentdb_vector::to_vector_entry;
use crate::memory::unified::consolidation_types::MemoryCluster;
use crate::memory::unified::ids::random_uuid;

pub(super) const SOFT_DELETE: &str = "UPDATE memories SET consolidated_into = ?, consolidated_at = ?, value = json_set(value, '$.consolidated_into', ?, '$.consolidated_at', ?), updated_at = ? WHERE id = ?";
pub(super) const INSERT_MEMORY: &str = "INSERT OR REPLACE INTO memories (id, key, value, metadata, embedding, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)";
pub(super) const INSERT_PENDING_LOG: &str = "INSERT INTO consolidation_log (id, summary_entry_id, source_entry_ids, similarity_score, model_used, cost, timestamp, depth, status, agent_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
pub(super) const MARK_LOG_COMPLETED: &str =
    "UPDATE consolidation_log SET status = 'completed' WHERE id = ?";
pub(super) const MARK_LOG_FAILED: &str =
    "UPDATE consolidation_log SET status = 'failed' WHERE id = ?";
pub(super) const UNFLAG: &str = "UPDATE memories SET consolidated_into = NULL, consolidated_at = NULL, value = json_remove(value, '$.consolidated_into', '$.consolidated_at'), updated_at = ? WHERE id = ?";
pub(super) const DELETE_SUMMARY: &str = "DELETE FROM memories WHERE id = ?";

/// What a processed cluster came to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClusterOutcome {
    pub cost: f64,
    /// Changed while it was being summarized: not merged.
    pub skipped: bool,
}

/// The members as they were when the summary was asked for.
struct Snapshot {
    members: Vec<EntryRef>,
    contents: Vec<JsString>,
    versions: Vec<(Option<f64>, Option<Value>)>,
    provenance: Option<Value>,
}

impl Snapshot {
    fn version(entry: &UnifiedMemoryEntry) -> (Option<f64>, Option<Value>) {
        (
            entry.state.version,
            entry.base.read_from.get("version").cloned(),
        )
    }
}

fn text(value: &str) -> Value {
    Value::from(value)
}

fn strings(ids: &[String]) -> Value {
    Value::Array(ids.iter().map(|id| text(id)).collect())
}

fn member_owners(members: &[EntryRef]) -> Vec<OwnedRow> {
    members
        .iter()
        .map(|m| OwnedRow::from(&*m.borrow()))
        .collect()
}

/// The `value` column of a summary.
fn summary_value(entry: &UnifiedMemoryEntry) -> Result<String, ConsolidationError> {
    let (base, state) = (&entry.base, &entry.state);
    let mut out = Object::new();
    // `None` is `undefined`: the member is left out.
    let mut put = |name: &str, typed: Option<Value>| {
        if let Some(value) = kept(entry, name).cloned().or(typed) {
            out.insert(name, value);
        }
    };
    let optional = |value: &Option<String>| value.as_deref().map(text);
    let last_accessed_at = base.last_accessed_at.unwrap_or(f64::NAN);
    put("type", Some(text("note")));
    put("content", Some(Value::String(base.content.clone())));
    put("tags", Some(Value::Array(Vec::new())));
    put("importance", Some(text(base.importance.as_str())));
    put("tier", Some(text(state.tier.as_str())));
    put("accessCount", Some(Value::Number(base.access_count)));
    put("lastAccessedAt", Some(Value::Number(last_accessed_at)));
    put(
        "importanceScore",
        Some(Value::Number(state.importance_score)),
    );
    put("chatId", optional(&base.chat_id));
    put("embeddingProvenance", optional(&state.embedding_provenance));
    // The identity scope travels with the summary: without it the row matches every scope.
    put("userId", optional(&base.user_id));
    put("projectId", optional(&base.project_id));
    put(
        "shared",
        (base.shared == Some(true)).then_some(Value::Bool(true)),
    );
    put("version", Some(Value::Number(1.0)));
    Ok(json::stringify(&Value::Object(out))?)
}

impl MemoryConsolidationEngine {
    fn summarized_members(&self, cluster: &MemoryCluster) -> Vec<EntryRef> {
        let entries = self.entries.borrow();
        cluster
            .member_ids
            .iter()
            .filter_map(|id| entries.get(id))
            .collect()
    }

    /// Summarizes a cluster, soft-deletes its members and stores the summary.
    pub async fn process_cluster(
        self: Rc<Self>,
        cluster: MemoryCluster,
    ) -> Result<ClusterOutcome, ConsolidationError> {
        let members = self.summarized_members(&cluster);

        // A cluster that does not share one ownership is refused: the merge could only
        // publish private rows or hide the rest.
        let owners: HashSet<String> = member_owners(&members).iter().map(ownership_key).collect();
        if owners.len() > 1 {
            let mut meta = Object::new();
            meta.insert("clusterId", text(&cluster.seed_id));
            meta.insert("memberIds", strings(&cluster.member_ids));
            meta.insert("owners", Value::Number(owners.len() as f64));
            self.logger.log(
                Level::Warn,
                "[Consolidation] Cluster spans mixed ownership — not consolidated (a summary of private rows must not be shared)",
                meta,
            );
            return Ok(ClusterOutcome {
                cost: 0.0,
                skipped: false,
            });
        }

        // One semantic embedder per cluster, and the summary is embedded by it too.
        let provenance = match members.split_first() {
            Some((first, others)) => {
                let first = provenance_of(&first.borrow());
                others
                    .iter()
                    .all(|m| same_provenance(first.as_ref(), provenance_of(&m.borrow()).as_ref()))
                    .then_some(first)
                    .flatten()
                    .filter(|p| has_semantic_vector(Some(p)))
            }
            None => None,
        };
        let snapshot = Snapshot {
            contents: members
                .iter()
                .map(|m| m.borrow().base.content.clone())
                .collect(),
            versions: members
                .iter()
                .map(|m| Snapshot::version(&m.borrow()))
                .collect(),
            members,
            provenance,
        };

        let llm = start((self.summarize_with_llm)(snapshot.contents.clone())).await?;
        let embedding = start((self.generate_embedding)(llm.summary.clone())).await?;

        // Both calls take seconds. A member deleted or rewritten meanwhile must not live on
        // inside a new summary.
        let stale = cluster.member_ids.len() != snapshot.members.len() || {
            let entries = self.entries.borrow();
            snapshot.members.iter().enumerate().any(|(i, member)| {
                let held = member.borrow();
                !entries
                    .get(&held.base.id)
                    .is_some_and(|live| Rc::ptr_eq(&live, member))
                    || snapshot.contents.get(i) != Some(&held.base.content)
                    || snapshot.versions.get(i) != Some(&Snapshot::version(&held))
            })
        };
        if stale {
            let mut meta = Object::new();
            meta.insert("clusterId", text(&cluster.seed_id));
            self.logger.log(
                Level::Debug,
                "[Consolidation] Cluster changed while it was being summarized — not consolidated",
                meta,
            );
            return Ok(ClusterOutcome {
                cost: llm.cost,
                skipped: true,
            });
        }

        let max_depth = snapshot
            .members
            .iter()
            .map(|m| Self::get_depth(&m.borrow()))
            .fold(f64::NEG_INFINITY, js_max);
        let new_depth = max_depth + 1.0;
        let max_importance = snapshot
            .members
            .iter()
            .map(|m| importance_score(&m.borrow()))
            .fold(f64::NEG_INFINITY, js_max);

        let summary_id = random_uuid().map_err(|e| ConsolidationError::Error(e.to_string()))?;
        let now = sb_rt::date_now();
        let log_id = random_uuid().map_err(|e| ConsolidationError::Error(e.to_string()))?;

        let mut consolidation = Object::new();
        consolidation.insert("sourceIds", strings(&cluster.member_ids));
        consolidation.insert("depth", Value::Number(new_depth));
        consolidation.insert("consolidatedAt", Value::Number(now));
        consolidation.insert(
            "originalCount",
            Value::Number(cluster.member_ids.len() as f64),
        );
        consolidation.insert("avgSimilarity", Value::Number(cluster.avg_similarity));
        consolidation.insert("logId", text(&log_id));
        let mut metadata = Object::new();
        metadata.insert("consolidation", Value::Object(consolidation));

        let mut owner = summary_ownership(&member_owners(&snapshot.members));
        let provenance = snapshot.provenance.as_ref().and_then(|p| {
            let read = p.as_str().and_then(|s| String::from_utf16(s.units()).ok());
            if read.is_none() {
                owner.kept.insert("embeddingProvenance", p.clone());
            }
            read
        });
        let summary = UnifiedMemoryEntry {
            base: MemoryEntryBase {
                id: summary_id.clone(),
                content: llm.summary.clone(),
                created_at: now,
                last_accessed_at: Some(now),
                access_count: 0.0,
                tags: Vec::new(),
                importance: MemoryImportance::from("medium"),
                archived: false,
                embedding: Some(embedding.clone()),
                metadata: metadata.clone(),
                chat_id: Some(owner.chat_id),
                user_id: owner.user_id,
                project_id: owner.project_id,
                shared: owner.shared.then_some(true),
                unified: None,
                read_from: owner.kept,
            },
            state: UnifiedState {
                embedding_provenance: provenance,
                domain: None,
                tier: cluster.tier.clone(),
                expires_at: None,
                importance_score: max_importance,
                decayed_at: None,
                persistent_origin: None,
                hnsw_index: None,
                version: None,
            },
            body: MemoryEntryBody::Other(Some("note".to_owned())),
        };

        // Two phases: an intent row marked 'pending' before any change; the SQL change in one
        // transaction; then the index, under the write mutex, which marks the row
        // 'completed' or takes the SQL change back.
        let value = summary_value(&summary)?;
        let metadata_text = json::stringify(&Value::Object(metadata))?;
        let blob = embedding_to_buffer(&embedding);

        self.run(
            INSERT_PENDING_LOG,
            vec![
                text(&log_id),
                text(&summary_id),
                Value::from(json::stringify(&strings(&cluster.member_ids))?),
                Value::Number(cluster.avg_similarity),
                text(&llm.model),
                Value::Number(llm.cost),
                Value::Number(now),
                Value::Number(new_depth),
                text("pending"),
                Value::Null,
            ],
        )?;

        let ids = cluster.member_ids.clone();
        let id = summary_id.clone();
        self.db.with(&self.handle, move |c| {
            transaction(c, || {
                for member in &ids {
                    sb_sqlite::run(
                        c,
                        SOFT_DELETE,
                        &[
                            text(&id),
                            Value::Number(now),
                            text(&id),
                            Value::Number(now),
                            Value::Number(now),
                            text(member),
                        ],
                    )?;
                }
                let params = [
                    text(&id),
                    text("note"),
                    Value::from(value),
                    Value::from(metadata_text),
                    Value::Number(now),
                    Value::Number(now),
                ];
                let [a, b, c_, d, e, f] = &params;
                sb_sqlite::run_bound(
                    c,
                    INSERT_MEMORY,
                    &[
                        Param::Value(a),
                        Param::Value(b),
                        Param::Value(c_),
                        Param::Value(d),
                        Param::Blob(&blob),
                        Param::Value(e),
                        Param::Value(f),
                    ],
                )?;
                Ok(())
            })
        })?;

        let vector = to_vector_entry(
            &summary_id,
            &llm.summary,
            summary.base.chat_id.as_deref(),
            embedding,
            now,
            0.0,
        );
        let finalize = {
            let (engine, ids, id, log) = (
                self.clone(),
                cluster.member_ids.clone(),
                summary_id.clone(),
                log_id.clone(),
            );
            move || engine.index_and_finalize(ids, id, log, vector, now)
        };
        match &self.hnsw_mutex {
            Some(mutex) => {
                let mutex = mutex.clone();
                start(async move { mutex.with_lock(finalize).await }).await?;
            }
            None => start(finalize()).await?,
        }

        // Only after both stores took it. Terms leave before the content leaves the map.
        if let Some(index) = &self.text_index {
            for member in &snapshot.members {
                index.remove_document(&terms_of(&member.borrow())?);
            }
        }
        for id in &cluster.member_ids {
            self.entries.borrow_mut().delete(id);
        }
        let content = summary.base.content.to_string_lossy();
        self.entries
            .borrow_mut()
            .set(&summary_id, entry_ref(summary));
        if let Some(index) = &self.text_index {
            index.add_document(&extract_terms(&content));
        }

        let mut meta = Object::new();
        meta.insert("clusterId", text(&cluster.seed_id));
        meta.insert("members", Value::Number(cluster.member_ids.len() as f64));
        meta.insert("summaryId", text(&summary_id));
        meta.insert("depth", Value::Number(new_depth));
        self.logger
            .log(Level::Debug, "[Consolidation] Processed cluster", meta);

        Ok(ClusterOutcome {
            cost: llm.cost,
            skipped: false,
        })
    }

    /// The index change of a merge, and what takes the merge back when it fails.
    async fn index_and_finalize(
        self: Rc<Self>,
        member_ids: Vec<String>,
        summary_id: String,
        log_id: String,
        vector: sb_contracts::rag::types::VectorEntry,
        now: f64,
    ) -> Result<(), ConsolidationError> {
        let changed = async {
            start(self.hnsw.remove(member_ids.clone())).await?;
            start(self.hnsw.upsert(vec![vector])).await?;
            // 'completed' only once the index took it.
            self.run(MARK_LOG_COMPLETED, vec![text(&log_id)])
        }
        .await;
        let Err(error) = changed else {
            return Ok(());
        };
        let mut meta = Object::new();
        meta.insert("summaryId", text(&summary_id));
        meta.insert("memberIds", strings(&member_ids));
        meta.insert("error", Value::from(error.thrown()));
        self.logger.log(
            Level::Error,
            "[Consolidation] HNSW update failed, rolling back SQLite commit",
            meta,
        );
        self.db.with(&self.handle, move |c| {
            transaction(c, || {
                for member in &member_ids {
                    sb_sqlite::run(c, UNFLAG, &[Value::Number(now), text(member)])?;
                }
                sb_sqlite::run(c, DELETE_SUMMARY, &[text(&summary_id)])?;
                sb_sqlite::run(c, MARK_LOG_FAILED, &[text(&log_id)])?;
                Ok(())
            })
        })?;
        Err(error)
    }

    /// Restores the originals of a completed merge and removes its summary.
    pub async fn undo(self: Rc<Self>, log_id: String) -> Result<(), ConsolidationError> {
        let log = self
            .get(
                "SELECT * FROM consolidation_log WHERE id = ?",
                text(&log_id),
            )?
            .ok_or_else(|| {
                ConsolidationError::Error(format!("Consolidation log entry not found: {log_id}"))
            })?;
        let column = |name: &str| {
            log.get(name)
                .and_then(Value::as_str)
                .map(|s| s.to_string_lossy())
        };
        let status = column("status");
        if status.as_deref() != Some("completed") {
            return Err(ConsolidationError::Error(format!(
                "Cannot undo consolidation with status '{}'. Only 'completed' entries can be undone.",
                status.as_deref().unwrap_or("null")
            )));
        }

        let summary_id = column("summary_entry_id").unwrap_or_default();
        let sources = json::parse(&column("source_entry_ids").unwrap_or_default())?;
        for sql in [UNFLAG, DELETE_SUMMARY, MARK_UNDONE] {
            self.db
                .with(&self.handle, move |c| sb_sqlite::check(c, sql))?;
        }

        // What `for (const id of sourceEntryIds)` goes through: the ids as they are stored.
        let (sources, count) = match &sources {
            Value::Array(items) => (items.clone(), items.len()),
            // A text goes by code points.
            Value::String(s) => {
                let points = char::decode_utf16(s.units().iter().copied());
                let points = points.map(|c| text(&c.unwrap_or('\u{fffd}').to_string()));
                (points.collect(), s.units().len())
            }
            _ => {
                return Err(ConsolidationError::Type(
                    "sourceEntryIds is not iterable".to_owned(),
                ));
            }
        };

        // Read before the transaction, for the index.
        let mut originals: Vec<(String, Vec<f64>)> = Vec::new();
        for id in &sources {
            let row = self.get("SELECT embedding FROM memories WHERE id = ?", id.clone())?;
            if let Some(embedding) = row.and_then(|r| embedding_of(r.get("embedding"))) {
                originals.push((key_of(id), embedding));
            }
        }

        let now = sb_rt::date_now();
        {
            let (sources, summary, log) = (sources.clone(), summary_id.clone(), log_id.clone());
            self.db.with(&self.handle, move |c| {
                transaction(c, || {
                    for id in &sources {
                        sb_sqlite::run(c, UNFLAG, &[Value::Number(now), id.clone()])?;
                    }
                    sb_sqlite::run(c, DELETE_SUMMARY, &[text(&summary)])?;
                    sb_sqlite::run(c, MARK_UNDONE, &[text(&log)])?;
                    Ok(())
                })
            })?;
        }

        let summary = self.entries.borrow().get(&summary_id);
        if let (Some(summary), Some(index)) = (&summary, &self.text_index) {
            index.remove_document(&terms_of(&summary.borrow())?);
        }
        self.entries.borrow_mut().delete(&summary_id);

        for id in &sources {
            let row = self.get("SELECT * FROM memories WHERE id = ?", id.clone())?;
            if let Some(row) = row {
                let id = key_of(id);
                let entry = entry_ref(restored_entry(&id, &row)?);
                self.entries.borrow_mut().set(&id, entry.clone());
                if let Some(index) = &self.text_index {
                    index.add_document(&terms_of(&entry.borrow())?);
                }
            }
        }

        // Awaited, so that the index is restored when this returns.
        let restore = {
            let (engine, summary) = (self.clone(), summary_id.clone());
            move || engine.undo_index(summary, originals, now)
        };
        let indexed = match &self.hnsw_mutex {
            Some(mutex) => {
                let mutex = mutex.clone();
                start(async move { mutex.with_lock(restore).await }).await
            }
            None => start(restore()).await,
        };
        if let Err(error) = indexed {
            let mut meta = Object::new();
            meta.insert("error", Value::from(error.thrown()));
            self.logger.log(
                Level::Warn,
                "[Consolidation] HNSW update failed during undo",
                meta,
            );
        }

        let mut meta = Object::new();
        meta.insert("logId", text(&log_id));
        meta.insert("summaryEntryId", text(&summary_id));
        meta.insert("restoredCount", Value::Number(count as f64));
        self.logger
            .log(Level::Info, "[Consolidation] Undo completed", meta);
        Ok(())
    }

    async fn undo_index(
        self: Rc<Self>,
        summary_id: String,
        originals: Vec<(String, Vec<f64>)>,
        now: f64,
    ) -> Result<(), ConsolidationError> {
        start(self.hnsw.remove(vec![summary_id])).await?;
        if originals.is_empty() {
            return Ok(());
        }
        let vectors = originals
            .into_iter()
            .map(|(id, embedding)| {
                let restored = self.entries.borrow().get(&id);
                let restored = restored.as_ref().map(|e| e.borrow());
                to_vector_entry(
                    &id,
                    &restored
                        .as_ref()
                        .map_or_else(|| JsString::from(""), |e| e.base.content.clone()),
                    restored.as_ref().and_then(|e| e.base.chat_id.as_deref()),
                    embedding,
                    restored.as_ref().map_or(now, |e| e.base.created_at),
                    restored.as_ref().map_or(0.0, |e| e.base.access_count),
                )
            })
            .collect();
        start(self.hnsw.upsert(vectors)).await?;
        Ok(())
    }
}

const MARK_UNDONE: &str = "UPDATE consolidation_log SET status = 'undone' WHERE id = ?";

/// A listed id as the key of its entry; one that is no text finds its row by its text.
fn key_of(id: &Value) -> String {
    match id {
        Value::Array(items) => items.first().map(key_of).unwrap_or_default(),
        other => other
            .as_str()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default(),
    }
}

/// `Math.max` of two numbers.
fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

/// `extractTerms(entry.content)`
fn terms_of(entry: &UnifiedMemoryEntry) -> Result<Vec<String>, ConsolidationError> {
    let why = match kept(entry, "content") {
        None => return Ok(extract_terms(&entry.base.content.to_string_lossy())),
        Some(Value::Undefined) => "Cannot read properties of undefined (reading 'toLowerCase')",
        Some(Value::Null) => "Cannot read properties of null (reading 'toLowerCase')",
        Some(_) => "text.toLowerCase is not a function",
    };
    Err(ConsolidationError::Type(why.to_owned()))
}
