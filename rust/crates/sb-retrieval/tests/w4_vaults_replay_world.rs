//! W4-RET4: the four vaults over a folder against what the original recorded, with every call
//! to the embedder, the vector store, the Obsidian API and the watcher in its order.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod vault_values;
mod w4;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, UNIX_EPOCH};

use sb_contracts::vault::vault_interface::{IVault, VaultFile, VaultId, VaultQuery};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value, parse, stringify};
use sb_net::net::{Fetch, RequestInit, Response, Thrown};
use sb_replay::{Case, Outcome, TempDir};
use sb_retrieval::vault::dev_knowledge_vault::DevKnowledgeVault;
use sb_retrieval::vault::embedding_adapter::{EmbeddingProvider, VectorHit, VectorStore};
use sb_retrieval::vault::obsidian_client::{NetTransport, ObsidianApiConfig};
use sb_retrieval::vault::obsidian_vault::{ObsidianVault, ObsidianVaultDeps};
use sb_retrieval::vault::path_policy as policy;
use sb_retrieval::vault::self_vault::SelfVault;
use sb_retrieval::vault::unity_project_vault::{UnityProjectVault, UnityVaultDeps};
use sb_retrieval::vault::watcher::{
    EventSink, WatchBackend, WatchEvent, WatchHandle, WatchOptions,
};
use sb_rt::{Task, set_timeout, sleep};
use vault_values::{chunk_value, edge_value, file_value, symbol_value, wikilink_value};
use w4::{ScriptedFetch, items, object, str_of, text};

type Events = Rc<RefCell<Vec<Value>>>;

fn event<const N: usize>(events: &Events, parts: [Value; N]) {
    events.borrow_mut().push(Value::Array(parts.to_vec()));
}

fn number(n: f64) -> Value {
    Value::Number(n)
}

fn str_value(s: &str) -> Value {
    text(s)
}

fn as_text(v: &Value) -> String {
    v.as_str()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn floats(v: &[f32]) -> Value {
    Value::Array(v.iter().map(|&n| number(f64::from(n))).collect())
}

fn done<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

// -- the collaborators ----------------------------------------------------------------------------

struct Script {
    events: Events,
    embed: RefCell<String>,
    embeds: Cell<u32>,
    add_fail: Cell<Option<i64>>,
    remove_fail: Cell<bool>,
    ids: Cell<f64>,
    payloads: RefCell<Vec<Value>>,
    semantic: Option<bool>,
}

struct Embedder(Rc<Script>);

impl EmbeddingProvider for Embedder {
    fn model(&self) -> String {
        "test-model".to_owned()
    }

    fn dim(&self) -> f64 {
        2.0
    }

    fn embed(&self, texts: Vec<JsString>) -> LocalFuture<'static, Result<Vec<Vec<f32>>, AppError>> {
        let script = self.0.clone();
        let given = texts.iter().cloned().map(Value::String).collect();
        event(&script.events, ["embed".into_value(), Value::Array(given)]);
        script.embeds.set(script.embeds.get() + 1);
        let call = script.embeds.get() as f32;
        let mode = script.embed.borrow().clone();
        Box::pin(async move {
            if mode == "throw" {
                return Err(AppError::new("embedding backend is down"));
            }
            let n = texts.len() - usize::from(mode == "short");
            Ok((0..n).map(|j| vec![call, j as f32]).collect())
        })
    }
}

trait IntoValue {
    fn into_value(self) -> Value;
}

impl IntoValue for &str {
    fn into_value(self) -> Value {
        text(self)
    }
}

struct Vectors(Rc<Script>);

impl VectorStore for Vectors {
    fn add(&self, vector: Vec<f32>, payload: Value) -> Result<f64, AppError> {
        let s = &self.0;
        event(
            &s.events,
            ["add".into_value(), floats(&vector), payload.clone()],
        );
        if let Some(left) = s.add_fail.get() {
            s.add_fail.set(Some(left - 1));
            if left == 0 {
                s.add_fail.set(None);
                return Err(AppError::new("vector store is full"));
            }
        }
        let id = s.ids.get();
        s.ids.set(id + 1.0);
        s.payloads.borrow_mut().push(payload);
        Ok(id)
    }

    fn remove(&self, id: f64) -> Result<(), AppError> {
        event(&self.0.events, ["remove".into_value(), number(id)]);
        if self.0.remove_fail.get() {
            return Err(AppError::new("cannot remove"));
        }
        Ok(())
    }

