//! Folders, providers, vaults and the watcher against cases recorded from the original
//! (`fixtures/sb-retrieval/W4-RET3/record-world.ts`). The folders are built as the recording
//! built them; on macOS its temporary folder sits behind a link, so the real name is used.

#![allow(clippy::unwrap_used)]

mod vault_values;

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, UNIX_EPOCH};

use async_trait::async_trait;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::vault::vault_interface::{
    IVault, VaultFile, VaultId, VaultKind, VaultQuery, VaultQueryResult, VaultStats,
    VaultSyncResult, VaultUpdate,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value, parse, stringify};
use sb_replay::{Case, Outcome, TempDir, number, object, to_number};
use sb_retrieval::vault::discovery::{discover_unity_roots, scan_indexable_files};
use sb_retrieval::vault::embedding_adapter::{
    ChunkToEmbed, EmbeddingAdapter, EmbeddingProvider, VectorHit, VectorStore,
};
use sb_retrieval::vault::error::VaultError;
use sb_retrieval::vault::path_policy as policy;
use sb_retrieval::vault::symbol_summarizer::{SymbolInfo, summarize_symbol};
use sb_retrieval::vault::vault_registry::{VaultFactory, VaultRegistry};
use sb_retrieval::vault::watcher::{
    EventSink, Ignored, VaultWatcher, VaultWatcherOptions, WatchBackend, WatchEvent, WatchHandle,
    WatchOptions, set_poll_variable,
};
use sb_retrieval::vault::write_hook::{ReindexingVault, WriteHook};
use sb_rt::{Task, set_timeout, sleep, start};
use vault_values::*;

// -- the folders --------------------------------------------------------------------------------

/// Builds a world in `top` and gives its root.
fn build(top: &str, entries: &Value) -> String {
    let root = format!("{top}/w");
    fs::create_dir_all(&root).unwrap();
    for entry in list(entries) {
        let entry = list(entry);
        let (kind, at) = (text(&entry[0]), format!("{root}/{}", text(&entry[1])));
        let at = PathBuf::from(at);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        match kind.as_str() {
            "d" => fs::create_dir_all(&at).unwrap(),
            "l" => sb_log::node_fs::symlink(&text(&entry[2]), at.to_str().unwrap()).unwrap(),
            _ => {
                let size = || to_number(&entry[2]) as usize;
                let bytes = match kind.as_str() {
                    "f" => text(&entry[2]).into_bytes(),
                    "x" => {
                        let hex = text(&entry[2]);
                        (0..sb_js::len16(&hex) / 2)
                            .map(|i| u8::from_str_radix(hex.get(i * 2..i * 2 + 2).unwrap(), 16))
                            .collect::<Result<_, _>>()
                            .unwrap()
                    }
                    "c" => {
                        let mut bytes = vec![b'a'; size()];
                        bytes.extend("é".bytes());
                        bytes
                    }
                    _ => vec![b'a'; size()],
                };
                fs::write(&at, bytes).unwrap();
                let stamp = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
                let file = fs::File::options().write(true).open(&at).unwrap();
                file.set_modified(stamp).unwrap();
            }
        }
    }
    root
}

fn map_text(value: &Value, from: &str, to: &str) -> Value {
    match value {
        Value::String(s) => Value::from(s.to_string_lossy().replace(from, to).as_str()),
        Value::Array(items) => Value::Array(items.iter().map(|v| map_text(v, from, to)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), map_text(v, from, to)))
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}

fn mask(root: &str, value: &Value) -> Value {
    let masked = map_text(value, root, "<W>");
    if cfg!(windows) {
        // What the product joined is `\\` throughout, and doubled where Node quotes it.
        let joined = sb_js::path::join(&[root]);
        let masked = map_text(&masked, &joined, "<W>");
        slashed(&map_text(&masked, &joined.replace('\\', "\\\\"), "<W>"))
    } else {
        masked
    }
}

/// The paths under the world with the recording's `/`: the original names them with `path.join`.
fn slashed(value: &Value) -> Value {
    match value {
        Value::String(s) if s.to_string_lossy().contains("<W>") => {
            let text = s.to_string_lossy();
            // A quoted path doubles its separators; a single `\\` there starts an escape.
            let text = if text.contains("without null bytes") {
                text.replace("\\\\", "/")
            } else {
                text.replace('\\', "/")
            };
            Value::from(text.as_str())
        }
        Value::Array(items) => Value::Array(items.iter().map(slashed).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), slashed(v)))
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}

