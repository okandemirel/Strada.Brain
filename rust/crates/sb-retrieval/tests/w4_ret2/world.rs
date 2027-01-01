//! The stateful operations, against collaborators that log every call.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::rag::docs::doc_rag_interface::PackageRoot;
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline, IVectorStore};
use sb_contracts::rag::types::{
    ChunkBody, ChunkKind, EmbeddingBatch, EmbeddingUsage, IndexedFile, SearchOptions, SearchResult,
    VectorEntry, VectorSearchHit,
};
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_log::{get_log_ring_buffer, get_logger};
use sb_net::net::{Body, BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_replay::{Outcome, TempDir, object, to_number};
use sb_retrieval::rag::chunk_json::chunk_to_value;
use sb_retrieval::rag::docs::composite_rag_pipeline::CompositeRAGPipeline;
use sb_retrieval::rag::docs::doc_rag_pipeline::DocRAGPipeline;
use sb_retrieval::rag::docs::version_tagger::{discover_package_roots, read_package_version};
use sb_retrieval::rag::embeddings::embedding_cache::{
    CachedEmbeddingProvider, CachedEmbeddingProviderOptions,
};
use sb_retrieval::rag::embeddings::embedding_resolver::{
    ResolvedEmbeddingProvider, describe_embedding_resolution_failure, resolve_embedding_provider,
};
use sb_retrieval::rag::embeddings::ollama_embeddings::{
    OllamaEmbeddingOptions, OllamaEmbeddingProvider,
};
use sb_retrieval::rag::embeddings::openai_embeddings::{
    OpenAIEmbeddingOptions, OpenAIEmbeddingProvider,
};
use sb_retrieval::rag::rag_pipeline::{CodeStore, HnswOverrides, RAGPipeline, RAGPipelineConfig};
use sb_retrieval::rag::vector_store::FileVectorStore;
use sb_rt::{Task, all, start};
use sb_security::security::browser_security::FetchBody;
use sha2::{Digest, Sha256};

use super::{
    arr, budget_of, config_of, get, js, list, num, num_of, numbers, str_of, string, text, unhex,
};

/// A score to six decimals: the original's HNSW library keeps single precision.
fn near(n: f64) -> Value {
    num(sb_js::number::to_number(
        &sb_js::number::to_fixed(n, 6).unwrap(),
    ))
}

// ─── log lines ───────────────────────────────────────────────────────────────

thread_local! {
    static MARKS: Cell<u64> = const { Cell::new(0) };
}

fn blanked(v: &Value) -> Value {
    match v {
        Value::Array(items) => Value::Array(items.iter().map(blanked).collect()),
        Value::Object(members) => Value::Object(
            members
                .iter()
                .filter(|(k, x)| !matches!(x, Value::Undefined) && k.to_string_lossy() != "stack")
                .map(|(k, x)| {
                    let timed = matches!(
                        k.to_string_lossy().as_str(),
                        "indexedAt" | "durationMs" | "queuedMs"
                    );
                    (k.clone(), if timed { text("<t>") } else { blanked(x) })
                })
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}

/// The log lines since the last look, with the folder masked and clock readings blanked.
struct Logs {
    mark: JsString,
    root: String,
}

impl Logs {
    fn mark() -> JsString {
        let n = MARKS.with(|m| {
            m.set(m.get() + 1);
            m.get()
        });
        let mark = format!("@mark {n}");
        get_logger().unwrap().debug(mark.as_str(), None).unwrap();
        JsString::from(mark.as_str())
    }

    fn new(root: &str) -> Self {
        Logs {
            mark: Self::mark(),
            root: root.to_owned(),
        }
    }

    fn take(&mut self) -> Value {
        let all = get_log_ring_buffer();
        let at = all.iter().rposition(|e| e.message == self.mark);
        let from = at.expect("the mark is still in the ring") + 1;
        // The store's own lines are unit W4-RET1's: its index is exact where the original's is
        // the HNSW library.
        let lines = all[from..]
            .iter()
            .filter(|e| !e.message.to_string_lossy().starts_with("[HNSWVectorStore]"))
            .map(|e| {
                let line = arr([
                    text(e.level.name()),
                    Value::String(e.message.clone()),
                    e.meta
                        .as_ref()
                        .map_or(Value::Null, |m| blanked(&Value::Object(m.clone()))),
                ]);
                let line = stringify(&line).unwrap();
                text(&mask(&line, &self.root))
            })
            .collect();
        self.mark = Self::mark();
        Value::Array(lines)
    }
}

fn mask(value: &str, root: &str) -> String {
    if root.is_empty() {
        value.to_owned()
    } else if cfg!(windows) {
        // The root as given, and as `path.join` rewrites it. A logged path is JSON, where its
        // `\\` is doubled.
        let mut masked = value.to_owned();
        for spelling in [sb_js::path::join(&[root]), root.to_owned()] {
            masked = masked
                .replace(&spelling.replace('\\', "\\\\"), "<root>")
                .replace(&spelling, "<root>");
        }
        slashed_after_root(&masked)
    } else {
        value.replace(root, "<root>")
    }
}

/// What follows each `<root>`, with the recording's `/` for the `\\` of `path.join`.
fn slashed_after_root(masked: &str) -> String {
    let mut parts = masked.split("<root>");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (path, rest) = part
            .split_at_checked(part.find('"').unwrap_or(usize::MAX))
            .unwrap_or((part, ""));
        out.push_str("<root>");
        out.push_str(&path.replace("\\\\", "/").replace('\\', "/"));
        out.push_str(rest);
    }
    out
}

/// `mask` of text that may hold a lone surrogate.
fn mask_js(value: &JsString, root: &str) -> Value {
    if cfg!(windows)
        && let Some(text) = value.to_utf8()
    {
        return text_of_masked(&mask(&text, root));
    }
    let root: Vec<u16> = root.encode_utf16().collect();
    let masked: Vec<u16> = "<root>".encode_utf16().collect();
    let units = value.units();
    let (mut out, mut at) = (Vec::new(), 0);
    while let Some(&unit) = units.get(at) {
        if !root.is_empty() && units[at..].starts_with(&root) {
            out.extend_from_slice(&masked);
            at += root.len();
        } else {
            out.push(unit);
            at += 1;
        }
    }
    Value::String(JsString::from_units(out))
}

fn text_of_masked(masked: &str) -> Value {
    Value::String(JsString::from(masked))
}

fn failure(e: &AppError, root: &str) -> String {
    mask(&format!("{}: {}", e.name, e.message), root)
}

// ─── providers over a scripted fetch ─────────────────────────────────────────

fn done<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

struct Bytes(RefCell<Option<Vec<u8>>>);

impl BodyStream for Bytes {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        done(Ok(self.0.borrow_mut().take()))
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        done(Ok(()))
    }
}

#[derive(Default)]
struct Scripted {
    replies: RefCell<VecDeque<Value>>,
    seen: RefCell<Vec<Value>>,
}

impl Fetch for Scripted {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let headers = arr(init.headers.iter().map(|(k, v)| arr([text(k), text(v)])));
        let body = match &init.body {
            Some(FetchBody::Text(body)) => text(body),
            Some(FetchBody::Bytes(body)) => text(&String::from_utf8_lossy(body)),
            None => Value::Undefined,
        };
        self.seen.borrow_mut().push(object([
            ("url", text(url)),
            ("method", text(init.method.as_deref().unwrap_or("GET"))),
            ("headers", headers),
            ("body", body),
        ]));
        // The last reply answers every call after it.
        let mut replies = self.replies.borrow_mut();
        let reply = if replies.len() > 1 {
            replies.pop_front().unwrap()
        } else {
            replies.front().unwrap().clone()
        };
        if let Some(message) = str_of(&reply, "throw") {
            return done(Err(Thrown::type_error(message)));
        }
        let mut names = Headers::new();
        if let Some(Value::Object(headers)) = reply.get("headers") {
            for (k, v) in headers.iter() {
                names.push(k.to_string_lossy(), string(v));
            }
        }
        let bytes = str_of(&reply, "body").unwrap_or_default().into_bytes();
        let mut response = Response::new(num_of(&reply, "status").unwrap(), names, None);
        let stream: Rc<dyn BodyStream> =
            Rc::new(Bytes(RefCell::new((!bytes.is_empty()).then_some(bytes))));
        response.body = Some(Body::new(stream));
        done(Ok(response))
    }

    fn random(&self) -> f64 {
        0.5
    }
}

