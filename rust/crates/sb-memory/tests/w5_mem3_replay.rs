//! The worlds `W5-MEM3/record.ts` ran on `FileMemoryManager`, `AgentDBAdapter` and
//! `MemoryMigrator`, run on the port; every trace must be equal.

#![allow(clippy::unwrap_used, clippy::string_slice)]

mod unmeasured_store;

use std::path::{Path, PathBuf};
use std::rc::Rc;

use sb_contracts::memory::memory_interface::*;
use sb_contracts::memory::unified::unified_memory_interface::*;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::Level;
use sb_log::logger::{create_logger, get_log_ring_buffer};
use sb_memory::memory::file_memory_manager::{
    FileMemoryManager, analysis_from_json, analysis_to_json,
};
use sb_memory::memory::unified::agentdb_adapter::AgentDbAdapter;
use sb_memory::memory::unified::agentdb_memory::AgentDbMemory;
use sb_memory::memory::unified::migration::{
    MemoryMigrator, MigrationConfig, MigrationTarget, TierAssignment, run_automatic_migration,
};
use sb_replay::{Case, Outcome};
use sb_sqlite::Db;
use unmeasured_store::unmeasured;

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
    get(v, key).map(|x| *x == Value::Bool(true))
}

fn items(v: &Value) -> &[Value] {
    match v {
        Value::Array(items) => items,
        _ => &[],
    }
}

fn texts(v: &Value, key: &str) -> Vec<JsString> {
    get(v, key)
        .map(|x| items(x).iter().map(js_of).collect())
        .unwrap_or_default()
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

// --- masking, as record.ts does it -----------------------------------------------

struct Mask {
    clock: f64,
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
        let text = names(&text);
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

/// The names a run draws: temporary files, quarantined files and backup directories.
fn names(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("corrupt-") {
            out.push_str("corrupt-<at>");
            rest = after.trim_start_matches(|c: char| c.is_ascii_digit() || "TZ.-".contains(c));
        } else if let Some(after) = rest.strip_prefix("backup/")
            && after
                .as_bytes()
                .get(..13)
                .is_some_and(|d| d.iter().all(u8::is_ascii_digit))
        {
            out.push_str("backup/<at>");
            rest = &after[13..];
        } else if let Some(after) = temporary(rest) {
            out.push_str(".<tmp>");
            rest = after;
        } else {
            out.push(first);
            rest = &rest[first.len_utf8()..];
        }
    }
    out
}

/// What follows `.<pid>.<counter>.<8 hex>.tmp`.
fn temporary(text: &str) -> Option<&str> {
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let rest = text.strip_prefix('.')?;
    let pid = digits(rest);
    let rest = rest.get(pid..)?.strip_prefix('.')?;
    let counter = digits(rest);
    let rest = rest.get(counter..)?.strip_prefix('.')?;
    let hex = rest.get(..8)?;
    if pid == 0 || counter == 0 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    rest.get(8..)?.strip_prefix(".tmp")
}

fn masked(clock: f64, dirs: &[&str], trace: Vec<Value>) -> Value {
    let mut value = arr(trace);
    for dir in dirs {
        value = without(&value, dir);
    }
    Mask {
        clock,
        uuids: Vec::new(),
    }
    .walk(&value)
}

/// `text` with `dir` written as `<dir>`. What lies under it is compared with `/`, as the
/// recording has it: on Windows the product joins with `\`, as the original does there.
fn named(text: &str, dir: &str) -> String {
    // Inside a JSON text the file holds, every `\` is written twice.
    let escaped = dir.replace('\\', "\\\\");
    let text = match cfg!(windows) {
        true => text.replace(&escaped, dir),
        false => text.to_owned(),
    };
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

fn without(v: &Value, dir: &str) -> Value {
    match v {
        Value::String(text) => match String::from_utf16(text.units()) {
            Ok(text) => s(&named(&text, dir)),
            Err(_) => v.clone(),
        },
        Value::Array(a) => arr(a.iter().map(|x| without(x, dir)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), without(x, dir)))
                .collect(),
        ),
        _ => v.clone(),
    }
}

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
        ("averageQueryTimeMs", s("<timings>")),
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

fn thrown(error: &AppError) -> Value {
    s(&format!("{}: {}", error.name, error.message))
}

fn outcome(op: &str, result: Result<Value, AppError>) -> Value {
    match result {
        Ok(value) => arr(vec![s(op), s("ok"), value]),
        Err(error) => arr(vec![s(op), s("err"), thrown(&error)]),
    }
}

/// `<iso:-5>` in a file is the time of the recording's clock.
fn timed(content: &str) -> String {
    let mut parts = content.split("<iso:");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (offset, rest) = part.split_once('>').unwrap();
        let at = sb_rt::date_now() + offset.parse::<f64>().unwrap();
        out.push_str(&sb_js::date::to_iso_string(at).unwrap());
        out.push_str(rest);
    }
    out
}