    fn search(&self, vector: Vec<f32>, k: f64) -> Result<Vec<VectorHit>, AppError> {
        event(
            &self.0.events,
            ["search".into_value(), floats(&vector), number(k)],
        );
        let payloads = self.0.payloads.borrow();
        let last = &payloads[payloads.len().saturating_sub(3)..];
        let mut hits = vec![VectorHit {
            id: 0.0,
            score: 0.9,
            payload: None,
        }];
        hits.extend(last.iter().enumerate().map(|(i, payload)| VectorHit {
            id: i as f64 + 1.0,
            score: 0.8 - i as f64 / 10.0,
            payload: Some(payload.clone()),
        }));
        Ok(hits)
    }

    fn clear(&self) -> Result<(), AppError> {
        Ok(())
    }

    fn semantic(&self) -> Option<bool> {
        self.0.semantic
    }
}

struct Api {
    fetch: ScriptedFetch,
    events: Events,
}

impl Fetch for Api {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let response = self.fetch.fetch(url, init);
        for seen in self.fetch.seen.borrow_mut().drain(..) {
            let part = |key: &str| seen.get(key).cloned().unwrap_or(Value::Null);
            event(
                &self.events,
                [
                    "fetch".into_value(),
                    part("url"),
                    part("method"),
                    part("headers"),
                    part("body"),
                ],
            );
        }
        response
    }
}

/// Each running watch: its root and where its events go.
#[derive(Default)]
struct Watches {
    events: Events,
    running: Rc<RefCell<Vec<(u32, String, EventSink)>>>,
    next: Cell<u32>,
}

struct Closing {
    events: Events,
    running: Rc<RefCell<Vec<(u32, String, EventSink)>>>,
    id: u32,
    root: String,
}

impl WatchHandle for Closing {
    fn close(&self) -> Task<()> {
        event(&self.events, ["close".into_value(), str_value(&self.root)]);
        self.running.borrow_mut().retain(|w| w.0 != self.id);
        done(())
    }

    fn watched(&self) -> Vec<(String, Vec<String>)> {
        Vec::new()
    }
}

impl WatchBackend for Watches {
    fn watch(&self, root: &str, _: WatchOptions, sink: EventSink) -> Rc<dyn WatchHandle> {
        event(&self.events, ["watch".into_value(), str_value(root)]);
        let id = self.next.get();
        self.next.set(id + 1);
        self.running
            .borrow_mut()
            .push((id, root.to_owned(), sink.clone()));
        set_timeout(0.0, move || sink(WatchEvent::Ready));
        Rc::new(Closing {
            events: self.events.clone(),
            running: self.running.clone(),
            id,
            root: root.to_owned(),
        })
    }
}

// -- the log --------------------------------------------------------------------------------------

thread_local! {
    static MARK: RefCell<String> = const { RefCell::new(String::new()) };
    static MARKS: Cell<u64> = const { Cell::new(0) };
}

fn mark() {
    let n = MARKS.replace(MARKS.get() + 1);
    let line = format!("mark-{n}");
    let _ = sb_log::get_logger_safe().info(line.as_str(), None);
    MARK.set(line);
}

/// The lines since the last mark.
fn logs() -> Value {
    let all = sb_log::get_log_ring_buffer();
    let line = MARK.with_borrow(Clone::clone);
    let from = all
        .iter()
        .position(|e| e.message.to_string_lossy() == line)
        .map_or(0, |i| i + 1);
    let fresh = all[from..]
        .iter()
        .map(|e| {
            object([
                ("level", str_value(e.level.name())),
                ("message", Value::String(e.message.clone())),
                ("meta", e.meta.clone().map_or(Value::Null, Value::Object)),
            ])
        })
        .collect();
    mark();
    Value::Array(fresh)
}

// -- what the recorder masks ----------------------------------------------------------------------

