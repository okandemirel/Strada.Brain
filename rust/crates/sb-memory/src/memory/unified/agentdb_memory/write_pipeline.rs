//! Writing entries, and the project analysis cache.

use super::super::memory_store::js_thrown;
use std::future::{Ready, ready};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::memory_interface::{
    AnalysisCategory, AnalysisFields, CommandFields, ConversationFields, ErrorFields,
    MemoryEntryBase, MemoryEntryBody, MemoryImportance, MemoryTaskStatus, NewMemoryEntry,
    NoteFields, NoteKind, ProjectFields, TaskFields,
};
use sb_contracts::memory::unified::unified_memory_interface::{
    MemoryTier, NewUnifiedEntry, UnifiedMemoryEntry, UnifiedState,
};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::secret_patterns::redact_secrets_js;
use sb_log::secret_sanitizer::sanitize_secrets_deep;
use sb_log::{MetaValue, log};
use sb_rt::start;

use super::super::agentdb_retrieval::terms_of;
use super::super::agentdb_sqlite::{EntryRef, entry_ref, persist_entry};
use super::super::agentdb_time::get_now;
use super::super::agentdb_vector::{
    can_enter_index, embed_with_provenance, index_provenance, infer_provenance,
    provider_provenance, to_vector_entry,
};
use super::super::ids::random_uuid;
use super::{AgentDbMemory, analysis_json};

/// How long a cached analysis is served when the caller does not say.
const DEFAULT_MAX_AGE_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

/// Identity supplied through metadata by callers that cannot set the fields themselves.
fn read_identity(metadata: &Object, key: &str) -> Option<JsString> {
    metadata
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .cloned()
}

impl AgentDbMemory {
    pub async fn cache_analysis(
        &self,
        analysis: StradaProjectAnalysis,
        project_path: &str,
    ) -> Result<(), AppError> {
        let analysis = Rc::new(analysis);
        *self.0.cached_analysis.borrow_mut() = Some((project_path.to_owned(), analysis.clone()));

        // A project analysis is global: every chat may recall it, so it is written shared.
        let content =
            json::stringify(&analysis_json::analysis_value(&analysis)).map_err(js_thrown)?;
        let mut metadata = Object::new();
        metadata.insert("projectPath", project_path);
        let entry = NewUnifiedEntry {
            entry: NewMemoryEntry {
                content: JsString::from(content),
                last_accessed_at: None,
                tags: vec!["project-analysis".into(), "cached".into()],
                importance: MemoryImportance::High,
                archived: false,
                embedding: None,
                metadata,
                chat_id: None,
                user_id: None,
                project_id: None,
                shared: Some(true),
                body: MemoryEntryBody::Other(Some("analysis".to_owned())),
                read_from: Object::new(),
            },
            state: UnifiedState {
                embedding_provenance: None,
                domain: Some("analysis-cache".to_owned()),
                tier: MemoryTier::Persistent,
                expires_at: None,
                importance_score: 0.9,
                decayed_at: None,
                persistent_origin: None,
                hnsw_index: None,
                version: None,
            },
            created_at: None,
        };
        let this = self.clone();
        start(async move { this.store_entry(entry).await }).await?;

        log!(
            Debug,
            "[AgentDBMemory] Cached project analysis",
            "projectPath" => project_path
        );
        Ok(())
    }

    pub fn get_cached_analysis(
        &self,
        project_path: &str,
        max_age_ms: Option<f64>,
    ) -> Ready<Option<Rc<StradaProjectAnalysis>>> {
        let max_age_ms = max_age_ms.unwrap_or(DEFAULT_MAX_AGE_MS);
        let found = self
            .0
            .cached_analysis
            .borrow()
            .as_ref()
            .filter(|(path, analysis)| {
                // An age that is not a number is not over the limit.
                let age = sb_rt::date_now() - analysis.analyzed_at;
                path == project_path
                    && age.partial_cmp(&max_age_ms) != Some(std::cmp::Ordering::Greater)
            })
            .map(|(_, analysis)| analysis.clone());
        let counter = if found.is_some() {
            &self.0.cache_hits
        } else {
            &self.0.cache_misses
        };
        counter.set(counter.get() + 1.0);
        ready(found)
    }