fn place(root: &str, p: &str) -> String {
    p.replace("<W>", root)
}

fn done(value: Value) -> Value {
    object([("ok", value)])
}

fn thrown(name: &str, message: &str) -> Value {
    object([(
        "err",
        object([("name", name.into()), ("message", message.into())]),
    )])
}

fn settled(result: Result<Value, VaultError>) -> Value {
    match result {
        Ok(v) => done(v),
        Err(error) => thrown(error.name(), &error.to_string()),
    }
}

fn app_settled(result: Result<Value, AppError>) -> Value {
    match result {
        Ok(v) => done(v),
        Err(error) => thrown(&error.name, &error.message),
    }
}

// -- log lines ----------------------------------------------------------------------------------

thread_local! {
    static MARK: RefCell<String> = const { RefCell::new(String::new()) };
    static MARKS: Cell<u64> = const { Cell::new(0) };
}

fn mark() {
    let n = MARKS.replace(MARKS.get() + 1);
    let text = format!("mark-{n}");
    let _ = sb_log::get_logger_safe().info(text.as_str(), None);
    MARK.set(text);
}

/// The lines since the last mark.
fn logs() -> Value {
    let all = sb_log::get_log_ring_buffer();
    let mark_text = MARK.with_borrow(Clone::clone);
    let from = all
        .iter()
        .position(|e| e.message.to_string_lossy() == mark_text)
        .map_or(0, |i| i + 1);
    let fresh = all[from..]
        .iter()
        .map(|e| {
            object([
                ("level", e.level.name().into()),
                ("message", Value::String(e.message.clone())),
                ("meta", e.meta.clone().map_or(Value::Null, Value::Object)),
            ])
        })
        .collect();
    mark();
    Value::Array(fresh)
}

type Events = Rc<RefCell<Vec<Value>>>;

fn event<const N: usize>(events: &Events, parts: [Value; N]) {
    events.borrow_mut().push(Value::Array(parts.to_vec()));
}

fn taken(events: &Events) -> Value {
    Value::Array(std::mem::take(&mut *events.borrow_mut()))
}

// -- files --------------------------------------------------------------------------------------

fn info_value(info: policy::IndexableFileInfo) -> Value {
    match info {
        policy::IndexableFileInfo::Ok {
            abs_path,
            rel_path,
            size,
            mtime_ms,
            lang,
        } => object([
            ("ok", Value::Bool(true)),
            ("absPath", abs_path.as_str().into()),
            ("relPath", rel_path.as_str().into()),
            ("size", number(size)),
            ("mtimeMs", number(mtime_ms)),
            ("lang", lang.as_str().into()),
        ]),
        policy::IndexableFileInfo::Refused { rel_path, reason } => object([
            ("ok", Value::Bool(false)),
            ("relPath", rel_path.as_str().into()),
            ("reason", reason.into()),
        ]),
    }
}

fn scanned(files: &[VaultFile]) -> Vec<VaultFile> {
    let mut files = files.to_vec();
    files.sort_by(|a, b| sb_js::cmp16(&a.path, &b.path));
    files
}

