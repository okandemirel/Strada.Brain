//! The worlds `W5-MEM2/check.ts` ran on the original, run on the port: calls at once with the
//! microtask of each event, failures, timers, odd rows; every trace must be equal.

#![allow(clippy::unwrap_used, clippy::string_slice)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::intelligence::strada_analyzer::*;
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
use sb_memory::memory::unified::session_summarizer::{SessionSummarizer, SessionSummary};
use sb_memory::memory::unified::task_execution_store::TaskExecutionStore;
use sb_replay::{Case, Outcome};
use sb_retrieval::rag::hnsw::hnsw_vector_store::HnswStats;
use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;
use sb_rt::{start, yield_now};
use sb_sqlite::Db;

/// The pinned clock of the recording.
const NOW: f64 = 1_500_000_000_000.0;
const WINDOW: f64 = 1e10;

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
    v.get(key)
        .filter(|x| !matches!(x, Value::Null | Value::Undefined))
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

/// The world with what JSON cannot hold read back and the recording's clock moved to this run's.
fn shifted(v: &Value, clock: f64) -> Value {
    match v {
        Value::Number(x) if (x - NOW).abs() < WINDOW => n(x - NOW + clock),
        // The JSON of a stored row holds times too.
        Value::String(held) if held.len() > 13 => {
            let Ok(held) = String::from_utf16(held.units()) else {
                return v.clone();
            };
            let mut out = String::new();
            let mut rest = held.as_str();
            while let Some(at) = rest.find(|c: char| c.is_ascii_digit()) {
                let digits = rest[at..].chars().take_while(char::is_ascii_digit).count();
                let (before, after) = (&rest[..at], &rest[at + digits..]);
                let found = &rest[at..at + digits];
                out.push_str(before);
                match found.parse::<f64>() {
                    Ok(x) if digits == 13 && (x - NOW).abs() < WINDOW => {
                        out.push_str(&(x - NOW + clock).to_string());
                    }
                    _ => out.push_str(found),
                }
                rest = after;
            }
            Value::from(out + rest)
        }
        Value::Array(a) => arr(a.iter().map(|x| shifted(x, clock)).collect()),
        Value::Object(o) if o.get("$js").is_some() => match text(v.get("$js").unwrap()).as_str() {
            "undefined" => Value::Undefined,
            _ => n(sb_replay::to_number(v)),
        },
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
            } else if rest.len() >= 13
                && rest[..13].iter().all(u8::is_ascii_digit)
                // A part of a longer number is no time.
                && !rest.get(13).is_some_and(u8::is_ascii_digit)
                && (i == 0 || !(bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b'.'))
            {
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

// --- one trace of everything, in order -----------------------------------------------------------

thread_local! {
    static EVENTS: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
}

fn logs() {
    static DIR: std::sync::OnceLock<sb_replay::TempDir> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = sb_replay::TempDir::new().unwrap();
        create_logger("debug", &dir.join("replay.log")).unwrap();
        dir
    });
}

/// The log is the one place that sees the port's own lines, so what else happens goes there too.
fn mark(text: &str) {
    let _ = sb_log::logger().unwrap().log(Level::Debug, text, None);
}

fn note(event: Vec<Value>) {
    let at = EVENTS.with_borrow_mut(|events| {
        events.push(arr(event));
        events.len() - 1
    });
    mark(&format!("##event {at}"));
}

/// What the original's recorder keeps of a member that is an error.
fn plain(v: &Value) -> Value {
    let Some(o) = v.as_object() else {
        return v.clone();
    };
    Value::Object(
        o.iter()
            .filter(|(k, _)| k.to_string_lossy() != "stack")
            .map(|(k, x)| (k.clone(), x.clone()))
            .collect(),
    )
}

/// The trace since the last call of this, taken before the log's ring lets go of it.
fn collect(trace: &mut Vec<Value>) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    thread_local!(static LAST: RefCell<String> = const { RefCell::new(String::new()) });
    let ring = get_log_ring_buffer();
    let last = LAST.with_borrow(Clone::clone);
    let from = ring
        .iter()
        .position(|l| l.message.to_string_lossy() == last)
        .map(|i| i + 1);
    assert!(
        from.is_some() || last.is_empty(),
        "the step logged more than the ring holds"
    );
    let events = EVENTS.with_borrow_mut(std::mem::take);
    let mut tick: Option<String> = None;
    for line in &ring[from.unwrap_or(ring.len())..] {
        let message = line.message.to_string_lossy();
        if message.starts_with("[HNSWVectorStore]") {
            continue;
        }
        if let Some(at) = message.strip_prefix("##tick ") {
            tick = (at != "-").then(|| format!("@{at}"));
            continue;
        }
        let event = match message.strip_prefix("##event ") {
            Some(at) => events[at.parse::<usize>().unwrap()].clone(),
            None => arr(vec![
                s("logline"),
                s(&format!("{:?}", line.level).to_lowercase()),
                js(&line.message),
                Value::Object(
                    line.meta
                        .iter()
                        .flat_map(Object::iter)
                        .map(|(k, v)| (k.clone(), plain(v)))
                        .collect(),
                ),
            ]),
        };
        let mut members = event.as_array().unwrap().to_vec();
        if let Some(tick) = &tick {
            members.insert(0, s(tick));
        }
        trace.push(arr(members));
    }
    let next = format!(
        "##mark {}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    mark(&next);
    LAST.set(next);
}

/// Marks each microtask that passes.
async fn count(ticks: usize) {
    for i in 1..=ticks {
        yield_now().await;
        mark(&format!("##tick {i}"));
    }
}

async fn settled() {
    for _ in 0..12 {
        sb_rt::set_immediate().await;
    }
}