    /// Stores one entry. What is returned is the entry the memory holds.
    pub async fn store_entry(&self, entry: NewUnifiedEntry) -> Result<EntryRef, AppError> {
        if !self.0.is_initialized.get() {
            return Err(AppError::new("AgentDBMemory not initialized"));
        }
        let NewUnifiedEntry {
            mut entry,
            state,
            created_at,
        } = entry;

        // Free text is redacted before it is embedded, indexed or stored.
        entry.content = redact_secrets_js(&entry.content).map_err(js_thrown)?;
        let sanitized = sanitize_secrets_deep(&Value::Object(std::mem::take(&mut entry.metadata)))
            .map_err(js_thrown)?;
        if let Value::Object(metadata) = &sanitized {
            entry.metadata = metadata.clone();
        }

        let id = random_uuid().map_err(|e| AppError::new(e.to_string()))?;
        let now = get_now();

        // A caller's vector without provenance is classified by its shape.
        let embedding: Vec<f64>;
        let embedding_provenance: Option<String>;
        if let Some(supplied) = entry.embedding.take() {
            embedding_provenance = state
                .embedding_provenance
                .clone()
                .or_else(|| infer_provenance(Some(&supplied)));
            embedding = supplied;
        } else {
            let embedded = start(embed_with_provenance(
                self.config().clone(),
                entry.content.clone(),
            ))
            .await?;
            embedding = embedded.embedding;
            // The provider answered at another size than the index's: adopt it, so that this
            // entry and the next ones are indexed.
            if embedded.provenance == provider_provenance(self.config())
                && embedding.len() as f64 != self.config().dimensions
            {
                self.adopt_embedding_size(embedding.len() as f64);
            }
            embedding_provenance = Some(embedded.provenance);
        }

        let tier = state.tier.clone();
        let expires_at = (tier == MemoryTier::Ephemeral)
            .then(|| sb_rt::date_now() + self.config().ephemeral_ttl_ms);
        let hnsw_index = match self.store().and_then(|s| s.count()) {
            Some(count) => count?,
            None => 0.0,
        };
        let entry_type = entry.body.entry_type().map(|t| t.as_str().to_owned());
        // The index is given the chat the caller named, not the `default` the entry gets.
        let chat_id = entry.chat_id.clone();
        let unified = build_entry(
            entry,
            state,
            Built {
                id: id.clone(),
                created_at: created_at.unwrap_or(now),
                now,
                embedding: embedding.clone(),
                embedding_provenance: embedding_provenance.clone(),
                expires_at,
                hnsw_index,
            },
        );
        let content = unified.base.content.clone();
        let unified = entry_ref(unified);

        // Only a vector of the index's provenance enters it; a histogram made during a
        // provider outage stays on the row and is served by the text path.
        let mut inserted = false;
        let store = self.store();
        let fits = embedding.len() as f64 == self.config().dimensions;
        if let Some(store) = store {
            if fits
                && !can_enter_index(
                    self.config(),
                    Some(&embedding),
                    embedding_provenance.as_deref(),
                )
            {
                log!(
                    Warn,
                    "[AgentDBMemory] Vector kept out of HNSW index — provenance differs from index",
                    "id" => id.as_str(),
                    "embeddingProvenance" => provenance_meta(embedding_provenance.as_deref()),
                    "indexProvenance" => index_provenance(self.config())
                );
            } else if fits {
                let vector_entry = to_vector_entry(
                    &id,
                    &content,
                    chat_id.as_deref(),
                    embedding.clone(),
                    sb_rt::date_now(),
                    0.0,
                );
                let mutex = self.0.write_mutex.clone();
                let added = vec![vector_entry.clone()];
                let written =
                    start(async move { mutex.with_lock(move || store.upsert(added)).await }).await;
                match written {
                    Ok(()) => inserted = true,
                    Err(error)
                        if error.message.contains("exceeds the specified limit")
                            || error.message.contains("Index capacity exceeded") =>
                    {
                        log!(
                            Warn,
                            "[AgentDBMemory] HNSW index capacity mismatch detected, rebuilding index",
                            "error" => error.message.as_str(),
                            "entryId" => id.as_str()
                        );
                        // The rebuild reads the map, which does not hold this entry yet.
                        let this = self.clone();
                        start(async move { this.rebuild_index(vec![vector_entry]).await }).await?;
                        inserted = true;
                    }
                    Err(error) => return Err(error),
                }
            } else {
                log!(
                    Warn,
                    format!(
                        "[AgentDB] Skipping entry with mismatched dimensions (got {}, expected {})",
                        embedding.len(),
                        sb_js::number::number_to_string(self.config().dimensions)
                    ),
                    "id" => id.as_str()
                );
            }
        }

        if let Err(error) = persist_entry(&self.0.sqlite, &unified) {
            if inserted && let Some(store) = self.store() {
                let mutex = self.0.write_mutex.clone();
                let removed = vec![id.clone()];
                start(async move { mutex.with_lock(move || store.remove(removed)).await }).await?;
            }
            return Err(AppError {
                name: error.name().to_owned(),
                ..AppError::new(error.message())
            });
        }

        // The in-memory indexes change only after the persistent stores have succeeded.
        self.0.sqlite.entries.borrow_mut().set(&id, unified.clone());
        let terms = terms_of(&unified.borrow())?;
        self.0.text_index.borrow_mut().add_document(&terms);

        start(self.enforce_tier_limits(tier.clone())).await?;

        log!(
            Debug,
            "[AgentDBMemory] Stored entry",
            "id" => id.as_str(),
            "type" => provenance_meta(entry_type.as_deref()),
            "tier" => tier.as_str()
        );

        Ok(unified)
    }
}