async fn files_case(op: String, input: Value, top: String) -> Value {
    let root = build(&top, member(&input, "world"));
    let v = format!("{root}/v");
    let out = match op.as_str() {
        "file" => {
            let rel = text(member(&input, "rel"));
            let joined = sb_js::path::join(&[&v, &rel]);
            let info = settled(
                policy::get_indexable_file_info(&v, &rel)
                    .await
                    .map(info_value),
            );
            let read = settled(
                policy::resolve_safe_vault_read_path(&v, &rel)
                    .await
                    .map(|p| p.as_str().into()),
            );
            let ancestor = done(Value::Bool(policy::has_symlink_ancestor(&v, &joined).await));
            let binary = settled(
                policy::is_likely_binary_file(&joined)
                    .await
                    .map(Value::Bool),
            );
            object([
                ("info", info),
                ("read", read),
                ("ancestor", ancestor),
                ("binary", binary),
            ])
        }
        "root" | "allowed" => {
            let given = place(&root, &text(member(&input, "root")));
            if op == "root" {
                done(match policy::resolve_existing_vault_root(&given).await {
                    Ok(real) => object([
                        ("ok", Value::Bool(true)),
                        ("realPath", real.as_str().into()),
                    ]),
                    Err(error) => object([("ok", Value::Bool(false)), ("error", error.into())]),
                })
            } else {
                let allowed: Vec<String> = list(member(&input, "allowed"))
                    .iter()
                    .map(|a| place(&root, &text(a)))
                    .collect();
                done(Value::Bool(
                    policy::is_vault_root_allowed(&given, &allowed).await,
                ))
            }
        }
        "scan" => {
            let dir = format!("{root}/{}", text(member(&input, "dir")));
            let found = scan_indexable_files(&dir).await;
            let scan = done({
                object([
                    (
                        "files",
                        Value::Array(scanned(&found.files).iter().map(file_value).collect()),
                    ),
                    (
                        "unreadable",
                        Value::Array(found.unreadable.iter().map(|u| u.as_str().into()).collect()),
                    ),
                ])
            });
            let unity = done(discover_unity_roots(&dir).await.map_or(Value::Null, |u| {
                object([
                    ("assets", u.assets.into()),
                    ("projectSettings", u.project_settings.into()),
                    ("packages", u.packages.into()),
                ])
            }));
            object([("scan", scan), ("unity", unity)])
        }
        "prepare" => {
            let rel = text(member(&input, "rel"));
            let bytes = to_number(member(&input, "bytes"));
            let out = settled(
                policy::prepare_safe_vault_write_path(&v, &rel, bytes)
                    .await
                    .map(|p| p.as_str().into()),
            );
            let found = scan_indexable_files(&v).await;
            let after = scanned(&found.files)
                .iter()
                .map(|f| f.path.as_str().into())
                .collect();
            object([("out", out), ("after", Value::Array(after))])
        }
        other => panic!("unknown file operation {other}"),
    };
    mask(&root, &out)
}

// -- write hook ---------------------------------------------------------------------------------

struct Reindexed {
    events: Events,
    slow: bool,
    fail: bool,
}

impl ReindexingVault for Reindexed {
    fn root_path(&self) -> String {
        "/w/vault".to_owned()
    }

    fn reindex_file(&self, rel_path: String) -> LocalFuture<'static, Result<bool, AppError>> {
        let (events, slow, fail) = (self.events.clone(), self.slow, self.fail);
        Box::pin(async move {
            event(&events, ["reindex".into(), rel_path.as_str().into()]);
            sleep(if slow { 120.0 } else { 5.0 }).await;
            event(&events, ["reindexed".into(), rel_path.as_str().into()]);
            if fail {
                return Err(AppError::new("boom"));
            }
            Ok(true)
        })
    }
}

async fn hook_case(input: Value) -> Value {
    let flag = |key: &str| member(&input, key) == &Value::Bool(true);
    let events = Events::default();
    let logged = events.clone();
    let hook = WriteHook {
        vault: Rc::new(Reindexed {
            events: events.clone(),
            slow: flag("slow"),
            fail: flag("fail"),
        }),
        budget_ms: to_number(member(&input, "budget")),
        logger: flag("logger").then(|| {
            Rc::new(move |message: &str, meta: sb_log::Meta| {
                let meta: Object = meta
                    .iter()
                    .map(|(k, v)| match v {
                        sb_log::MetaValue::Data(value) => (k.clone(), value.clone()),
                        other => panic!("unexpected meta {other:?}"),
                    })
                    .collect();
                event(
                    &logged,
                    ["debug".into(), message.into(), Value::Object(meta)],
                );
            }) as _
        }),
    };
    let root = "/w/vault";
    let path = place(root, &text(member(&input, "path")));
    let out = app_settled(
        hook.after_write(&path)
            .await
            .map(|warning| warning.map_or(Value::Null, |w| w.as_str().into())),
    );
    event(&events, ["returned".into()]);
    sleep(150.0).await;
    object([
        ("out", mask(root, &out)),
        ("events", mask(root, &taken(&events))),
    ])
}

// -- embedding adapter --------------------------------------------------------------------------

struct Embedder {
    events: Events,
    dim: f64,
    replies: Vec<String>,
    calls: Cell<usize>,
}

impl EmbeddingProvider for Embedder {
    fn model(&self) -> String {
        "m".to_owned()
    }

    fn dim(&self) -> f64 {
        self.dim
    }