/// `null` makes a directory of the name.
fn plant(dir: &str, files: &Value) {
    for (name, content) in files.as_object().unwrap().iter() {
        let path = Path::new(dir).join(name.to_string());
        if *content == Value::Null {
            std::fs::create_dir_all(&path).unwrap();
        } else {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            // A directory planted over a file takes its place.
            std::fs::write(&path, timed(&text(content))).unwrap();
        }
    }
}

fn files(dir: &Path, under: &str) -> Vec<Value> {
    let Ok(entries) = std::fs::read_dir(dir.join(under)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| !name.starts_with("memory.db") && !name.starts_with("hnsw"))
        .collect();
    names.sort();
    names
        .into_iter()
        .flat_map(|name| {
            let path = if under.is_empty() {
                name
            } else {
                format!("{under}/{name}")
            };
            if dir.join(&path).is_dir() {
                let mut found = vec![arr(vec![s(&format!("{path}/")), Value::Null])];
                found.extend(files(dir, &path));
                found
            } else {
                let content = std::fs::read_to_string(dir.join(&path)).unwrap();
                vec![arr(vec![s(&path), s(&content)])]
            }
        })
        .collect()
}

fn kind_of(entry: &MemoryEntry) -> Value {
    match entry.base.read_from.get("type") {
        Some(kept) => kept.clone(),
        None => entry
            .body
            .entry_type()
            .map_or(Value::Null, |t| s(t.as_str())),
    }
}

/// The members record.ts lists as `whole`: a kept one counts and not its field.
fn whole(entry: &MemoryEntry) -> Value {
    let base = &entry.base;
    let state = base.unified.as_deref();
    let mut fields = vec![
        ("type", entry.body.entry_type().map(|t| s(t.as_str()))),
        ("chatId", base.chat_id.as_deref().map(s)),
        ("userId", base.user_id.as_deref().map(s)),
        ("projectId", base.project_id.as_deref().map(s)),
        ("shared", base.shared.map(Value::Bool)),
        ("tags", Some(arr(base.tags.iter().map(js).collect()))),
        ("importance", Some(s(base.importance.as_str()))),
        ("archived", Some(Value::Bool(base.archived))),
        ("metadata", Some(Value::Object(base.metadata.clone()))),
        (
            "domain",
            state.and_then(|state| state.domain.as_deref()).map(s),
        ),
        ("tier", state.map(|state| s(state.tier.as_str()))),
    ];
    let mut version = state.and_then(|state| state.version).map(n);
    let own = match &entry.body {
        MemoryEntryBody::Conversation(f) => vec![
            ("userMessage", Some(js(&f.user_message))),
            ("assistantMessage", f.assistant_message.as_ref().map(js)),
            ("turnNumber", f.turn_number.map(n)),
        ],
        MemoryEntryBody::Analysis(f) => {
            version = f.version.as_deref().map(s).or(version);
            vec![
                ("projectPath", Some(s(&f.project_path))),
                ("category", Some(s(f.category.as_str()))),
                ("analysisVersion", f.analysis_version.as_deref().map(s)),
            ]
        }
        MemoryEntryBody::Note(f) => vec![
            ("title", f.title.as_ref().map(js)),
            ("source", Some(js(&f.source))),
        ],
        MemoryEntryBody::Error(f) => vec![
            ("errorCategory", Some(js(&f.error_category))),
            ("errorCode", f.error_code.as_deref().map(s)),
            ("location", f.location.as_ref().map(js)),
            ("resolved", Some(Value::Bool(f.resolved))),
            ("resolution", f.resolution.as_ref().map(js)),
        ],
        MemoryEntryBody::Command(f) => vec![
            ("command", Some(js(&f.command))),
            ("workingDirectory", Some(s(&f.working_directory))),
            ("exitCode", Some(n(f.exit_code))),
            ("success", Some(Value::Bool(f.success))),
        ],
        MemoryEntryBody::Task(f) => vec![
            ("task", Some(js(&f.task))),
            ("status", Some(s(f.status.as_str()))),
            ("parentTaskId", f.parent_task_id.as_deref().map(s)),
            ("dueDate", f.due_date.map(n)),
        ],
        MemoryEntryBody::Project(f) => vec![("source", f.source.as_ref().map(js))],
        MemoryEntryBody::Other(_) => Vec::new(),
    };
    fields.push(("version", version));
    fields.extend(own);
    let mut out = Object::new();
    for (name, field) in fields {
        let value = base.read_from.get(name).cloned().or(field);
        if let Some(value) = value.filter(|value| *value != Value::Undefined) {
            out.insert(name, value);
        }
    }
    Value::Object(out)
}

type Step = LocalFuture<'static, Result<Value, AppError>>;

