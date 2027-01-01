//! Runs a scenario of steps on the port's stores, as `fixtures/sb-retrieval/W4-RET1/world.ts`
//! runs it on the original's.

#![allow(clippy::unwrap_used, dead_code)]

use std::cell::{Cell, RefCell};
use std::fs;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::rc::Rc;

use sb_contracts::rag::types::{VectorEntry, VectorSearchHit};
use sb_js::json::{Object, Value, parse, stringify};
use sb_js::{JsString, Regex};
use sb_log::{create_logger, get_log_ring_buffer, get_logger};
use sb_replay::{TempDir, object, to_number};
use sb_retrieval::rag::StoreError;
use sb_retrieval::rag::chunk_json::{chunk_from_value, chunk_to_value};
use sb_retrieval::rag::hnsw::hnsw_vector_store::HnswVectorStore;
use sb_retrieval::rag::vector_store::FileVectorStore;
use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;
use sb_rt::{Task, sleep, start, yield_now};

pub fn member<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.as_object().unwrap().get(key).unwrap()
}

pub fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}

pub fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}

fn numbers(v: &Value) -> Vec<f64> {
    list(v).iter().map(to_number).collect()
}

fn strings(v: &Value) -> Vec<String> {
    list(v).iter().map(text).collect()
}

pub fn entry(v: &Value) -> VectorEntry {
    VectorEntry {
        id: text(member(v, "id")),
        vector: numbers(member(v, "vector")),
        chunk: chunk_from_value(member(v, "chunk")),
        added_at: to_number(member(v, "addedAt")),
        access_count: to_number(member(v, "accessCount")),
        last_accessed_at: None,
    }
}

fn entries(v: &Value) -> Vec<VectorEntry> {
    list(v).iter().map(entry).collect()
}

fn texts(values: Vec<String>) -> Value {
    Value::Array(
        values
            .iter()
            .map(|s| Value::String(s.as_str().into()))
            .collect(),
    )
}

fn hits(found: Vec<VectorSearchHit>) -> Value {
    Value::Array(
        found
            .iter()
            .map(|hit| {
                object([
                    ("id", hit.id.as_str().into()),
                    (
                        "chunk",
                        stringify(&chunk_to_value(&hit.chunk))
                            .unwrap()
                            .as_str()
                            .into(),
                    ),
                    ("score", Value::Number(hit.score)),
                    (
                        "metric",
                        hit.distance_metric
                            .map_or(Value::Null, |m| Value::String(m.as_str().into())),
                    ),
                ])
            })
            .collect(),
    )
}

#[derive(Clone)]
enum Store {
    Hnsw(HnswVectorStore),
    Flat(FileVectorStore),
}

pub struct World {
    _root: TempDir,
    root: String,
    pub dir: String,
    store: RefCell<Option<Store>>,
    marks: RefCell<u32>,
}

fn snapshot(dir: &Path, prefix: &str, out: &mut Vec<Value>) {
    let Ok(read) = fs::read_dir(dir.join(prefix)) else {
        return;
    };
    let mut names: Vec<String> = read
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    for name in names {
        let rel = format!("{prefix}{name}");
        let path = dir.join(&rel);
        if path.is_dir() {
            snapshot(dir, &format!("{rel}/"), out);
            continue;
        }
        let data = fs::read(path).unwrap();
        let content = if name.ends_with(".f64") || name.ends_with(".bin") {
            data.iter().map(|b| format!("{b:02x}")).collect()
        } else {
            String::from_utf8_lossy(&data).into_owned()
        };
        out.push(Value::Array(vec![
            rel.as_str().into(),
            content.as_str().into(),
        ]));
    }
}

fn files(dir: &str) -> Value {
    let mut out = Vec::new();
    snapshot(Path::new(dir), "", &mut out);
    Value::Array(out)
}