/// The folder's name as `<W>`, a temporary file's `.<pid>.<n>.<hex>.tmp` as `.tmp`, and no
/// `stack`.
fn clean(root: &str, value: &Value) -> Value {
    match value {
        Value::String(s) => {
            let s = s.to_string_lossy().replace(root, "<W>");
            let mut parts: Vec<&str> = s.split('.').collect();
            while let Some(at) = parts.iter().position(|p| p.starts_with("tmp")) {
                let is_number = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit());
                if at < 3 || !is_number(parts[at - 3]) || !is_number(parts[at - 2]) {
                    break;
                }
                parts.drain(at - 3..at);
            }
            let joined = parts.join(".");
            // The original names a file under the folder with `path.join`: `\\` on Windows.
            if cfg!(windows) && joined.contains("<W>") {
                str_value(&joined.replace('\\', "/"))
            } else {
                str_value(&joined)
            }
        }
        Value::Array(items) => Value::Array(items.iter().map(|v| clean(root, v)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(k, _)| k.to_string_lossy() != "stack")
                .map(|(k, v)| (k.clone(), clean(root, v)))
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}

// -- one vault through its steps ------------------------------------------------------------------

/// SelfVault starts its watchers at once, and the original's each stats its root before it
/// watches: the order among neighbours is the file system's.
fn unordered(mut events: Vec<Value>) -> Vec<Value> {
    let part = |e: &Value, i: usize| items(Some(e)).get(i).map(as_text).unwrap_or_default();
    let mut start = 0;
    while start < events.len() {
        let kind = part(&events[start], 0);
        let mut end = start + 1;
        while (kind == "watch" || kind == "close")
            && events.get(end).is_some_and(|e| part(e, 0) == kind)
        {
            end += 1;
        }
        events[start..end].sort_by(|a, b| sb_js::cmp16(&part(a, 1), &part(b, 1)));
        start = end;
    }
    events
}

fn stamp(path: &str, later: u64) {
    if let Ok(file) = fs::File::options().write(true).open(path) {
        file.set_modified(UNIX_EPOCH + Duration::from_secs(1_600_000_000 + later))
            .unwrap();
    }
}

fn put(root: &str, rel: &str, content: &str, later: u64) {
    let at = format!("{root}/{rel}");
    fs::create_dir_all(PathBuf::from(&at).parent().unwrap()).unwrap();
    fs::write(&at, content).unwrap();
    stamp(&at, later);
}

enum Vault {
    Folder(UnityProjectVault),
    Obsidian(ObsidianVault),
}

impl Vault {
    fn api(&self) -> &dyn IVault {
        match self {
            Vault::Folder(v) => v,
            Vault::Obsidian(v) => v,
        }
    }
}

fn settled_rows(files: Vec<VaultFile>) -> Value {
    Value::Array(
        files
            .iter()
            .map(|f| {
                let row = file_value(f);
                let part = |key: &str| row.get(key).cloned().unwrap_or(Value::Null);
                Value::Array(
                    ["path", "blobHash", "mtimeMs", "size", "lang", "kind"]
                        .map(part)
                        .to_vec(),
                )
            })
            .collect(),
    )
}

fn query_of(value: &Value) -> VaultQuery {
    let strings = |key: &str| {
        value
            .get(key)
            .map(|v| items(Some(v)).iter().map(as_text).collect::<Vec<_>>())
    };
    VaultQuery {
        text: value.get("text").and_then(Value::as_str).cloned().unwrap(),
        top_k: w4::num_of(value, "topK"),
        lang_filter: strings("langFilter").map(|l| l.into_iter().map(Into::into).collect()),
        path_glob: value.get("pathGlob").and_then(Value::as_str).cloned(),
        budget_tokens: w4::num_of(value, "budgetTokens"),
        focus_files: strings("focusFiles").map(|l| l.into_iter().map(Into::into).collect()),
    }
}

/// `path.join(root, rel)`, which is how the recorder names what the watcher reports.
fn joined(root: &str, rel: &str) -> String {
    if cfg!(windows) {
        return sb_js::path::join(&[root, rel]);
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in root.split('/').chain(rel.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    format!("/{}", parts.join("/"))
}

async fn step(
    vault: &Vault,
    root: &str,
    watches: &Watches,
    parts: &[Value],
) -> Result<Value, AppError> {
    let arg = |i: usize| parts.get(i).cloned().unwrap_or(Value::Null);
    let word = |i: usize| as_text(&arg(i));
    let js = |i: usize| arg(i).as_str().cloned().unwrap_or_default();
    let api = vault.api();
    let written = |w: sb_contracts::vault::vault_interface::VaultNoteWriteResult| {
        let mut out = Object::new();
        out.insert("reindexed", Value::Bool(w.reindexed));
        if let Some(error) = w.reindex_error {
            out.insert("reindexError", str_value(&error));
        }
        Value::Object(out)
    };
    Ok(match word(0).as_str() {
        "init" => {
            api.init().await?;
            Value::Null
        }
        "sync" => {
            let r = api.sync().await?;
            let mut out = Object::new();
            out.insert("changed", number(r.changed));
            out.insert("failed", number(r.failed));
            out.insert("durationMs", number(0.0));
            if let Some(canvas) = r.canvas {
                let mut status = Object::new();
                status.insert("ok", Value::Bool(canvas.ok));
                if let Some(error) = canvas.error {
                    status.insert("error", str_value(&error));
                }
                out.insert("canvas", Value::Object(status));
            }
            Value::Object(out)
        }
        "reindex" => Value::Bool(api.reindex_file(word(1)).unwrap().await?),
        "write" => {
            let (path, content) = (word(1), js(2));
            api.write_file(&path, &content).unwrap().await?;
            stamp(&format!("{root}/{}", path.replace('\\', "/")), 7);
            Value::Null
        }
        "append" => written(api.append_note(&word(1), &js(2)).unwrap().await?),
        "heading" => written(
            api.append_to_heading(&word(1), &js(2), &js(3))
                .unwrap()
                .await?,
        ),
        "search" => api.search_obsidian(&js(1)).unwrap().await?,
        "read" => str_value(&api.read_file(&word(1)).await?),
        "query" => {
            let r = api.query(query_of(&arg(1))).await?;
            let score = |s: Option<f64>| s.map_or(Value::Null, number);
            let hits = r
                .hits
                .iter()
                .map(|h| {
                    object([
                        ("chunk", chunk_value(&h.chunk)),
                        (
                            "scores",
                            object([
                                ("fts", score(h.scores.fts)),
                                ("hnsw", score(h.scores.hnsw)),
                                ("rrf", number(h.scores.rrf)),
                            ]),
                        ),
                    ])
                })
                .collect();
            object([
                ("hits", Value::Array(hits)),
                ("budgetUsed", number(r.budget_used)),
                ("truncated", Value::Bool(r.truncated)),
            ])
        }
        "stats" => {
            let s = api.stats().await?;
            Value::Array(vec![
                number(s.file_count),
                number(s.symbol_count),
                number(s.chunk_count),
                s.last_indexed_at.map_or(Value::Null, |_| str_value("n")),
                Value::Bool(s.db_bytes > 0.0),
            ])
        }
        "files" => settled_rows(api.list_files()?),
        "symbols" => {
            let limit = match arg(2) {
                Value::Number(n) => Some(n),
                _ => None,
            };
            let found = api.find_symbols_by_name(&word(1), limit).unwrap().await?;
            Value::Array(found.iter().map(symbol_value).collect())
        }
        "callers" => {
            let name = word(1);
            let symbols = api.find_symbols_by_name(&name, Some(8.0)).unwrap().await?;
            let mut asked: Vec<String> = symbols
                .iter()
                .flat_map(|s| {
                    let id = s.symbol_id.clone();
                    // `/\(.*$/`
                    let bare = id.split('(').next().unwrap_or_default().to_owned();
                    [id, bare]
                })
                .collect();
            asked.extend([
                format!("csharp::unresolved::{name}"),
                format!("x::Game.Player.{name}"),
                name.clone(),
                format!("{name}(int)"),
            ]);
            let mut got = Vec::new();
            for id in asked {
                let callers = api.find_callers(&id).unwrap().await?;
                got.push(Value::Array(vec![
                    str_value(&id),
                    Value::Array(callers.iter().map(edge_value).collect()),
                ]));
            }
            Value::Array(got)
        }
        "backlinks" => {
            let b = api.list_backlinks(&word(1)).unwrap().await?;
            object([
                (
                    "wikilinks",
                    Value::Array(b.wikilinks.iter().map(wikilink_value).collect()),
                ),
                (
                    "callers",
                    Value::Array(b.callers.iter().map(edge_value).collect()),
                ),
            ])
        }
        "canvas" => api.read_canvas().unwrap().await?,
        "regen" => {
            api.regenerate_canvas().unwrap().await?;
            Value::Null
        }
        "watch" => {
            api.start_watch(Some(100.0)).unwrap().await?;
            Value::Null
        }
        "emit" => {
            let target = joined(root, &word(2));
            let sink = watches
                .running
                .borrow()
                .iter()
                .find(|(_, at, _)| {
                    *at == target || target.starts_with(&format!("{at}{}", sb_js::path::SEP))
                })
                .map(|w| w.2.clone());
            let found = sink.is_some();
            if let Some(sink) = sink {
                sink(match word(1).as_str() {
                    "add" => WatchEvent::Add(target),
                    "change" => WatchEvent::Change(target),
                    _ => WatchEvent::Unlink(target),
                });
                sleep(400.0).await;
            }
            Value::Bool(found)
        }
        "stopWatch" => {
            if let Vault::Folder(v) = vault {
                v.clone().stop_watch().await;
            }
            Value::Null
        }
        "dispose" => {
            api.dispose().await?;
            Value::Null
        }
        other => panic!("unknown step {other}"),
    })
}

async fn scenario(input: Value, root: String, db: sb_sqlite::Db) -> Value {
    sb_rt::use_virtual_time();
    let kind = str_of(&input, "kind").unwrap();
    for entry in items(input.get("world")) {
        let entry = items(Some(&entry));
        put(&root, &as_text(&entry[0]), &as_text(&entry[1]), 0);
    }
    let events = Events::default();
    let script = Rc::new(Script {
        events: events.clone(),
        embed: RefCell::new("ok".to_owned()),
        embeds: Cell::new(0),
        add_fail: Cell::new(None),
        remove_fail: Cell::new(false),
        ids: Cell::new(1.0),
        payloads: RefCell::new(Vec::new()),
        semantic: match input.get("semantic") {
            Some(Value::Bool(b)) => Some(*b),
            _ => None,
        },
    });
    let api = Rc::new(Api {
        fetch: ScriptedFetch {
            answers: RefCell::new(VecDeque::new()),
            seen: RefCell::default(),
        },
        events: events.clone(),
    });
    let watches = Rc::new(Watches {
        events: events.clone(),
        ..Watches::default()
    });
    let make = || {
        let id = VaultId::from(format!("{kind}:test"));
        let embedding = Rc::new(Embedder(script.clone()));
        let vector_store = Rc::new(Vectors(script.clone()));
        let vault = if kind == "obsidian" {
            Vault::Obsidian(
                ObsidianVault::new(ObsidianVaultDeps {
                    id,
                    root_path: root.clone(),
                    embedding,
                    vector_store,
                    obsidian: ObsidianApiConfig {
                        api_url: "http://127.0.0.1:27123".to_owned(),
                        api_key: "test-key".to_owned(),
                        cert_path: None,
                        request_timeout_ms: None,
                    },
                    db: db.clone(),
                    transport: Rc::new(NetTransport(api.clone())),
                })
                .unwrap(),
            )
        } else {
            let deps = UnityVaultDeps {
                id,
                root_path: root.clone(),
                embedding,
                vector_store,
                include_path: None,
                state_dir: None,
                db: db.clone(),
                watch_backend: Some(watches.clone()),
            };
            Vault::Folder(match kind.as_str() {
                "unity" => UnityProjectVault::new(deps).unwrap(),
                "self" => SelfVault::new(deps).unwrap(),
                _ => DevKnowledgeVault::new(deps).unwrap(),
            })
        };
        let heard = events.clone();
        vault
            .api()
            .on_update(Rc::new(move |update| {
                let paths = update.changed_paths.iter().map(|p| str_value(p)).collect();
                event(
                    &heard,
                    [
                        "update".into_value(),
                        str_value(update.vault_id.as_ref()),
                        Value::Array(paths),
                    ],
                );
            }))
            .unwrap();
        vault
    };
    let mut vault = make();
    let mut disposed = false;
    let canvas = format!("{root}/.strada/vault/graph.canvas");
    let mut results = Vec::new();
    mark();
    for parts in items(input.get("steps")) {
        let parts = items(Some(&parts));
        let op = as_text(&parts[0]);
        let arg = |i: usize| parts.get(i).cloned().unwrap_or(Value::Null);
        if disposed && op == "init" {
            vault = make();
            disposed = false;
        }
        let outcome = match op.as_str() {
            "embed" => {
                *script.embed.borrow_mut() = as_text(&arg(1));
                Ok(Value::Null)
            }
            "addFail" => {
                script.add_fail.set(match arg(1) {
                    Value::Number(n) => Some(n as i64),
                    _ => None,
                });
                Ok(Value::Null)
            }
            "removeFail" => {
                script.remove_fail.set(arg(1) == Value::Bool(true));
                Ok(Value::Null)
            }
            "answers" => {
                api.fetch.answers.borrow_mut().extend(items(parts.get(1)));
                Ok(Value::Null)
            }
            "fsWrite" => {
                let later = w4::num_of(&object([("n", arg(3))]), "n").unwrap() as u64;
                put(&root, &as_text(&arg(1)), &as_text(&arg(2)), later);
                Ok(Value::Null)
            }
            "fsDel" => {
                let _ = fs::remove_file(format!("{root}/{}", as_text(&arg(1))));
                Ok(Value::Null)
            }
            "blockCanvas" => {
                if arg(1) == Value::Bool(true) {
                    let _ = fs::remove_file(&canvas);
                    let _ = fs::create_dir_all(&canvas);
                } else {
                    let _ = fs::remove_dir(&canvas);
                }
                Ok(Value::Null)
            }
            _ if disposed => Ok(str_value("disposed")),
            _ => {
                if op == "dispose" {
                    disposed = true;
                }
                step(&vault, &root, &watches, &parts).await
            }
        };
        results.push(match outcome {
            // The recorder's `undefined` is `null`.
            Ok(Value::Undefined) => object([("ok", Value::Null)]),
            Ok(out) => object([("ok", clean(&root, &out))]),
            Err(error) => object([(
                "err",
                clean(
                    &root,
                    &object([
                        ("name", str_value(&error.name)),
                        ("message", str_value(&error.message)),
                    ]),
                ),
            )]),
        });
        let taken = unordered(std::mem::take(&mut *events.borrow_mut()));
        results.push(clean(
            &root,
            &object([("events", Value::Array(taken)), ("logs", logs())]),
        ));
    }
    if !disposed {
        vault.api().dispose().await.unwrap();
    }
    Value::Array(results)
}

fn run(case: &Case) -> Value {
    let dir = TempDir::new().unwrap();
    let root = sb_log::node_fs::canonicalize(dir.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let input = case.input.clone();
    let db = sb_sqlite::Db::spawn().unwrap();
    let out = sb_rt::run(scenario(input, root, db)).unwrap();
    // Numbers and text are compared as the recording's JSON holds them.
    parse(&stringify(&out).unwrap()).unwrap()
}

/// The first step that differs, with both sides.
fn difference(want: &Value, got: &Value, steps: &[Value]) -> String {
    let (want, got) = (items(Some(want)), items(Some(got)));
    let at = (0..want.len().max(got.len()))
        .find(|&i| want.get(i) != got.get(i))
        .unwrap_or(0);
    let show = |v: Option<&Value>| {
        let shown = v.map(|v| stringify(v).unwrap()).unwrap_or_default();
        shown.chars().take(2500).collect::<String>()
    };
    format!(
        "step {} {} ({})\n  want {}\n  got  {}",
        at / 2,
        show(steps.get(at / 2)),
        if at % 2 == 0 {
            "result"
        } else {
            "events and logs"
        },
        show(want.get(at)),
        show(got.get(at))
    )
}

#[test]
#[cfg_attr(
    windows,
    ignore = "recorded on Unix: directory order, `\\` in a name and rename's error code are the system's"
)]
fn recorded_vault_scenarios_replay() {
    let dir = TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/replay.log", dir.path())).unwrap();
    // The recording's home folder.
    policy::set_redact_home("/home/someone");
    let fixture = std::env::var_os("SB_W4_RET4_WORLD").map_or_else(
        || {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/sb-retrieval/W4-RET4/world.json")
        },
        PathBuf::from,
    );
    let cases = sb_replay::load_here(&fixture).unwrap();
    assert!(!cases.is_empty());
    let only = std::env::var("SB_ONLY").unwrap_or_default();
    let mut failures = Vec::new();
    for case in cases.iter().filter(|c| c.name.starts_with(&only)) {
        let Outcome::Ok(want) = &case.expect else {
            panic!("{} did not record", case.name)
        };
        let got = run(case);
        if *want != got {
            let steps = items(case.input.get("steps"));
            failures.push(format!("{}: {}", case.name, difference(want, &got, &steps)));
        }
    }
    let shown = failures.iter().take(3).cloned().collect::<Vec<_>>();
    assert!(
        failures.is_empty(),
        "{} of {} differ:\n{}",
        failures.len(),
        cases.len(),
        shown.join("\n")
    );
}