// --- the stores ----------------------------------------------------------------------------------

fn briefly(entries: &[VectorEntry]) -> Value {
    arr(entries
        .iter()
        .map(|e| {
            arr(vec![
                s(&e.id),
                e.chunk.base.read_from.get("filePath").cloned().unwrap(),
                n(e.vector.len() as f64),
                n(e.added_at),
                n(e.access_count),
            ])
        })
        .collect())
}

/// The real store, noting what the memory asks of it.
struct Noted(Rc<dyn AgentStore>);

impl MemoryVectorStore for Noted {
    fn has(&self, id: &str) -> bool {
        self.0.has(id)
    }
    fn upsert(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        note(vec![s("upsert"), briefly(&entries)]);
        self.0.upsert(entries)
    }
    fn remove(&self, ids: Vec<String>) -> StoreFuture<()> {
        note(vec![s("remove"), strings(&ids)]);
        self.0.remove(ids)
    }
    fn search(&self, query: &[f64], top_k: f64) -> StoreFuture<Vec<SearchHit>> {
        note(vec![s("search"), n(top_k)]);
        self.0.search(query, top_k)
    }
    fn can_reset_dimensions(&self) -> bool {
        self.0.can_reset_dimensions()
    }
    fn reset_dimensions(&self, dimensions: f64) -> Result<(), AppError> {
        self.0.reset_dimensions(dimensions)
    }
    fn set_write_serializer(&self, mutex: Rc<HnswWriteMutex>) {
        self.0.set_write_serializer(mutex);
    }
}

impl AgentStore for Noted {
    fn replace_all(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        note(vec![s("replaceAll"), briefly(&entries)]);
        self.0.replace_all(entries)
    }
    fn shutdown(&self) -> StoreFuture<()> {
        note(vec![s("shutdown")]);
        self.0.shutdown()
    }
    fn count(&self) -> Option<Result<f64, AppError>> {
        self.0.count()
    }
    fn dimensions(&self) -> Option<f64> {
        self.0.dimensions()
    }
    fn hnsw_stats(&self) -> Result<Option<HnswStats>, AppError> {
        // The measured time is the machine's: above 10 ms the memory calls the index unhealthy.
        let stats = self.0.hnsw_stats()?;
        Ok(stats.map(|stats| HnswStats {
            avg_search_time_ms: 0.0,
            ..stats
        }))
    }
}

/// A store that fails the calls it is told to, and takes `turns` of the event loop and `ticks`
/// microtasks over each.
struct Fake {
    plan: Value,
    dimensions: Cell<f64>,
    held: Rc<RefCell<Vec<String>>>,
    calls: RefCell<HashMap<&'static str, usize>>,
}

impl Fake {
    fn new(plan: Value, dimensions: f64) -> Self {
        Fake {
            dimensions: Cell::new(opt_num(&plan, "dimensions").unwrap_or(dimensions)),
            plan,
            held: Rc::default(),
            calls: RefCell::default(),
        }
    }

    fn failure(&self, op: &str) -> Option<Value> {
        self.plan.get("fail").and_then(|f| get(f, op)).cloned()
    }

    /// One call: noted now, ended by `end` once its microtasks have passed.
    fn work<T: Clone + 'static>(
        &self,
        op: &'static str,
        noted: Option<Value>,
        end: impl FnOnce() -> T + 'static,
    ) -> StoreFuture<T> {
        let mut event = vec![s(op)];
        event.extend(noted);
        note(event);
        let nth = {
            let mut calls = self.calls.borrow_mut();
            let nth = calls.entry(op).or_default();
            *nth += 1;
            *nth - 1
        };
        let failure = self
            .failure(op)
            .and_then(|f| f.as_array().and_then(|f| f.get(nth).cloned()))
            .filter(|f| f.as_str().is_some());
        let turns = opt_num(&self.plan, "turns").unwrap_or(0.0) as usize;
        let ticks = opt_num(&self.plan, "ticks").unwrap_or(0.0) as usize;
        Box::pin(async move {
            let working = start(async move {
                for _ in 0..turns {
                    sb_rt::set_immediate().await;
                }
                for _ in 0..ticks {
                    yield_now().await;
                }
                match failure {
                    Some(message) => Err(AppError::new(text(&message))),
                    None => Ok(()),
                }
            });
            // `async () => work(...)` hands on the promise it returns.
            if op == "shutdown" {
                yield_now().await;
            }
            working.await?;
            Ok(end())
        })
    }
}

impl MemoryVectorStore for Fake {
    fn has(&self, id: &str) -> bool {
        self.held.borrow().iter().any(|h| h == id)
    }
    fn upsert(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        let held = self.held.clone();
        self.work("upsert", Some(briefly(&entries)), move || {
            for e in entries {
                if !held.borrow().contains(&e.id) {
                    held.borrow_mut().push(e.id);
                }
            }
        })
    }
    fn remove(&self, ids: Vec<String>) -> StoreFuture<()> {
        let held = self.held.clone();
        self.work("remove", Some(strings(&ids)), move || {
            held.borrow_mut().retain(|h| !ids.contains(h));
        })
    }
    fn search(&self, _query: &[f64], top_k: f64) -> StoreFuture<Vec<SearchHit>> {
        let held = self.held.clone();
        let scores = self.plan.get("scores").cloned();
        self.work("search", Some(n(top_k)), move || {
            let score = |i: usize| scores.as_ref()?.as_array()?.get(i)?.as_number();
            held.borrow()
                .iter()
                .take(top_k.max(0.0) as usize)
                .enumerate()
                .map(|(i, id)| SearchHit {
                    id: id.clone(),
                    score: score(i).unwrap_or(0.5),
                })
                .collect()
        })
    }
    fn can_reset_dimensions(&self) -> bool {
        true
    }
    fn reset_dimensions(&self, dimensions: f64) -> Result<(), AppError> {
        note(vec![s("reset"), n(dimensions)]);
        if let Some(message) = self.failure("reset") {
            return Err(AppError::new(text(&message)));
        }
        self.held.borrow_mut().clear();
        self.dimensions.set(dimensions);
        Ok(())
    }
    fn set_write_serializer(&self, _mutex: Rc<HnswWriteMutex>) {}
}

