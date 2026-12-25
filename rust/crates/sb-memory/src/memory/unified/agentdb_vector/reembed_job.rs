//! Embedding again the vectors the provider index cannot hold.

use std::rc::Rc;

use sb_contracts::memory::unified::unified_memory_interface::{
    UnifiedMemoryConfig, UnifiedMemoryEntry,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::{MetaValue, log};
use sb_rt::{sleep, start};

use super::embedder::{refusal_passes, refused_content};
use super::index_store::{AgentDbVectorContext, MemoryVectorStore, vector_entry_of};
use super::{ReEmbedReason, needs_re_embedding, provider_provenance};
use crate::memory::unified::agentdb_sqlite::{
    EntryMap, EntryRef, EntryRow, entry_row, kept, run_upsert, thrown, transaction,
};

/// Rows per provider call when the provider takes arrays.
pub const RE_EMBED_BATCH_SIZE: usize = 64;

const MARKER_KEY: &str = "re_embed_complete_v1";

/// Outcome of one pass.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ReEmbedResult {
    pub migrated: f64,
    /// Entries with an embedding that were scanned.
    pub total: f64,
    pub skipped: f64,
    pub hash_detected: f64,
    pub unknown_detected: f64,
    pub foreign_detected: f64,
    /// The stop check ended the pass early.
    pub stopped: bool,
}

impl ReEmbedResult {
    /// The counts, as the marker's metadata holds them.
    pub fn counts(&self) -> Object {
        let mut out = Object::new();
        for (name, value) in [
            ("migrated", self.migrated),
            ("total", self.total),
            ("skipped", self.skipped),
            ("hashDetected", self.hash_detected),
            ("unknownDetected", self.unknown_detected),
            ("foreignDetected", self.foreign_detected),
        ] {
            out.insert(name, Value::Number(value));
        }
        out
    }
}

/// Pacing for a pass that must not compete with live traffic.
#[derive(Clone, Default)]
pub struct ReEmbedOptions {
    pub batch_size: Option<f64>,
    pub pause_ms: Option<f64>,
    pub should_stop: Option<Rc<dyn Fn() -> bool>>,
    /// Scan progress at debug instead of info.
    pub quiet: bool,
}

/// Rows a pass would send to the provider.
pub fn count_entries_needing_re_embedding(config: &UnifiedMemoryConfig, entries: &EntryMap) -> f64 {
    entries
        .values()
        .iter()
        .filter(|e| re_embed_reason(config, &e.borrow()).is_some())
        .count() as f64
}

/// [`needs_re_embedding`] of an entry.
pub fn re_embed_reason(
    config: &UnifiedMemoryConfig,
    entry: &UnifiedMemoryEntry,
) -> Option<ReEmbedReason> {
    // `entry.embeddingProvenance ?? inferred`: a stored `null` is inferred like none.
    if kept(entry, "embeddingProvenance").is_some_and(|raw| *raw != Value::Null)
        && entry.base.embedding.as_ref().is_some_and(|e| !e.is_empty())
    {
        return Some(ReEmbedReason::Foreign);
    }
    needs_re_embedding(
        config,
        entry.base.embedding.as_deref(),
        entry.state.embedding_provenance.as_deref(),
    )
}

/// The row's write version; analysis rows carry a string.
pub type RowVersion = (Option<f64>, Option<Value>);

pub fn row_version(entry: &EntryRef) -> RowVersion {
    let entry = entry.borrow();
    (
        entry.state.version,
        entry.base.read_from.get("version").cloned(),
    )
}

/// A row as it was when its embedding was asked for.
#[derive(Clone)]
pub struct InFlightRow {
    pub entry: EntryRef,
    pub version: RowVersion,
    pub content: JsString,
}

#[derive(Clone)]
struct Embedded {
    row: InFlightRow,
    embedding: Vec<f64>,
}

/// True when the row is still the live one: same object, version and content.
pub fn is_still_live(entries: &EntryMap, row: &InFlightRow) -> bool {
    let id = row.entry.borrow().base.id.clone();
    entries.get(&id).is_some_and(|live| {
        Rc::ptr_eq(&live, &row.entry)
            && row_version(&live) == row.version
            && live.borrow().base.content == row.content
    })
}

