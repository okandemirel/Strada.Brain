//! The worlds `W5-MEM2/record.ts` ran on the original, run on the port; every trace must be equal.

#![allow(clippy::unwrap_used, clippy::string_slice)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::memory_interface::*;
use sb_contracts::memory::unified::unified_memory_interface::*;
use sb_contracts::rag::types::VectorEntry;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::Level;
use sb_log::logger::{create_logger, get_log_ring_buffer};
use sb_memory::memory::unified::agentdb_memory::{AgentDbMemory, OpenStore};
use sb_memory::memory::unified::agentdb_retrieval::Hit;
use sb_memory::memory::unified::agentdb_sqlite::EntryRef;
use sb_memory::memory::unified::agentdb_tiering::decay_sweep;
use sb_memory::memory::unified::agentdb_vector::{
    MemoryVectorStore, ReEmbedOptions, SearchHit, StoreFuture, open_agent_db_hnsw_store,
};
use sb_memory::memory::unified::memory_store::AgentStore;
use sb_memory::memory::unified::session_summarizer::{
    SessionSummarizer, SessionSummary, SessionSummaryStore,
};
use sb_replay::{Case, Outcome, assert_replay};
use sb_retrieval::rag::hnsw::hnsw_vector_store::HnswStats;
use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;
use sb_sqlite::Db;

/// The pinned clock of the recording.
const NOW: f64 = 1_500_000_000_000.0;
const WINDOW: f64 = 1e10;

type Calls = Rc<RefCell<Vec<Value>>>;

fn s(text: &str) -> Value {
    Value::from(text)
}

fn n(number: f64) -> Value {
    Value::Number(number)
}

fn js(text: &JsString) -> Value {
    Value::String(text.clone())
}

fn arr(items: Vec<Value>) -> Value {
    Value::Array(items)
}

fn obj(members: Vec<(&str, Value)>) -> Value {
    let mut out = Object::new();
    for (key, value) in members {
        out.insert(key, value);
    }
    Value::Object(out)
}

fn maybe<T>(value: Option<T>, make: impl FnOnce(T) -> Value) -> Value {
    value.map_or(Value::Null, make)
}

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|x| **x != Value::Null)
}

fn js_of(v: &Value) -> JsString {
    v.as_str().cloned().unwrap_or_default()
}

fn text(v: &Value) -> String {
    js_of(v).to_string_lossy()
}

fn num(v: &Value) -> f64 {
    v.as_number().unwrap_or(f64::NAN)
}

fn opt_num(v: &Value, key: &str) -> Option<f64> {
    get(v, key).map(num)
}

fn opt_text(v: &Value, key: &str) -> Option<String> {
    get(v, key).map(text)
}

fn opt_flag(v: &Value, key: &str) -> Option<bool> {
    get(v, key).and_then(Value::as_bool)
}

fn texts(v: &Value, key: &str) -> Vec<JsString> {
    get(v, key)
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |a| a.iter().map(js_of).collect())
}

fn strings(items: &[String]) -> Value {
    arr(items.iter().map(|i| s(i)).collect())
}

/// The world with the recording's clock moved to this run's.
fn shifted(v: &Value, clock: f64) -> Value {
    match v {
        Value::Number(x) if (x - NOW).abs() < WINDOW => n(x - NOW + clock),
        Value::Array(a) => arr(a.iter().map(|x| shifted(x, clock)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), shifted(x, clock)))
                .collect(),
        ),
        _ => v.clone(),
    }
}

// --- masking, as record.ts does it ---------------------------------------------------------------

/// `text` with `dir` written as `<dir>`. What lies under it is compared with `/`, as the
/// recording has it: on Windows the product joins with `\`, as the original does there.
fn named(text: &str, dir: &str) -> String {
    let mut parts = text.split(dir);
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push_str("<dir>");
        let (below, rest) = match part.find([' ', '"', '\'']) {
            Some(end) => part.split_at(end),
            None => (part, ""),
        };
        match cfg!(windows) {
            true => out.push_str(&below.replace('\\', "/")),
            false => out.push_str(below),
        }
        out.push_str(rest);
    }
    out
}

struct Mask {
    clock: f64,
    dir: String,
    uuids: Vec<String>,
}

impl Mask {
    fn time(&self, x: f64) -> Option<String> {
        ((x - self.clock).abs() < WINDOW).then(|| format!("T{}", x - self.clock))
    }