impl AgentStore for Fake {
    fn replace_all(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        let held = self.held.clone();
        self.work("replaceAll", Some(briefly(&entries)), move || {
            *held.borrow_mut() = entries.into_iter().map(|e| e.id).collect();
        })
    }
    fn shutdown(&self) -> StoreFuture<()> {
        self.work("shutdown", None, || ())
    }
    fn count(&self) -> Option<Result<f64, AppError>> {
        if opt_text(&self.plan, "count").as_deref() == Some("throws") {
            return Some(Err(AppError::new("count failed")));
        }
        Some(Ok(self.held.borrow().len() as f64))
    }
    fn dimensions(&self) -> Option<f64> {
        Some(self.dimensions.get())
    }
    fn hnsw_stats(&self) -> Result<Option<HnswStats>, AppError> {
        Ok(Some(HnswStats {
            element_count: self.held.borrow().len() as f64,
            max_elements: opt_num(&self.plan, "max").unwrap_or(10.0),
            config: Object::new(),
            avg_search_time_ms: opt_num(&self.plan, "slow").unwrap_or(0.0),
            total_searches: 0.0,
            memory_usage_bytes: 0.0,
            quantization: None,
        }))
    }
}

/// The number after `word`, in a text of the recording's embedder.
fn told(text: &str, word: &str) -> Option<usize> {
    let (_, rest) = text.split_once(word)?;
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    rest[..digits].parse().ok()
}

fn embed(dimensions: f64, input: JsString) -> LocalFuture<'static, Result<Vec<f64>, AppError>> {
    note(vec![s("embed"), js(&input)]);
    Box::pin(async move {
        let text = input.to_string_lossy();
        for _ in 0..told(&text, "slow ").unwrap_or(0) {
            yield_now().await;
        }
        if text.contains("boom") {
            return Err(AppError::new("embed boom"));
        }
        let size = told(&text, "sized ").unwrap_or(dimensions as usize);
        let mut v = vec![0.0; size];
        if size > 0 {
            for unit in input.units() {
                v[usize::from(*unit) % size] += 1.0;
            }
        }
        if text.contains("minus") {
            v[0] = -1.0;
        }
        Ok(v)
    })
}

/// The array form: one vector too few when a text says so.
fn embed_all(
    dimensions: f64,
    texts: Vec<JsString>,
) -> LocalFuture<'static, Result<Vec<Vec<f64>>, AppError>> {
    note(vec![s("embedAll"), n(texts.len() as f64)]);
    Box::pin(async move {
        let mut vectors = Vec::new();
        for text in &texts {
            vectors.push(start(embed(dimensions, text.clone())).await?);
        }
        if texts.iter().any(|t| t.to_string_lossy().contains("short")) {
            vectors.remove(0);
        }
        Ok(vectors)
    })
}

// --- memory worlds -------------------------------------------------------------------------------

fn config_of(world: &Value, dir: &str) -> UnifiedMemoryConfig {
    let c = world.get("config").unwrap();
    let max = c.get("max").and_then(Value::as_array).unwrap();
    let dimensions = num(c.get("dimensions").unwrap());
    let provided = opt_flag(c, "provider") == Some(true);
    UnifiedMemoryConfig {
        db_path: dir.to_owned(),
        dimensions,
        max_entries_per_tier: MaxEntriesPerTier {
            working: num(&max[0]),
            ephemeral: num(&max[1]),
            persistent: num(&max[2]),
        },
        ephemeral_ttl_ms: num(c.get("ttl").unwrap()),
        embedding_provider_id: provided.then(|| "fake".to_owned()),
        embedding_provider: provided.then(|| {
            Rc::new(move |text: JsString| {
                Box::pin(async move { start(embed(dimensions, text)).await })
                    as LocalFuture<'static, Result<Vec<f64>, AppError>>
            }) as EmbeddingFn
        }),
        embedding_provider_batch: (provided && opt_flag(c, "batch") == Some(true)).then(|| {
            Rc::new(move |texts| {
                Box::pin(async move { start(embed_all(dimensions, texts)).await })
                    as LocalFuture<'static, Result<Vec<Vec<f64>>, AppError>>
            }) as EmbeddingBatchFn
        }),
        ..default_memory_config()
    }
}

fn open_memory(world: &Value, dir: &str, db: &Db) -> AgentDbMemory {
    let memory = AgentDbMemory::new(config_of(world, dir), db.clone());
    let open: OpenStore = Rc::new(move |path, config| {
        Box::pin(async move {
            let store = open_agent_db_hnsw_store(path, config).await?;
            Ok(Rc::new(Noted(Rc::new(store))) as Rc<dyn AgentStore>)
        })
    });
    memory.set_store_opener(open);
    memory
}

fn numbers(v: &Value, key: &str) -> Option<Vec<f64>> {
    get(v, key).map(|a| a.as_array().unwrap().iter().map(num).collect())
}