fn scripted(replies: Vec<Value>) -> Rc<Scripted> {
    Rc::new(Scripted {
        replies: RefCell::new(replies.into()),
        ..Scripted::default()
    })
}

fn batch_value(batch: &EmbeddingBatch) -> Value {
    object([
        (
            "embeddings",
            arr(batch.embeddings.iter().map(|v| numbers(v))),
        ),
        (
            "usage",
            object([("totalTokens", num(batch.usage.total_tokens))]),
        ),
    ])
}

async fn provider(input: Value) -> Value {
    let mut logs = Logs::new("");
    let fetch = scripted(list(input.get("replies")));
    let options = input.get("options").unwrap();
    let made: Rc<dyn IEmbeddingProvider> = if str_of(&input, "kind").as_deref() == Some("openai") {
        Rc::new(OpenAIEmbeddingProvider::new(
            OpenAIEmbeddingOptions {
                api_key: str_of(options, "apiKey").unwrap(),
                model: str_of(options, "model"),
                base_url: str_of(options, "baseUrl"),
                dimensions: num_of(options, "dimensions"),
                request_dimensions: num_of(options, "requestDimensions"),
                label: str_of(options, "label"),
                batch_size: num_of(options, "batchSize"),
            },
            fetch.clone(),
        ))
    } else {
        Rc::new(OllamaEmbeddingProvider::new(
            OllamaEmbeddingOptions {
                model: str_of(options, "model"),
                base_url: str_of(options, "baseUrl"),
            },
            fetch.clone(),
        ))
    };
    // With `again` the provider is asked through the cache, as the product asks it.
    let more = get(&input, "again");
    let target: Rc<dyn IEmbeddingProvider> = match more {
        Some(_) => Rc::new(CachedEmbeddingProvider::new(
            made.clone(),
            CachedEmbeddingProviderOptions::default(),
        )),
        None => made.clone(),
    };
    let mut results = Vec::new();
    for texts in input.get("texts").into_iter().chain(&list(more)) {
        let texts: Vec<JsString> = list(Some(texts)).iter().map(js).collect();
        let embedding = target.clone();
        results.push(
            match start(async move { embedding.embed(texts).await }).await {
                Ok(batch) => object([("ok", batch_value(&batch))]),
                Err(e) => object([("err", text(&failure(&e, "")))]),
            },
        );
    }
    let mut out = Object::new();
    out.insert("name", text(&made.name()));
    out.insert("dimensions", num(made.dimensions()));
    out.insert("result", results.remove(0));
    if more.is_some() {
        out.insert("again", Value::Array(results));
    }
    out.insert("calls", arr(fetch.seen.borrow().iter().cloned()));
    out.insert("logs", logs.take());
    Value::Object(out)
}