/// `together` of record.ts: every step started at once, each after its number of ticks.
async fn together(
    steps: &Value,
    order: Rc<std::cell::RefCell<Vec<Value>>>,
    run: impl Fn(Value) -> Step + Clone + 'static,
) -> Value {
    let started: Vec<_> = items(steps)
        .iter()
        .enumerate()
        .map(|(i, step)| {
            let (ticks, step) = (num(&items(step)[0]), items(step)[1].clone());
            let (order, run) = (order.clone(), run.clone());
            sb_rt::start(async move {
                for _ in 0..ticks as usize {
                    sb_rt::yield_now().await;
                }
                let op = text(&items(&step)[0]);
                let result = sb_rt::start(run(step)).await;
                order.borrow_mut().push(n(i as f64));
                outcome(&op, result)
            })
        })
        .collect();
    let mut outcomes = Vec::new();
    for step in started {
        outcomes.push(step.await);
    }
    arr(outcomes)
}

/// `await f()` of an `async` function whose arguments are borrowed: its promise takes a tick.
async fn awaited<T>(call: impl Future<Output = T>) -> T {
    let value = call.await;
    sb_rt::yield_now().await;
    value
}

/// `ticksOf` of record.ts.
async fn ticks_of(step: Step) -> Value {
    let done = Rc::new(std::cell::Cell::new(false));
    let running = sb_rt::start(step);
    let (watched, set) = (running.clone(), done.clone());
    sb_rt::start(async move {
        let _ = watched.await;
        set.set(true);
    });
    let mut ticks = 0;
    while !done.get() && ticks < 1000 {
        sb_rt::yield_now().await;
        ticks += 1;
    }
    let _ = running.await;
    if ticks < 1000 {
        n(f64::from(ticks))
    } else {
        s("waits")
    }
}

// --- inputs -----------------------------------------------------------------------------------

fn conversation_options(v: &Value) -> Option<StoreConversationOptions> {
    (*v != Value::Null).then(|| StoreConversationOptions {
        tags: get(v, "tags").map(|_| texts(v, "tags")),
        importance: opt_text(v, "importance").map(|i| MemoryImportance::from(i.as_str())),
        turn_number: opt_num(v, "turnNumber"),
        user_message: get(v, "userMessage").map(js_of),
        assistant_message: get(v, "assistantMessage").map(js_of),
        user_id: opt_text(v, "userId"),
    })
}

fn base_options(v: &Value) -> BaseRetrievalOptions {
    BaseRetrievalOptions {
        limit: opt_num(v, "limit"),
        min_score: opt_num(v, "minScore"),
        tags: get(v, "tags").map(|_| texts(v, "tags")),
        types: get(v, "types").map(|t| {
            items(t)
                .iter()
                .map(|t| MemoryEntryType::from(text(t).as_str()))
                .collect()
        }),
        importance: get(v, "importance").map(|i| {
            items(i)
                .iter()
                .map(|i| MemoryImportance::from(text(i).as_str()))
                .collect()
        }),
        sort_by: get(v, "sortBy").map(|by| match text(by).as_str() {
            "newest" => SortOrder::Newest,
            "oldest" => SortOrder::Oldest,
            "most_accessed" => SortOrder::MostAccessed,
            _ => SortOrder::Relevance,
        }),
        include_archived: opt_flag(v, "includeArchived"),
        scope: get(v, "scope").map(|scope| MemoryScope {
            user_id: opt_text(scope, "userId"),
            chat_id: opt_text(scope, "chatId"),
            project_id: opt_text(scope, "projectId"),
        }),
        ..BaseRetrievalOptions::default()
    }
}

fn retrieval_options(v: &Value) -> RetrievalOptions {
    let query = get(v, "query").map(js_of);
    let mode = match text(v.get("mode").unwrap()).as_str() {
        "text" => RetrievalMode::Text(TextMode {
            query: query.unwrap_or_default(),
            use_tf_idf: None,
        }),
        "semantic" => RetrievalMode::Semantic(SemanticMode {
            query: query.unwrap_or_default(),
            embedding: None,
        }),
        "hybrid" => RetrievalMode::Hybrid(HybridMode {
            query: query.unwrap_or_default(),
            semantic_weight: None,
        }),
        "chat" => RetrievalMode::Chat(ChatMode {
            chat_id: opt_text(v, "chatId").unwrap(),
            query,
        }),
        _ => RetrievalMode::Type(TypeMode { query }),
    };
    RetrievalOptions {
        base: base_options(v),
        mode,
    }
}

// --- the file backend -------------------------------------------------------------------------

fn memory_stats(stats: &MemoryStats) -> Value {
    obj(vec![
        ("totalEntries", n(stats.total_entries)),
        (
            "entriesByType",
            Value::Object(stats.entries_by_type.clone()),
        ),
        (
            "entriesByImportance",
            Value::Object(stats.entries_by_importance.clone()),
        ),
        ("conversationCount", n(stats.conversation_count)),
        ("noteCount", n(stats.note_count)),
        ("errorCount", n(stats.error_count)),
        ("archivedCount", n(stats.archived_count)),
        ("hasAnalysisCache", Value::Bool(stats.has_analysis_cache)),
        ("storageSizeBytes", n(stats.storage_size_bytes)),
        ("averageQueryTimeMs", n(stats.average_query_time_ms)),
    ])
}