fn new_entry(spec: &Value) -> NewUnifiedEntry {
    let mut read_from = Object::new();
    if let Some(source) = get(spec, "source") {
        read_from.insert("source", source.clone());
    }
    NewUnifiedEntry {
        entry: NewMemoryEntry {
            content: js_of(spec.get("content").unwrap()),
            last_accessed_at: None,
            tags: texts(spec, "tags"),
            importance: MemoryImportance::from(text(spec.get("importance").unwrap()).as_str()),
            archived: opt_flag(spec, "archived").unwrap_or(false),
            embedding: numbers(spec, "embedding"),
            metadata: get(spec, "metadata")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            chat_id: opt_text(spec, "chatId"),
            user_id: opt_text(spec, "userId"),
            project_id: opt_text(spec, "projectId"),
            shared: opt_flag(spec, "shared"),
            body: MemoryEntryBody::Other(opt_text(spec, "type")),
            read_from,
        },
        state: UnifiedState {
            embedding_provenance: opt_text(spec, "embeddingProvenance"),
            domain: opt_text(spec, "domain"),
            tier: MemoryTier::from(text(spec.get("tier").unwrap()).as_str()),
            expires_at: None,
            importance_score: num(spec.get("importanceScore").unwrap()),
            decayed_at: None,
            persistent_origin: None,
            hnsw_index: None,
            version: None,
        },
        created_at: opt_num(spec, "createdAt"),
    }
}

fn scope(v: &Value) -> Option<MemoryScope> {
    get(v, "scope").map(|v| MemoryScope {
        user_id: opt_text(v, "userId"),
        chat_id: opt_text(v, "chatId"),
        project_id: opt_text(v, "projectId"),
    })
}

fn words(v: &Value, key: &str) -> Option<Vec<String>> {
    get(v, key).map(|_| {
        texts(v, key)
            .iter()
            .map(JsString::to_string_lossy)
            .collect()
    })
}

fn base_options(v: &Value) -> BaseRetrievalOptions {
    BaseRetrievalOptions {
        limit: opt_num(v, "limit"),
        min_score: opt_num(v, "minScore"),
        tags: get(v, "tags").map(|_| texts(v, "tags")),
        types: words(v, "types").map(|a| {
            a.iter()
                .map(|t| MemoryEntryType::from(t.as_str()))
                .collect()
        }),
        importance: words(v, "importance").map(|a| {
            a.iter()
                .map(|t| MemoryImportance::from(t.as_str()))
                .collect()
        }),
        after: opt_num(v, "after"),
        before: opt_num(v, "before"),
        scope: scope(v),
        ..BaseRetrievalOptions::default()
    }
}

fn semantic_options(v: &Value) -> UnifiedMemoryQuery {
    UnifiedMemoryQuery {
        base: base_options(v),
        embedding: numbers(v, "embedding"),
        tier: opt_text(v, "tier").map(|t| MemoryTier::from(t.as_str())),
        use_mmr: opt_flag(v, "useMMR"),
        mmr_lambda: opt_num(v, "mmrLambda"),
        r#type: opt_text(v, "type").map(|t| MemoryEntryType::from(t.as_str())),
        ..UnifiedMemoryQuery::default()
    }
}