    fn embed(&self, texts: Vec<JsString>) -> LocalFuture<'static, Result<Vec<Vec<f32>>, AppError>> {
        let given = texts.iter().cloned().map(Value::String).collect();
        event(&self.events, ["embed".into(), Value::Array(given)]);
        let reply = self.replies[self.calls.get() % self.replies.len()].clone();
        self.calls.set(self.calls.get() + 1);
        let call = self.calls.get();
        Box::pin(async move {
            let n = match reply.as_str() {
                "throw" => return Err(AppError::new("embed failed")),
                "short" => texts.len().saturating_sub(1),
                "long" => texts.len() + 1,
                "empty" => 0,
                _ => texts.len(),
            };
            Ok((0..n).map(|j| vec![call as f32, j as f32]).collect())
        })
    }
}

struct Vectors {
    events: Events,
    semantic: Option<bool>,
    next: Cell<f64>,
}

fn floats(v: &[f32]) -> Value {
    Value::Array(v.iter().map(|&n| number(f64::from(n))).collect())
}

impl VectorStore for Vectors {
    fn add(&self, vector: Vec<f32>, payload: Value) -> Result<f64, AppError> {
        event(&self.events, ["add".into(), floats(&vector), payload]);
        let id = self.next.get();
        self.next.set(id + 1.0);
        Ok(id)
    }

    fn remove(&self, id: f64) -> Result<(), AppError> {
        event(&self.events, ["remove".into(), number(id)]);
        Ok(())
    }

    fn search(&self, vector: Vec<f32>, k: f64) -> Result<Vec<VectorHit>, AppError> {
        event(&self.events, ["search".into(), floats(&vector), number(k)]);
        Ok(vec![VectorHit {
            id: 1.0,
            score: 0.5,
            payload: None,
        }])
    }

    fn clear(&self) -> Result<(), AppError> {
        Ok(())
    }

    fn semantic(&self) -> Option<bool> {
        self.semantic
    }
}

async fn adapter_case(input: Value) -> Value {
    mark();
    let events = Events::default();
    let provider = Rc::new(Embedder {
        events: events.clone(),
        dim: to_number(member(&input, "dim")),
        replies: list(member(&input, "replies")).iter().map(text).collect(),
        calls: Cell::new(0),
    });
    let store = Rc::new(Vectors {
        events: events.clone(),
        semantic: match member(&input, "semantic") {
            Value::Bool(b) => Some(*b),
            _ => None,
        },
        next: Cell::new(100.0),
    });
    let batch = match member(&input, "batch") {
        Value::Null => None,
        v => Some(to_number(v)),
    };
    let chunks: Vec<ChunkToEmbed> = list(member(&input, "chunks"))
        .iter()
        .map(|c| ChunkToEmbed {
            chunk_id: text(member(c, "chunkId")),
            content: js(member(c, "content")).clone(),
        })
        .collect();
    let adapter = EmbeddingAdapter::new(provider, store, batch);
    let upsert = app_settled(adapter.upsert_batch(&chunks).await.map(Value::Object));
    let hits = adapter.search(&JsString::from("q"), 3.0).await;
    let search = done(Value::Array(
        hits.iter()
            .map(|h| object([("id", number(h.id)), ("score", number(h.score))]))
            .collect(),
    ));
    let semantic = Value::Bool(adapter.is_semantic());
    // The recording kept the list of calls itself, so the removal is in it.
    let before = events.borrow().len();
    adapter.remove(7.0).unwrap();
    assert_eq!(events.borrow().len(), before + 1);
    object([
        ("upsert", upsert),
        ("search", search),
        ("semantic", semantic),
        ("events", taken(&events)),
        ("logs", logs()),
    ])
}

// -- summarizer ---------------------------------------------------------------------------------

use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderResponse, StopReason, TokenUsage, ToolDefinition, UserContent,
};

fn prompt_value(messages: &[ConversationMessage]) -> Value {
    Value::Array(
        messages
            .iter()
            .map(|message| match message {
                ConversationMessage::User(user) => match &user.content {
                    UserContent::Text(text) => object([
                        ("role", "user".into()),
                        ("content", Value::String(text.clone())),
                    ]),
                    _ => Value::Null,
                },
                _ => Value::Null,
            })
            .collect(),
    )
}

fn reply(text: JsString) -> ProviderResponse {
    ProviderResponse {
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
    }
}