/// A text, or `undefined`.
fn provenance_meta(text: Option<&str>) -> MetaValue {
    MetaValue::from(text.map_or(Value::Undefined, Value::from))
}

/// The members of a new entry the memory sets itself.
struct Built {
    id: String,
    created_at: f64,
    now: f64,
    embedding: Vec<f64>,
    embedding_provenance: Option<String>,
    expires_at: Option<f64>,
    hnsw_index: f64,
}

/// The entry as the memory holds it, with the fields its type has.
fn build_entry(input: NewMemoryEntry, state: UnifiedState, built: Built) -> UnifiedMemoryEntry {
    let shared =
        input.shared == Some(true) || input.metadata.get("shared") == Some(&Value::Bool(true));
    let mut read_from = input.read_from;
    // `entry.userId ?? readIdentity(entry.metadata, "userId")`
    let mut identity = |typed: Option<String>, name: &str| {
        typed.or_else(|| {
            let found = read_identity(&input.metadata, name)?;
            if String::from_utf16(found.units()).is_err() {
                read_from.insert(name, Value::String(found.clone()));
            }
            Some(found.to_string_lossy())
        })
    };
    let user_id = identity(input.user_id, "userId");
    let mut project_id = identity(input.project_id, "projectId");

    let content = input.content;
    let body = match input.body.entry_type().as_ref().map(|t| t.as_str()) {
        Some("conversation") => MemoryEntryBody::Conversation(ConversationFields {
            user_message: content.clone(),
            assistant_message: None,
            turn_number: None,
        }),
        Some(kind @ ("note" | "insight")) => MemoryEntryBody::Note(NoteFields {
            kind: NoteKind::from(kind),
            title: None,
            source: "user".into(),
        }),
        Some("analysis") => MemoryEntryBody::Analysis(AnalysisFields {
            project_path: state.domain.clone().unwrap_or_else(|| "unknown".to_owned()),
            category: AnalysisCategory::Structure,
            version: None,
            analysis_version: Some("1.0".to_owned()),
        }),
        Some("error") => MemoryEntryBody::Error(ErrorFields {
            error_category: "general".into(),
            error_code: None,
            location: None,
            resolved: false,
            resolution: None,
        }),
        Some("command") => MemoryEntryBody::Command(CommandFields {
            command: content.clone(),
            working_directory: ".".to_owned(),
            exit_code: 0.0,
            success: true,
        }),
        Some("task") => MemoryEntryBody::Task(TaskFields {
            task: content.clone(),
            status: MemoryTaskStatus::Pending,
            parent_task_id: None,
            due_date: None,
        }),
        Some("project") => {
            project_id = project_id
                .or_else(|| state.domain.clone())
                .or_else(|| Some("unknown".to_owned()));
            MemoryEntryBody::Project(ProjectFields {
                source: match input.body {
                    MemoryEntryBody::Project(fields) => fields.source,
                    _ => None,
                },
            })
        }
        _ => input.body,
    };

    UnifiedMemoryEntry {
        base: MemoryEntryBase {
            id: built.id,
            content,
            created_at: built.created_at,
            last_accessed_at: Some(built.now),
            access_count: 0.0,
            tags: input.tags,
            importance: input.importance,
            archived: input.archived,
            embedding: Some(built.embedding),
            metadata: input.metadata,
            chat_id: input.chat_id.or_else(|| Some("default".to_owned())),
            user_id,
            project_id,
            shared: shared.then_some(true),
            unified: None,
            read_from,
        },
        state: UnifiedState {
            embedding_provenance: built.embedding_provenance,
            domain: state.domain,
            tier: state.tier,
            expires_at: built.expires_at,
            importance_score: state.importance_score,
            decayed_at: None,
            persistent_origin: None,
            hnsw_index: Some(built.hnsw_index),
            version: Some(1.0),
        },
        body,
    }
}