fn health_value(health: &MemoryHealth) -> Value {
    obj(vec![
        ("healthy", Value::Bool(health.healthy)),
        ("issues", arr(health.issues.iter().map(js).collect())),
        ("storageUsagePercent", n(health.storage_usage_percent)),
        ("indexHealth", s(health.index_health.as_str())),
    ])
}

/// The lines record.ts keeps.
fn own_lines(mark: &str) -> Vec<Value> {
    lines_since(mark)
        .into_iter()
        .filter(|line| {
            let message = text(&items(line)[2]);
            [
                "[FileMemoryManager]",
                "[MemoryMigrator]",
                "Memory manager initialized",
                "Memory flushed",
            ]
            .iter()
            .any(|start| message.starts_with(start))
        })
        .collect()
}

/// Lets what a step left running finish.
async fn settle() {
    for _ in 0..50 {
        sb_rt::yield_now().await;
    }
}

fn manager(world: &Value, dir: &str) -> FileMemoryManager {
    FileMemoryManager::new(dir, opt_num(world, "max"))
}

#[derive(Clone)]
struct FileWorld {
    world: Value,
    dir: String,
    memory: Rc<std::cell::RefCell<FileMemoryManager>>,
    /// What the steps a timer started came to.
    late: Rc<std::cell::RefCell<Vec<Value>>>,
}

fn file_step(at: FileWorld, step: Value) -> Step {
    Box::pin(run_file_step(at, step))
}

async fn run_file_step(at: FileWorld, step: Value) -> Result<Value, AppError> {
    let (op, args) = items(&step).split_first().unwrap();
    let dir = at.dir.as_str();
    let memory = at.memory.borrow().clone();
    let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Null);
    let mut value = Value::Null;
    match text(op).as_str() {
        "init" => memory.initialize().await??,
        "shutdown" => memory.shutdown().await??,
        "reopen" => {
            let memory = manager(&at.world, dir);
            *at.memory.borrow_mut() = memory.clone();
            memory.initialize().await??;
        }
        "store" => {
            memory
                .store_conversation(
                    &text(&arg(0)),
                    &js_of(&arg(1)),
                    conversation_options(&arg(2)),
                )
                .await??;
        }
        "retrieve" => {
            let found = memory.retrieve(retrieval_options(&arg(0))).await??;
            value = arr(found
                .iter()
                .map(|r| {
                    arr(vec![
                        s(&r.entry.base.id),
                        kind_of(&r.entry),
                        js(&r.entry.base.content),
                        n(r.score),
                        whole(&r.entry),
                    ])
                })
                .collect());
        }
        "cache" => {
            let mut analysis = analysis_from_json(&arg(1));
            analysis.analyzed_at = sb_rt::date_now() + num(&arg(2));
            memory
                .cache_analysis(analysis, &text(&arg(0)), None)
                .await??;
        }
        "cached" => {
            let max_age = args.get(1).filter(|x| **x != Value::Null).map(num);
            let found = memory
                .get_cached_analysis(&text(&arg(0)), max_age)
                .await??;
            if let Some(found) = found {
                let mut members = analysis_to_json(&found).as_object().unwrap().clone();
                members.insert("analyzedAt", n(found.analyzed_at));
                value = Value::Object(members);
            }
        }
        "stats" => value = memory_stats(&memory.get_stats()?),
        "health" => value = health_value(&memory.get_health()?),
        "sleep" => sb_rt::sleep(num(&arg(0))).await,
        "files" => value = arr(files(Path::new(dir), "")),
        "plant" => plant(dir, &arg(0)),
        "together" => {
            let of = at.clone();
            value = together(&arg(0), Rc::default(), move |s| file_step(of.clone(), s)).await;
        }
        "at" => {
            let (of, steps) = (at.clone(), arg(1));
            sb_rt::set_timeout(num(&arg(0)), move || {
                sb_rt::start(async move {
                    let late = of.late.clone();
                    let found =
                        together(&steps, Rc::default(), move |s| file_step(of.clone(), s)).await;
                    late.borrow_mut().push(arr(vec![s("late"), found]));
                });
            });
        }
        other => panic!("no op {other}"),
    }
    Ok(value)
}

async fn file_world(world: Value, clock: f64) -> Value {
    let temp = sb_replay::TempDir::new().unwrap();
    let dir = sb_js::path::join(&[&temp.path(), "world"]);
    std::fs::create_dir_all(&dir).unwrap();
    let mut trace = Vec::new();
    plant(&dir, world.get("files").unwrap());
    let at = FileWorld {
        memory: Rc::new(std::cell::RefCell::new(manager(&world, &dir))),
        world: world.clone(),
        dir: dir.clone(),
        late: Rc::default(),
    };
    for step in items(world.get("steps").unwrap()) {
        let op = text(&items(step)[0]);
        let from = mark();
        let result = file_step(at.clone(), step.clone()).await;
        settle().await;
        trace.extend(own_lines(&from).into_iter().map(|line| {
            // A save counts the entries once the disk is done: see record.ts.
            let save = text(&items(&line)[2]) == "Memory flushed to disk";
            if save && opt_flag(&world, "inFlight") == Some(true) {
                arr(items(&line)[..3].to_vec())
            } else {
                line
            }
        }));
        trace.push(outcome(&op, result));
        trace.append(&mut at.late.borrow_mut());
    }
    let last = at.memory.borrow().clone();
    let _ = last.shutdown().await;
    masked(clock, &[&dir], trace)
}