struct Model {
    events: Events,
    reply: Option<JsString>,
}

#[async_trait(?Send)]
impl IAIProvider for Model {
    fn name(&self) -> String {
        "fake".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.events.borrow_mut().push(Value::Array(vec![
            "chat".into(),
            Value::String(system_prompt.clone()),
            prompt_value(&messages),
            Value::Array(tools.iter().map(|_| Value::Null).collect()),
        ]));
        match &self.reply {
            None => Err(AppError::new("down")),
            Some(text) => Ok(reply(text.clone())),
        }
    }
}

async fn summary_case(input: Value) -> Value {
    let events = Events::default();
    let provider = Rc::new(Model {
        events: events.clone(),
        reply: member(&input, "reply").as_str().cloned(),
    });
    let symbol = member(&input, "symbol");
    let info = SymbolInfo {
        name: text(member(symbol, "name")),
        kind: text(member(symbol, "kind")),
        path: text(member(symbol, "path")),
        start_line: to_number(member(symbol, "startLine")),
        end_line: to_number(member(symbol, "endLine")),
    };
    let body = js(member(&input, "body")).clone();
    let read_events = events.clone();
    let out = app_settled(
        summarize_symbol(provider, &info, move |path| {
            Box::pin(async move {
                event(&read_events, ["read".into(), path.as_str().into()]);
                Ok(body)
            })
        })
        .await
        .map(|s| s.map_or(Value::Null, Value::String)),
    );
    object([("out", out), ("events", taken(&events))])
}

// -- registry -----------------------------------------------------------------------------------

struct FakeVault {
    n: usize,
    id: String,
    kind: String,
    root: String,
    fail_dispose: bool,
    events: Events,
}

#[async_trait(?Send)]
impl IVault for FakeVault {
    fn id(&self) -> VaultId {
        self.id.as_str().into()
    }
    fn kind(&self) -> VaultKind {
        VaultKind::parse(&self.kind).unwrap()
    }
    fn root_path(&self) -> String {
        self.root.clone()
    }
    async fn init(&self) -> Result<(), AppError> {
        unreachable!("the registry does not call init")
    }
    async fn sync(&self) -> Result<VaultSyncResult, AppError> {
        unreachable!("the registry does not call sync")
    }
    async fn query(&self, _: VaultQuery) -> Result<VaultQueryResult, AppError> {
        unreachable!("query belongs to another unit")
    }
    async fn stats(&self) -> Result<VaultStats, AppError> {
        unreachable!("the registry does not call stats")
    }
    async fn dispose(&self) -> Result<(), AppError> {
        event(&self.events, ["dispose".into(), number(self.n as f64)]);
        if self.fail_dispose {
            return Err(AppError::new(format!("cannot dispose {}", self.root)));
        }
        Ok(())
    }
    fn list_files(&self) -> Result<Vec<VaultFile>, AppError> {
        unreachable!("the registry does not list files")
    }
    async fn read_file(&self, _: &str) -> Result<String, AppError> {
        unreachable!("the registry does not read files")
    }
    fn on_update(&self, _: Rc<dyn Fn(VaultUpdate)>) -> Result<Rc<dyn Fn()>, AppError> {
        unreachable!("the registry does not listen to vaults")
    }
}

/// The number each vault was made with, by its address.
type Numbers = Rc<RefCell<Vec<(Rc<dyn IVault>, f64)>>>;

fn which(numbers: &Numbers, vault: Option<&Rc<dyn IVault>>) -> Value {
    let Some(vault) = vault else {
        return Value::Null;
    };
    let found = numbers
        .borrow()
        .iter()
        .find(|(v, _)| std::ptr::addr_eq(Rc::as_ptr(v), Rc::as_ptr(vault)))
        .map(|(_, n)| *n);
    number(found.unwrap())
}

struct Factory {
    works: bool,
    allowed: Option<Vec<String>>,
    made: Rc<Cell<usize>>,
    numbers: Numbers,
    events: Events,
}