/// `clean` of the recorder: no `stack`, no undefined member.
fn clean(v: &Value) -> Value {
    match v {
        Value::Array(items) => Value::Array(items.iter().map(clean).collect()),
        Value::Object(members) => Value::Object(
            members
                .iter()
                .filter(|(k, x)| !matches!(x, Value::Undefined) && k.to_string_lossy() != "stack")
                .map(|(k, x)| (k.clone(), clean(x)))
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}

impl World {
    pub fn new() -> Rc<World> {
        let temp = TempDir::new().unwrap();
        let root = temp.path().to_owned();
        Rc::new(World {
            dir: format!("{root}/store"),
            root,
            _root: temp,
            store: RefCell::new(None),
            marks: RefCell::new(0),
        })
    }

    fn mark(&self) -> String {
        let mut marks = self.marks.borrow_mut();
        *marks += 1;
        let mark = format!("@mark {marks} {}", self.root);
        get_logger().unwrap().debug(mark.as_str(), None).unwrap();
        mark
    }

    fn since(&self, mark: &str) -> Value {
        let all = get_log_ring_buffer();
        let mark = JsString::from(mark);
        let at = all.iter().position(|e| e.message == mark).unwrap();
        Value::Array(
            all.iter()
                .skip(at + 1)
                .filter(|e| !e.message.to_string_lossy().starts_with("@mark"))
                .map(|e| {
                    object([
                        ("level", e.level.name().into()),
                        ("message", Value::String(e.message.clone())),
                        (
                            "meta",
                            e.meta
                                .as_ref()
                                .map_or(Value::Null, |m| clean(&Value::Object(m.clone()))),
                        ),
                    ])
                })
                .collect(),
        )
    }

    fn hnsw(&self) -> HnswVectorStore {
        match self.store.borrow().as_ref() {
            Some(Store::Hnsw(store)) => store.clone(),
            _ => panic!("no hnsw store"),
        }
    }

    fn at(&self, args: &[Value]) -> String {
        args.first()
            .filter(|a| !matches!(a, Value::Null))
            .map_or_else(
                || self.dir.clone(),
                |a| format!("{}/{}", self.root, text(a)),
            )
    }

    async fn call(self: Rc<World>, step: Value) -> Result<Value, StoreError> {
        let step = list(&step);
        let (op, args) = (text(&step[0]), &step[1..]);
        let file = |name: &Value| format!("{}/{}", self.dir, text(name));
        let store = self.store.borrow().clone();
        let value = match op.as_str() {
            "new" => {
                let mut config = args[0].as_object().unwrap().clone();
                config.insert("allowExactFallback", Value::Bool(true));
                let store = HnswVectorStore::new(&self.dir, &config);
                self.store.replace(Some(Store::Hnsw(store)));
                Value::Null
            }
            "newFlat" => {
                let store = FileVectorStore::new(&self.dir, to_number(&args[0]));
                self.store.replace(Some(Store::Flat(store)));
                Value::Null
            }
            "serializer" => {
                self.hnsw()
                    .set_write_serializer(Some(Rc::new(HnswWriteMutex::new())));
                Value::Null
            }
            "write" => {
                fs::create_dir_all(&self.dir).unwrap();
                let content = text(&args[2]);
                let data = if text(&args[1]) == "hex" {
                    (0..sb_js::len16(&content) / 2)
                        .map(|i| {
                            u8::from_str_radix(content.get(2 * i..2 * i + 2).unwrap(), 16).unwrap()
                        })
                        .collect()
                } else {
                    content.into_bytes()
                };
                fs::write(file(&args[0]), data).unwrap();
                Value::Null
            }
            "truncate" => {
                let handle = fs::OpenOptions::new()
                    .write(true)
                    .open(file(&args[0]))
                    .unwrap();
                let length = handle.metadata().unwrap().len();
                handle
                    .set_len(length.saturating_sub(to_number(&args[1]) as u64))
                    .unwrap();
                Value::Null
            }
            "delete" => {
                let path = file(&args[0]);
                if text(&args[0]) == "." {
                    fs::remove_dir_all(&self.dir).unwrap();
                } else if Path::new(&path).is_dir() {
                    fs::remove_dir_all(path).unwrap();
                } else {
                    let _ = fs::remove_file(path);
                }
                Value::Null
            }
            "mkdir" => {
                fs::create_dir_all(file(&args[0])).unwrap();
                Value::Null
            }
            "rewriteMetadata" => {
                let path = format!("{}/metadata.json", self.dir);
                let data = parse(&fs::read_to_string(&path).unwrap()).unwrap();
                let mut data = data.as_object().unwrap().clone();
                for change in list(&args[0]) {
                    let change = list(change);
                    let key = text(&change[0]);
                    if change[1] == Value::String("@delete".into()) {
                        data.remove(key.as_str());
                    } else {
                        data.insert(key.as_str(), change[1].clone());
                    }
                }
                fs::write(&path, stringify(&Value::Object(data)).unwrap()).unwrap();
                Value::Null
            }
            "seq" => {
                let mut out = Vec::new();
                for step in list(&args[0]) {
                    out.push(start(self.clone().run(step.clone(), false)).await);
                }
                Value::Array(out)
            }
            "tick" => {
                for _ in 0..to_number(&args[0]) as usize {
                    yield_now().await;
                }
                Value::Null
            }
            "files" => files(&self.dir),
            "idle" => {
                sleep(args.first().map_or(30.0, to_number)).await;
                Value::Null
            }
            "par" => {
                let order: Rc<RefCell<Vec<Value>>> = Rc::default();
                let steps = list(&args[0]);
                // `Promise.all`: settled a turn after the last of them.
                let all: Task<()> = Task::pending();
                let results = Rc::new(RefCell::new(vec![Value::Null; steps.len()]));
                let left = Rc::new(Cell::new(steps.len()));
                for (i, step) in steps.iter().enumerate() {
                    let one = start({
                        let (world, step, order) = (self.clone(), step.clone(), order.clone());
                        async move {
                            let value = start(world.run(step, false)).await;
                            order.borrow_mut().push(Value::Number(i as f64));
                            value
                        }
                    });
                    let (all, results, left) = (all.clone(), results.clone(), left.clone());
                    start(async move {
                        let value = one.await;
                        results.borrow_mut()[i] = value;
                        left.set(left.get() - 1);
                        if left.get() == 0 {
                            all.settle(());
                        }
                    });
                }
                all.await;
                let results = results.borrow().clone();
                let order = order.borrow().clone();
                object([
                    ("order", Value::Array(order)),
                    ("results", Value::Array(results)),
                ])
            }
            _ => match store.unwrap() {
                Store::Hnsw(store) => self.clone().call_hnsw(store, &op, args).await?,
                Store::Flat(store) => call_flat(store, &op, args).await?,
            },
        };
        Ok(value)
    }

    async fn call_hnsw(
        self: Rc<World>,
        store: HnswVectorStore,
        op: &str,
        args: &[Value],
    ) -> Result<Value, StoreError> {
        let value = match op {
            "initialize" => {
                {
                    let s = store.clone();
                    start(async move { s.initialize().await }).await?
                };
                Value::Null
            }
            "shutdown" => {
                {
                    let s = store.clone();
                    start(async move { s.shutdown().await }).await?
                };
                Value::Null
            }
            "upsert" => {
                {
                    let (s, a) = (store.clone(), entries(&args[0]));
                    start(async move { s.upsert(a).await }).await?
                };
                Value::Null
            }
            "upsertBatch" => {
                {
                    let (s, a) = (store.clone(), entries(&args[0]));
                    start(async move { s.upsert_batch(a).await }).await?
                };
                Value::Null
            }
            "replaceAll" => {
                {
                    let (s, a) = (store.clone(), entries(&args[0]));
                    start(async move { s.replace_all(a).await }).await?
                };
                Value::Null
            }
            "remove" => {
                {
                    let (s, a) = (store.clone(), strings(&args[0]));
                    start(async move { s.remove(a).await }).await?
                };
                Value::Null
            }
            "removeByFile" => {
                {
                    let (s, a) = (store.clone(), text(&args[0]));
                    start(async move { s.remove_by_file(&a).await }).await?
                };
                Value::Null
            }
            // An async function that awaits nothing: its caller goes on a turn later.
            "search" => {
                let found = store.search(&numbers(&args[0]), to_number(&args[1]));
                yield_now().await;
                hits(found?)
            }
            "count" => Value::Number(store.count()),
            "dimensions" => Value::Number(store.dimensions()),
            "resetDimensions" => {
                store.reset_dimensions(to_number(&args[0]))?;
                Value::Null
            }
            "has" => Value::Bool(store.has(&text(&args[0]))),
            "files_of" => indexed(store.list_indexed_files()),
            "ids_of" => texts(store.get_file_chunk_ids(&text(&args[0]))),
            "stats" => {
                let s = store.get_hnsw_stats()?;
                object([
                    ("elementCount", Value::Number(s.element_count)),
                    ("maxElements", Value::Number(s.max_elements)),
                    (
                        "config",
                        stringify(&Value::Object(s.config)).unwrap().as_str().into(),
                    ),
                    ("totalSearches", Value::Number(s.total_searches)),
                    ("memoryUsageBytes", Value::Number(s.memory_usage_bytes)),
                    (
                        "quantization",
                        s.quantization.map_or(Value::Null, |q| {
                            Value::Array(vec![
                                q.kind.as_str().into(),
                                Value::Number(q.compression_ratio),
                            ])
                        }),
                    ),
                ])
            }
            "memory" => Value::Number(store.get_memory_usage()?),
            "rebuild" => {
                {
                    let s = store.clone();
                    start(async move { s.rebuild_index().await }).await?
                };
                Value::Null
            }
            "save" => {
                {
                    let (s, a) = (store.clone(), self.at(args));
                    start(async move { s.save_index(&a).await }).await?
                };
                Value::Null
            }
            "load" => {
                {
                    let (s, a) = (store.clone(), self.at(args));
                    start(async move { s.load_index(&a).await }).await?
                };
                Value::Null
            }
            "migrate" => Value::Bool({
                let (s, a) = (store.clone(), self.at(args));
                start(async move { s.migrate_from_legacy(&a).await }).await?
            }),
            "clear" => {
                store.clear();
                Value::Null
            }
            other => panic!("unknown step {other}"),
        };
        Ok(value)
    }

    pub fn run(self: Rc<World>, step: Value, logs: bool) -> Pin<Box<dyn Future<Output = Value>>> {
        Box::pin(async move {
            let parallel = text(&list(&step)[0]) == "par";
            let mark = (logs || parallel).then(|| self.mark());
            let mut out = Object::new();
            match start(self.clone().call(step)).await {
                Ok(value) => out.insert("ok", value),
                Err(error) => out.insert(
                    "err",
                    object([
                        ("name", error.name().into()),
                        ("message", error.to_string().as_str().into()),
                    ]),
                ),
            };
            if let Some(mark) = mark {
                if parallel {
                    yield_now().await;
                }
                out.insert("logs", self.since(&mark));
            }
            Value::Object(out)
        })
    }

    /// What the recorder writes: no folder of this run, no time of it, and JSON's numbers.
    fn mask(&self, v: &Value) -> Value {
        match v {
            Value::Number(n) if !n.is_finite() => {
                object([("$js", sb_js::number::number_to_string(*n).as_str().into())])
            }
            Value::Number(n) if *n == 0.0 => Value::Number(0.0),
            Value::String(s) => {
                let mut text = s.to_string_lossy();
                if cfg!(windows) {
                    // The product names a file with `path.join`, the recording with `/`.
                    let dir = sb_js::path::join(&[&self.dir]);
                    text = text.replace(&dir, "<dir>").replace("<dir>\\", "<dir>/");
                }
                let text = text
                    .replace(&self.dir, "<dir>")
                    .replace(&self.root, "<root>");
                let mut time =
                    Regex::new(r"corrupt-\d{4}-\d\d-\d\dT\d\d-\d\d-\d\d-\d{3}Z", "g").unwrap();
                let text = time.replace(&text, "corrupt-<t>").unwrap();
                let mut time = Regex::new(r"(chunks|vectors)-\d{10,}\.(json|bin)", "g").unwrap();
                let text = time.replace(&text, "$1-<t>.$2").unwrap();
                let mut temp = Regex::new(r"\.\d+\.\d+\.[0-9a-f]{8}\.tmp", "g").unwrap();
                let masked = temp.replace(&text, ".<t>.tmp").unwrap();
                if masked == s.to_string_lossy() {
                    v.clone()
                } else {
                    masked.as_str().into()
                }
            }
            Value::Array(items) => Value::Array(items.iter().map(|i| self.mask(i)).collect()),
            Value::Object(members) => Value::Object(
                members
                    .iter()
                    .map(|(k, x)| (k.clone(), self.mask(x)))
                    .collect::<Object>(),
            ),
            other => other.clone(),
        }
    }
}

fn indexed(files: Vec<sb_contracts::rag::types::IndexedFile>) -> Value {
    Value::Array(
        files
            .into_iter()
            .map(|f| {
                Value::Array(vec![
                    f.file_path.as_str().into(),
                    f.file_content_hash
                        .map_or(Value::Null, |h| Value::String(h.as_str().into())),
                ])
            })
            .collect(),
    )
}

async fn call_flat(store: FileVectorStore, op: &str, args: &[Value]) -> Result<Value, StoreError> {
    let value = match op {
        "initialize" => {
            store.initialize()?;
            Value::Null
        }
        "shutdown" => {
            store.shutdown()?;
            Value::Null
        }
        "upsert" => {
            {
                let (s, a) = (store.clone(), entries(&args[0]));
                start(async move { s.upsert(a).await }).await?
            };
            Value::Null
        }
        "remove" => {
            store.remove(strings(&args[0]))?;
            Value::Null
        }
        "removeByFile" => {
            {
                let (s, a) = (store.clone(), text(&args[0]));
                start(async move { s.remove_by_file(&a).await }).await?
            };
            Value::Null
        }
        "search" => hits(store.search(&numbers(&args[0]), to_number(&args[1]))?),
        "count" => Value::Number(store.count()),
        "has" => Value::Bool(store.has(&text(&args[0]))),
        "files_of" => indexed(store.list_indexed_files()),
        "ids_of" => texts(store.get_file_chunk_ids(&text(&args[0]))),
        other => panic!("unknown step {other}"),
    };
    Ok(value)
}

/// The whole scenario, as the recorder returns it.
pub fn run_scenario(steps: &[Value]) -> Value {
    let logs = TempDir::new().unwrap();
    create_logger("debug", &format!("{}/test.log", logs.path())).unwrap();
    let world = World::new();
    let steps = steps.to_vec();
    let inner = world.clone();
    let results = sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let mut results = Vec::new();
        for step in steps {
            results.push(start(inner.clone().run(step, true)).await);
        }
        let mut last = Object::new();
        last.insert("ok", files(&inner.dir));
        results.push(Value::Object(last));
        Rc::new(Value::Array(results))
    })
    .unwrap();
    world.mask(&results)
}