// --- the stores over AgentDB ------------------------------------------------------------------

fn embed(dimensions: usize, text: &JsString) -> Vec<f64> {
    let mut v = vec![0.0; dimensions];
    // Without the digits, as record.ts does.
    let digit = |unit: u16| (u16::from(b'0')..=u16::from(b'9')).contains(&unit);
    for unit in text.units().iter().copied().filter(|u| !digit(*u)) {
        v[usize::from(unit) % dimensions] += 1.0;
    }
    v[0] += 1.0;
    v
}

fn config_of(world: &Value, dir: &str) -> UnifiedMemoryConfig {
    let mut config = UnifiedMemoryConfig {
        db_path: dir.to_owned(),
        dimensions: 8.0,
        max_entries_per_tier: MaxEntriesPerTier {
            working: 50.0,
            ephemeral: 50.0,
            persistent: 50.0,
        },
        enable_auto_tiering: false,
        ephemeral_ttl_ms: 86_400_000.0,
        ..default_memory_config()
    };
    if opt_flag(world, "provider") == Some(true) {
        config.embedding_provider_id = Some("fake:8".to_owned());
        config.embedding_provider = Some(Rc::new(|input: JsString| {
            let outcome = if input.to_string_lossy().contains("boom") {
                Err(AppError::new("embed boom"))
            } else {
                Ok(embed(8, &input))
            };
            Box::pin(std::future::ready(outcome)) as LocalFuture<'static, _>
        }));
    }
    config
}

fn brief<T>(found: &[RetrievalResult<T>], entry: impl Fn(&T) -> Vec<Value>) -> Value {
    arr(found
        .iter()
        .map(|r| {
            let mut out = entry(&r.entry);
            // The original hands out `undefined` here, the port the entry as stored.
            if out.is_empty() {
                return arr(vec![s("<unknown>"), n(r.score)]);
            }
            out.insert(out.len() - 1, n(r.score));
            arr(out)
        })
        .collect())
}

fn brief_entry(e: &MemoryEntry) -> Vec<Value> {
    const KNOWN: [&str; 8] = [
        "conversation",
        "analysis",
        "note",
        "insight",
        "error",
        "command",
        "task",
        "project",
    ];
    if !KNOWN.contains(&text(&kind_of(e)).as_str()) {
        return Vec::new();
    }
    vec![
        s(&e.base.id),
        kind_of(e),
        js(&e.base.content),
        e.base
            .read_from
            .get("chatId")
            .cloned()
            .or_else(|| e.base.chat_id.as_deref().map(s))
            .unwrap_or(Value::Null),
        s(e.base.importance.as_str()),
        n(e.base.created_at),
        whole(e),
    ]
}

fn brief_conversation(e: &ConversationMemoryEntry) -> Vec<Value> {
    vec![
        s(&e.base.id),
        s("conversation"),
        js(&e.base.content),
        e.base.chat_id.as_deref().map_or(Value::Null, s),
        s(e.base.importance.as_str()),
        n(e.base.created_at),
        whole(&e.clone().widen()),
    ]
}

#[derive(Clone)]
struct AdapterWorld {
    world: Value,
    dir: String,
    db: Db,
    adapter: Rc<std::cell::RefCell<AgentDbAdapter>>,
}

impl AdapterWorld {
    fn open(world: &Value, dir: &str, db: &Db) -> AgentDbAdapter {
        AgentDbAdapter::new(unmeasured(AgentDbMemory::new(
            config_of(world, dir),
            db.clone(),
        )))
    }
}

/// Lays members over stored rows: `[row, members of the value, members of the metadata]`.
fn edit(db: &Db, dir: &str, edits: &Value) {
    let laid = |under: &Value, over: &Value| {
        let mut members = sb_js::json::parse(&text(under))
            .unwrap()
            .as_object()
            .unwrap()
            .clone();
        for (name, value) in over.as_object().unwrap().iter() {
            members.insert(name.clone(), value.clone());
        }
        s(&sb_js::json::stringify(&Value::Object(members)).unwrap())
    };
    let handle = db.open(&format!("{dir}/memory.db")).unwrap();
    let rows = db
        .with(&handle, |c| {
            sb_sqlite::all(
                c,
                "SELECT id, value, metadata FROM memories ORDER BY rowid",
                &[],
            )
        })
        .unwrap();
    for change in items(edits) {
        let [at, value, metadata] = items(change) else {
            panic!("no edit");
        };
        let Some(row) = rows.get(num(at) as usize) else {
            continue;
        };
        let given = vec![
            laid(row.get("value").unwrap(), value),
            laid(row.get("metadata").unwrap(), metadata),
            row.get("id").unwrap().clone(),
        ];
        db.with(&handle, move |c| {
            sb_sqlite::run(
                c,
                "UPDATE memories SET value = ?, metadata = ? WHERE id = ?",
                &given,
            )
        })
        .unwrap();
    }
    db.close(&handle).unwrap();
}