impl VaultFactory for Factory {
    fn create_vault(
        &self,
        root_path: String,
    ) -> LocalFuture<'static, Result<Rc<dyn IVault>, AppError>> {
        event(
            &self.events,
            ["createVault".into(), root_path.as_str().into()],
        );
        let (works, made) = (self.works, self.made.clone());
        let (numbers, events) = (self.numbers.clone(), self.events.clone());
        Box::pin(async move {
            if !works {
                return Err(AppError::new(format!("no vault at {root_path}")));
            }
            let n = made.replace(made.get() + 1);
            let vault: Rc<dyn IVault> = Rc::new(FakeVault {
                n: 100 + n,
                id: format!("made:{n}"),
                kind: "unity-project".to_owned(),
                root: root_path,
                fail_dispose: false,
                events,
            });
            numbers.borrow_mut().push((vault.clone(), (100 + n) as f64));
            Ok(vault)
        })
    }

    fn allowed_root_paths(&self) -> Option<Vec<String>> {
        self.allowed.clone()
    }
}

fn state_value(state: Option<sb_contracts::vault::vault_registry::VaultInitState>) -> Value {
    let Some(state) = state else {
        return Value::Null;
    };
    let mut out = Object::new();
    out.insert("status", state.status.as_str());
    if let Some(error) = state.error {
        out.insert("error", error.as_str());
    }
    Value::Object(out)
}

async fn registry_case(input: Value, top: String) -> Value {
    let root = build(&top, member(&input, "world"));
    let events = Events::default();
    let numbers = Numbers::default();
    let vaults: Vec<Rc<dyn IVault>> = list(member(&input, "vaults"))
        .iter()
        .enumerate()
        .map(|(n, spec)| {
            let vault: Rc<dyn IVault> = Rc::new(FakeVault {
                n,
                id: text(member(spec, "id")),
                kind: text(member(spec, "kind")),
                root: place(&root, &text(member(spec, "root"))),
                fail_dispose: member(spec, "failDispose") == &Value::Bool(true),
                events: events.clone(),
            });
            numbers.borrow_mut().push((vault.clone(), n as f64));
            vault
        })
        .collect();
    let allowed: Option<Vec<String>> = member(&input, "allowed")
        .as_array()
        .map(|a| a.iter().map(|p| place(&root, &text(p))).collect());
    let registry = VaultRegistry::new();
    let made = Rc::new(Cell::new(0));
    let mut offs: Vec<Box<dyn Fn()>> = Vec::new();
    let mut results = Vec::new();
    mark();
    for op in list(member(&input, "ops")) {
        let op = list(op);
        let name = text(&op[0]);
        let null = Value::Null;
        let a = op.get(1).unwrap_or(&null);
        let b = op.get(2).unwrap_or(&null);
        let index = || to_number(a) as usize;
        let out: Result<Value, AppError> = match name.as_str() {
            "register" => registry
                .register(
                    vaults[index()].clone(),
                    b.as_str().map(JsString::to_string_lossy).as_deref(),
                )
                .map(|()| Value::Null),
            "unregister" => {
                registry.unregister(&text(a));
                Ok(Value::Null)
            }
            "get" => Ok(which(&numbers, registry.get(&text(a)).as_ref())),
            "name" => Ok(registry
                .name(&text(a))
                .map_or(Value::Null, |n| n.as_str().into())),
            "resolve" => Ok(which(
                &numbers,
                registry.resolve_requested(&text(a)).as_ref(),
            )),
            "ids" => Ok(Value::Array(
                registry
                    .registered_ids()
                    .iter()
                    .map(|i| i.as_str().into())
                    .collect(),
            )),
            "list" => Ok(Value::Array(
                registry
                    .registered()
                    .iter()
                    .map(|v| which(&numbers, Some(v)))
                    .collect(),
            )),
            "forPath" => {
                let cwd = match b {
                    Value::Null => format!("{root}/b"),
                    v => place(&root, &text(v)),
                };
                let path = place(&root, &text(a));
                Ok(which(
                    &numbers,
                    registry.vault_for_path(&path, Some(&cwd)).as_ref(),
                ))
            }
            "listen" => {
                let n = offs.len() as f64;
                let (heard, numbers) = (events.clone(), numbers.clone());
                offs.push(registry.on_register(Rc::new(move |v| {
                    event(
                        &heard,
                        ["heard".into(), number(n), which(&numbers, Some(&v))],
                    );
                    Ok(())
                })));
                Ok(Value::Null)
            }
            "unlisten" => {
                if let Some(off) = offs.get(index()) {
                    off();
                }
                Ok(Value::Null)
            }
            "factory" => {
                registry.set_factory(Rc::new(Factory {
                    works: a == &Value::Bool(true),
                    allowed: allowed.clone(),
                    made: made.clone(),
                    numbers: numbers.clone(),
                    events: events.clone(),
                }));
                Ok(Value::Null)
            }
            "create" => {
                let (registry, path) = (registry.clone(), place(&root, &text(a)));
                start(async move { registry.create_and_register(&path).await })
                    .await
                    .map(|v| which(&numbers, Some(&v)))
            }
            "track" => {
                let init: Task<Result<(), AppError>> = Task::pending();
                init.settle(match b {
                    Value::Null => Ok(()),
                    v => Err(AppError::new(place(&root, &text(v)))),
                });
                registry.track_init(&vaults[index()], init);
                Ok(state_value(registry.init_state(&vaults[index()].id())))
            }
            "state" => Ok(state_value(registry.init_state(&text(a)))),
            "disposeAll" => {
                let registry = registry.clone();
                start(async move { registry.dispose_all().await }).await;
                Ok(Value::Null)
            }
            other => panic!("unknown registry operation {other}"),
        };
        sleep(0.0).await;
        results.push(app_settled(out));
        results.push(object([("events", taken(&events)), ("logs", logs())]));
    }
    mask(&root, &Value::Array(results))
}