async fn resolve(input: Value) -> Value {
    let fetch = scripted(vec![object([
        ("status", num(200.0)),
        ("body", text(r#"{"data":[],"embeddings":[]}"#)),
    ])]);
    let config = config_of(&input);
    let found = resolve_embedding_provider(&config, fetch.clone());
    let found = match found {
        Some(found) => {
            let class = match &found.provider {
                ResolvedEmbeddingProvider::OpenAI(_) => "OpenAIEmbeddingProvider",
                ResolvedEmbeddingProvider::Ollama(_) => "OllamaEmbeddingProvider",
            };
            let made = found.provider.into_provider();
            let embedding = made.clone();
            start(async move { embedding.embed(vec!["a".into()]).await })
                .await
                .unwrap();
            object([
                ("source", text(&found.source)),
                ("name", text(&made.name())),
                ("dimensions", num(made.dimensions())),
                ("class", text(class)),
            ])
        }
        None => Value::Null,
    };
    object([
        ("found", found),
        ("calls", arr(fetch.seen.borrow().iter().cloned())),
        (
            "failure",
            text(&describe_embedding_resolution_failure(&config, "RAG")),
        ),
    ])
}

// ─── the cache ───────────────────────────────────────────────────────────────

fn vector_of(input: &JsString, dimensions: f64) -> Vec<f64> {
    let units = input.units();
    (0..dimensions as usize)
        .map(|i| {
            let unit = units.get(i % units.len().max(1)).copied().unwrap_or(0);
            f64::from(unit) / 128.0 + i as f64
        })
        .collect()
}

struct Stub {
    name: String,
    dimensions: f64,
    events: Events,
}

type Events = Rc<RefCell<Vec<Value>>>;

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Stub {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn dimensions(&self) -> f64 {
        self.dimensions
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.events.borrow_mut().push(arr([
            text("inner"),
            arr(texts.iter().map(|t| Value::String(t.clone()))),
        ]));
        let has = |word: &str| texts.iter().any(|t| t.to_string_lossy() == word);
        if has("FAIL") {
            return Err(AppError::new("inner failed"));
        }
        let mut embeddings: Vec<Vec<f64>> = texts
            .iter()
            .map(|t| vector_of(t, self.dimensions))
            .collect();
        if has("SHORT") {
            embeddings.pop();
        }
        let total = texts.iter().map(|t| t.units().len()).sum::<usize>() as f64;
        Ok(EmbeddingBatch {
            embeddings,
            usage: EmbeddingUsage {
                total_tokens: total,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

async fn cache(input: Value) -> Value {
    let temp = TempDir::new().unwrap();
    let root = sb_log::node_fs::canonicalize(temp.path())
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let mut logs = Logs::new(&root);
    let dir = format!("{root}/cache");
    if let Some(Value::Object(files)) = input.get("files") {
        for (name, content) in files.iter() {
            fs::create_dir_all(&dir).unwrap();
            let data = match str_of(content, "hex") {
                Some(hex) => unhex(&hex),
                None => str_of(content, "text").unwrap().into_bytes(),
            };
            fs::write(format!("{dir}/{}", name.to_string_lossy()), data).unwrap();
        }
    }
    if matches!(input.get("dirInTheWay"), Some(Value::Bool(true))) {
        fs::write(&dir, "not a folder").unwrap();
    }
    for name in list(input.get("dirs")) {
        fs::create_dir_all(format!("{dir}/{}", string(&name))).unwrap();
    }
    let events: Events = Rc::default();
    let inner = Rc::new(Stub {
        name: str_of(&input, "name").unwrap(),
        dimensions: num_of(&input, "dimensions").unwrap(),
        events: events.clone(),
    });
    let world = Rc::new(CacheWorld {
        inner,
        max: num_of(&input, "max"),
        dir,
        root,
        events: events.clone(),
        made: RefCell::new(None),
    });
    world.open(!matches!(input.get("persist"), Some(Value::Bool(false))));
    for step in list(input.get("steps")) {
        world.clone().step(step).await;
        let lines = logs.take();
        events.borrow_mut().push(arr([text("logs"), lines]));
    }
    let out = events.borrow().clone();
    Value::Array(out)
}

struct CacheWorld {
    inner: Rc<Stub>,
    max: Option<f64>,
    dir: String,
    root: String,
    events: Events,
    made: RefCell<Option<Rc<CachedEmbeddingProvider>>>,
}

impl CacheWorld {
    fn open(&self, persist: bool) {
        self.made.replace(Some(Rc::new(CachedEmbeddingProvider::new(
            self.inner.clone(),
            CachedEmbeddingProviderOptions {
                max_cache_size: self.max,
                persist_path: persist.then(|| self.dir.clone()),
            },
        ))));
    }

    fn event(&self, items: impl IntoIterator<Item = Value>) {
        self.events.borrow_mut().push(arr(items));
    }

    async fn act(self: Rc<Self>, op: String, arg: Value) -> Result<(), AppError> {
        let made = self.made.borrow().clone().unwrap();
        match op.as_str() {
            "initialize" => start(async move { made.initialize().await }).await?,
            "shutdown" => start(async move { made.shutdown().await }).await?,
            "embed" => {
                let texts: Vec<JsString> = list(Some(&arg)).iter().map(js).collect();
                let batch = start(async move { made.embed(texts).await }).await?;
                self.event([text("embed"), batch_value(&batch)]);
            }
            "adopt" => made.adopt_measured_dimensions(to_number(&arg)),
            "dimensions" => self.event([text("dimensions"), num(made.dimensions())]),
            "reopen" => self.open(true),
            "file" => {
                let file = fs::read(format!("{}/embedding-cache.bin", self.dir));
                let hex = file.map_or(Value::Null, |bytes| {
                    text(&bytes.iter().map(|b| format!("{b:02x}")).collect::<String>())
                });
                self.event([text("file"), hex]);
            }
            "together" => {
                let tasks = list(Some(&arg))
                    .into_iter()
                    .map(|step| start(self.clone().step(step)))
                    .collect();
                all(tasks).await;
            }
            other => panic!("unknown step {other}"),
        }
        Ok(())
    }

    fn step(self: Rc<Self>, step: Value) -> std::pin::Pin<Box<dyn Future<Output = ()>>> {
        Box::pin(async move {
            let step = list(Some(&step));
            let op = string(&step[0]);
            let arg = step.get(1).cloned().unwrap_or(Value::Undefined);
            if let Err(e) = self.clone().act(op.clone(), arg).await {
                let message = failure(&e, &self.root);
                self.event([text("error"), text(&op), text(&message)]);
            }
        })
    }
}

// ─── the version tagger ──────────────────────────────────────────────────────

fn put(root: &str, rel: &str, content: &str) {
    let path = format!("{root}/{rel}");
    fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn versions(input: &Value) -> Value {
    let temp = TempDir::new().unwrap();
    let root = sb_log::node_fs::canonicalize(temp.path())
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    if let Some(Value::Object(files)) = input.get("files") {
        for (rel, content) in files.iter() {
            put(&root, &rel.to_string_lossy(), &string(content));
        }
    }
    let deps_in = input.get("deps").unwrap();
    let at = |key: &str| {
        str_of(deps_in, key).map(|p| {
            if p.is_empty() {
                p
            } else {
                format!("{root}/{p}")
            }
        })
    };
    let installed = |key: &str| matches!(deps_in.get(key), Some(Value::Bool(true)));
    let deps = sb_config::config::strada_deps::StradaDepsStatus {
        core_installed: installed("coreInstalled"),
        core_path: at("corePath").map(|p| p.as_str().into()),
        modules_installed: installed("modulesInstalled"),
        modules_path: at("modulesPath").map(|p| p.as_str().into()),
        mcp_installed: installed("mcpInstalled"),
        mcp_path: at("mcpPath"),
        mcp_version: get(deps_in, "mcpVersion").cloned().unwrap_or_default(),
        ..Default::default()
    };
    let roots = arr(discover_package_roots(&deps).iter().map(|r| {
        object([
            ("name", text(&r.name)),
            ("path", text(&mask(&r.path, &root))),
            ("version", text(&r.version)),
        ])
    }));
    let read = arr(list(input.get("read")).iter().map(|p| {
        read_package_version(&format!("{root}/{}", string(p))).map_or(Value::Null, |v| text(&v))
    }));
    object([("roots", roots), ("read", read)])
}

// ─── the pipelines ───────────────────────────────────────────────────────────

const VOCAB: [&str; 9] = [
    "seed", "tray", "water", "litre", "compost", "trellis", "vine", "damage", "pool",
];

/// Collaborators that are never called.
pub struct Nothing;

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Nothing {
    fn name(&self) -> String {
        "nothing".to_owned()
    }

    fn dimensions(&self) -> f64 {
        0.0
    }

    async fn embed(&self, _texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        unreachable!("never embeds")
    }
}

#[async_trait::async_trait(?Send)]
impl IVectorStore for Nothing {
    async fn initialize(&self) -> Result<(), AppError> {
        unreachable!()
    }

    async fn shutdown(&self) -> Result<(), AppError> {
        unreachable!()
    }

    async fn upsert(&self, _entries: Vec<VectorEntry>) -> Result<(), AppError> {
        unreachable!()
    }

    async fn remove(&self, _ids: Vec<String>) -> Result<(), AppError> {
        unreachable!()
    }

    async fn remove_by_file(&self, _file_path: &str) -> Result<(), AppError> {
        unreachable!()
    }

    async fn search(&self, _v: &[f64], _k: f64) -> Result<Vec<VectorSearchHit>, AppError> {
        unreachable!()
    }

    fn count(&self) -> Result<f64, AppError> {
        unreachable!()
    }

    fn has(&self, _id: &str) -> Result<bool, AppError> {
        unreachable!()
    }

    fn get_file_chunk_ids(&self, _file_path: &str) -> Result<Vec<String>, AppError> {
        unreachable!()
    }
}

struct Vocab {
    events: Events,
    root: String,
}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Vocab {
    fn name(&self) -> String {
        "vocab".to_owned()
    }

    fn dimensions(&self) -> f64 {
        VOCAB.len() as f64 + 1.0
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        let digests = arr(texts.iter().map(|t| {
            let digest = Sha256::digest(mask(&t.to_string_lossy(), &self.root).as_bytes());
            text(
                &digest
                    .iter()
                    .take(4)
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>(),
            )
        }));
        self.events.borrow_mut().push(arr([text("embed"), digests]));
        let texts: Vec<String> = texts.iter().map(JsString::to_string_lossy).collect();
        if texts.iter().any(|t| t.contains("FAILEMBED")) {
            return Err(AppError::new("embed down"));
        }
        let embeddings = texts
            .iter()
            .map(|t| {
                if t.contains("NOVEC") {
                    return Vec::new();
                }
                let lower = sb_js::to_lower_case(t);
                VOCAB
                    .iter()
                    .map(|w| lower.matches(w).count() as f64)
                    .chain([0.1])
                    .collect()
            })
            .collect();
        Ok(EmbeddingBatch {
            embeddings,
            usage: EmbeddingUsage {
                total_tokens: 0.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

/// A store that keeps its entries in memory and logs each call.
struct Memory {
    name: &'static str,
    events: Events,
    listing: bool,
    root: String,
    entries: RefCell<Vec<VectorEntry>>,
    failing: Failing,
}

/// The store calls that throw, as `<store>.<call>`.
type Failing = Rc<RefCell<Vec<String>>>;

impl Memory {
    fn may(&self, call: &str) -> Result<(), AppError> {
        if !self
            .failing
            .borrow()
            .contains(&format!("{}.{call}", self.name))
        {
            return Ok(());
        }
        Err(AppError {
            name: "TypeError".to_owned(),
            ..AppError::new(format!("{} refused {call}", self.name))
        })
    }

    fn log(&self, call: &str, rest: impl IntoIterator<Item = Value>) {
        let mut line = vec![text(self.name), text(call)];
        line.extend(rest);
        self.events.borrow_mut().push(Value::Array(line));
    }

    fn rel(&self, path: &str) -> String {
        let masked = mask(path, &self.root);
        match masked.strip_prefix("<root>/") {
            Some(rest) if rest.starts_with("project/") || rest.starts_with("pkg/") => {
                rest.to_owned()
            }
            _ => masked,
        }
    }
}

fn cosine(a: &[f64], b: &[f64]) -> f64 {
    let (mut dot, mut na, mut nb) = (0.0, 0.0, 0.0);
    for (i, &x) in a.iter().enumerate() {
        let y = b.get(i).copied().unwrap_or(f64::NAN);
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let both = |v: f64| v != 0.0 && !v.is_nan();
    if both(na) && both(nb) {
        dot / (na * nb).sqrt()
    } else {
        0.0
    }
}

#[async_trait::async_trait(?Send)]
impl IVectorStore for Memory {
    async fn initialize(&self) -> Result<(), AppError> {
        self.log("initialize", []);
        self.may("initialize")
    }

    async fn shutdown(&self) -> Result<(), AppError> {
        self.log("shutdown", []);
        self.may("shutdown")
    }

    async fn upsert(&self, added: Vec<VectorEntry>) -> Result<(), AppError> {
        let rows = arr(added.iter().map(|e| {
            let chunk = chunk_to_value(&e.chunk);
            let keys: Vec<String> = chunk
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, _)| k.to_string_lossy())
                .collect();
            arr([
                text(&self.rel(&e.chunk.base.file_path)),
                text(e.chunk.kind().as_str()),
                e.chunk
                    .base
                    .file_content_hash
                    .as_deref()
                    .map_or(Value::Null, text),
                text(&keys.join(",")),
            ])
        }));
        self.log("upsert", [rows]);
        self.may("upsert")?;
        let mut entries = self.entries.borrow_mut();
        for e in added {
            entries.retain(|o| o.id != e.id);
            entries.push(e);
        }
        Ok(())
    }

    async fn remove(&self, ids: Vec<String>) -> Result<(), AppError> {
        self.log("remove", [num(ids.len() as f64)]);
        self.may("remove")?;
        self.entries.borrow_mut().retain(|e| !ids.contains(&e.id));
        Ok(())
    }

    async fn remove_by_file(&self, file_path: &str) -> Result<(), AppError> {
        self.log("removeByFile", [text(&self.rel(file_path))]);
        self.may("removeByFile")?;
        self.entries
            .borrow_mut()
            .retain(|e| e.chunk.base.file_path != file_path);
        Ok(())
    }

    async fn search(&self, vector: &[f64], top_k: f64) -> Result<Vec<VectorSearchHit>, AppError> {
        self.log("search", [num(top_k)]);
        self.may("search")?;
        let mut hits: Vec<VectorSearchHit> = self
            .entries
            .borrow()
            .iter()
            .map(|e| VectorSearchHit {
                id: e.id.clone(),
                chunk: e.chunk.clone(),
                score: cosine(vector, &e.vector),
                distance_metric: None,
            })
            .collect();
        sb_js::sort_by(&mut hits, |a, b| b.score - a.score);
        // `slice(0, topK)`.
        let end = if top_k.is_nan() { 0.0 } else { top_k.trunc() };
        let end = if end < 0.0 {
            (hits.len() as f64 + end).max(0.0)
        } else {
            end
        };
        hits.truncate(end as usize);
        Ok(hits)
    }

    fn count(&self) -> Result<f64, AppError> {
        Ok(self.entries.borrow().len() as f64)
    }

    fn has(&self, id: &str) -> Result<bool, AppError> {
        Ok(self.entries.borrow().iter().any(|e| e.id == id))
    }

    fn get_file_chunk_ids(&self, file_path: &str) -> Result<Vec<String>, AppError> {
        Ok(self
            .entries
            .borrow()
            .iter()
            .filter(|e| e.chunk.base.file_path == file_path)
            .map(|e| e.id.clone())
            .collect())
    }

    fn list_indexed_files(&self) -> Option<Result<Vec<IndexedFile>, AppError>> {
        if !self.listing {
            return None;
        }
        if let Err(error) = self.may("listIndexedFiles") {
            return Some(Err(error));
        }
        let mut files: Vec<IndexedFile> = Vec::new();
        for e in self.entries.borrow().iter() {
            let file = IndexedFile {
                file_path: e.chunk.base.file_path.clone(),
                file_content_hash: e.chunk.base.file_content_hash.clone(),
            };
            match files.iter_mut().find(|f| f.file_path == file.file_path) {
                Some(seen) => *seen = file,
                None => files.push(file),
            }
        }
        Some(Ok(files))
    }
}

struct World {
    root: String,
    events: Events,
    composite_target: bool,
    provider: Rc<Vocab>,
    store: Option<Rc<Memory>>,
    doc_store: Rc<Memory>,
    config: Value,
    failing: Failing,
    /// The harness's own list; the composite was given a copy.
    packages: RefCell<Vec<PackageRoot>>,
    open: RefCell<Option<(RAGPipeline, DocRAGPipeline, CompositeRAGPipeline)>>,
}

impl World {
    fn open_code(&self) -> RAGPipeline {
        let store = match &self.store {
            Some(memory) => CodeStore::Other(memory.clone()),
            None => CodeStore::File(FileVectorStore::new(
                &format!("{}/vectors", self.root),
                self.provider.dimensions(),
            )),
        };
        let hnsw = get(&self.config, "hnswConfig");
        RAGPipeline::new(
            self.provider.clone(),
            store,
            RAGPipelineConfig {
                use_hnsw: match get(&self.config, "useHNSW") {
                    Some(Value::Bool(b)) => Some(*b),
                    _ => None,
                },
                hnsw_config: HnswOverrides {
                    m: hnsw.and_then(|h| num_of(h, "M")),
                    ..HnswOverrides::default()
                },
                context_max_tokens: num_of(&self.config, "contextMaxTokens"),
            },
        )
    }

    fn open_all(&self, code: RAGPipeline) {
        let docs = DocRAGPipeline::new(self.provider.clone(), self.doc_store.clone());
        let composite = CompositeRAGPipeline::new(
            code.clone(),
            docs.clone(),
            self.provider.clone(),
            self.packages.borrow().clone(),
        );
        self.open.replace(Some((code, docs, composite)));
    }

    fn handles(&self) -> (RAGPipeline, DocRAGPipeline, CompositeRAGPipeline) {
        self.open.borrow().clone().unwrap()
    }

    fn target(&self) -> Rc<dyn IRAGPipeline> {
        let (code, _, composite) = self.handles();
        if self.composite_target {
            Rc::new(composite)
        } else {
            Rc::new(code)
        }
    }

    fn at(&self, rel: &str) -> String {
        sb_js::path::resolve(&[&self.root, rel], || self.root.clone())
    }

    fn found(&self, results: &[SearchResult]) -> Value {
        arr(results.iter().map(|r| {
            let start_line = match &r.chunk.body {
                ChunkBody::Code(code) => num(code.start_line),
                _ => Value::Null,
            };
            arr([
                text(&mask(&r.chunk.base.file_path, &self.root)),
                text(r.chunk.kind().as_str()),
                start_line,
                near(r.vector_score),
                near(r.final_score),
                mask_js(&r.chunk.base.content, &self.root),
            ])
        }))
    }

    fn options(&self, v: Option<&Value>) -> Option<SearchOptions> {
        let v = v.filter(|v| v.as_object().is_some() && v.get("$js").is_none())?;
        Some(SearchOptions {
            top_k: num_of(v, "topK"),
            min_score: num_of(v, "minScore"),
            kinds: get(v, "kinds").map(|k| {
                list(Some(k))
                    .iter()
                    .map(|k| ChunkKind::from(string(k).as_str()))
                    .collect()
            }),
            file_pattern: get(v, "filePattern").map(js),
            file_pattern_root: str_of(v, "filePatternRoot").map(|p| self.at(&p)),
            candidate_multiplier: num_of(v, "candidateMultiplier"),
            query_embedding: get(v, "queryEmbedding")
                .map(|e| list(Some(e)).iter().map(to_number).collect()),
            ..SearchOptions::default()
        })
    }

    fn event(&self, items: impl IntoIterator<Item = Value>) {
        self.events.borrow_mut().push(arr(items));
    }

    async fn act(self: Rc<World>, op: String, args: Vec<Value>) -> Result<(), AppError> {
        let first = args.first().cloned().unwrap_or(Value::Undefined);
        let second = args.get(1).cloned();
        match op.as_str() {
            "write" => put(
                &self.root,
                &string(&first),
                &string(second.as_ref().unwrap()),
            ),
            "delete" => {
                let path = self.at(&string(&first));
                if Path::new(&path).is_dir() {
                    fs::remove_dir_all(path).unwrap();
                } else {
                    let _ = fs::remove_file(path);
                }
            }
            "mkdir" => fs::create_dir_all(self.at(&string(&first))).unwrap(),
            "link" => link(&string(second.as_ref().unwrap()), &self.at(&string(&first))),
            "bytes" => fs::write(
                self.at(&string(&first)),
                unhex(&string(second.as_ref().unwrap())),
            )
            .unwrap(),
            "fail" => {
                self.failing
                    .replace(list(Some(&first)).iter().map(string).collect());
            }
            "version" => {
                for package in self.packages.borrow_mut().iter_mut() {
                    package.version = string(&first);
                }
            }
            "initialize" => {
                let target = self.target();
                start(async move { target.initialize().await }).await?;
            }
            "shutdown" => {
                let target = self.target();
                start(async move { target.shutdown().await }).await?;
            }
            "reopen" => {
                let code = self.open_code();
                self.open_all(code);
            }
            "indexFile" => {
                let (target, path) = (self.target(), self.at(&string(&first)));
                let content = string(second.as_ref().unwrap());
                let count = start(async move { target.index_file(&path, &content).await }).await?;
                self.event([text("indexed"), num(count)]);
            }
            "removeFile" => {
                let (target, path) = (self.target(), self.at(&string(&first)));
                start(async move { target.remove_file(&path).await }).await?;
                self.event([text("removed"), first]);
            }
            "indexProject" => {
                let folder = str_or(&first, "project");
                let (target, path) = (self.target(), format!("{}/{folder}", self.root));
                let stats = start(async move { target.index_project(&path, None).await }).await?;
                let errors = arr(stats.errors.iter().map(|e| {
                    arr([
                        text(&mask(&e.file_path, &self.root)),
                        text(&mask(&e.error.to_string_lossy(), &self.root)),
                    ])
                }));
                self.event([
                    text("stats"),
                    num(stats.total_files),
                    num(stats.total_chunks),
                    num(stats.changed_files),
                    errors,
                ]);
            }
            "indexPackage" => {
                let (_, docs, _) = self.handles();
                let package = self.packages.borrow()[to_number(&first) as usize].clone();
                let count = start(async move { docs.index_package(&package).await }).await?;
                self.event([text("package"), num(count)]);
            }
            "search" => {
                let (target, query) = (self.target(), js(&first));
                let options = self.options(second.as_ref());
                let found = start(async move { target.search(&query, options).await }).await?;
                self.event([text("found"), self.found(&found)]);
            }
            "format" => {
                let (target, query) = (self.target(), js(&first));
                let options = self.options(second.as_ref());
                let searched = target.clone();
                let found = start(async move { searched.search(&query, options).await }).await?;
                let budget = budget_of(args.get(2));
                let out = target
                    .format_context_with_spans(&found, budget.as_ref())
                    .unwrap()?;
                let same = target.format_context(&found, budget.as_ref())? == out.text;
                self.event([
                    text("context"),
                    mask_js(&out.text, &self.root),
                    num(out.included.len() as f64),
                    num(out.dropped.len() as f64),
                    Value::Bool(same),
                ]);
            }
            "usingHnsw" => {
                let (code, _, _) = self.handles();
                self.event([text("usingHnsw"), Value::Bool(code.is_using_hnsw())]);
            }
            "together" => {
                let tasks = list(Some(&first))
                    .into_iter()
                    .map(|step| start(self.clone().step(step)))
                    .collect();
                all(tasks).await;
            }
            other => panic!("unknown step {other}"),
        }
        Ok(())
    }

    fn step(self: Rc<World>, step: Value) -> std::pin::Pin<Box<dyn Future<Output = ()>>> {
        Box::pin(async move {
            let mut parts = list(Some(&step));
            let op = string(&parts.remove(0));
            if let Err(e) = self.clone().act(op.clone(), parts).await {
                let message = failure(&e, &self.root);
                self.event([text("error"), text(&op), text(&message)]);
            }
        })
    }
}

/// A folder under `base` whose path is 180 units long: a context budget counts file paths, so
/// their length is part of the result.
fn pinned(base: &str) -> String {
    let root = format!("{base}/{}", "w".repeat(180 - sb_js::len16(base) - 1));
    fs::create_dir(&root).unwrap();
    root
}

/// The text, or `other` where a step has no such argument.
fn str_or(value: &Value, other: &str) -> String {
    value
        .as_str()
        .map_or_else(|| other.to_owned(), JsString::to_string_lossy)
}

fn link(target: &str, at: &str) {
    sb_log::node_fs::symlink(target, at).unwrap();
}

async fn pipeline(input: Value) -> Value {
    // On Windows an example is titled by its whole path (the original splits on `/`), and a
    // term of the query found in a title raises the score: a process id holding `42` did.
    let temp = TempDir::spelled_apart().unwrap();
    let root = pinned(
        sb_log::node_fs::canonicalize(temp.path())
            .unwrap()
            .to_str()
            .unwrap(),
    );
    let mut logs = Logs::new(&root);
    let events: Events = Rc::default();
    fs::create_dir_all(format!("{root}/project")).unwrap();
    let failing = Failing::default();
    let memory = |name, listing| {
        Rc::new(Memory {
            name,
            events: events.clone(),
            listing,
            root: root.clone(),
            entries: RefCell::default(),
            failing: failing.clone(),
        })
    };
    let listing = !matches!(input.get("listing"), Some(Value::Bool(false)));
    let packages = list(input.get("packages"))
        .iter()
        .map(|p| {
            let name = str_of(p, "name").unwrap();
            PackageRoot {
                path: match str_of(p, "path") {
                    Some(path) => format!("{root}/{path}"),
                    // The recorder's `join(root, "pkg", name)`.
                    None => sb_js::path::join(&[&root, "pkg", &name]),
                },
                version: str_of(p, "version").unwrap(),
                name,
            }
        })
        .collect();
    let world = Rc::new(World {
        root: root.clone(),
        events: events.clone(),
        composite_target: matches!(input.get("composite"), Some(Value::Bool(true))),
        provider: Rc::new(Vocab {
            events: events.clone(),
            root: root.clone(),
        }),
        store: (str_of(&input, "store").as_deref() == Some("memory"))
            .then(|| memory("code", listing)),
        doc_store: memory("docs", true),
        config: input.get("config").cloned().unwrap_or_default(),
        failing: failing.clone(),
        packages: RefCell::new(packages),
        open: RefCell::new(None),
    });
    world.open_all(world.open_code());
    for step in list(input.get("steps")) {
        start(world.clone().step(step)).await;
        let lines = logs.take();
        world.event([text("logs"), lines]);
    }
    let out = events.borrow().clone();
    Value::Array(out)
}

/// The operations that need the runtime.
pub fn run(op: &str, input: &Value) -> Outcome {
    let input = input.clone();
    let op = op.to_owned();
    Outcome::Ok(
        sb_rt::run(async move {
            match op.as_str() {
                "provider" => provider(input).await,
                "resolve" => resolve(input).await,
                "cache" => cache(input).await,
                "versions" => versions(&input),
                "pipeline" => pipeline(input).await,
                other => panic!("unknown operation {other}"),
            }
        })
        .unwrap(),
    )
}