fn adapter_step(at: AdapterWorld, step: Value) -> Step {
    Box::pin(run_adapter_step(at, step))
}

async fn run_adapter_step(at: AdapterWorld, step: Value) -> Result<Value, AppError> {
    let (op, args) = items(&step).split_first().unwrap();
    let adapter = at.adapter.borrow().clone();
    let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Null);
    let mut value = Value::Null;
    match text(op).as_str() {
        "init" => awaited(adapter.initialize()).await??,
        "shutdown" => awaited(adapter.shutdown()).await??,
        "reopen" => {
            awaited(adapter.shutdown()).await??;
            edit(&at.db, &at.dir, &arg(0));
            let adapter = AdapterWorld::open(&at.world, &at.dir, &at.db);
            *at.adapter.borrow_mut() = adapter.clone();
            awaited(adapter.initialize()).await??;
        }
        "store" => {
            awaited(adapter.store_conversation(
                &text(&arg(0)),
                &js_of(&arg(1)),
                conversation_options(&arg(2)),
            ))
            .await??;
        }
        "seed" => {
            awaited(adapter.get_agentdb_memory().store_entry(new_entry(&arg(0)))).await?;
        }
        "retrieve" => {
            let found = awaited(adapter.retrieve(retrieval_options(&arg(0)))).await??;
            value = brief(&found, brief_entry);
        }
        "from_chat" => {
            let options = arg(1);
            let options = (options != Value::Null).then(|| ChatSearchOptions {
                base: base_options(&options),
                query: get(&options, "query").map(js_of),
            });
            let found = awaited(adapter.retrieve_from_chat(&text(&arg(0)), options)).await??;
            value = brief(&found, brief_conversation);
        }
        "cache" => {
            let mut analysis = analysis_from_json(&arg(1));
            analysis.analyzed_at = num(&arg(2));
            awaited(adapter.cache_analysis(analysis, &text(&arg(0)), None)).await??;
        }
        "cached" => {
            let max_age = args.get(1).filter(|x| **x != Value::Null).map(num);
            let found = awaited(adapter.get_cached_analysis(&text(&arg(0)), max_age)).await??;
            value = found.map_or(Value::Null, |a| n(a.analyzed_at));
        }
        "stats" => {
            let unified = adapter.get_unified_stats()?;
            assert_eq!(adapter.get_stats()?, unified.base);
            value = stats_value(&unified);
        }
        "health" => value = health_value(&adapter.get_health()?),
        "advance" => sb_rt::sleep(num(&arg(0))).await,
        "ticks" => value = ticks_of(adapter_step(at.clone(), arg(0))).await,
        "together" => {
            let (of, order) = (at.clone(), Rc::<std::cell::RefCell<Vec<Value>>>::default());
            let found =
                together(&arg(0), order.clone(), move |s| adapter_step(of.clone(), s)).await;
            value = arr(vec![found, arr(order.take())]);
        }
        other => panic!("no op {other}"),
    }
    Ok(value)
}

async fn adapter_world(world: Value, clock: f64) -> Value {
    let temp = sb_replay::TempDir::new().unwrap();
    let dir = sb_js::path::join(&[&temp.path(), "world"]);
    let db = Db::spawn().unwrap();
    let at = AdapterWorld {
        adapter: Rc::new(std::cell::RefCell::new(AdapterWorld::open(
            &world, &dir, &db,
        ))),
        world: world.clone(),
        dir: dir.clone(),
        db,
    };
    let mut trace = Vec::new();
    for step in items(world.get("steps").unwrap()) {
        let op = text(&items(step)[0]);
        let result = adapter_step(at.clone(), step.clone()).await;
        settle().await;
        trace.push(outcome(&op, result));
    }
    let last = at.adapter.borrow().clone();
    let _ = last.shutdown().await;
    masked(clock, &[&dir], trace)
}

fn rows(db: &Db, dir: &str) -> Value {
    const SQL: &str = "SELECT id, key, value, metadata, hex(embedding), created_at, updated_at FROM memories ORDER BY rowid";
    let handle = db.open(&format!("{dir}/memory.db")).unwrap();
    let rows = db.with(&handle, |c| sb_sqlite::all(c, SQL, &[])).unwrap();
    db.close(&handle).unwrap();
    arr(rows
        .iter()
        .map(|row| arr(row.iter().map(|(_, v)| v.clone()).collect()))
        .collect())
}

/// The real memory, noting what the migration hands it.
struct Target {
    memory: AgentDbMemory,
    calls: Rc<std::cell::RefCell<Vec<Value>>>,
}