// -- watcher ------------------------------------------------------------------------------------

#[derive(Default)]
struct Scripted {
    events: Events,
    ready_after: Option<f64>,
    sink: RefCell<Option<EventSink>>,
    ignored: RefCell<Option<Ignored>>,
}

struct Closing(Events);

impl WatchHandle for Closing {
    fn close(&self) -> Task<()> {
        event(&self.0, ["close".into()]);
        let done = Task::pending();
        done.settle(());
        done
    }

    fn watched(&self) -> Vec<(String, Vec<String>)> {
        Vec::new()
    }
}

impl WatchBackend for Scripted {
    fn watch(&self, root: &str, options: WatchOptions, sink: EventSink) -> Rc<dyn WatchHandle> {
        event(
            &self.events,
            [
                "watch".into(),
                root.into(),
                Value::Bool(true),
                Value::Bool(false),
                Value::Bool(options.use_polling),
                options.interval.map_or(Value::Null, number),
            ],
        );
        *self.ignored.borrow_mut() = Some(options.ignored);
        *self.sink.borrow_mut() = Some(sink.clone());
        if let Some(after) = self.ready_after {
            set_timeout(after, move || sink(WatchEvent::Ready));
        }
        Rc::new(Closing(self.events.clone()))
    }
}

async fn watcher_case(input: Value, top: String) -> Value {
    sb_rt::use_virtual_time();
    let root = build(&top, member(&input, "world"));
    let file = member(&input, "file") == &Value::Bool(true);
    let root_path = if file {
        format!("{root}/single.ts")
    } else {
        format!("{root}/v")
    };
    let optional = |key: &str| match member(&input, key) {
        Value::Null => None,
        v => Some(to_number(v)),
    };
    let events = Events::default();
    set_poll_variable(Some(
        &member(&input, "env")
            .as_str()
            .map(JsString::to_string_lossy)
            .unwrap_or_default(),
    ));
    let backend = Rc::new(Scripted {
        events: events.clone(),
        ready_after: optional("readyAfter"),
        ..Scripted::default()
    });
    let batch_ms = to_number(member(&input, "batchMs"));
    let fail = member(&input, "failBatch") == &Value::Bool(true);
    let batched = events.clone();
    mark();
    let watcher = VaultWatcher::with_backend(
        VaultWatcherOptions {
            root: root_path.clone(),
            debounce_ms: to_number(member(&input, "debounce")),
            max_wait_ms: optional("maxWait"),
            poll_interval_ms: optional("poll"),
            ready_timeout_ms: optional("readyAfter").is_none().then_some(60.0),
            on_batch: Rc::new(move |paths| {
                let events = batched.clone();
                let names = paths.iter().map(|p| p.as_str().into()).collect();
                event(&events, ["batch".into(), Value::Array(names)]);
                Box::pin(async move {
                    if batch_ms != 0.0 {
                        sleep(batch_ms).await;
                    }
                    event(&events, ["batched".into()]);
                    if fail {
                        return Err(AppError::new("batch failed"));
                    }
                    Ok(())
                })
            }),
        },
        backend.clone(),
    );
    let starting = watcher.clone();
    start(async move { starting.start().await }).await;
    event(&events, ["started".into()]);
    let ignored = backend.ignored.borrow().clone().unwrap();
    let probed = list(member(&input, "probes"))
        .iter()
        .map(|probe| {
            let probe = list(probe);
            let path = sb_js::path::join(&[&root_path, &text(&probe[0])]);
            let is_file = match &probe[1] {
                Value::Bool(b) => Some(*b),
                _ => None,
            };
            Value::Bool(ignored(&path, is_file))
        })
        .collect();
    let sink = backend.sink.borrow().clone().unwrap();
    for step in list(member(&input, "steps")) {
        let step = list(step);
        let kind = text(&step[0]);
        match kind.as_str() {
            "wait" => sleep(to_number(&step[1])).await,
            "error" => {
                let code = step[1].as_str().map(JsString::to_string_lossy);
                let message = code
                    .as_ref()
                    .map_or("odd failure".to_owned(), |c| format!("{c}: limit"));
                sink(WatchEvent::Error { code, message });
            }
            _ => {
                let path = if file {
                    root_path.clone()
                } else {
                    sb_js::path::join(&[&root_path, &text(&step[1])])
                };
                sink(match kind.as_str() {
                    "add" => WatchEvent::Add(path),
                    "change" => WatchEvent::Change(path),
                    _ => WatchEvent::Unlink(path),
                });
                sleep(5.0).await;
            }
        }
    }
    sleep(to_number(member(&input, "stopAfter"))).await;
    event(&events, ["stopping".into()]);
    let stopping = watcher.clone();
    start(async move { stopping.stop().await }).await;
    event(&events, ["stopped".into()]);
    sleep(400.0).await;
    set_poll_variable(None);
    let out = object([
        ("events", taken(&events)),
        ("probed", Value::Array(probed)),
        ("logs", logs()),
    ]);
    mask(&root, &out)
}

