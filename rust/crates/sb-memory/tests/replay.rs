//! The worlds `record.ts` ran on the original, run on the port; every trace must be equal.

// The slices of `Mask` are cut at ASCII matches.
#![allow(clippy::unwrap_used, clippy::string_slice)]

mod replay_odd;

use replay_odd::{js_texts, owner_of};

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sb_contracts::memory::memory_interface::{
    MemoryEntryBase, MemoryEntryBody, MemoryImportance, MemoryScope,
};
use sb_contracts::memory::unified::unified_memory_interface::{
    EmbeddingBatchFn, EmbeddingFn, MaxEntriesPerTier, MemoryTier, UnifiedMemoryConfig,
    UnifiedMemoryEntry, UnifiedState, default_memory_config,
};
use sb_contracts::rag::types::{ChunkBody, VectorEntry};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::Level;
use sb_log::logger::{create_logger, get_log_ring_buffer};
use sb_memory::memory::retrieval_filters::*;
use sb_memory::memory::text_index::*;
use sb_memory::memory::unified::agentdb_sqlite::*;
use sb_memory::memory::unified::agentdb_vector::*;
use sb_memory::memory::unified::consolidation_engine::*;
use sb_memory::memory::unified::consolidation_types::*;
use sb_memory::memory::unified::task_execution_store::*;
use sb_memory::memory::unified::user_profile_store::*;
use sb_replay::{Case, Outcome, assert_replay};
use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;
use sb_rt::{AbortController, AbortReason};
use sb_sqlite::{Db, Handle};

/// The pinned clock of the recording, and the base of the times in its database files.
const NOW: f64 = 1_500_000_000_000.0;
const FILE: f64 = 1_400_000_000_000.0;
const WINDOW: f64 = 1e10;

type Trace = Rc<RefCell<Vec<Value>>>;

fn ready<T: 'static>(value: T) -> LocalFuture<'static, T> {
    Box::pin(std::future::ready(value))
}

fn arr(items: Vec<Value>) -> Value {
    Value::Array(items)
}

fn s(text: &str) -> Value {
    Value::from(text)
}

fn js(text: &JsString) -> Value {
    Value::String(text.clone())
}

fn n(number: f64) -> Value {
    Value::Number(number)
}

fn maybe<T>(value: Option<T>, make: impl FnOnce(T) -> Value) -> Value {
    value.map_or(Value::Null, make)
}

fn strings<T: AsRef<str>>(items: &[T]) -> Value {
    arr(items.iter().map(|i| s(i.as_ref())).collect())
}

fn numbers(items: &[f64]) -> Value {
    arr(items.iter().map(|v| n(*v)).collect())
}

/// An object; a `None` member is left out, as `undefined` is.
fn obj(members: Vec<(&str, Option<Value>)>) -> Value {
    let mut out = Object::new();
    for (key, value) in members {
        if let Some(value) = value {
            out.insert(key, value);
        }
    }
    Value::Object(out)
}

// --- reading a world ---------------------------------------------------------------------------

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|x| **x != Value::Null)
}