impl MigrationTarget for Target {
    fn store_entry(
        &self,
        entry: NewUnifiedEntry,
    ) -> LocalFuture<'static, Result<Result<(), AppError>, AppError>> {
        let content = entry.entry.content.clone();
        let kind = entry
            .entry
            .read_from
            .get("type")
            .cloned()
            .unwrap_or_else(|| {
                entry
                    .entry
                    .body
                    .entry_type()
                    .map_or(Value::Null, |t| s(t.as_str()))
            });
        self.calls.borrow_mut().push(arr(vec![
            s("storeEntry"),
            kind,
            match entry.entry.read_from.get("content") {
                Some(Value::Undefined) => Value::Null,
                _ => js(&content),
            },
        ]));
        let content = content.to_string_lossy();
        if content.contains("rejectme") {
            return Box::pin(std::future::ready(Err(AppError::new("store rejected"))));
        }
        if content.contains("errme") {
            return Box::pin(std::future::ready(Ok(Err(AppError::new("store err")))));
        }
        MigrationTarget::store_entry(&self.memory, entry)
    }
}

fn status_value(status: &MigrationStatus) -> Value {
    let mut members = vec![
        ("version", n(status.version)),
        ("isComplete", Value::Bool(status.is_complete)),
        ("sourceSystem", s(&status.source_system)),
        ("entriesMigrated", n(status.entries_migrated)),
        ("entriesFailed", n(status.entries_failed)),
        ("startedAt", n(status.started_at)),
    ];
    members.push(("errors", arr(status.errors.iter().map(js).collect())));
    members.push(("completedAt", status.completed_at.map_or(Value::Null, n)));
    obj(members)
}

fn migrator(world: &Value, source: &str, target: &Rc<Target>) -> MemoryMigrator {
    MemoryMigrator::new(MigrationConfig {
        source_path: source.to_owned(),
        target_memory: target.clone(),
        tier_assignment: match text(world.get("tier").unwrap()).as_str() {
            "age" => TierAssignment::Age,
            "all-persistent" => TierAssignment::AllPersistent,
            _ => TierAssignment::AllEphemeral,
        },
        max_entries: opt_num(world, "max"),
    })
}

#[derive(Clone)]
struct MigrationWorld {
    world: Value,
    source: String,
    store: String,
    db: Db,
    target: Rc<Target>,
    migrator: Rc<std::cell::RefCell<MemoryMigrator>>,
}

fn migration_step(at: MigrationWorld, step: Value) -> Step {
    Box::pin(run_migration_step(at, step))
}

async fn run_migration_step(at: MigrationWorld, step: Value) -> Result<Value, AppError> {
    let (op, args) = items(&step).split_first().unwrap();
    let source = at.source.as_str();
    let current = at.migrator.borrow().clone();
    Ok(match text(op).as_str() {
        "needed" => Value::Bool(MemoryMigrator::is_migration_needed(source)?),
        "preview" => {
            let preview = MemoryMigrator::get_migration_preview(source);
            obj(vec![
                ("canMigrate", Value::Bool(preview.can_migrate)),
                ("entryCount", preview.entry_count),
                ("hasAnalysisCache", Value::Bool(preview.has_analysis_cache)),
                ("estimatedSizeBytes", n(preview.estimated_size_bytes)),
            ])
        }
        "new" => {
            *at.migrator.borrow_mut() = migrator(&at.world, source, &at.target);
            Value::Null
        }
        "migrate" => status_value(&awaited(current.migrate()).await),
        "status" => status_value(&current.get_status()),
        "auto" => awaited(run_automatic_migration(source, at.target.clone()))
            .await?
            .map_or(Value::Null, |status| status_value(&status)),
        "files" => arr(files(Path::new(source), "")),
        "rows" => rows(&at.db, &at.store),
        "plant" => {
            plant(source, &args[0]);
            Value::Null
        }
        "advance" => {
            sb_rt::sleep(num(&args[0])).await;
            Value::Null
        }
        "together" => {
            let (of, order) = (at.clone(), Rc::<std::cell::RefCell<Vec<Value>>>::default());
            let found = together(&args[0], order.clone(), move |s| {
                migration_step(of.clone(), s)
            })
            .await;
            arr(vec![found, arr(order.take())])
        }
        other => panic!("no op {other}"),
    })
}

async fn migration_world(world: Value, clock: f64) -> Value {
    let temp = sb_replay::TempDir::new().unwrap();
    let source = sb_js::path::join(&[&temp.path(), "source"]);
    let store = sb_js::path::join(&[&temp.path(), "store"]);
    std::fs::create_dir_all(&source).unwrap();
    plant(&source, world.get("files").unwrap());
    let db = Db::spawn().unwrap();
    let memory = AgentDbMemory::new(config_of(&world, &store), db.clone());
    memory.initialize().await.unwrap();
    let calls: Rc<std::cell::RefCell<Vec<Value>>> = Rc::default();
    let target = Rc::new(Target {
        memory: memory.clone(),
        calls: calls.clone(),
    });
    let at = MigrationWorld {
        migrator: Rc::new(std::cell::RefCell::new(migrator(&world, &source, &target))),
        world: world.clone(),
        source: source.clone(),
        store: store.clone(),
        db,
        target,
    };
    let mut trace = Vec::new();
    for step in items(world.get("steps").unwrap()) {
        let op = text(&items(step)[0]);
        let from = mark();
        calls.borrow_mut().clear();
        let result = migration_step(at.clone(), step.clone()).await;
        settle().await;
        trace.extend(calls.borrow().iter().cloned());
        trace.extend(own_lines(&from));
        trace.push(outcome(&op, result));
    }
    let _ = memory.shutdown().await;
    masked(clock, &[&source, &store], trace)
}