// -- the replay ---------------------------------------------------------------------------------

fn run(case: &Case) -> Outcome {
    let got = compared(case);
    if let Some(dir) = std::env::var_os("SB_W4_RET3_DUMP")
        && got != case.expect
    {
        let Outcome::Ok(value) = &got else {
            return got;
        };
        let file = PathBuf::from(dir).join(format!("{}.json", case.name));
        fs::write(file, stringify(value).unwrap()).unwrap();
    }
    got
}

fn compared(case: &Case) -> Outcome {
    let dir = TempDir::new().unwrap();
    let top = sb_log::node_fs::canonicalize(dir.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let (op, input) = (case.op.clone(), case.input.clone());
    let out = sb_rt::run(async move {
        match op.as_str() {
            "hook" => hook_case(input).await,
            "adapter" => adapter_case(input).await,
            "summary" => summary_case(input).await,
            "registry" => registry_case(input, top).await,
            "watcher" => watcher_case(input, top).await,
            _ => files_case(op, input, top).await,
        }
    })
    .unwrap();
    // Numbers and text are compared as the recording's JSON holds them.
    Outcome::Ok(parse(&stringify(&out).unwrap()).unwrap())
}

/// Recorded on Unix, and answered otherwise by Windows: a file in the middle of a path (`ENOENT`,
/// not `ENOTDIR`), a name too long for one component (no `ENAMETOOLONG`), and `/` as an allowed
/// root (the root of the working directory's drive only).
const UNIX_ANSWERS: [&str; 6] = [
    "file-32",
    "file-39",
    "allowed-0-6",
    "allowed-6-6",
    "allowed-7-6",
    "allowed-10-6",
];

#[test]
fn recorded_world_cases_replay() {
    let dir = TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/replay.log", dir.path())).unwrap();
    // The recording's home folder.
    policy::set_redact_home("/home/someone");
    mark();
    let fixture = std::env::var_os("SB_W4_RET3_WORLD").map_or_else(
        || {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/sb-retrieval/W4-RET3/world.json")
        },
        PathBuf::from,
    );
    let mut cases = sb_replay::load_here(&fixture).unwrap();
    if cfg!(windows) {
        cases.retain(|case| !UNIX_ANSWERS.contains(&case.name.as_str()));
    }
    assert!(!cases.is_empty());
    let report = sb_replay::replay(&cases, run);
    assert!(report.failed == 0, "{}: {report}", fixture.display());
}