    fn uuid_at(text: &[u8]) -> bool {
        text.len() >= 36
            && text[..36].iter().enumerate().all(|(i, c)| {
                if [8, 13, 18, 23].contains(&i) {
                    *c == b'-'
                } else {
                    c.is_ascii_digit() || (b'a'..=b'f').contains(c)
                }
            })
    }

    fn iso_at(text: &[u8]) -> bool {
        const SHAPE: &[u8] = b"0000-00-00T00:00:00.000Z";
        text.len() >= SHAPE.len()
            && SHAPE.iter().zip(text).all(|(want, c)| {
                if *want == b'0' {
                    c.is_ascii_digit()
                } else {
                    c == want
                }
            })
    }

    fn string(&mut self, value: &JsString) -> Value {
        // A lone surrogate stays as it is: none of what is masked holds one.
        let Ok(text) = String::from_utf16(value.units()) else {
            return Value::String(value.clone());
        };
        let text = if self.dir.is_empty() {
            text
        } else {
            named(&text, &self.dir)
        };
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            let rest = &bytes[i..];
            if Self::iso_at(rest) {
                out.extend_from_slice(b"<iso>");
                i += 24;
            } else if Self::uuid_at(rest) {
                let id = text[i..i + 36].to_owned();
                let at = self.uuids.iter().position(|u| *u == id).unwrap_or_else(|| {
                    self.uuids.push(id);
                    self.uuids.len() - 1
                });
                out.extend_from_slice(format!("<u{}>", at + 1).as_bytes());
                i += 36;
            } else if rest.len() >= 13 && rest[..13].iter().all(u8::is_ascii_digit) {
                let found: f64 = text[i..i + 13].parse().unwrap();
                match self.time(found) {
                    Some(masked) => out.extend_from_slice(masked.as_bytes()),
                    None => out.extend_from_slice(&rest[..13]),
                }
                i += 13;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        Value::from(String::from_utf8(out).unwrap())
    }

    fn walk(&mut self, v: &Value) -> Value {
        match v {
            Value::Number(x) => self.time(*x).map_or_else(|| n(*x), Value::from),
            Value::String(text) => self.string(text),
            Value::Array(a) => arr(a.iter().map(|x| self.walk(x)).collect()),
            Value::Object(o) => {
                let mut out = Object::new();
                for (k, x) in o.iter() {
                    if *x != Value::Undefined {
                        out.insert(k.clone(), self.walk(x));
                    }
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }
}

// --- logs ----------------------------------------------------------------------------------------

fn logs() {
    static DIR: std::sync::OnceLock<sb_replay::TempDir> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = sb_replay::TempDir::new().unwrap();
        create_logger("debug", &dir.join("replay.log")).unwrap();
        dir
    });
}

fn mark() -> String {
    static MARKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let mark = format!(
        "##mark {}",
        MARKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let _ = sb_log::logger()
        .unwrap()
        .log(Level::Debug, mark.as_str(), None);
    mark
}

fn lines_since(mark: &str) -> Vec<Value> {
    let ring = get_log_ring_buffer();
    let from = ring
        .iter()
        .position(|l| l.message.to_string_lossy() == mark)
        .map(|i| i + 1)
        .expect("the step logged more than the ring holds");
    // The vector store's own lines are unit W4-RET1's.
    ring[from..]
        .iter()
        .filter(|l| !l.message.to_string_lossy().starts_with("[HNSWVectorStore]"))
        .map(|line| {
            arr(vec![
                s("logline"),
                s(&format!("{:?}", line.level).to_lowercase()),
                js(&line.message),
                Value::Object(line.meta.clone().unwrap_or_default()),
            ])
        })
        .collect()
}

// --- the store's calls -----------------------------------------------------------------------------

/// The real store, noting what the memory asks of it.
struct Noted {
    store: Rc<dyn AgentStore>,
    calls: Calls,
}

impl Noted {
    fn note(&self, call: Vec<Value>) {
        self.calls.borrow_mut().push(arr(call));
    }
}

fn ids_of(entries: &[VectorEntry]) -> Value {
    arr(entries.iter().map(|e| s(&e.id)).collect())
}

impl MemoryVectorStore for Noted {
    fn has(&self, id: &str) -> bool {
        self.store.has(id)
    }
    fn upsert(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        self.note(vec![s("upsert"), ids_of(&entries)]);
        self.store.upsert(entries)
    }
    fn remove(&self, ids: Vec<String>) -> StoreFuture<()> {
        self.note(vec![s("remove"), strings(&ids)]);
        self.store.remove(ids)
    }
    fn search(&self, query: &[f64], top_k: f64) -> StoreFuture<Vec<SearchHit>> {
        self.note(vec![s("search"), n(top_k)]);
        self.store.search(query, top_k)
    }
    fn can_reset_dimensions(&self) -> bool {
        self.store.can_reset_dimensions()
    }
    fn reset_dimensions(&self, dimensions: f64) -> Result<(), AppError> {
        self.store.reset_dimensions(dimensions)
    }
    fn set_write_serializer(&self, mutex: Rc<HnswWriteMutex>) {
        self.store.set_write_serializer(mutex);
    }
}

impl AgentStore for Noted {
    fn replace_all(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        self.note(vec![s("replaceAll"), ids_of(&entries)]);
        self.store.replace_all(entries)
    }
    fn shutdown(&self) -> StoreFuture<()> {
        self.note(vec![s("shutdown")]);
        self.store.shutdown()
    }
    fn count(&self) -> Option<Result<f64, AppError>> {
        self.store.count()
    }
    fn dimensions(&self) -> Option<f64> {
        self.store.dimensions()
    }
    fn hnsw_stats(&self) -> Result<Option<HnswStats>, AppError> {
        // The measured time is the machine's: above 10 ms the memory calls the index unhealthy.
        let stats = self.store.hnsw_stats()?;
        Ok(stats.map(|stats| HnswStats {
            avg_search_time_ms: 0.0,
            ..stats
        }))
    }
}

// --- memory worlds -------------------------------------------------------------------------------

fn embed(dimensions: usize, text: &JsString) -> Vec<f64> {
    let size = if text.to_string_lossy().contains("wide") {
        dimensions + 2
    } else {
        dimensions
    };
    let mut v = vec![0.0; size];
    for unit in text.units() {
        v[usize::from(*unit) % size] += 1.0;
    }
    v[0] += 1.0;
    v
}

fn config_of(world: &Value, dir: &str, calls: &Calls) -> UnifiedMemoryConfig {
    let c = world.get("config").unwrap();
    let max = c.get("max").and_then(Value::as_array).unwrap();
    let dimensions = num(c.get("dimensions").unwrap());
    let mut config = UnifiedMemoryConfig {
        db_path: dir.to_owned(),
        dimensions,
        max_entries_per_tier: MaxEntriesPerTier {
            working: num(&max[0]),
            ephemeral: num(&max[1]),
            persistent: num(&max[2]),
        },
        enable_auto_tiering: opt_flag(c, "autoTiering").unwrap(),
        ephemeral_ttl_ms: num(c.get("ttl").unwrap()),
        ..default_memory_config()
    };
    if opt_flag(c, "provider") == Some(true) {
        config.embedding_provider_id = opt_text(c, "providerId");
        let calls = calls.clone();
        config.embedding_provider = Some(Rc::new(move |input: JsString| {
            calls.borrow_mut().push(arr(vec![s("embed"), js(&input)]));
            let outcome = if input.to_string_lossy().contains("boom") {
                Err(AppError::new("embed boom"))
            } else {
                Ok(embed(dimensions as usize, &input))
            };
            Box::pin(std::future::ready(outcome)) as LocalFuture<'static, _>
        }));
    }
    config
}

fn open_memory(world: &Value, dir: &str, calls: &Calls, db: &Db) -> AgentDbMemory {
    let memory = AgentDbMemory::new(config_of(world, dir, calls), db.clone());
    let calls = calls.clone();
    let open: OpenStore = Rc::new(move |path, config| {
        let calls = calls.clone();
        Box::pin(async move {
            let store = open_agent_db_hnsw_store(path, config).await?;
            Ok(Rc::new(Noted {
                store: Rc::new(store),
                calls,
            }) as Rc<dyn AgentStore>)
        })
    });
    memory.set_store_opener(open);
    memory
}

fn new_entry(spec: &Value) -> NewUnifiedEntry {
    NewUnifiedEntry {
        entry: NewMemoryEntry {
            content: js_of(spec.get("content").unwrap()),
            last_accessed_at: None,
            tags: texts(spec, "tags"),
            importance: MemoryImportance::from(text(spec.get("importance").unwrap()).as_str()),
            archived: opt_flag(spec, "archived").unwrap_or(false),
            embedding: None,
            metadata: get(spec, "metadata")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            chat_id: opt_text(spec, "chatId"),
            user_id: opt_text(spec, "userId"),
            project_id: opt_text(spec, "projectId"),
            shared: opt_flag(spec, "shared"),
            body: MemoryEntryBody::Other(opt_text(spec, "type")),
            read_from: Object::new(),
        },
        state: UnifiedState {
            embedding_provenance: None,
            domain: opt_text(spec, "domain"),
            tier: MemoryTier::from(text(spec.get("tier").unwrap()).as_str()),
            expires_at: None,
            importance_score: num(spec.get("importanceScore").unwrap()),
            decayed_at: None,
            persistent_origin: None,
            hnsw_index: None,
            version: None,
        },
        created_at: None,
    }
}

fn base_options(v: &Value) -> BaseRetrievalOptions {
    BaseRetrievalOptions {
        limit: opt_num(v, "limit"),
        min_score: opt_num(v, "minScore"),
        tags: get(v, "tags").map(|_| texts(v, "tags")),
        include_archived: opt_flag(v, "includeArchived"),
        ..BaseRetrievalOptions::default()
    }
}

fn semantic_options(v: &Value) -> UnifiedMemoryQuery {
    UnifiedMemoryQuery {
        base: base_options(v),
        tier: opt_text(v, "tier").map(|t| MemoryTier::from(t.as_str())),
        domain: opt_text(v, "domain"),
        min_importance: opt_num(v, "minImportance"),
        include_expired: opt_flag(v, "includeExpired"),
        use_mmr: opt_flag(v, "useMMR"),
        mmr_lambda: opt_num(v, "mmrLambda"),
        mode: opt_text(v, "mode").map(|m| match m.as_str() {
            "semantic" => SearchMode::Semantic,
            "hybrid" => SearchMode::Hybrid,
            _ => SearchMode::Fulltext,
        }),
        chat_id: opt_text(v, "chatId"),
        ..UnifiedMemoryQuery::default()
    }
}

fn retrieval_options(query: &JsString, v: &Value) -> RetrievalOptions {
    let mode = match opt_text(v, "mode").as_deref() {
        Some("semantic") => RetrievalMode::Semantic(SemanticMode {
            query: query.clone(),
            embedding: None,
        }),
        _ => RetrievalMode::Text(TextMode {
            query: query.clone(),
            use_tf_idf: None,
        }),
    };
    RetrievalOptions {
        base: base_options(v),
        mode,
    }
}

fn hits(found: &[Hit]) -> Value {
    arr(found
        .iter()
        .map(|h| {
            arr(vec![
                s(&h.entry.borrow().base.id),
                n(h.score),
                maybe(h.match_reason.as_ref(), js),
            ])
        })
        .collect())
}

fn brief(entry: &EntryRef) -> Value {
    let e = entry.borrow();
    arr(vec![
        s(&e.base.id),
        s(e.state.tier.as_str()),
        maybe(e.body.entry_type(), |t| s(t.as_str())),
        js(&e.base.content),
        n(e.base.access_count),
        n(e.state.importance_score),
        s(e.base.importance.as_str()),
        maybe(e.state.expires_at, n),
    ])
}

fn tier_members<T>(items: &[(MemoryTier, T)], make: impl Fn(&T) -> Value) -> Value {
    obj(items.iter().map(|(t, v)| (t.as_str(), make(v))).collect())
}

fn stats_value(stats: &UnifiedMemoryStats) -> Value {
    let (b, h, q, c) = (
        &stats.base,
        &stats.hnsw_stats,
        &stats.quantization_stats,
        &stats.cache_stats,
    );
    let mut members = vec![
        ("totalEntries", n(b.total_entries)),
        ("entriesByType", Value::Object(b.entries_by_type.clone())),
        (
            "entriesByImportance",
            Value::Object(b.entries_by_importance.clone()),
        ),
        ("conversationCount", n(b.conversation_count)),
        ("noteCount", n(b.note_count)),
        ("errorCount", n(b.error_count)),
        ("archivedCount", n(b.archived_count)),
        ("hasAnalysisCache", Value::Bool(b.has_analysis_cache)),
        ("storageSizeBytes", n(b.storage_size_bytes)),
    ];
    if let Some(at) = b.last_compacted_at {
        members.push(("lastCompactedAt", n(at)));
    }
    members.extend([
        ("averageQueryTimeMs", s("<timing>")),
        (
            "entriesByTier",
            tier_members(&stats.entries_by_tier, |v| n(*v)),
        ),
        (
            "hnswStats",
            obj(vec![
                ("indexedVectors", n(h.indexed_vectors)),
                ("dimensions", n(h.dimensions)),
                ("efConstruction", n(h.ef_construction)),
                ("M", n(h.m)),
                ("efSearch", n(h.ef_search)),
                ("maxElements", n(h.max_elements)),
                ("currentCount", n(h.current_count)),
                ("memoryUsedBytes", s("<bytes>")),
            ]),
        ),
        (
            "quantizationStats",
            obj(vec![
                ("type", s(q.r#type.as_str())),
                ("originalSizeBytes", n(q.original_size_bytes)),
                ("compressedSizeBytes", s("<bytes>")),
                ("compressionRatio", s("<bytes>")),
                ("bitsPerDimension", n(q.bits_per_dimension)),
            ]),
        ),
        ("performance", s("<timings>")),
        (
            "cacheStats",
            obj(vec![
                ("hits", n(c.hits)),
                ("misses", n(c.misses)),
                ("evictions", n(c.evictions)),
                ("currentSize", n(c.current_size)),
                ("maxSize", n(c.max_size)),
                ("hitRate", n(c.hit_rate)),
            ]),
        ),
        (
            "tierStats",
            tier_members(&stats.tier_stats, |t| {
                let mut members = vec![
                    ("tier", s(t.tier.as_str())),
                    ("entryCount", n(t.entry_count)),
                    ("maxEntries", n(t.max_entries)),
                ];
                if let Some(at) = t.oldest_entry_at {
                    members.push(("oldestEntryAt", n(at)));
                }
                if let Some(at) = t.newest_entry_at {
                    members.push(("newestEntryAt", n(at)));
                }
                members.push(("averageImportance", n(t.average_importance)));
                obj(members)
            }),
        ),
    ]);
    obj(members)
}

const MEMORIES: &str = "SELECT id, key, value, metadata, hex(embedding), created_at, updated_at FROM memories ORDER BY rowid";

fn dump(db: &Db, dir: &str) -> Value {
    table(db, dir, MEMORIES)
}

fn table(db: &Db, dir: &str, sql: &'static str) -> Value {
    let handle = db.open(&format!("{dir}/memory.db")).unwrap();
    let rows = db
        .with(&handle, move |c| sb_sqlite::all(c, sql, &[]))
        .unwrap();
    db.close(&handle).unwrap();
    arr(rows
        .iter()
        .map(|row| arr(row.iter().map(|(_, v)| v.clone()).collect()))
        .collect())
}

fn analysis(v: &Value) -> StradaProjectAnalysis {
    StradaProjectAnalysis {
        modules: Vec::new(),
        systems: Vec::new(),
        components: Vec::new(),
        services: Vec::new(),
        mediators: Vec::new(),
        controllers: Vec::new(),
        events: Vec::new(),
        dependencies: Vec::new(),
        asmdefs: Vec::new(),
        prefabs: Vec::new(),
        scenes: Vec::new(),
        cs_file_count: 0.0,
        analyzed_file_count: 0.0,
        skipped_files: Vec::new(),
        analyzed_at: num(v.get("analyzedAt").unwrap()),
    }
}

async fn memory_world(world: Value, mask_clock: f64) -> Value {
    let temp = sb_replay::TempDir::new().unwrap();
    let dir = sb_js::path::join(&[&temp.path(), "world"]);
    let calls: Calls = Rc::default();
    let db = Db::spawn().unwrap();
    let mut memory = open_memory(&world, &dir, &calls, &db);
    let mut ids: Vec<String> = Vec::new();
    let mut trace = Vec::new();

    for step in world.get("steps").and_then(Value::as_array).unwrap() {
        let step = step.as_array().unwrap();
        let op = text(&step[0]);
        let arg = |i: usize| step.get(i + 1).cloned().unwrap_or(Value::Null);
        let at = |i: f64| {
            ids.get(i as usize % ids.len().max(1))
                .cloned()
                .unwrap_or_else(|| "missing".to_owned())
        };
        calls.borrow_mut().clear();
        let marked = mark();
        let failed = |e: AppError| format!("{}: {}", e.name, e.message);
        let done = |()| Value::Null;
        let outcome: Result<Value, String> = match op.as_str() {
            "init" => {
                let m = memory.clone();
                sb_rt::start(async move { m.initialize().await })
                    .await
                    .map(done)
                    .map_err(failed)
            }
            "shutdown" => {
                let m = memory.clone();
                sb_rt::start(async move { m.shutdown().await })
                    .await
                    .map(done)
                    .map_err(failed)
            }
            "reopen" => {
                memory = open_memory(&world, &dir, &calls, &db);
                let m = memory.clone();
                sb_rt::start(async move { m.initialize().await })
                    .await
                    .map(done)
                    .map_err(failed)
            }
            "store" => {
                let m = memory.clone();
                let entry = new_entry(&arg(0));
                sb_rt::start(async move { m.store_entry(entry).await })
                    .await
                    .map(|entry| {
                        ids.push(entry.borrow().base.id.clone());
                        let first = brief(&entry);
                        let e = entry.borrow();
                        arr(vec![
                            first,
                            maybe(e.base.chat_id.as_deref(), s),
                            maybe(e.base.user_id.as_deref(), s),
                            maybe(e.base.project_id.as_deref(), s),
                            maybe(e.base.shared, Value::Bool),
                            maybe(e.state.hnsw_index, n),
                            maybe(e.state.embedding_provenance.as_deref(), s),
                        ])
                    })
                    .map_err(failed)
            }
            "retrieve" => {
                let query = js_of(&arg(0));
                let options = retrieval_options(&query, &arg(1));
                memory
                    .retrieve(&query, &options)
                    .await
                    .map(|f| hits(&f))
                    .map_err(failed)
            }
            "semantic" => memory
                .retrieve_semantic(&js_of(&arg(0)), semantic_options(&arg(1)))
                .await
                .map(|f| hits(&f))
                .map_err(failed),
            "hybrid" => {
                let v = arg(1);
                let options = HybridOptions {
                    semantic_weight: opt_num(&v, "semanticWeight"),
                    tier: opt_text(&v, "tier").map(|t| MemoryTier::from(t.as_str())),
                    limit: opt_num(&v, "limit"),
                    use_mmr: opt_flag(&v, "useMMR"),
                    scope: None,
                };
                Ok(hits(
                    &memory.retrieve_hybrid(&js_of(&arg(0)), Some(options)).await,
                ))
            }
            "tier" => {
                let limit = arg(1).as_number();
                let found = memory
                    .get_by_tier(MemoryTier::from(text(&arg(0)).as_str()), limit)
                    .await;
                Ok(arr(found.iter().map(brief).collect()))
            }
            "promote" => memory
                .promote_entry(&at(num(&arg(0))), MemoryTier::from(text(&arg(1)).as_str()))
                .await
                .map(|e| brief(&e))
                .map_err(failed),
            "demote" => memory
                .demote_entry(&at(num(&arg(0))), MemoryTier::from(text(&arg(1)).as_str()))
                .await
                .map(|e| brief(&e))
                .map_err(failed),
            "cleanup" => {
                let m = memory.clone();
                sb_rt::start(async move { m.cleanup_expired().await })
                    .await
                    .map(n)
                    .map_err(failed)
            }
            "stats" => memory.get_stats().map(|s| stats_value(&s)).map_err(failed),
            "health" => memory
                .get_index_health()
                .map(|h| {
                    obj(vec![
                        ("isHealthy", Value::Bool(h.is_healthy)),
                        ("issues", arr(h.issues.iter().map(js).collect())),
                        ("fillRatio", n(h.fill_ratio)),
                        ("averageConnections", n(h.average_connections)),
                        ("fragmentationRatio", n(h.fragmentation_ratio)),
                    ])
                })
                .map_err(failed),
            "cache" => {
                let m = memory.clone();
                let (path, found) = (text(&arg(0)), analysis(&arg(1)));
                sb_rt::start(async move { m.cache_analysis(found, &path).await })
                    .await
                    .map(done)
                    .map_err(failed)
            }
            "cached" => {
                let found = memory
                    .get_cached_analysis(&text(&arg(0)), arg(1).as_number())
                    .await;
                Ok(maybe(found, |a| n(a.analyzed_at)))
            }
            "rebuild" => {
                let m = memory.clone();
                sb_rt::start(async move { m.rebuild_index(Vec::new()).await })
                    .await
                    .map(done)
                    .map_err(failed)
            }
            "awaiting" => Ok(n(memory.count_entries_awaiting_re_embed())),
            "reembed" => {
                let m = memory.clone();
                let options = ReEmbedOptions {
                    batch_size: Some(num(&arg(0))),
                    pause_ms: Some(0.0),
                    ..ReEmbedOptions::default()
                };
                sb_rt::start(async move { m.re_embed_hash_entries(options).await })
                    .await
                    .map(|r| {
                        obj(vec![
                            ("migrated", n(r.migrated)),
                            ("total", n(r.total)),
                            ("skipped", n(r.skipped)),
                            ("hashDetected", n(r.hash_detected)),
                            ("unknownDetected", n(r.unknown_detected)),
                            ("foreignDetected", n(r.foreign_detected)),
                        ])
                    })
                    .map_err(failed)
            }
            "marker_has" => Ok(Value::Bool(
                memory.has_migration_marker(&text(&arg(0))).await,
            )),
            "marker_set" => {
                let metadata = arg(1).as_object().cloned();
                memory.set_migration_marker(&text(&arg(0)), metadata).await;
                Ok(Value::Null)
            }
            "sweep" => memory
                .run_auto_tiering_sweep(num(&arg(0)), num(&arg(1)))
                .await
                .map(done)
                .map_err(failed),
            "decay_config" => {
                let v = arg(0);
                let lambdas = v.get("lambdas").unwrap();
                memory.set_decay_config(MemoryDecayConfig {
                    enabled: opt_flag(&v, "enabled").unwrap(),
                    lambdas: DecayLambdas {
                        working: num(lambdas.get("working").unwrap()),
                        ephemeral: num(lambdas.get("ephemeral").unwrap()),
                        persistent: num(lambdas.get("persistent").unwrap()),
                    },
                    exempt_domains: texts(&v, "exemptDomains")
                        .iter()
                        .map(JsString::to_string_lossy)
                        .collect(),
                    timeout_ms: num(v.get("timeoutMs").unwrap()),
                });
                Ok(Value::Null)
            }
            "decay" => {
                decay_sweep(&memory);
                Ok(Value::Null)
            }
            "decay_stats" => {
                let d = memory.get_decay_stats();
                let tiers = obj(d
                    .tiers
                    .iter()
                    .map(|(tier, t)| {
                        (
                            tier.as_str(),
                            obj(vec![
                                ("entries", n(t.entries)),
                                ("avgScore", n(t.avg_score)),
                                ("atFloor", n(t.at_floor)),
                                ("lambda", n(t.lambda)),
                            ]),
                        )
                    })
                    .collect());
                Ok(obj(vec![
                    ("enabled", Value::Bool(d.enabled)),
                    ("tiers", tiers),
                    ("exemptDomains", strings(&d.exempt_domains)),
                    ("totalExempt", n(d.total_exempt)),
                ]))
            }
            "advance" => {
                // A timer longer than 2^31 ms fires at once, so the clock moves in parts.
                let mut left = num(&arg(0));
                while left > 0.0 {
                    let part = left.min(1e9);
                    sb_rt::sleep(part).await;
                    left -= part;
                }
                Ok(Value::Null)
            }
            "dump" => Ok(dump(&db, &dir)),
            "seed" => {
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::copy(fixtures().join("db/memory.db"), format!("{dir}/memory.db")).unwrap();
                Ok(Value::Null)
            }
            "patterns" => Ok(table(&db, &dir, "SELECT * FROM patterns")),
            other => panic!("no op {other}"),
        };
        sb_rt::set_immediate().await;
        trace.extend(lines_since(&marked));
        trace.extend(calls.borrow().iter().cloned());
        trace.push(match outcome {
            Ok(value) => arr(vec![s(&op), s("ok"), value]),
            Err(error) => arr(vec![s(&op), s("err"), s(&error)]),
        });
    }
    let m = memory.clone();
    sb_rt::start(async move { m.shutdown().await })
        .await
        .unwrap();
    let mut mask = Mask {
        clock: mask_clock,
        dir,
        uuids: Vec::new(),
    };
    mask.walk(&arr(trace))
}

// --- the session summarizer ----------------------------------------------------------------------

struct Provider {
    reply: Option<JsString>,
    calls: Calls,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Provider {
    fn name(&self) -> String {
        "fake".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    async fn chat(
        &self,
        system: &JsString,
        messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let messages = messages
            .iter()
            .map(|m| {
                let content = match m {
                    ConversationMessage::User(UserMessage {
                        content: UserContent::Text(text),
                    }) => text,
                    ConversationMessage::Assistant(a) => &a.content,
                    ConversationMessage::User(_) => panic!("blocks"),
                };
                arr(vec![s(m.role()), js(content)])
            })
            .collect();
        self.calls
            .borrow_mut()
            .push(arr(vec![s("chat"), js(system), arr(messages)]));
        let Some(text) = self.reply.clone() else {
            return Err(AppError::new("provider down"));
        };
        Ok(ProviderResponse {
            text,
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage {
                input_tokens: 1.0,
                output_tokens: 1.0,
                total_tokens: 2.0,
                ..TokenUsage::default()
            }),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

struct Summaries(Calls);

impl SessionSummaryStore for Summaries {
    fn update_session_summary(
        &self,
        scope_key: &str,
        summary: &JsString,
        open_items: &[Value],
        topics: &[Value],
    ) -> Result<(), AppError> {
        self.0.borrow_mut().push(arr(vec![
            s("update"),
            s(scope_key),
            js(summary),
            arr(open_items.to_vec()),
            arr(topics.to_vec()),
        ]));
        Ok(())
    }
}

fn message(v: &Value) -> ConversationMessage {
    let content = js_of(v.get("content").unwrap());
    if text(v.get("role").unwrap()) == "user" {
        ConversationMessage::User(UserMessage {
            content: UserContent::Text(content),
        })
    } else {
        ConversationMessage::Assistant(AssistantMessage {
            content,
            tool_calls: None,
            stop_reason: None,
        })
    }
}

fn summary_value(found: &SessionSummary) -> Value {
    obj(vec![
        ("summary", js(&found.summary)),
        ("keyDecisions", arr(found.key_decisions.clone())),
        ("openItems", arr(found.open_items.clone())),
        ("topics", arr(found.topics.clone())),
    ])
}

async fn summary_world(input: Value, mask_clock: f64) -> Value {
    let calls: Calls = Rc::default();
    let provider = Rc::new(Provider {
        reply: get(&input, "reply").map(js_of),
        calls: calls.clone(),
    });
    let summarizer = SessionSummarizer::new(provider, Rc::new(Summaries(calls.clone())));
    let messages: Vec<ConversationMessage> = input
        .get("messages")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(message)
        .collect();
    let marked = mark();
    if opt_flag(&input, "profile") == Some(true) {
        let (s, m) = (summarizer.clone(), messages.clone());
        sb_rt::start(async move { s.summarize_and_update_profile("chat-a".to_owned(), m).await })
            .await;
    }
    let found = summarizer.summarize("chat-a", messages).await;
    let mut trace = calls.borrow().clone();
    trace.extend(lines_since(&marked).into_iter().filter(|line| {
        line.as_array()
            .is_some_and(|l| text(&l[2]).starts_with("[Session"))
    }));
    trace.push(arr(vec![s("ok"), summary_value(&found)]));
    Mask {
        clock: mask_clock,
        dir: String::new(),
        uuids: Vec::new(),
    }
    .walk(&arr(trace))
}

fn run_case(case: &Case) -> Outcome {
    logs();
    let (op, input) = (case.op.clone(), case.input.clone());
    let value = sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let clock = sb_rt::date_now();
        let world = shifted(&input, clock);
        match op.as_str() {
            "memory" => memory_world(world, clock).await,
            "summary" => summary_world(world, clock).await,
            other => panic!("no world {other}"),
        }
    })
    .unwrap();
    Outcome::Ok(value)
}

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-memory/W5-MEM2")
}

#[test]
fn replays_the_recorded_worlds() {
    for name in ["cases.json", "heldout.json"] {
        if sb_replay::exists(fixtures().join(name)) {
            let report = assert_replay(&fixtures().join(name), run_case);
            eprintln!("{name}: {report}");
        }
    }
}