fn run_case(case: &Case) -> Outcome {
    logs();
    let (op, input) = (case.op.clone(), case.input.clone());
    let value = sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let clock = sb_rt::date_now();
        let world = shifted(&input, clock);
        match op.as_str() {
            "file" => file_world(world, clock).await,
            "adapter" => adapter_world(world, clock).await,
            "migration" => migration_world(world, clock).await,
            other => panic!("no world {other}"),
        }
    })
    .unwrap();
    Outcome::Ok(value)
}

/// Windows answers `EPERM` to a rename onto a directory, to the original too; the recording,
/// made on Linux, has `EISDIR`.
const RENAMES_ONTO_A_DIRECTORY: &[&str] = &[
    "file a write that fails",
    "file odd: analysis is a directory",
    "migration odd: marker is a directory",
    "migration odd: progress is a directory",
];

#[test]
fn replays_the_recorded_worlds() {
    let fixtures: PathBuf =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-memory/W5-MEM3");
    for name in ["cases.json", "heldout.json"] {
        if sb_replay::exists(fixtures.join(name)) {
            let path = fixtures.join(name);
            let mut cases = sb_replay::load_here(&path).unwrap();
            if cfg!(windows) {
                cases.retain(|case| !RENAMES_ONTO_A_DIRECTORY.contains(&case.name.as_str()));
            }
            let report = sb_replay::replay(&cases, run_case);
            assert!(!cases.is_empty(), "{name}: no cases");
            assert!(report.failed == 0, "{}: {report}", path.display());
            eprintln!("{name}: {report}");
        }
    }
}

/// Writes `dirs/port`, what `dirs.ts` writes to `dirs/node` with the original:
/// `SB_WRITE_DIRS=1 cargo test -p sb-memory --test w5_mem3_replay`.
#[test]
fn writes_the_port_directory() {
    if std::env::var_os("SB_WRITE_DIRS").is_none() {
        return;
    }
    logs();
    sb_rt::run(async {
        let temp = sb_replay::TempDir::new().unwrap();
        let work = temp.join("work");
        let memory = FileMemoryManager::new(&work, None);
        memory.initialize().await.unwrap().unwrap();
        let first = StoreConversationOptions {
            user_id: Some("u-1".to_owned()),
            tags: Some(vec!["delta".into()]),
            importance: Some(MemoryImportance::High),
            turn_number: Some(2.0),
            ..StoreConversationOptions::default()
        };
        for (chat, said, options) in [
            ("chat-a", "harbor lantern kettle", Some(first)),
            ("chat-b", "garnet juniper cargo", None),
        ] {
            memory
                .store_conversation(chat, &said.into(), options)
                .await
                .unwrap()
                .unwrap();
        }
        let mut analysis = analysis_from_json(
            &sb_js::json::parse(
                r#"{"systems":[{"name":"Move","filePath":"Move.cs","namespace":"G","baseClass":"SystemBase","lineNumber":9}],"csFileCount":3,"analyzedFileCount":3}"#,
            )
            .unwrap(),
        );
        analysis.analyzed_at = 4_100_000_000_000.0;
        memory
            .cache_analysis(analysis, "/p/one", None)
            .await
            .unwrap()
            .unwrap();
        memory.shutdown().await.unwrap().unwrap();

        let out = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sb-memory/W5-MEM3/dirs/port");
        std::fs::create_dir_all(&out).unwrap();
        let failing = Rc::new(Failing(std::cell::Cell::new(true)));
        let config = || MigrationConfig {
            source_path: work.clone(),
            target_memory: failing.clone(),
            tier_assignment: TierAssignment::AllPersistent,
            max_entries: None,
        };
        MemoryMigrator::new(config()).migrate().await;
        for name in ["memory.json", "analysis.json", "migration-progress.json"] {
            std::fs::copy(format!("{work}/{name}"), out.join(name)).unwrap();
        }
        failing.0.set(false);
        MemoryMigrator::new(config()).migrate().await;
        let marker = "migration-complete.json";
        std::fs::copy(format!("{work}/{marker}"), out.join(marker)).unwrap();
    })
    .unwrap();
}

/// Refuses one entry while set.
struct Failing(std::cell::Cell<bool>);

impl MigrationTarget for Failing {
    fn store_entry(
        &self,
        entry: NewUnifiedEntry,
    ) -> LocalFuture<'static, Result<Result<(), AppError>, AppError>> {
        let refused = self.0.get() && entry.entry.content.to_string_lossy().contains("garnet");
        let outcome = if refused {
            Err(AppError::new("down"))
        } else {
            Ok(())
        };
        Box::pin(std::future::ready(Ok(outcome)))
    }
}