fn retrieval_options(query: &JsString, v: &Value) -> RetrievalOptions {
    let mode = match opt_text(v, "mode").as_deref() {
        Some("semantic") => RetrievalMode::Semantic(SemanticMode {
            query: query.clone(),
            embedding: None,
        }),
        Some("chat") => RetrievalMode::Chat(ChatMode {
            chat_id: opt_text(v, "chatId").unwrap(),
            query: None,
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

/// A member as the entry holds it: the stored value when the typed field cannot.
fn member(entry: &UnifiedMemoryEntry, name: &str, typed: Value) -> Value {
    match entry.base.read_from.get(name) {
        Some(Value::Undefined) => Value::Null,
        Some(kept) => kept.clone(),
        None => typed,
    }
}

fn hits(found: &[Hit]) -> Value {
    arr(found
        .iter()
        .map(|h| {
            let e = h.entry.borrow();
            arr(vec![
                s(&e.base.id),
                n(h.score),
                member(&e, "content", js(&e.base.content)),
                member(&e, "accessCount", n(e.base.access_count)),
            ])
        })
        .collect())
}

fn brief(entry: &EntryRef) -> Value {
    let e = entry.borrow();
    let (b, t) = (&e.base, &e.state);
    let own = |name: &str, typed: Value| member(&e, name, typed);
    arr(vec![
        s(&b.id),
        own("tier", s(t.tier.as_str())),
        own("type", maybe(e.body.entry_type(), |t| s(t.as_str()))),
        own("content", js(&b.content)),
        own("accessCount", n(b.access_count)),
        own("importanceScore", n(t.importance_score)),
        own("importance", s(b.importance.as_str())),
        own("archived", Value::Bool(b.archived)),
        own("tags", arr(b.tags.iter().map(js).collect())),
        own("expiresAt", maybe(t.expires_at, n)),
        own("lastAccessedAt", maybe(b.last_accessed_at, n)),
        own("chatId", maybe(b.chat_id.as_deref(), s)),
        own("userId", maybe(b.user_id.as_deref(), s)),
        own("projectId", maybe(b.project_id.as_deref(), s)),
        own("shared", maybe(b.shared, Value::Bool)),
        own("domain", maybe(t.domain.as_deref(), s)),
        own(
            "embeddingProvenance",
            maybe(t.embedding_provenance.as_deref(), s),
        ),
        maybe(b.embedding.as_ref(), |v| n(v.len() as f64)),
        own("metadata", Value::Object(b.metadata.clone())),
    ])
}

fn table(db: &Db, dir: &str, sql: &'static str) -> Result<Value, String> {
    let rows = on_file(db, dir, move |c| sb_sqlite::all(c, sql, &[]))?;
    Ok(arr(rows
        .iter()
        .map(|row| arr(row.iter().map(|(_, v)| v.clone()).collect()))
        .collect()))
}

fn files(dir: &Path) -> Value {
    let Ok(found) = std::fs::read_dir(dir) else {
        return Value::Null;
    };
    let mut names: Vec<String> = found
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    arr(names
        .iter()
        .map(|name| {
            let kept = name
                .ends_with(".json")
                .then(|| std::fs::read_to_string(dir.join(name)).unwrap());
            arr(vec![s(name), maybe(kept.as_deref(), s)])
        })
        .collect())
}

fn on_file<R: Send + 'static>(
    db: &Db,
    dir: &str,
    work: impl FnOnce(&sb_sqlite::Connection) -> Result<R, sb_sqlite::DbError> + Send + 'static,
) -> Result<R, String> {
    let failed = |e: sb_sqlite::DbError| format!("{}: {}", e.name(), e.message());
    let handle = db.open(&format!("{dir}/memory.db")).map_err(failed)?;
    let done = db.with(&handle, work).map_err(failed);
    db.close(&handle).map_err(failed)?;
    done
}

fn all_of<T>(v: &Value, key: &str, make: impl Fn(&Value) -> T) -> Vec<T> {
    get(v, key)
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |a| a.iter().map(make).collect())
}

fn analysis(v: &Value) -> StradaProjectAnalysis {
    let t = |v: &Value, key: &str| opt_text(v, key).unwrap_or_default();
    let x = |v: &Value, key: &str| opt_num(v, key).unwrap_or(0.0);
    let l = |v: &Value, key: &str| words(v, key).unwrap_or_default();
    StradaProjectAnalysis {
        modules: all_of(v, "modules", |m| ModuleInfo {
            name: t(m, "name"),
            class_name: t(m, "className"),
            file_path: t(m, "filePath"),
            namespace: t(m, "namespace"),
            systems: l(m, "systems"),
            services: l(m, "services"),
            dependencies: l(m, "dependencies"),
            line_number: x(m, "lineNumber"),
        }),
        systems: all_of(v, "systems", |m| SystemInfo {
            name: t(m, "name"),
            file_path: t(m, "filePath"),
            namespace: t(m, "namespace"),
            base_class: t(m, "baseClass"),
            line_number: x(m, "lineNumber"),
        }),
        components: all_of(v, "components", |m| ComponentInfo {
            name: t(m, "name"),
            file_path: t(m, "filePath"),
            namespace: t(m, "namespace"),
            is_readonly: opt_flag(m, "isReadonly").unwrap(),
            line_number: x(m, "lineNumber"),
        }),
        services: all_of(v, "services", |m| ServiceInfo {
            interface_name: t(m, "interfaceName"),
            implementation_name: t(m, "implementationName"),
            interface_file: t(m, "interfaceFile"),
            implementation_file: t(m, "implementationFile"),
            namespace: t(m, "namespace"),
        }),
        mediators: all_of(v, "mediators", |m| MediatorInfo {
            name: t(m, "name"),
            view_type: t(m, "viewType"),
            file_path: t(m, "filePath"),
            namespace: t(m, "namespace"),
            line_number: x(m, "lineNumber"),
        }),
        controllers: all_of(v, "controllers", |m| ControllerInfo {
            name: t(m, "name"),
            model_type: t(m, "modelType"),
            file_path: t(m, "filePath"),
            namespace: t(m, "namespace"),
            line_number: x(m, "lineNumber"),
        }),
        events: all_of(v, "events", |m| EventUsage {
            event_type: t(m, "eventType"),
            action: EventAction::Publish,
            file_path: t(m, "filePath"),
            line_number: x(m, "lineNumber"),
            class_name: t(m, "className"),
        }),
        dependencies: all_of(v, "dependencies", |m| DependencyEdge {
            from: t(m, "from"),
            to: t(m, "to"),
            r#type: DependencyKind::UsesEvent,
        }),
        asmdefs: all_of(v, "asmdefs", |m| AsmdefInfo {
            name: t(m, "name"),
            file_path: t(m, "filePath"),
            root_namespace: t(m, "rootNamespace"),
            references: l(m, "references"),
        }),
        prefabs: all_of(v, "prefabs", |m| PrefabInfo {
            name: t(m, "name"),
            file_path: t(m, "filePath"),
            script_guids: l(m, "scriptGuids"),
        }),
        scenes: all_of(v, "scenes", |m| SceneInfo {
            name: t(m, "name"),
            file_path: t(m, "filePath"),
            root_object_count: x(m, "rootObjectCount"),
        }),
        cs_file_count: x(v, "csFileCount"),
        analyzed_file_count: x(v, "analyzedFileCount"),
        skipped_files: all_of(v, "skippedFiles", |m| SkippedFileInfo {
            file_path: t(m, "filePath"),
            reason: t(m, "reason"),
        }),
        analyzed_at: num(v.get("analyzedAt").unwrap()),
    }
}

struct World {
    given: Value,
    root: PathBuf,
    dir: String,
    db: Db,
    memory: RefCell<AgentDbMemory>,
    ids: RefCell<Vec<String>>,
}

fn failed(e: AppError) -> String {
    format!("{}: {}", e.name, e.message)
}

impl World {
    fn path(&self, name: &Value) -> PathBuf {
        let path = self.root.join(text(name));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        path
    }

    fn id(&self, at: &Value) -> String {
        if at.as_str().is_some() {
            return text(at);
        }
        let ids = self.ids.borrow();
        ids.get(num(at) as usize % ids.len().max(1))
            .cloned()
            .unwrap_or_else(|| "missing".to_owned())
    }

    /// One operation; it notes its own end.
    fn perform(self: Rc<Self>, step: Value) -> LocalFuture<'static, ()> {
        Box::pin(async move {
            let step = step.as_array().unwrap();
            let op = text(&step[0]);
            let outcome = self.outcome(&op, &step[1..]).await;
            note(match outcome {
                Ok(value) => vec![s(&op), s("ok"), value],
                Err(error) => vec![s(&op), s("err"), s(&error)],
            });
        })
    }

    async fn outcome(self: &Rc<Self>, op: &str, args: &[Value]) -> Result<Value, String> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Undefined);
        let m = self.memory.borrow().clone();
        let tier = |i: usize| MemoryTier::from(text(&arg(i)).as_str());
        Ok(match op {
            "init" => {
                let done = start(async move { m.initialize().await }).await;
                done.map_err(failed)?;
                Value::Null
            }
            "shutdown" => {
                let done = start(async move { m.shutdown().await }).await;
                done.map_err(failed)?;
                Value::Null
            }
            "open" => {
                *self.memory.borrow_mut() = open_memory(&self.given, &self.dir, &self.db);
                Value::Null
            }
            "store" => {
                let entry = new_entry(&arg(0));
                let stored = start(async move { m.store_entry(entry).await }).await;
                let entry = stored.map_err(failed)?;
                self.ids.borrow_mut().push(entry.borrow().base.id.clone());
                brief(&entry)
            }
            "retrieve" => {
                let query = js_of(&arg(0));
                let options = retrieval_options(&query, &arg(1));
                hits(&start(m.retrieve(&query, &options)).await.map_err(failed)?)
            }
            "semantic" => {
                let found = m.retrieve_semantic(&js_of(&arg(0)), semantic_options(&arg(1)));
                hits(&start(found).await.map_err(failed)?)
            }
            "hybrid" => {
                let v = arg(1);
                let options = HybridOptions {
                    semantic_weight: opt_num(&v, "semanticWeight"),
                    tier: opt_text(&v, "tier").map(|t| MemoryTier::from(t.as_str())),
                    limit: opt_num(&v, "limit"),
                    use_mmr: opt_flag(&v, "useMMR"),
                    scope: scope(&v),
                };
                hits(&start(m.retrieve_hybrid(&js_of(&arg(0)), Some(options))).await)
            }
            "tier" => {
                let found = start(m.get_by_tier(tier(0), arg(1).as_number())).await;
                arr(found.iter().map(brief).collect())
            }
            "promote" => brief(
                &start(m.promote_entry(&self.id(&arg(0)), tier(1)))
                    .await
                    .map_err(failed)?,
            ),
            "demote" => brief(
                &start(m.demote_entry(&self.id(&arg(0)), tier(1)))
                    .await
                    .map_err(failed)?,
            ),
            "cleanup" => {
                let removed = start(async move { m.cleanup_expired().await }).await;
                n(removed.map_err(failed)?)
            }
            "stats" => {
                let found = m.get_stats().map_err(failed)?;
                let b = &found.base;
                arr(vec![
                    n(b.total_entries),
                    Value::Object(b.entries_by_type.clone()),
                    Value::Object(b.entries_by_importance.clone()),
                    n(b.archived_count),
                    n(b.storage_size_bytes),
                    obj(found
                        .entries_by_tier
                        .iter()
                        .map(|(t, v)| (t.as_str(), n(*v)))
                        .collect()),
                    n(found.hnsw_stats.indexed_vectors),
                    n(found.hnsw_stats.dimensions),
                    n(found.hnsw_stats.max_elements),
                    n(found.cache_stats.max_size),
                    arr(found
                        .tier_stats
                        .iter()
                        .map(|(_, t)| n(t.average_importance))
                        .collect()),
                    n(found.performance.total_searches),
                ])
            }
            "health" => {
                let h = m.get_index_health().map_err(failed)?;
                obj(vec![
                    ("isHealthy", Value::Bool(h.is_healthy)),
                    ("issues", arr(h.issues.iter().map(js).collect())),
                    ("fillRatio", n(h.fill_ratio)),
                    ("averageConnections", n(h.average_connections)),
                    ("fragmentationRatio", n(h.fragmentation_ratio)),
                ])
            }
            "rebuild" => {
                let done = start(async move { m.rebuild_index(Vec::new()).await }).await;
                done.map_err(failed)?;
                Value::Null
            }
            "awaiting" => n(m.count_entries_awaiting_re_embed()),
            "reembed" => {
                let options = ReEmbedOptions {
                    batch_size: Some(num(&arg(0))),
                    pause_ms: Some(0.0),
                    ..ReEmbedOptions::default()
                };
                let done = start(async move { m.re_embed_hash_entries(options).await }).await;
                let r = done.map_err(failed)?;
                let mut found = vec![
                    ("migrated", n(r.migrated)),
                    ("total", n(r.total)),
                    ("skipped", n(r.skipped)),
                    ("hashDetected", n(r.hash_detected)),
                    ("unknownDetected", n(r.unknown_detected)),
                    ("foreignDetected", n(r.foreign_detected)),
                ];
                if r.stopped {
                    found.push(("stopped", Value::Bool(true)));
                }
                obj(found)
            }
            "marker" => Value::Bool(start(m.has_migration_marker(&text(&arg(0)))).await),
            "marker_set" => {
                let metadata = arg(1).as_object().cloned();
                start(m.set_migration_marker(&text(&arg(0)), metadata)).await;
                Value::Null
            }
            "sweep" => {
                let sweep = m.run_auto_tiering_sweep(num(&arg(0)), num(&arg(1)));
                start(sweep).await.map_err(failed)?;
                Value::Null
            }
            "decay_config" => {
                let v = arg(0);
                let lambdas = v.get("lambdas").unwrap();
                m.set_decay_config(MemoryDecayConfig {
                    enabled: opt_flag(&v, "enabled").unwrap(),
                    lambdas: DecayLambdas {
                        working: num(lambdas.get("working").unwrap()),
                        ephemeral: num(lambdas.get("ephemeral").unwrap()),
                        persistent: num(lambdas.get("persistent").unwrap()),
                    },
                    exempt_domains: words(&v, "exemptDomains").unwrap(),
                    timeout_ms: num(v.get("timeoutMs").unwrap()),
                });
                Value::Null
            }
            "decay" => {
                decay_sweep(&m);
                Value::Null
            }
            "decay_stats" => {
                let d = m.get_decay_stats();
                let tier = |t: &DecayTierStats| {
                    obj(vec![
                        ("entries", n(t.entries)),
                        ("avgScore", n(t.avg_score)),
                        ("atFloor", n(t.at_floor)),
                        ("lambda", n(t.lambda)),
                    ])
                };
                obj(vec![
                    ("enabled", Value::Bool(d.enabled)),
                    (
                        "tiers",
                        obj(d.tiers.iter().map(|(k, t)| (k.as_str(), tier(t))).collect()),
                    ),
                    ("exemptDomains", strings(&d.exempt_domains)),
                    ("totalExempt", n(d.total_exempt)),
                ])
            }
            "cache" => {
                let (path, found) = (text(&arg(0)), analysis(&arg(1)));
                let done = start(async move { m.cache_analysis(found, &path).await }).await;
                done.map_err(failed)?;
                Value::Null
            }
            "cached" => {
                let found = m.get_cached_analysis(&text(&arg(0)), arg(1).as_number());
                Value::Bool(start(found).await.is_some())
            }
            "tiering" => {
                m.start_auto_tiering(num(&arg(0)), num(&arg(1)), num(&arg(2)));
                Value::Null
            }
            "tiering_stop" => {
                m.stop_auto_tiering();
                Value::Null
            }
            "decaying" => {
                m.start_decay(num(&arg(0)));
                Value::Null
            }
            "decaying_stop" => {
                m.stop_decay();
                Value::Null
            }
            "timers" => arr(vec![
                Value::Bool(m.tiering_timer_is_set()),
                Value::Bool(m.decay_timer_is_set()),
            ]),
            "advance" => {
                sb_rt::sleep(num(&arg(0))).await;
                Value::Null
            }
            "fire" => {
                sb_rt::sleep(num(&arg(0))).await;
                sb_rt::set_immediate().await;
                if arg(1) != Value::Undefined {
                    start(self.clone().perform(arg(1))).await;
                }
                settled().await;
                Value::Null
            }
            "fake" => {
                let dimensions = num(self.given.get("config").unwrap().get("dimensions").unwrap());
                m.set_store(Some(Rc::new(Fake::new(arg(0), dimensions))));
                Value::Null
            }
            "no_store" => {
                m.set_store(None);
                Value::Null
            }
            "file" => {
                std::fs::write(self.path(&arg(0)), "x").unwrap();
                Value::Null
            }
            "link" => {
                sb_log::node_fs::symlink(&text(&arg(0)), self.path(&arg(1)).to_str().unwrap())
                    .unwrap();
                Value::Null
            }
            // What the vector store left on disk.
            "files" => files(&Path::new(&self.dir).join("hnsw")),
            "exec" => {
                let sql = text(&arg(0));
                on_file(&self.db, &self.dir, move |c| sb_sqlite::exec(c, &sql))?;
                Value::Null
            }
            "row" => {
                const ROW: &str = "INSERT INTO memories (id, key, value, metadata, embedding, created_at, updated_at) VALUES (?, 'k', ?, ?, unhex(?), ?, 1)";
                let values = args.to_vec();
                on_file(&self.db, &self.dir, move |c| {
                    sb_sqlite::run(c, ROW, &values)
                })?;
                Value::Null
            }
            "dump" => table(
                &self.db,
                &self.dir,
                "SELECT id, key, value, metadata, hex(embedding) e, embedding IS NULL n, created_at FROM memories ORDER BY rowid",
            )?,
            "decayed" => table(
                &self.db,
                &self.dir,
                "SELECT d.* FROM memory_decay d LEFT JOIN memories m USING (id) ORDER BY m.rowid",
            )?,
            // The call, some microtasks later.
            "after" => {
                for _ in 0..num(&arg(0)) as usize {
                    yield_now().await;
                }
                start(self.clone().perform(arg(1))).await;
                Value::Null
            }
            "all" => {
                mark("##tick 0");
                let counting = start(count(num(&arg(0)) as usize));
                let running: Vec<_> = args[1..]
                    .iter()
                    .map(|sub| start(self.clone().perform(sub.clone())))
                    .collect();
                counting.await;
                sb_rt::all(running).await;
                mark("##tick -");
                Value::Null
            }
            other => panic!("no op {other}"),
        })
    }
}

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