fn still_live(ctx: &Rc<dyn AgentDbVectorContext>, row: &InFlightRow) -> bool {
    is_still_live(&ctx.sqlite().entries.borrow(), row)
}

fn id_of(row: &InFlightRow) -> String {
    row.entry.borrow().base.id.clone()
}

/// What the provider throws for the row, when its content is no text.
fn refused(row: &InFlightRow) -> Option<AppError> {
    kept(&row.entry.borrow(), "content").map(refused_content)
}

async fn embed_one_by_one(
    ctx: Rc<dyn AgentDbVectorContext>,
    chunk: Vec<InFlightRow>,
) -> (Vec<Embedded>, f64) {
    let mut embedded = Vec::new();
    let mut failed = 0.0;
    let single = ctx.config().embedding_provider.clone();
    for row in chunk {
        let Some(single) = &single else { break };
        let embedding = match refused(&row) {
            Some(error) => {
                refusal_passes().await;
                Err(error)
            }
            None => start(single(row.content.clone())).await,
        };
        match embedding {
            Ok(embedding) => embedded.push(Embedded { row, embedding }),
            Err(error) => {
                failed += 1.0;
                log!(
                    Warn,
                    "[AgentDB] Failed to re-embed entry, skipping",
                    "entryId" => id_of(&row),
                    "error" => thrown(&error.name, &error.message)
                );
            }
        }
    }
    (embedded, failed)
}

/// Embeds the rows, through the array form in chunks when there is one. Rows the provider
/// could not embed are left out and counted.
async fn embed_rows(
    ctx: Rc<dyn AgentDbVectorContext>,
    rows: Vec<InFlightRow>,
) -> (Vec<Embedded>, f64) {
    let mut embedded = Vec::new();
    let mut failed = 0.0;
    let batch = ctx.config().embedding_provider_batch.clone();
    for chunk in rows.chunks(RE_EMBED_BATCH_SIZE) {
        let chunk = chunk.to_vec();
        if let Some(batch) = &batch {
            let texts = chunk.iter().map(|row| row.content.clone()).collect();
            let answered = match chunk.iter().find_map(refused) {
                Some(error) => {
                    refusal_passes().await;
                    Err(error)
                }
                None => start(batch(texts)).await,
            };
            let vectors = answered.and_then(|vectors| {
                if vectors.len() == chunk.len() {
                    Ok(vectors)
                } else {
                    Err(AppError::new(format!(
                        "batch provider returned {} vectors for {} texts",
                        vectors.len(),
                        chunk.len()
                    )))
                }
            });
            match vectors {
                Ok(vectors) => {
                    embedded.extend(
                        chunk
                            .into_iter()
                            .zip(vectors)
                            .map(|(row, embedding)| Embedded { row, embedding }),
                    );
                    continue;
                }
                Err(error) => log!(
                    Warn,
                    "[AgentDB] Batch re-embed failed, retrying rows one by one",
                    "batchSize" => chunk.len() as f64,
                    "error" => thrown(&error.name, &error.message)
                ),
            }
        }
        let (one_by_one, lost) = start(embed_one_by_one(ctx.clone(), chunk)).await;
        embedded.extend(one_by_one);
        failed += lost;
    }
    (embedded, failed)
}

/// Writes the rows with their new vectors in one transaction.
fn persist_batch(ctx: &Rc<dyn AgentDbVectorContext>, rows: &[Embedded]) -> Result<(), String> {
    let sqlite = ctx.sqlite();
    let Some((handle, sql)) = sqlite.statement("upsertMemory") else {
        return Err("Error: upsertMemory statement unavailable".to_owned());
    };
    let provenance = provider_provenance(ctx.config());
    let serialized: Vec<EntryRow> = rows
        .iter()
        .map(|item| {
            let mut copy = item.row.entry.borrow().clone();
            copy.base.embedding = Some(item.embedding.clone());
            copy.base.read_from.remove("embeddingProvenance");
            copy.state.embedding_provenance = Some(provenance.clone());
            entry_row(&copy)
        })
        .collect::<Result<_, _>>()
        .map_err(|e| thrown(crate::memory::unified::kind_name(e.kind), &e.message))?;
    sqlite
        .db
        .with(&handle, move |c| {
            transaction(c, || {
                for row in &serialized {
                    run_upsert(c, sql, row)?;
                }
                Ok(())
            })
        })
        .map_err(|e| thrown(e.name(), e.message()))
}