fn text(v: &Value) -> String {
    v.as_str()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn opt_text(v: &Value, key: &str) -> Option<String> {
    get(v, key).map(text)
}

fn num(v: &Value) -> f64 {
    v.as_number().unwrap_or(f64::NAN)
}

fn opt_num(v: &Value, key: &str) -> Option<f64> {
    get(v, key).map(num)
}

fn flag(v: &Value, key: &str) -> bool {
    get(v, key).and_then(Value::as_bool).unwrap_or(false)
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    get(v, key).and_then(Value::as_array).map_or(&[], |a| a)
}

fn floats(v: &Value) -> Vec<f64> {
    v.as_array()
        .map_or_else(Vec::new, |a| a.iter().map(num).collect())
}

fn texts(v: &Value) -> Vec<String> {
    v.as_array()
        .map_or_else(Vec::new, |a| a.iter().map(text).collect())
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

struct Mask {
    clock: f64,
    uuids: Vec<String>,
}

impl Mask {
    fn time(&self, x: f64) -> Option<String> {
        if (x - self.clock).abs() < WINDOW {
            Some(format!("T{}", x - self.clock))
        } else if (x - FILE).abs() < WINDOW {
            Some(format!("F{}", x - FILE))
        } else {
            None
        }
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

    fn string(&mut self, value: &JsString) -> Value {
        // A lone surrogate stays as it is: none of what is masked holds one.
        let Ok(mut text) = String::from_utf16(value.units()) else {
            return Value::String(value.clone());
        };
        // Windows joins the folder and the name with `\`.
        if cfg!(windows) {
            text = text.replace("\\memory.db", "/memory.db");
        }
        if let Some(end) = text.find("/memory.db") {
            let start = text[..end].rfind([' ', '"', '\'']).map_or(0, |i| i + 1);
            text.replace_range(start..end, "<db>");
        }
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            let rest = &bytes[i..];
            if rest.starts_with(b"idlink_") && rest.len() >= 29 {
                out.extend_from_slice(b"idlink_<id>");
                i += 29;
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

fn level_name(level: Level) -> Value {
    Value::from(format!("{level:?}").to_lowercase())
}

/// Runs one step and appends what the modules logged during it.
async fn step(trace: &Trace, name: &str, call: impl Future<Output = Result<Value, String>>) {
    static MARKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let mark = format!(
        "##mark {}",
        MARKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let _ = sb_log::logger()
        .unwrap()
        .log(Level::Debug, mark.as_str(), None);
    let outcome = call.await;
    let ring = get_log_ring_buffer();
    let from = ring
        .iter()
        .position(|l| l.message.to_string_lossy() == mark)
        .map_or(0, |i| i + 1);
    let mut trace = trace.borrow_mut();
    for line in &ring[from..] {
        trace.push(arr(vec![
            s("logline"),
            level_name(line.level),
            js(&line.message),
            Value::Object(line.meta.clone().unwrap_or_default()),
        ]));
    }
    trace.push(match outcome {
        Ok(value) => arr(vec![s(name), s("ok"), value]),
        Err(error) => arr(vec![s(name), s("err"), s(&error)]),
    });
}

// --- entries and tables --------------------------------------------------------------------------

fn entry_of(spec: &Value, clock: f64) -> UnifiedMemoryEntry {
    UnifiedMemoryEntry {
        base: MemoryEntryBase {
            id: text(spec.get("id").unwrap()),
            content: spec.get("content").and_then(Value::as_str).unwrap().clone(),
            created_at: clock - opt_num(spec, "age").unwrap_or(100_000.0),
            last_accessed_at: Some(clock - 5.0),
            access_count: opt_num(spec, "accessCount").unwrap_or(0.0),
            tags: list(spec, "tags")
                .iter()
                .filter_map(|t| t.as_str().cloned())
                .collect(),
            importance: MemoryImportance::from(
                opt_text(spec, "importance").as_deref().unwrap_or("medium"),
            ),
            archived: false,
            embedding: Some(spec.get("embedding").map_or_else(Vec::new, floats)),
            metadata: get(spec, "metadata")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            chat_id: opt_text(spec, "chatId"),
            user_id: opt_text(spec, "userId"),
            project_id: opt_text(spec, "projectId"),
            shared: get(spec, "shared").and_then(Value::as_bool),
            unified: None,
            read_from: Object::new(),
        },
        state: UnifiedState {
            embedding_provenance: opt_text(spec, "prov"),
            domain: opt_text(spec, "domain"),
            tier: MemoryTier::from(opt_text(spec, "tier").as_deref().unwrap_or("ephemeral")),
            expires_at: None,
            importance_score: opt_num(spec, "score").unwrap_or(0.5),
            decayed_at: None,
            persistent_origin: None,
            hnsw_index: None,
            version: Some(opt_num(spec, "version").unwrap_or(1.0)),
        },
        body: MemoryEntryBody::Other(Some(
            opt_text(spec, "type").unwrap_or_else(|| "note".to_owned()),
        )),
    }
}

fn dump_entry(e: &UnifiedMemoryEntry) -> Value {
    let (base, state) = (&e.base, &e.state);
    let kind = match &e.body {
        MemoryEntryBody::Other(kind) => maybe(kind.as_deref(), s),
        other => panic!("{other:?}"),
    };
    let fields: Vec<(&str, Value)> = vec![
        ("id", s(&base.id)),
        ("content", js(&base.content)),
        ("type", kind),
        ("tier", s(state.tier.as_str())),
        ("domain", maybe(state.domain.as_deref(), s)),
        ("importance", s(base.importance.as_str())),
        ("importanceScore", n(state.importance_score)),
        ("embedding", maybe(base.embedding.as_deref(), numbers)),
        (
            "embeddingProvenance",
            maybe(state.embedding_provenance.as_deref(), s),
        ),
        ("createdAt", n(base.created_at)),
        ("lastAccessedAt", maybe(base.last_accessed_at, n)),
        ("accessCount", n(base.access_count)),
        ("tags", arr(base.tags.iter().map(js).collect())),
        ("archived", Value::Bool(base.archived)),
        ("metadata", Value::Object(base.metadata.clone())),
        ("chatId", maybe(base.chat_id.as_deref(), s)),
        ("userId", maybe(base.user_id.as_deref(), s)),
        ("projectId", maybe(base.project_id.as_deref(), s)),
        ("shared", maybe(base.shared, Value::Bool)),
        ("version", maybe(state.version, n)),
        ("hnswIndex", maybe(state.hnsw_index, n)),
        ("expiresAt", maybe(state.expires_at, n)),
        ("decayedAt", maybe(state.decayed_at, n)),
    ];
    arr(fields
        .into_iter()
        .map(|(name, typed)| match base.read_from.get(name) {
            // `entry[name] ?? null`, as the recording writes it.
            Some(Value::Undefined) => Value::Null,
            read => read.cloned().unwrap_or(typed),
        })
        .collect())
}

fn dump_entries(entries: &SharedEntries) -> Value {
    arr(entries
        .borrow()
        .values()
        .iter()
        .map(|e| dump_entry(&e.borrow()))
        .collect())
}

fn rows(db: &Db, handle: &Handle, sql: &'static str) -> Value {
    let found = db
        .with(handle, move |c| sb_sqlite::all(c, sql, &[]))
        .unwrap();
    arr(found
        .iter()
        .map(|row| arr(row.iter().map(|(_, v)| v.clone()).collect()))
        .collect())
}

const MEMORIES: &str = "SELECT id, key, value, metadata, hex(embedding), created_at, updated_at, consolidated_into, consolidated_at FROM memories ORDER BY rowid";

fn open(specs: &[Value], clock: f64) -> AgentDbSqliteContext {
    let db = Db::spawn().unwrap();
    let handle = db.open(":memory:").unwrap();
    db.with(&handle, |c| {
        sb_sqlite::exec(c, MEMORY_SCHEMA_SQL)?;
        ensure_consolidation_columns(c)
    })
    .unwrap();
    let ctx = AgentDbSqliteContext::new(db, "/nonexistent-sb-memory");
    *ctx.sqlite_db.borrow_mut() = Some(handle);
    prepare_sqlite_statements(&ctx).unwrap();
    for spec in specs {
        let entry = entry_of(spec, clock);
        let id = entry.base.id.clone();
        let entry = entry_ref(entry);
        ctx.entries.borrow_mut().set(&id, entry.clone());
        persist_entry(&ctx, &entry).unwrap();
    }
    ctx
}

fn vector_trace(v: &VectorEntry) -> Value {
    let ChunkBody::Code(code) = &v.chunk.body else {
        panic!("not a code chunk");
    };
    arr(vec![
        s(&v.id),
        numbers(&v.vector),
        s(&v.chunk.base.id),
        js(&v.chunk.base.content),
        s(&v.chunk.base.file_path),
        s(code.kind.as_str()),
        s(&code.language),
        n(v.chunk.base.indexed_at),
        n(v.added_at),
        n(v.access_count),
    ])
}

// --- consolidation worlds --------------------------------------------------------------------

struct Store {
    trace: Trace,
    neighbors: Vec<Value>,
    removes: Cell<usize>,
    upserts: Cell<usize>,
    fail_remove: Vec<f64>,
    fail_upsert: Vec<f64>,
}

impl MemoryVectorStore for Store {
    fn has(&self, _id: &str) -> bool {
        false
    }
    fn search(&self, query: &[f64], top_k: f64) -> StoreFuture<Vec<SearchHit>> {
        let wanted = json::stringify(&numbers(query)).unwrap();
        let found = self
            .neighbors
            .iter()
            .filter_map(Value::as_array)
            .find(|pair| json::stringify(&pair[0]).unwrap() == wanted);
        self.trace
            .borrow_mut()
            .push(arr(vec![s("search"), numbers(query), n(top_k)]));
        let hits = found
            .and_then(|pair| pair[1].as_array())
            .map_or_else(Vec::new, |hits| {
                hits.iter()
                    .filter_map(Value::as_array)
                    .map(|h| SearchHit {
                        id: text(&h[0]),
                        score: num(&h[1]),
                    })
                    .collect()
            });
        ready(Ok(hits))
    }
    fn remove(&self, ids: Vec<String>) -> StoreFuture<()> {
        self.trace
            .borrow_mut()
            .push(arr(vec![s("remove"), strings(&ids)]));
        let at = self.removes.replace(self.removes.get() + 1);
        ready(if self.fail_remove.contains(&(at as f64)) {
            Err(AppError::new("remove failed"))
        } else {
            Ok(())
        })
    }
    fn upsert(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        self.trace.borrow_mut().push(arr(vec![
            s("upsert"),
            arr(entries.iter().map(vector_trace).collect()),
        ]));
        let at = self.upserts.replace(self.upserts.get() + 1);
        ready(if self.fail_upsert.contains(&(at as f64)) {
            Err(AppError::new("upsert failed"))
        } else {
            Ok(())
        })
    }
    fn can_reset_dimensions(&self) -> bool {
        false
    }
    fn reset_dimensions(&self, _dimensions: f64) -> Result<(), AppError> {
        Ok(())
    }
    fn set_write_serializer(&self, _mutex: Rc<HnswWriteMutex>) {}
}

struct Traced(Trace);

impl ConsolidationLogger for Traced {
    fn log(&self, level: Level, message: &str, meta: Object) {
        self.0.borrow_mut().push(arr(vec![
            s("log"),
            level_name(level),
            s(message),
            Value::Object(meta),
        ]));
    }
}

impl ConsolidationEmitter for Traced {
    fn emit(&self, event: &str, payload: Object) {
        self.0
            .borrow_mut()
            .push(arr(vec![s("event"), s(event), Value::Object(payload)]));
    }
}

fn cluster_value(c: &MemoryCluster) -> Value {
    obj(vec![
        ("seedId", Some(s(&c.seed_id))),
        ("memberIds", Some(strings(&c.member_ids))),
        ("avgSimilarity", Some(n(c.avg_similarity))),
        ("tier", Some(s(c.tier.as_str()))),
    ])
}

fn stats_value(stats: &ConsolidationStats) -> Value {
    let mut tiers = Object::new();
    for (tier, counts) in &stats.per_tier {
        tiers.insert(
            tier.as_str(),
            obj(vec![
                ("clustered", Some(n(counts.clustered))),
                ("pending", Some(n(counts.pending))),
                ("total", Some(n(counts.total))),
            ]),
        );
    }
    obj(vec![
        ("perTier", Some(Value::Object(tiers))),
        ("lifetimeSavings", Some(n(stats.lifetime_savings))),
        ("totalRuns", Some(n(stats.total_runs))),
        ("totalCostUsd", Some(n(stats.total_cost_usd))),
    ])
}

async fn consolidate(world: Value, clock: f64) -> Vec<Value> {
    let world = &world;
    let trace: Trace = Rc::default();
    let ctx = open(list(world, "entries"), clock);
    let handle = ctx.connection().unwrap();
    let index = Rc::new(RefCell::new(TextIndex::new()));
    for e in ctx.entries.borrow().values() {
        let content = e.borrow().base.content.to_string_lossy();
        index.borrow_mut().add_document(&extract_terms(&content));
    }
    let controller = Rc::new(RefCell::new(AbortController::new()));

    let embeddings = RefCell::new(list(world, "embed").to_vec().into_iter());
    let t = trace.clone();
    let generate: EmbeddingFn = Rc::new(move |input| {
        t.borrow_mut().push(arr(vec![s("embed"), js(&input)]));
        let next = embeddings.borrow_mut().next();
        ready(match next {
            Some(next) => match opt_text(&next, "error") {
                Some(error) => Err(AppError::new(error)),
                None => Ok(floats(next.get("vector").unwrap())),
            },
            None => Ok(vec![0.5, 0.25, 0.125, 0.0625]),
        })
    });
    let answers = RefCell::new(list(world, "llm").to_vec().into_iter());
    let (t, entries, abort) = (trace.clone(), ctx.entries.clone(), controller.clone());
    let summarize: SummarizeFn = Rc::new(move |contents: Vec<JsString>| {
        t.borrow_mut()
            .push(arr(vec![s("llm"), arr(contents.iter().map(js).collect())]));
        let next = answers.borrow_mut().next().unwrap_or_else(|| {
            obj(vec![
                (
                    "summary",
                    Some(Value::from(format!("summary of {}", contents.len()))),
                ),
                ("cost", Some(n(0.001))),
            ])
        });
        if let Some(id) = opt_text(&next, "delete") {
            entries.borrow_mut().delete(&id);
        }
        if let Some(e) = opt_text(&next, "rewrite").and_then(|id| entries.borrow().get(&id)) {
            let mut e = e.borrow_mut();
            let mut units = e.base.content.units().to_vec();
            units.extend(" rewritten".encode_utf16());
            e.base.content = JsString::from_units(units);
        }
        if let Some(e) = opt_text(&next, "bump").and_then(|id| entries.borrow().get(&id)) {
            let mut e = e.borrow_mut();
            e.state.version = e.state.version.map(|v| v + 1.0);
        }
        if flag(&next, "abort") {
            abort.borrow().abort(AbortReason::Aborted);
        }
        ready(match opt_text(&next, "error") {
            Some(error) => Err(AppError::new(error)),
            None => Ok(SummarizeResult {
                summary: next.get("summary").and_then(Value::as_str).unwrap().clone(),
                cost: num(next.get("cost").unwrap()),
                model: "model-a".to_owned(),
            }),
        })
    });

    let store = Rc::new(Store {
        trace: trace.clone(),
        neighbors: list(world, "neighbors").to_vec(),
        removes: Cell::new(0),
        upserts: Cell::new(0),
        fail_remove: floats(world.get("failRemove").unwrap()),
        fail_upsert: floats(world.get("failUpsert").unwrap()),
    });
    let config = world.get("config").unwrap();
    let mutex = flag(world, "mutex").then(|| Rc::new(HnswWriteMutex::new()));
    let sink = Rc::new(Traced(trace.clone()));
    let (db, entries) = (ctx.db.clone(), ctx.entries.clone());
    let (opened, with_index, held) = (handle.clone(), flag(world, "index"), index.clone());
    let exempt = texts(world.get("exempt").unwrap());
    let config = ConsolidationConfig {
        enabled: true,
        idle_minutes: 5.0,
        model_tier: "fast".to_owned(),
        threshold: num(config.get("threshold").unwrap()),
        batch_size: num(config.get("batchSize").unwrap()),
        min_cluster_size: num(config.get("minClusterSize").unwrap()),
        max_depth: num(config.get("maxDepth").unwrap()),
        min_age_ms: num(config.get("minAgeMs").unwrap()),
    };
    let build = move || {
        MemoryConsolidationEngine::new(ConsolidationEngineOptions {
            db: db.clone(),
            sqlite_db: opened.clone(),
            entries: entries.clone(),
            hnsw_store: store.clone(),
            hnsw_write_mutex: mutex.clone(),
            text_index: with_index.then(|| held.clone() as Rc<dyn TextIndexContract>),
            config: config.clone(),
            generate_embedding: generate.clone(),
            summarize_with_llm: summarize.clone(),
            event_emitter: sink.clone(),
            logger: sink.clone(),
            exempt_domains: exempt.clone(),
        })
    };
    let engine: Rc<RefCell<Option<Rc<MemoryConsolidationEngine>>>> = Rc::default();
    step(&trace, "new", async {
        *engine.borrow_mut() = Some(build().map_err(|e| e.thrown())?);
        Ok(Value::Null)
    })
    .await;

    let mut last: Vec<(&str, String)> = Vec::new();
    for action in list(world, "actions") {
        let action = action.as_array().unwrap();
        let name = text(&action[0]);
        let arg = action.get(1).cloned().unwrap_or_default();
        step(&trace, &name, async {
            let current = engine.borrow().clone().unwrap();
            match name.as_str() {
                "find" => {
                    let tier = MemoryTier::from(text(&arg).as_str());
                    current
                        .find_clusters(tier)
                        .await
                        .map(|c| arr(c.iter().map(cluster_value).collect()))
                }
                "preview" => current.preview().await.map(|p| {
                    obj(vec![
                        (
                            "clusters",
                            Some(arr(p.clusters.iter().map(cluster_value).collect())),
                        ),
                        (
                            "estimatedCostPerCluster",
                            Some(n(p.estimated_cost_per_cluster)),
                        ),
                        ("totalEstimatedCost", Some(n(p.total_estimated_cost))),
                    ])
                }),
                "run" => {
                    *controller.borrow_mut() = AbortController::new();
                    if text(&arg) == "aborted" {
                        controller.borrow().abort(AbortReason::Aborted);
                    }
                    let signal = controller.borrow().signal().clone();
                    current.run_cycle(signal).await.map(|r| {
                        obj(vec![
                            ("status", Some(s(r.status.as_str()))),
                            ("processed", Some(n(r.processed))),
                            ("remaining", Some(n(r.remaining))),
                            ("clustersFound", Some(n(r.clusters_found))),
                            ("costUsd", Some(n(r.cost_usd))),
                        ])
                    })
                }
                "process" => {
                    let ids = texts(&arg);
                    let cluster = MemoryCluster {
                        seed_id: ids[0].clone(),
                        member_ids: ids,
                        avg_similarity: 0.875,
                        tier: MemoryTier::Ephemeral,
                    };
                    current.process_cluster(cluster).await.map(|o| {
                        obj(vec![
                            ("cost", Some(n(o.cost))),
                            ("skipped", o.skipped.then_some(Value::Bool(true))),
                        ])
                    })
                }
                "undo" => {
                    let logs = ctx
                        .db
                        .with(&handle, |c| {
                            sb_sqlite::all(
                                c,
                                "SELECT id FROM consolidation_log ORDER BY rowid",
                                &[],
                            )
                        })
                        .unwrap();
                    let id = logs
                        .get(num(&arg) as usize)
                        .and_then(|r| r.get("id"))
                        .map_or_else(|| "no-such-log".to_owned(), text);
                    current.undo(id).await.map(|()| Value::Null)
                }
                "histogram" => current.find_histogram_merges().map(|merges| {
                    arr(merges
                        .iter()
                        .map(|m| {
                            obj(vec![
                                ("logId", Some(s(&m.log_id))),
                                ("summaryEntryId", Some(s(&m.summary_entry_id))),
                                ("sourceEntryIds", Some(strings(&m.source_entry_ids))),
                                ("timestamp", Some(n(m.timestamp))),
                            ])
                        })
                        .collect())
                }),
                "stats" => current.get_stats().map(|stats| stats_value(&stats)),
                "stale" => {
                    let age = num(&arg);
                    let params = [Value::from(format!("stale-{age}")), n(clock - age)];
                    ctx.db
                        .with(&handle, move |c| {
                            sb_sqlite::run(c, "INSERT INTO consolidation_log (id, summary_entry_id, source_entry_ids, similarity_score, model_used, timestamp, status) VALUES (?, 's', '[]', 0, 'm', ?, 'pending')", &params)
                        })
                        .map_err(ConsolidationError::from)
                        .map(|_| Value::Null)
                }
                "reopen" => build().map(|built| {
                    *engine.borrow_mut() = Some(built);
                    Value::Null
                }),
                other => panic!("action {other}"),
            }
            .map_err(|e| e.thrown())
        })
        .await;
        let data = index.borrow().serialize();
        let parts: [(&str, Vec<Value>); 4] = [
            ("map", vec![dump_entries(&ctx.entries)]),
            ("memories", vec![rows(&ctx.db, &handle, MEMORIES)]),
            (
                "journal",
                vec![rows(
                    &ctx.db,
                    &handle,
                    "SELECT * FROM consolidation_log ORDER BY rowid",
                )],
            ),
            ("terms", vec![Value::Object(data.df), n(data.doc_count)]),
        ];
        for (name, mut values) in parts {
            let now = json::stringify(&arr(values.clone())).unwrap();
            match last.iter_mut().find(|(k, _)| *k == name) {
                Some((_, held)) if *held == now => continue,
                Some((_, held)) => *held = now,
                None => last.push((name, now)),
            }
            values.insert(0, s(name));
            trace.borrow_mut().push(arr(values));
        }
    }
    trace.take()
}

// --- re-embedding worlds --------------------------------------------------------------------

struct ReIndex {
    trace: Trace,
    fail: bool,
}

impl MemoryVectorStore for ReIndex {
    fn has(&self, _id: &str) -> bool {
        false
    }
    fn upsert(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        self.trace.borrow_mut().push(arr(vec![
            s("upsert"),
            arr(entries
                .iter()
                .map(|v| arr(vec![s(&v.id), numbers(&v.vector)]))
                .collect()),
        ]));
        ready(if self.fail {
            Err(AppError::new("index refused"))
        } else {
            Ok(())
        })
    }
    fn remove(&self, _ids: Vec<String>) -> StoreFuture<()> {
        ready(Ok(()))
    }
    fn search(&self, _query: &[f64], _top_k: f64) -> StoreFuture<Vec<SearchHit>> {
        ready(Ok(Vec::new()))
    }
    fn can_reset_dimensions(&self) -> bool {
        false
    }
    fn reset_dimensions(&self, _dimensions: f64) -> Result<(), AppError> {
        Ok(())
    }
    fn set_write_serializer(&self, _mutex: Rc<HnswWriteMutex>) {}
}

struct Ctx {
    sqlite: AgentDbSqliteContext,
    config: UnifiedMemoryConfig,
    store: RefCell<Option<Rc<dyn MemoryVectorStore>>>,
    mutex: Rc<HnswWriteMutex>,
    rebuilding: Cell<bool>,
}

impl AgentDbVectorContext for Ctx {
    fn sqlite(&self) -> &AgentDbSqliteContext {
        &self.sqlite
    }
    fn config(&self) -> &UnifiedMemoryConfig {
        &self.config
    }
    fn hnsw_store(&self) -> Option<Rc<dyn MemoryVectorStore>> {
        self.store.borrow().clone()
    }
    fn set_hnsw_store(&self, store: Rc<dyn MemoryVectorStore>) {
        *self.store.borrow_mut() = Some(store);
    }
    fn write_mutex(&self) -> Rc<HnswWriteMutex> {
        self.mutex.clone()
    }
    fn rebuild_in_progress(&self) -> &Cell<bool> {
        &self.rebuilding
    }
    fn tiering_timer_active(&self) -> bool {
        false
    }
    fn tiering_params(&self) -> Option<TieringParams> {
        None
    }
    fn start_auto_tiering(&self, _params: TieringParams) {}
    fn stop_auto_tiering(&self) {}
}

const REAL: [f64; 8] = [0.5, -0.5, 0.25, -0.25, 0.125, -0.125, 0.75, -0.75];

fn vector_for(text: &JsString) -> Vec<f64> {
    let factor = (1 + text.units().len() % 4) as f64;
    REAL.iter().map(|v| v * factor).collect()
}

async fn reembed(world: Value, clock: f64) -> Vec<Value> {
    let world = &world;
    let trace: Trace = Rc::default();
    let sqlite = open(list(world, "entries"), clock);
    let handle = sqlite.connection().unwrap();
    if let Some(id) = opt_text(world, "trigger") {
        let sql = format!(
            "CREATE TRIGGER refuse BEFORE UPDATE ON memories WHEN NEW.id = '{id}' BEGIN SELECT RAISE(ABORT, 'row refused'); END"
        );
        sqlite
            .db
            .with(&handle, move |c| sb_sqlite::exec(c, &sql))
            .unwrap();
    }
    if flag(world, "noStatement") {
        sqlite
            .sqlite_statements
            .borrow_mut()
            .retain(|name| *name != "upsertMemory");
    }
    let calls = Rc::new(Cell::new(0.0));
    let pair = |key: &str| get(world, key).map(texts);
    let (delete_on, rewrite_on) = (pair("deleteOn"), pair("rewriteOn"));
    let entries = sqlite.entries.clone();
    let act: Rc<dyn Fn(&JsString)> = Rc::new(move |input| {
        let input = input.to_string_lossy();
        if let Some(on) = &delete_on
            && on[0] == input
        {
            entries.borrow_mut().delete(&on[1]);
        }
        if let Some(on) = &rewrite_on
            && on[0] == input
            && let Some(e) = entries.borrow().get(&on[1])
        {
            let mut e = e.borrow_mut();
            e.state.version = e.state.version.map(|v| v + 1.0);
        }
    });
    let single: Option<EmbeddingFn> = flag(world, "provider").then(|| {
        let (t, calls, act) = (trace.clone(), calls.clone(), act.clone());
        Rc::new(move |input: JsString| {
            t.borrow_mut().push(arr(vec![s("single"), js(&input)]));
            calls.set(calls.get() + 1.0);
            act(&input);
            ready(if input.to_string_lossy().contains("boom") {
                Err(AppError::new("provider refused"))
            } else {
                Ok(vector_for(&input))
            })
        }) as EmbeddingFn
    });
    let batch: Option<EmbeddingBatchFn> = opt_text(world, "batch").map(|mode| {
        let (t, calls, act) = (trace.clone(), calls.clone(), act.clone());
        Rc::new(move |inputs: Vec<JsString>| {
            t.borrow_mut()
                .push(arr(vec![s("batch"), arr(inputs.iter().map(js).collect())]));
            calls.set(calls.get() + 1.0);
            inputs.iter().for_each(|i| act(i));
            ready(if mode == "fail" {
                Err(AppError::new("batch refused"))
            } else {
                let skip = usize::from(mode == "short");
                Ok(inputs.iter().map(vector_for).skip(skip).collect())
            })
        }) as EmbeddingBatchFn
    });
    let config = UnifiedMemoryConfig {
        dimensions: 8.0,
        embedding_provider_id: opt_text(world, "providerId"),
        embedding_provider: single,
        embedding_provider_batch: batch,
        ..default_memory_config()
    };
    let store: Option<Rc<dyn MemoryVectorStore>> = opt_text(world, "store").map(|mode| {
        Rc::new(ReIndex {
            trace: trace.clone(),
            fail: mode == "fail",
        }) as Rc<dyn MemoryVectorStore>
    });
    let ctx = Rc::new(Ctx {
        sqlite,
        config,
        store: RefCell::new(store),
        mutex: Rc::new(HnswWriteMutex::new()),
        rebuilding: Cell::new(false),
    });
    step(&trace, "count", async {
        Ok(n(count_entries_needing_re_embedding(
            &ctx.config,
            &ctx.sqlite.entries.borrow(),
        )))
    })
    .await;
    let (marker, t) = (flag(world, "marker"), trace.clone());
    let has: HasMarker = Box::new(move |key| {
        t.borrow_mut().push(arr(vec![s("has"), s(key)]));
        ready(Ok(marker))
    });
    let t = trace.clone();
    let set: SetMarker = Box::new(move |key, meta| {
        t.borrow_mut()
            .push(arr(vec![s("set"), s(key), Value::Object(meta)]));
        ready(Ok(()))
    });
    let stop = opt_num(world, "stopAfter").map(|after| {
        let calls = calls.clone();
        Rc::new(move || calls.get() >= after) as Rc<dyn Fn() -> bool>
    });
    let options = ReEmbedOptions {
        batch_size: opt_num(world, "batchSize"),
        pause_ms: opt_num(world, "pauseMs"),
        should_stop: stop,
        quiet: flag(world, "quiet"),
    };
    let passed = ctx.clone();
    step(&trace, "pass", async move {
        let ctx: Rc<dyn AgentDbVectorContext> = passed;
        re_embed_hash_entries(ctx, has, set, options)
            .await
            .map(|r| {
                let mut out = r.counts();
                if r.stopped {
                    out.insert("stopped", Value::Bool(true));
                }
                Value::Object(out)
            })
            .map_err(|e| format!("{}: {}", e.name, e.message))
    })
    .await;
    let mut trace = trace.borrow().clone();
    trace.push(arr(vec![s("map"), dump_entries(&ctx.sqlite.entries)]));
    trace.push(arr(vec![
        s("memories"),
        rows(&ctx.sqlite.db, &handle, MEMORIES),
    ]));
    trace
}

// --- rebuild worlds ---------------------------------------------------------------------------

struct Live {
    trace: Trace,
    held: RefCell<Vec<String>>,
    upserts: Cell<usize>,
    fail_upsert: Vec<f64>,
}

impl MemoryVectorStore for Live {
    fn has(&self, id: &str) -> bool {
        self.held.borrow().iter().any(|held| held == id)
    }
    fn upsert(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        self.trace.borrow_mut().push(arr(vec![
            s("upsert"),
            arr(entries
                .iter()
                .map(|v| {
                    arr(vec![
                        s(&v.id),
                        numbers(&v.vector),
                        js(&v.chunk.base.content),
                        s(&v.chunk.base.file_path),
                        n(v.chunk.base.indexed_at),
                        n(v.added_at),
                        n(v.access_count),
                    ])
                })
                .collect()),
        ]));
        let at = self.upserts.replace(self.upserts.get() + 1);
        if self.fail_upsert.contains(&(at as f64)) {
            return ready(Err(AppError::new("upsert failed")));
        }
        self.held
            .borrow_mut()
            .extend(entries.iter().map(|v| v.id.clone()));
        ready(Ok(()))
    }
    fn remove(&self, _ids: Vec<String>) -> StoreFuture<()> {
        ready(Ok(()))
    }
    fn search(&self, _query: &[f64], _top_k: f64) -> StoreFuture<Vec<SearchHit>> {
        ready(Ok(Vec::new()))
    }
    fn can_reset_dimensions(&self) -> bool {
        true
    }
    fn reset_dimensions(&self, dimensions: f64) -> Result<(), AppError> {
        self.trace
            .borrow_mut()
            .push(arr(vec![s("reset"), n(dimensions)]));
        self.held.borrow_mut().clear();
        Ok(())
    }
    fn set_write_serializer(&self, _mutex: Rc<HnswWriteMutex>) {}
}

struct Rebuilding {
    base: Ctx,
    trace: Trace,
    tiering: bool,
    params: bool,
}

impl AgentDbVectorContext for Rebuilding {
    fn sqlite(&self) -> &AgentDbSqliteContext {
        &self.base.sqlite
    }
    fn config(&self) -> &UnifiedMemoryConfig {
        &self.base.config
    }
    fn hnsw_store(&self) -> Option<Rc<dyn MemoryVectorStore>> {
        self.base.hnsw_store()
    }
    fn set_hnsw_store(&self, store: Rc<dyn MemoryVectorStore>) {
        self.base.set_hnsw_store(store);
    }
    fn write_mutex(&self) -> Rc<HnswWriteMutex> {
        self.base.write_mutex()
    }
    fn rebuild_in_progress(&self) -> &Cell<bool> {
        &self.base.rebuilding
    }
    fn tiering_timer_active(&self) -> bool {
        self.tiering
    }
    fn tiering_params(&self) -> Option<TieringParams> {
        self.params.then_some(TieringParams {
            interval_ms: 5.0,
            promotion_threshold: 4.0,
            demotion_timeout_days: 3.0,
        })
    }
    fn start_auto_tiering(&self, p: TieringParams) {
        self.trace.borrow_mut().push(arr(vec![
            s("startTiering"),
            n(p.interval_ms),
            n(p.promotion_threshold),
            n(p.demotion_timeout_days),
        ]));
    }
    fn stop_auto_tiering(&self) {
        self.trace.borrow_mut().push(arr(vec![s("stopTiering")]));
    }
}

async fn rebuild(world: Value, clock: f64) -> Vec<Value> {
    let world = &world;
    let trace: Trace = Rc::default();
    let dir = sb_replay::TempDir::new().unwrap();
    let mut sqlite = open(list(world, "entries"), clock);
    let handle = sqlite.connection().unwrap();
    let ids: Vec<String> = list(world, "entries")
        .iter()
        .map(|e| text(e.get("id").unwrap()))
        .collect();
    if flag(world, "fromDisk") {
        for id in &ids {
            sqlite.entries.borrow_mut().delete(id);
        }
    }
    sqlite.db_path = dir.join("").to_string();
    let entries = sqlite.entries.clone();
    let delete_on = get(world, "deleteOn").map(texts);
    let t = trace.clone();
    let provider: EmbeddingFn = Rc::new(move |input: JsString| {
        t.borrow_mut().push(arr(vec![s("single"), js(&input)]));
        let input_text = input.to_string_lossy();
        if let Some(on) = &delete_on
            && on[0] == input_text
        {
            entries.borrow_mut().delete(&on[1]);
        }
        ready(if input_text.contains("boom") {
            Err(AppError::new("provider refused"))
        } else {
            Ok(vector_for(&input))
        })
    });
    let config = UnifiedMemoryConfig {
        dimensions: 8.0,
        embedding_provider_id: Some("model-a".to_owned()),
        embedding_provider: Some(provider),
        max_entries_per_tier: MaxEntriesPerTier {
            working: 100.0,
            ephemeral: 1000.0,
            persistent: 1000.0,
        },
        ..default_memory_config()
    };
    let live: Option<Rc<dyn MemoryVectorStore>> = flag(world, "live").then(|| {
        Rc::new(Live {
            trace: trace.clone(),
            held: RefCell::new(texts(world.get("indexed").unwrap())),
            upserts: Cell::new(0),
            fail_upsert: floats(world.get("failUpsert").unwrap()),
        }) as Rc<dyn MemoryVectorStore>
    });
    let ctx = Rc::new(Rebuilding {
        base: Ctx {
            sqlite,
            config,
            store: RefCell::new(live),
            mutex: Rc::new(HnswWriteMutex::new()),
            rebuilding: Cell::new(flag(world, "busy")),
        },
        trace: trace.clone(),
        tiering: flag(world, "tiering"),
        params: flag(world, "params"),
    });
    let passed = ctx.clone();
    step(&trace, "rebuild", async move {
        rebuild_hnsw_index(passed)
            .await
            .map(|()| Value::Null)
            .map_err(|e| format!("{}: {}", e.name, e.message))
    })
    .await;
    let held: Vec<&String> = ids
        .iter()
        .filter(|id| ctx.hnsw_store().is_some_and(|store| store.has(id)))
        .collect();
    let mut trace = trace.borrow().clone();
    trace.push(arr(vec![
        s("has"),
        strings(&held),
        Value::Bool(ctx.base.rebuilding.get()),
    ]));
    trace.push(arr(vec![s("map"), dump_entries(&ctx.base.sqlite.entries)]));
    trace.push(arr(vec![
        s("memories"),
        rows(&ctx.base.sqlite.db, &handle, MEMORIES),
    ]));
    trace
}

// --- stores ------------------------------------------------------------------------------------

fn profile_value(p: &UserProfile) -> Value {
    obj(vec![
        ("chatId", Some(s(&p.chat_id))),
        ("language", Some(s(&p.language))),
        ("activePersona", Some(s(&p.active_persona))),
        ("preferences", Some(p.preferences.clone())),
        ("lastTopics", Some(p.last_topics.clone())),
        ("firstSeenAt", Some(n(p.first_seen_at))),
        ("lastSeenAt", Some(n(p.last_seen_at))),
        ("displayName", p.display_name.as_deref().map(s)),
        ("timezone", p.timezone.as_deref().map(s)),
        ("contextSummary", p.context_summary.as_deref().map(s)),
    ])
}

fn state_value(state: AutonomousState) -> Value {
    obj(vec![
        ("enabled", Some(Value::Bool(state.enabled))),
        ("expiresAt", state.expires_at.map(n)),
        ("remainingMs", state.remaining_ms.map(n)),
    ])
}

fn memory_value(m: &TaskExecutionMemory) -> Value {
    obj(vec![
        ("scopeKey", Some(s(&m.scope_key))),
        ("sessionSummary", m.session_summary.as_deref().map(s)),
        ("openItems", Some(m.open_items.clone())),
        ("topics", Some(m.topics.clone())),
        ("branchSummary", m.branch_summary.as_deref().map(s)),
        ("verifierSummary", m.verifier_summary.as_deref().map(s)),
        ("learnedInsights", Some(m.learned_insights.clone())),
        ("updatedAt", Some(n(m.updated_at))),
    ])
}

async fn stores(world: Value) -> Vec<Value> {
    let world = &world;
    let trace: Trace = Rc::default();
    let db = Db::spawn().unwrap();
    let handle = db.open(":memory:").unwrap();
    let mut made = None;
    step(&trace, "new", async {
        let profiles = UserProfileStore::new(db.clone(), handle.clone()).map_err(thrown_store)?;
        let tasks = TaskExecutionStore::new(db.clone(), handle.clone()).map_err(thrown_store)?;
        made = Some((profiles, tasks));
        Ok(Value::Null)
    })
    .await;
    let (profiles, tasks) = made.unwrap();
    for op in list(world, "ops") {
        let op = op.as_array().unwrap();
        let name = text(&op[0]);
        let a = |i: usize| op.get(i).cloned().unwrap_or_default();
        let t = |i: usize| text(&a(i));
        step(&trace, &name, async {
            let done = |()| Value::Null;
            match name.as_str() {
                "getProfile" => profiles
                    .get_profile(&t(1))
                    .map(|p| p.as_ref().map_or(Value::Null, profile_value)),
                "upsertProfile" => {
                    let u = a(2);
                    let updates = ProfileUpdates {
                        display_name: opt_text(&u, "displayName"),
                        language: opt_text(&u, "language"),
                        timezone: opt_text(&u, "timezone"),
                        active_persona: opt_text(&u, "activePersona"),
                        preferences: get(&u, "preferences").cloned(),
                        context_summary: opt_text(&u, "contextSummary"),
                        last_topics: get(&u, "lastTopics").cloned(),
                    };
                    profiles
                        .upsert_profile(&t(1), &updates)
                        .map(|p| profile_value(&p))
                }
                "setActivePersona" => profiles.set_active_persona(&t(1), &t(2)).map(done),
                "updateContextSummary" => profiles
                    .update_context_summary(&t(1), &t(2), &texts(&a(3)))
                    .map(done),
                "touchLastSeen" => profiles.touch_last_seen(&t(1)).map(done),
                "setAutonomousMode" => {
                    let set = profiles.set_autonomous_mode(
                        &t(1),
                        a(2) == Value::Bool(true),
                        a(3).as_number(),
                    );
                    set.await.map(done)
                }
                "isAutonomousMode" => profiles.is_autonomous_mode(&t(1)).await.map(state_value),
                "resolve" => {
                    let d = a(2);
                    let defaults = (d != Value::Null).then(|| AutonomousDefaultOptions {
                        enabled: flag(&d, "enabled"),
                        hours: opt_num(&d, "hours").unwrap_or(f64::NAN),
                        now: opt_num(&d, "now"),
                    });
                    let (store, chat) = (profiles.clone(), t(1));
                    resolve_autonomous_mode_with_default(&store, &chat, defaults)
                        .await
                        .map(state_value)
                }
                "linkIdentity" => {
                    let display = a(4);
                    let display = display.as_str().map(JsString::to_string_lossy);
                    profiles
                        .link_identity(&t(1), &t(2), &t(3), display.as_deref())
                        .map(done)
                }
                "resolveLinkedIdentity" => profiles
                    .resolve_linked_identity(&t(1), &t(2))
                    .map(|u| maybe(u.as_deref(), s)),
                "getLinkedIdentities" => profiles.get_linked_identities(&t(1)).map(|links| {
                    arr(links
                        .iter()
                        .map(|l| {
                            obj(vec![
                                ("id", Some(s(&l.id))),
                                ("channelType", Some(s(&l.channel_type))),
                                ("channelUserId", Some(s(&l.channel_user_id))),
                                ("displayName", Some(maybe(l.display_name.as_deref(), s))),
                                ("confirmed", Some(n(l.confirmed))),
                                ("createdAt", Some(n(l.created_at))),
                            ])
                        })
                        .collect())
                }),
                "confirm" => profiles.get_linked_identities(&t(1)).and_then(|links| {
                    let id = links.first().map_or("none", |l| l.id.as_str());
                    profiles.confirm_identity_link(id).map(done)
                }),
                "raw" => {
                    let params = [a(2), a(1)];
                    db.with(&handle, move |c| {
                        sb_sqlite::run(
                            c,
                            "UPDATE user_profiles SET preferences = ? WHERE chat_id = ?",
                            &params,
                        )
                    })
                    .map(|_| Value::Null)
                    .map_err(Into::into)
                }
                "getMemory" => tasks
                    .get_memory(&t(1))
                    .map(|m| m.as_ref().map_or(Value::Null, memory_value)),
                "updateSessionSummary" => tasks
                    .update_session_summary(&t(1), &t(2), &js_texts(&a(3)), &js_texts(&a(4)))
                    .map(|m| memory_value(&m)),
                "updateExecutionSnapshot" => {
                    let v = a(2);
                    let snapshot = TaskExecutionSnapshot {
                        branch_summary: opt_text(&v, "branchSummary"),
                        verifier_summary: opt_text(&v, "verifierSummary"),
                        learned_insights: get(&v, "learnedInsights").map(js_texts),
                    };
                    tasks
                        .update_execution_snapshot(&t(1), &snapshot)
                        .map(|m| memory_value(&m))
                }
                other => panic!("op {other}"),
            }
            .map_err(thrown_store)
        })
        .await;
    }
    let mut trace = trace.borrow().clone();
    for (name, sql) in [
        ("profiles", "SELECT * FROM user_profiles ORDER BY chat_id"),
        (
            "links",
            "SELECT unified_user_id, channel_type, channel_user_id, display_name, confirmed, created_at FROM identity_links ORDER BY rowid",
        ),
        (
            "tasks",
            "SELECT * FROM task_execution_memory ORDER BY scope_key",
        ),
    ] {
        trace.push(arr(vec![s(name), rows(&db, &handle, sql)]));
    }
    trace
}

fn thrown_store(e: sb_memory::memory::unified::StoreError) -> String {
    format!("{}: {e}", e.name())
}

// --- database files ----------------------------------------------------------------------------

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-memory/W5-MEM1")
}

async fn database(world: Value, clock: f64) -> Vec<Value> {
    let world = &world;
    let trace: Trace = Rc::default();
    let dir = sb_replay::TempDir::new().unwrap();
    if let Some(file) = opt_text(world, "file") {
        std::fs::copy(fixtures().join("db").join(file), dir.join("memory.db")).unwrap();
    }
    let ctx = AgentDbSqliteContext::new(Db::spawn().unwrap(), dir.join("").to_string());
    let failed = |e: sb_sqlite::DbError| format!("{}: {}", e.name(), e.message());
    step(&trace, "init", async {
        init_sqlite(&ctx).map(|()| Value::Null).map_err(failed)
    })
    .await;
    trace.borrow_mut().push(arr(vec![
        s("flags"),
        Value::Bool(ctx.sqlite_init_failed.get()),
        maybe(ctx.sqlite_integrity_failed.get(), Value::Bool),
    ]));
    step(&trace, "load", async {
        drop(load_entries_without_hnsw(&ctx));
        Ok(Value::Null)
    })
    .await;
    trace
        .borrow_mut()
        .push(arr(vec![s("map"), dump_entries(&ctx.entries)]));
    step(&trace, "save", async {
        save_all_entries(&ctx);
        Ok(Value::Null)
    })
    .await;
    for e in ctx.entries.borrow().values() {
        e.borrow_mut().state.decayed_at.get_or_insert(FILE - 3.0);
    }
    let ids: Vec<String> = ctx
        .entries
        .borrow()
        .values()
        .iter()
        .map(|e| e.borrow().base.id.clone())
        .collect();
    step(&trace, "decay", async {
        let mut all = ids.clone();
        all.push("ghost".to_owned());
        persist_decayed_entries(&ctx, &all);
        Ok(Value::Null)
    })
    .await;
    step(&trace, "remove", async {
        remove_persisted_entry(&ctx, ids.first().map_or("ghost", String::as_str));
        Ok(Value::Null)
    })
    .await;
    let handle = ctx.connection().unwrap();
    for (name, sql) in [
        ("memories", MEMORIES),
        ("decayed", "SELECT * FROM memory_decay ORDER BY id"),
        (
            "schema",
            "SELECT type, name, sql FROM sqlite_master WHERE name NOT LIKE '%patterns%' ORDER BY type, name",
        ),
    ] {
        trace
            .borrow_mut()
            .push(arr(vec![s(name), rows(&ctx.db, &handle, sql)]));
    }
    drop(handle);
    step(&trace, "close", async {
        close_sqlite(&ctx);
        Ok(Value::Null)
    })
    .await;
    let mut z = Object::new();
    z.insert("id", s("z"));
    z.insert("content", s("z"));
    let z = entry_ref(entry_of(&Value::Object(z), clock));
    step(&trace, "after", async {
        persist_entry(&ctx, &z)
            .map(|()| Value::Null)
            .map_err(failed)
    })
    .await;
    trace.take()
}

// --- pure functions ------------------------------------------------------------------------------

fn filters_of(v: &Value) -> RetrievalFilters {
    let words = |key: &str| get(v, key).map(texts);
    RetrievalFilters {
        chat_id: opt_text(v, "chatId"),
        entry_type: opt_text(v, "type"),
        types: words("types"),
        tier: opt_text(v, "tier"),
        domain: opt_text(v, "domain"),
        min_importance: opt_num(v, "minImportance"),
        include_expired: get(v, "includeExpired").and_then(Value::as_bool),
        tags: words("tags").map(|t| t.iter().map(|t| t.as_str().into()).collect()),
        importance: words("importance"),
        include_archived: get(v, "includeArchived").and_then(Value::as_bool),
        after: opt_num(v, "after"),
        before: opt_num(v, "before"),
        scope: get(v, "scope").map(|sc| MemoryScope {
            user_id: opt_text(sc, "userId"),
            chat_id: opt_text(sc, "chatId"),
            project_id: opt_text(sc, "projectId"),
        }),
    }
}

fn pure(world: &Value, clock: f64) -> Value {
    let docs: Vec<Vec<String>> = list(world, "docs")
        .iter()
        .map(|d| extract_terms(&text(d)))
        .collect();
    let mut index = TextIndex::new();
    for d in &docs {
        index.add_document(d);
    }
    let tfidf: Vec<Object> = docs.iter().map(|d| index.compute_tfidf(d)).collect();
    let sims = tfidf
        .iter()
        .map(|a| arr(tfidf.iter().map(|b| n(cosine_similarity(a, b))).collect()))
        .collect();
    if let Some(first) = docs.first() {
        index.remove_document(first);
    }
    let data = index.serialize();
    let text_df = json::stringify(&Value::Object(data.df.clone())).unwrap();
    let again = TextIndex::deserialize(&TextIndexData {
        df: json::parse(&text_df).unwrap().as_object().cloned().unwrap(),
        doc_count: data.doc_count,
    })
    .compute_tfidf(&texts(world.get("query").unwrap()));
    let spec = world.get("entry").unwrap();
    let entry = FilterableEntry::from(&entry_of(spec, clock));
    let filters = filters_of(world.get("filters").unwrap());
    let embedding = spec.get("embedding").map(floats);
    let provenance = opt_text(spec, "prov");
    let config = UnifiedMemoryConfig {
        dimensions: 8.0,
        embedding_provider_id: Some("model-a".to_owned()),
        embedding_provider: Some(Rc::new(|_| ready(Ok(Vec::new())))),
        ..default_memory_config()
    };
    let reason = |r: ReEmbedReason| s(&format!("{r:?}").to_lowercase());
    let reembed = list(world, "docs")
        .iter()
        .map(|_| {
            maybe(
                needs_re_embedding(&config, embedding.as_deref(), provenance.as_deref()),
                reason,
            )
        })
        .collect();
    let owners: Vec<OwnedRow> = list(world, "owners").iter().map(owner_of).collect();
    let owner = summary_ownership(&owners);
    obj(vec![
        (
            "terms",
            Some(arr(docs.iter().map(|d| strings(d)).collect())),
        ),
        (
            "tf",
            Some(arr(docs
                .iter()
                .map(|d| Value::Object(compute_tf(d)))
                .collect())),
        ),
        (
            "tfidf",
            Some(arr(tfidf.iter().cloned().map(Value::Object).collect())),
        ),
        ("sims", Some(arr(sims))),
        (
            "data",
            Some(arr(vec![Value::Object(data.df), n(data.doc_count)])),
        ),
        ("again", Some(Value::Object(again))),
        (
            "scope",
            Some(Value::Bool(matches_scope(&entry, filters.scope.as_ref()))),
        ),
        (
            "matches",
            Some(Value::Bool(
                matches_retrieval_filters(&entry, &filters, Some(clock)).unwrap(),
            )),
        ),
        (
            "active",
            Some(Value::Bool(has_active_filters(&to_retrieval_filters(
                &filters,
            )))),
        ),
        ("reembed", Some(arr(reembed))),
        (
            "inferred",
            Some(maybe(infer_provenance(embedding.as_deref()), Value::from)),
        ),
        (
            "hashBased",
            Some(Value::Bool(is_hash_based_embedding(
                embedding.as_deref().unwrap_or(&[]),
            ))),
        ),
        (
            "owner",
            Some(obj(vec![
                ("chatId", Some(s(&owner.chat_id))),
                ("userId", owner.user_id.as_deref().map(s)),
                ("projectId", owner.project_id.as_deref().map(s)),
                ("shared", owner.shared.then_some(Value::Bool(true))),
            ])),
        ),
        (
            "keys",
            Some(arr(owners
                .iter()
                .map(|o| Value::from(ownership_key(o)))
                .collect())),
        ),
    ])
}

async fn histogram(world: Value) -> Vec<Value> {
    let mut out = Vec::new();
    let world = &world;
    for input in list(world, "inputs") {
        let input = input.as_array().unwrap();
        let config = UnifiedMemoryConfig {
            dimensions: num(&input[0]),
            ..default_memory_config()
        };
        let value = input[1].as_str().unwrap().clone();
        out.push(match embed_with_provenance(config, value).await {
            Ok(r) => arr(vec![s("ok"), numbers(&r.embedding), s(&r.provenance)]),
            Err(e) => arr(vec![s("err"), s(&format!("{}: {}", e.name, e.message))]),
        });
    }
    out
}

fn run_case(case: &Case) -> Outcome {
    logs();
    // One kernel a case, so that its clock stands at one time from the first row to the last.
    let (op, input) = (case.op.clone(), case.input.clone());
    let (clock, value) = sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let clock = sb_rt::date_now();
        let world = shifted(&input, clock);
        let value = match op.as_str() {
            "consolidate" | "histogram-merges" => arr(consolidate(world, clock).await),
            "reembed" => arr(reembed(world, clock).await),
            "rebuild" => arr(rebuild(world, clock).await),
            "stores" => arr(stores(world).await),
            "database" => arr(database(world, clock).await),
            "pure" => pure(&world, clock),
            "histogram" => arr(histogram(world).await),
            "odd" => arr(replay_odd::odd(world, clock).await),
            "overlap" => arr(replay_odd::overlap(world, clock).await),
            "tasks" => replay_odd::tasks(&world),
            "ticks" => replay_odd::ticks(world, clock).await,
            other => panic!("unknown op {other}"),
        };
        (clock, value)
    })
    .unwrap();
    let value = Mask {
        clock,
        uuids: Vec::new(),
    }
    .walk(&value);
    // `SB_DUMP=<dir>` writes every trace down, for comparing by hand.
    if let Ok(dir) = std::env::var("SB_DUMP") {
        let file = Path::new(&dir).join(format!("{}.json", case.name));
        std::fs::write(file, json::stringify(&value).unwrap()).unwrap();
    }
    Outcome::Ok(value)
}

#[test]
fn replays_the_recorded_worlds() {
    for name in ["cases.json", "heldout.json", "odd.json"] {
        let report = assert_replay(&fixtures().join(name), run_case);
        eprintln!("{name}: {report}");
    }
}