fn masked(trace: Vec<Value>, clock: f64, root: &Path) -> Value {
    Mask {
        clock,
        dir: root.to_str().unwrap().to_owned(),
        uuids: Vec::new(),
    }
    .walk(&arr(trace))
}

async fn memory_world(given: Value, clock: f64) -> Value {
    let temp = sb_replay::TempDir::new().unwrap();
    let root = PathBuf::from(sb_js::path::join(&[&temp.path(), "world"]));
    std::fs::create_dir_all(&root).unwrap();
    let sub = text(given.get("config").unwrap().get("sub").unwrap());
    let dir = root.join(sub).to_str().unwrap().to_owned();
    let db = Db::spawn().unwrap();
    let steps = given.get("steps").cloned().unwrap();
    let world = Rc::new(World {
        memory: RefCell::new(open_memory(&given, &dir, &db)),
        given,
        root,
        dir,
        db,
        ids: RefCell::default(),
    });
    let mut trace = Vec::new();
    for step in steps.as_array().unwrap() {
        world.clone().perform(step.clone()).await;
        settled().await;
        collect(&mut trace);
    }
    masked(trace, clock, &world.root)
}

// --- the session summarizer ----------------------------------------------------------------------

struct Provider(Value);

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
        _system: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let Some(ConversationMessage::User(UserMessage {
            content: UserContent::Text(said),
        })) = messages.first()
        else {
            panic!("the summarizer asks with one text");
        };
        let units = said.units();
        let part = |from: usize, to: usize| js(&JsString::from_units(units[from..to].to_vec()));
        note(vec![
            s("chat"),
            s(messages[0].role()),
            n(units.len() as f64),
            part(0, units.len().min(60)),
            part(units.len().saturating_sub(20), units.len()),
            n(tools.len() as f64),
        ]);
        if let Some(fails) = get(&self.0, "fails") {
            return Err(AppError {
                name: "TypeError".to_owned(),
                code: fails.as_str().map(JsString::to_string_lossy),
                ..AppError::new("provider down")
            });
        }
        Ok(ProviderResponse {
            text: js_of(self.0.get("reply").unwrap()),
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

fn message(v: &Value) -> ConversationMessage {
    let content = v.get("content").unwrap();
    if text(v.get("role").unwrap()) == "assistant" {
        return ConversationMessage::Assistant(AssistantMessage {
            content: js_of(content),
            tool_calls: None,
            stop_reason: None,
        });
    }
    let content = match content.as_array() {
        Some(blocks) => UserContent::Blocks(
            blocks
                .iter()
                .map(|b| match get(b, "text") {
                    Some(text) => MessageContent::Text { text: js_of(text) },
                    None => MessageContent::ToolResult {
                        tool_use_id: "t".into(),
                        content: js_of(b.get("content").unwrap()),
                        is_error: None,
                    },
                })
                .collect(),
        ),
        // A long message is written as a text and how often it comes.
        None => UserContent::Text(JsString::from_units(
            js_of(content)
                .units()
                .repeat(opt_num(v, "times").unwrap_or(1.0) as usize),
        )),
    };
    ConversationMessage::User(UserMessage { content })
}

fn summary_value(found: &SessionSummary) -> Value {
    obj(vec![
        ("summary", js(&found.summary)),
        ("keyDecisions", arr(found.key_decisions.clone())),
        ("openItems", arr(found.open_items.clone())),
        ("topics", arr(found.topics.clone())),
    ])
}

async fn summary_world(input: Value, clock: f64) -> Value {
    let db = Db::spawn().unwrap();
    let handle = db.open(":memory:").unwrap();
    let store = Rc::new(TaskExecutionStore::new(db.clone(), handle.clone()).unwrap());
    let closed = opt_flag(&input, "closed") == Some(true);
    if closed {
        db.close(&handle).unwrap();
    }
    let messages: Vec<_> = all_of(&input, "messages", message);
    let keep = opt_flag(&input, "keep") == Some(true);
    let summarizer = SessionSummarizer::new(Rc::new(Provider(input)), store.clone());
    mark("##tick 0");
    let counting = start(count(60));
    let found = start(async move {
        let found = if keep {
            start(async move {
                summarizer
                    .summarize_and_update_profile("chat-a".to_owned(), messages)
                    .await
            })
            .await
        } else {
            start(async move { summarizer.summarize("chat-a", messages).await }).await
        };
        note(vec![s("found"), summary_value(&found)]);
    });
    counting.await;
    found.await;
    mark("##tick -");
    if !closed {
        let kept = store.get_memory("chat-a").unwrap();
        note(vec![
            s("kept"),
            maybe(kept, |k| {
                arr(vec![
                    maybe(k.session_summary.as_deref(), s),
                    k.open_items,
                    k.topics,
                ])
            }),
        ]);
    }
    let mut trace = Vec::new();
    collect(&mut trace);
    masked(trace, clock, Path::new("no directory"))
}

fn run_case(case: &Case) -> Outcome {
    logs();
    let (op, input) = (case.op.clone(), case.input.clone());
    let hooks = sb_rt::Hooks {
        rejection: Box::new(|_, thrown| note(vec![s("unhandled"), s(&thrown.0)])),
        ..sb_rt::Hooks::default()
    };
    let value = sb_rt::run_with(hooks, async move {
        sb_rt::use_virtual_time();
        let clock = sb_rt::date_now();
        let world = shifted(&input, clock);
        collect(&mut Vec::new());
        match op.as_str() {
            "check" => memory_world(world, clock).await,
            "summarize" => summary_world(world, clock).await,
            other => panic!("no world {other}"),
        }
    })
    .unwrap();
    Outcome::Ok(value)
}

#[test]
fn replays_the_checked_worlds() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-memory/W5-MEM2/check.json");
    let mut cases = sb_replay::load_here(&fixture).unwrap();
    // Its database is one byte long, which SQLite takes for empty on Unix and nowhere else.
    if cfg!(windows) {
        cases.retain(|case| case.name != "no database");
    }
    assert!(!cases.is_empty(), "{}: no cases", fixture.display());
    let report = sb_replay::replay(&cases, run_case);
    assert!(report.failed == 0, "{}: {report}", fixture.display());
    eprintln!("{report}");
}