async fn upsert_live(
    ctx: Rc<dyn AgentDbVectorContext>,
    store: Rc<dyn MemoryVectorStore>,
    rows: Vec<Embedded>,
) -> Result<(), AppError> {
    // Checked again under the lock: a delete that took it meanwhile must win.
    let live: Vec<_> = rows
        .into_iter()
        .filter(|item| still_live(&ctx, &item.row))
        .collect();
    if live.is_empty() {
        return Ok(());
    }
    let vectors = live
        .into_iter()
        .map(|item| vector_entry_of(&item.row.entry.borrow(), item.embedding))
        .collect();
    start(store.upsert(vectors)).await
}

/// `(key) => Promise<boolean>`.
pub type HasMarker = Box<dyn Fn(&'static str) -> LocalFuture<'static, Result<bool, AppError>>>;
/// `(key, metadata) => Promise<void>`.
pub type SetMarker =
    Box<dyn Fn(&'static str, Object) -> LocalFuture<'static, Result<(), AppError>>>;

fn progress(quiet: bool, message: impl Into<JsString>, meta: &[(&str, f64)]) {
    let message = message.into();
    let Some(logger) = sb_log::logger() else {
        return;
    };
    let level = if quiet {
        sb_log::Level::Debug
    } else {
        sb_log::Level::Info
    };
    let meta = (!meta.is_empty()).then(|| {
        meta.iter()
            .map(|(k, v)| (*k, MetaValue::from(*v)))
            .collect()
    });
    let _ = logger.log(level, message, meta);
}

/// Embeds again, with the current provider, every vector its index cannot hold.
pub async fn re_embed_hash_entries(
    ctx: Rc<dyn AgentDbVectorContext>,
    has_migration_marker: HasMarker,
    set_migration_marker: SetMarker,
    options: ReEmbedOptions,
) -> Result<ReEmbedResult, AppError> {
    // `Math.max(1, Math.floor(x))` and `Math.max(0, x)`: NaN stays NaN.
    let batch = options
        .batch_size
        .unwrap_or(RE_EMBED_BATCH_SIZE as f64)
        .floor();
    let batch_size = if batch < 1.0 { 1.0 } else { batch };
    let pause_ms = options.pause_ms.unwrap_or(0.0);
    let quiet = options.quiet;
    let mut result = ReEmbedResult::default();

    if ctx.config().embedding_provider.is_none() {
        log!(
            Warn,
            "[AgentDB] Re-embed skipped — no embedding provider configured"
        );
        return Ok(result);
    }
    if ctx.sqlite().connection().is_none() {
        log!(Warn, "[AgentDB] Re-embed skipped — SQLite not available");
        return Ok(result);
    }

    let all: Vec<EntryRef> = ctx
        .sqlite()
        .entries
        .borrow()
        .values()
        .into_iter()
        .filter(|e| {
            e.borrow()
                .base
                .embedding
                .as_ref()
                .is_some_and(|v| !v.is_empty())
        })
        .collect();
    result.total = all.len() as f64;

    let done_before = start(has_migration_marker(MARKER_KEY)).await?;
    if let Some(logger) = sb_log::logger() {
        let meta = [
            ("totalEntries", MetaValue::from(result.total)),
            ("previousPassCompleted", MetaValue::from(done_before)),
        ];
        let level = if quiet {
            sb_log::Level::Debug
        } else {
            sb_log::Level::Info
        };
        let _ = logger.log(
            level,
            "[AgentDB] Starting hash-to-real embedding scan",
            Some(meta.into_iter().collect()),
        );
    }

    let mut had_persist_failure = false;
    let mut pause_before_next = false;
    let mut batch_start = 0.0_f64;

    while batch_start < result.total {
        if pause_before_next && pause_ms > 0.0 {
            sleep(pause_ms).await;
        }
        if options.should_stop.as_ref().is_some_and(|stop| stop()) {
            result.stopped = true;
            break;
        }
        // `slice(start, start + size)`, then `start += size`.
        let from = batch_start as usize;
        let end = batch_start + batch_size;
        let to = if end.is_nan() {
            0
        } else {
            (end.trunc() as usize).min(all.len())
        };
        batch_start = end;

        let mut to_embed = Vec::new();
        for entry in all.get(from..to.max(from)).unwrap_or_default() {
            let Some(why) = re_embed_reason(ctx.config(), &entry.borrow()) else {
                result.skipped += 1.0;
                continue;
            };
            match why {
                ReEmbedReason::Histogram => result.hash_detected += 1.0,
                ReEmbedReason::Unknown => result.unknown_detected += 1.0,
                ReEmbedReason::Foreign => result.foreign_detected += 1.0,
            }
            to_embed.push(InFlightRow {
                entry: entry.clone(),
                version: row_version(entry),
                content: entry.borrow().base.content.clone(),
            });
        }

        pause_before_next = !to_embed.is_empty();
        let (embedded, failed) = start(embed_rows(ctx.clone(), to_embed)).await;
        result.skipped += failed;

        let mut to_persist = Vec::new();
        for item in embedded {
            if still_live(&ctx, &item.row) {
                to_persist.push(item);
            } else {
                result.skipped += 1.0;
                log!(
                    Debug,
                    "[AgentDB] Re-embed skipped a row deleted or rewritten while in flight",
                    "entryId" => id_of(&item.row)
                );
            }
        }

        if !to_persist.is_empty() && ctx.sqlite().connection().is_some() {
            let count = to_persist.len() as f64;
            if let Err(error) = persist_batch(&ctx, &to_persist) {
                had_persist_failure = true;
                result.skipped += count;
                log!(
                    Warn,
                    "[AgentDB] Failed to persist batch during re-embed",
                    "error" => error,
                    "batchSize" => count
                );
                continue;
            }

            let provenance = provider_provenance(ctx.config());
            for item in &to_persist {
                let mut entry = item.row.entry.borrow_mut();
                entry.base.embedding = Some(item.embedding.clone());
                entry.base.read_from.remove("embeddingProvenance");
                entry.state.embedding_provenance = Some(provenance.clone());
            }

            if let Some(store) = ctx.hnsw_store() {
                let mutex = ctx.write_mutex();
                let held = ctx.clone();
                let indexed = start(async move {
                    mutex
                        .with_lock(move || upsert_live(held, store, to_persist))
                        .await
                })
                .await;
                if let Err(error) = indexed {
                    log!(
                        Warn,
                        "[AgentDB] Failed to update HNSW during re-embed",
                        "error" => thrown(&error.name, &error.message),
                        "batchSize" => count
                    );
                }
            }

            result.migrated += count;
        }

        progress(
            quiet,
            format!(
                "[AgentDB] Re-embedding: {}/{} entries migrated",
                result.migrated, result.total
            ),
            &[],
        );
    }

    if result.stopped {
        progress(
            quiet,
            "[AgentDB] Re-embed pass stopped early; the next pass resumes with the rows left",
            &[("migrated", result.migrated), ("total", result.total)],
        );
        return Ok(result);
    }

    let counts = [
        ("migrated", result.migrated),
        ("total", result.total),
        ("skipped", result.skipped),
        ("hashDetected", result.hash_detected),
        ("unknownDetected", result.unknown_detected),
        ("foreignDetected", result.foreign_detected),
    ];
    if !had_persist_failure {
        start(set_migration_marker(MARKER_KEY, result.counts())).await?;
    } else if let Some(logger) = sb_log::logger() {
        let _ = logger.log(
            sb_log::Level::Warn,
            "[AgentDB] Re-embed finished with persistence failures; migration marker not set",
            Some(
                counts
                    .iter()
                    .map(|(k, v)| (*k, MetaValue::from(*v)))
                    .collect(),
            ),
        );
    }

    progress(
        quiet,
        "[AgentDB] Hash-to-real embedding scan complete",
        &counts,
    );
    Ok(result)
}
