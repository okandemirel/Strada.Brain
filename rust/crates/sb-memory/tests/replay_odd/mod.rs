//! What `odd.ts` recorded: stored rows whose members are not what their names say, the lists of
//! the task store, and the microtasks of every async function.

use super::*;
use sb_retrieval::rag::hnsw::hnsw_vector_store::create_hnsw_vector_store;
use sb_rt::{start, yield_now};

pub(super) fn js_texts(v: &Value) -> Vec<JsString> {
    v.as_array().map_or_else(Vec::new, |a| {
        a.iter().filter_map(|t| t.as_str().cloned()).collect()
    })
}

pub(super) fn owner_of(v: &Value) -> OwnedRow {
    OwnedRow {
        chat_id: opt_text(v, "chatId"),
        user_id: opt_text(v, "userId"),
        project_id: opt_text(v, "projectId"),
        shared: get(v, "shared").and_then(Value::as_bool),
        metadata: get(v, "metadata")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
        kept: Object::new(),
    }
}

/// The recording's times, moved to this run's clock wherever they stand in a text.
fn moved(text: &str, clock: f64) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let digits = bytes[i..].iter().take_while(|b| b.is_ascii_digit()).count();
        let number = (digits == 13).then(|| text[i..i + digits].parse::<f64>().unwrap());
        match number {
            Some(at) if (at - NOW).abs() < WINDOW => {
                out.extend_from_slice(format!("{}", at - NOW + clock).as_bytes());
            }
            _ => out.extend_from_slice(&bytes[i..i + digits.max(1)]),
        }
        i += digits.max(1);
    }
    String::from_utf8(out).unwrap()
}

fn open_rows(specs: &[Value], clock: f64) -> AgentDbSqliteContext {
    let ctx = open(&[], clock);
    let handle = ctx.connection().unwrap();
    for r in specs {
        let member = |name: &str| r.get(name).cloned().unwrap_or_default();
        let bytes = member("embedding")
            .as_array()
            .map(|_| embedding_to_buffer(&floats(&member("embedding"))));
        let values = [
            member("id"),
            Value::from(moved(&text(&member("value")), clock)),
            member("metadata"),
            member("embedding"),
            n(clock - num(&member("age"))),
            n(clock - 1.0),
        ];
        ctx.db
            .with(&handle, move |c| {
                use sb_sqlite::Param;
                let [id, value, metadata, embedding, created, updated] = &values;
                let embedding = bytes
                    .as_deref()
                    .map_or(Param::Value(embedding), Param::Blob);
                sb_sqlite::run_bound(
                    c,
                    "INSERT INTO memories (id, key, value, metadata, embedding, created_at, updated_at) VALUES (?, 'k', ?, ?, ?, ?, ?)",
                    &[
                        Param::Value(id),
                        Param::Value(value),
                        Param::Value(metadata),
                        embedding,
                        Param::Value(created),
                        Param::Value(updated),
                    ],
                )
            })
            .unwrap();
    }
    ctx
}

// --- odd rows ------------------------------------------------------------------------------------

/// A store that finds every entry there is.
struct Near {
    entries: SharedEntries,
    trace: Trace,
    /// The call that is refused.
    fail: Option<String>,
}

impl Near {
    fn answer(&self, call: &str) -> StoreFuture<()> {
        ready(if self.fail.as_deref() == Some(call) {
            Err(AppError::new("no"))
        } else {
            Ok(())
        })
    }
}

impl MemoryVectorStore for Near {
    fn has(&self, _id: &str) -> bool {
        false
    }
    fn search(&self, _query: &[f64], _top_k: f64) -> StoreFuture<Vec<SearchHit>> {
        let entries = self.entries.borrow().values();
        ready(Ok(entries
            .iter()
            .map(|e| SearchHit {
                id: e.borrow().base.id.clone(),
                score: 0.9,
            })
            .collect()))
    }
    fn remove(&self, ids: Vec<String>) -> StoreFuture<()> {
        self.trace
            .borrow_mut()
            .push(arr(vec![s("remove"), strings(&ids)]));
        self.answer("remove")
    }
    fn upsert(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        let shown = entries
            .iter()
            .map(|v| {
                arr(vec![
                    s(&v.id),
                    numbers(&v.vector),
                    js(&v.chunk.base.content),
                    n(v.added_at),
                ])
            })
            .collect();
        self.trace
            .borrow_mut()
            .push(arr(vec![s("upsert"), arr(shown)]));
        self.answer("upsert")
    }
    fn can_reset_dimensions(&self) -> bool {
        true
    }
    fn reset_dimensions(&self, _dimensions: f64) -> Result<(), AppError> {
        Ok(())
    }
    fn set_write_serializer(&self, _mutex: Rc<HnswWriteMutex>) {}
}

struct Warnings(Trace);

impl ConsolidationLogger for Warnings {
    fn log(&self, level: Level, message: &str, meta: Object) {
        if level == Level::Warn {
            self.0
                .borrow_mut()
                .push(arr(vec![s("warn"), s(message), Value::Object(meta)]));
        }
    }
}

struct Silent;

impl ConsolidationEmitter for Silent {
    fn emit(&self, _event: &str, _payload: Object) {}
}

struct Terms(Trace);

impl TextIndexContract for Terms {
    fn add_document(&self, terms: &[String]) {
        self.0
            .borrow_mut()
            .push(arr(vec![s("add"), strings(terms)]));
    }
    fn remove_document(&self, terms: &[String]) {
        self.0
            .borrow_mut()
            .push(arr(vec![s("drop"), strings(terms)]));
    }
}

/// How the calls an engine makes answer.
#[derive(Default)]
struct Answers {
    mutex: Option<Rc<HnswWriteMutex>>,
    /// The call the store refuses.
    fail: Option<String>,
    cost: f64,
    /// The microtasks a summary and an embedding take; the calls are then traced as well.
    paces: Option<(f64, f64)>,
}

async fn after(ticks: f64) {
    for _ in 0..ticks as usize {
        yield_now().await;
    }
}

fn engine_of(
    ctx: &AgentDbSqliteContext,
    trace: &Trace,
    answers: Answers,
) -> Rc<MemoryConsolidationEngine> {
    let Answers {
        mutex,
        fail,
        cost,
        paces,
    } = answers;
    let (embeds, summarizes) = (trace.clone(), trace.clone());
    MemoryConsolidationEngine::new(ConsolidationEngineOptions {
        db: ctx.db.clone(),
        sqlite_db: ctx.connection().unwrap(),
        entries: ctx.entries.clone(),
        hnsw_store: Rc::new(Near {
            entries: ctx.entries.clone(),
            trace: trace.clone(),
            fail,
        }),
        hnsw_write_mutex: mutex,
        text_index: Some(Rc::new(Terms(trace.clone()))),
        config: ConsolidationConfig {
            enabled: true,
            idle_minutes: 5.0,
            model_tier: "fast".to_owned(),
            threshold: 0.7,
            batch_size: 10.0,
            min_cluster_size: 2.0,
            max_depth: 3.0,
            min_age_ms: 0.0,
        },
        generate_embedding: Rc::new(move |_| {
            if paces.is_some() {
                embeds.borrow_mut().push(arr(vec![s("embed"), Value::Null]));
            }
            Box::pin(async move {
                if let Some(paces) = paces {
                    start(after(paces.1)).await;
                }
                Ok(vec![1.0, 2.0, 3.0, 4.0])
            })
        }),
        summarize_with_llm: Rc::new(move |contents| {
            if paces.is_some() {
                let shown = contents.iter().map(js).collect();
                let line = arr(vec![s("summarize"), arr(shown)]);
                summarizes.borrow_mut().push(line);
            }
            Box::pin(async move {
                if let Some(paces) = paces {
                    start(after(paces.0)).await;
                }
                Ok(SummarizeResult {
                    summary: format!("sum {}", contents.len()).into(),
                    cost,
                    model: "m".to_owned(),
                })
            })
        }),
        event_emitter: Rc::new(Silent),
        logger: Rc::new(Warnings(trace.clone())),
        exempt_domains: Vec::new(),
    })
    .unwrap()
}

fn provider_config(fail: bool) -> UnifiedMemoryConfig {
    UnifiedMemoryConfig {
        dimensions: 4.0,
        embedding_provider_id: Some("embedder-a".to_owned()),
        embedding_provider: Some(Rc::new(move |_| {
            ready(if fail {
                Err(AppError::new("no"))
            } else {
                Ok(vec![1.0, -1.0, 1.0, -1.0])
            })
        })),
        ..default_memory_config()
    }
}

fn preview_value(p: &ConsolidationPreview) -> Value {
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
}

fn result_value(r: &ConsolidationResult) -> Value {
    obj(vec![
        ("status", Some(s(r.status.as_str()))),
        ("processed", Some(n(r.processed))),
        ("remaining", Some(n(r.remaining))),
        ("clustersFound", Some(n(r.clusters_found))),
        ("costUsd", Some(n(r.cost_usd))),
    ])
}

fn push(trace: &Trace, name: &str, outcome: Result<Value, String>) {
    trace.borrow_mut().push(match outcome {
        Ok(value) => arr(vec![s(name), s("ok"), value]),
        Err(error) => arr(vec![s(name), s("err"), s(&error)]),
    });
}

pub(super) async fn odd(world: Value, clock: f64) -> Vec<Value> {
    let trace: Trace = Rc::default();
    let ctx = open_rows(list(&world, "rows"), clock);
    let handle = ctx.connection().unwrap();
    let dump = |name: &str| {
        let mut trace = trace.borrow_mut();
        trace.push(arr(vec![
            s(&format!("{name} map")),
            dump_entries(&ctx.entries),
        ]));
        trace.push(arr(vec![
            s(&format!("{name} rows")),
            rows(
                &ctx.db,
                &handle,
                "SELECT id, key, value, metadata, hex(embedding), consolidated_into FROM memories ORDER BY rowid",
            ),
        ]));
    };
    load_entries_without_hnsw(&ctx).await;
    dump("load");

    let entries = ctx.entries.borrow().values();
    let config = provider_config(false);
    let matches = list(&world, "filters")
        .iter()
        .map(|f| {
            let filters = filters_of(f);
            let held = entries.iter().map(|e| {
                let entry = FilterableEntry::from(&*e.borrow());
                Value::Bool(matches_retrieval_filters(&entry, &filters, Some(clock)).unwrap())
            });
            arr(held.collect())
        })
        .collect();
    trace
        .borrow_mut()
        .push(arr(vec![s("matches"), arr(matches)]));
    let keys = entries
        .iter()
        .map(|e| Value::from(ownership_key(&OwnedRow::from(&*e.borrow()))));
    let keys = arr(vec![s("keys"), arr(keys.collect())]);
    trace.borrow_mut().push(keys);
    let reasons = entries.iter().map(|e| {
        maybe(re_embed_reason(&config, &e.borrow()), |r| {
            s(&format!("{r:?}").to_lowercase())
        })
    });
    let enter = entries.iter().map(|e| {
        let e = e.borrow();
        Value::Bool(can_enter_index(
            &config,
            e.base.embedding.as_deref(),
            e.state.embedding_provenance.as_deref(),
        ))
    });
    let count = count_entries_needing_re_embedding(&config, &ctx.entries.borrow());
    let line = arr(vec![
        s("reembed"),
        arr(reasons.collect()),
        n(count),
        arr(enter.collect()),
    ]);
    trace.borrow_mut().push(line);
    let persist = |name: &str, e: &EntryRef| {
        let done = persist_entry(&ctx, e);
        push(
            &trace,
            name,
            done.map(|()| Value::Null)
                .map_err(|e| format!("{}: {}", e.name(), e.message())),
        );
    };
    for e in &entries {
        persist("persist", e);
    }
    dump("persist");
    for e in &entries {
        e.borrow_mut().state.decayed_at.get_or_insert(clock - 3.0);
    }
    let ids: Vec<String> = entries.iter().map(|e| e.borrow().base.id.clone()).collect();
    persist_decayed_entries(&ctx, &ids);
    let decayed = rows(&ctx.db, &handle, "SELECT * FROM memory_decay ORDER BY id");
    trace.borrow_mut().push(arr(vec![s("decayed"), decayed]));

    let engine = engine_of(
        &ctx,
        &trace,
        Answers {
            mutex: Some(Rc::default()),
            cost: 0.5,
            ..Answers::default()
        },
    );
    let failed = |e: ConsolidationError| e.thrown();
    push(
        &trace,
        "stats",
        engine.get_stats().map(|x| stats_value(&x)).map_err(failed),
    );
    let preview = start(engine.clone().preview()).await;
    push(
        &trace,
        "preview",
        preview.map(|p| preview_value(&p)).map_err(failed),
    );
    let signal = AbortController::new().signal().clone();
    let cycle = start(engine.clone().run_cycle(signal)).await;
    push(
        &trace,
        "run",
        cycle.map(|r| result_value(&r)).map_err(failed),
    );
    dump("run");
    let logs = rows(
        &ctx.db,
        &handle,
        "SELECT id FROM consolidation_log ORDER BY rowid",
    );
    let logs: Vec<String> = logs
        .as_array()
        .unwrap()
        .iter()
        .map(|row| text(&row.as_array().unwrap()[0]))
        .collect();
    if let (Some(first), Some(sources)) = (logs.first(), opt_text(&world, "sources")) {
        let params = [s(&sources), s(first)];
        ctx.db
            .with(&handle, move |c| {
                sb_sqlite::run(
                    c,
                    "UPDATE consolidation_log SET source_entry_ids = ? WHERE id = ?",
                    &params,
                )
            })
            .unwrap();
    }
    for log in logs {
        let undone = start(engine.clone().undo(log)).await;
        push(&trace, "undo", undone.map(|()| Value::Null).map_err(failed));
    }
    dump("undo");
    for e in ctx.entries.borrow().values() {
        persist("again", &e);
    }
    dump("again");
    trace.take()
}

// --- calls that overlap ----------------------------------------------------------------------------

/// Makes one call of a world and says how it went.
async fn call(
    name: String,
    trace: Trace,
    engine: Rc<MemoryConsolidationEngine>,
    ctx: Rc<dyn AgentDbVectorContext>,
) {
    let failed = |e: ConsolidationError| e.thrown();
    let (said, outcome) = match name.as_str() {
        "run" => {
            let signal = AbortController::new().signal().clone();
            let ran = start(engine.run_cycle(signal)).await;
            ("ran", ran.map(|r| result_value(&r)).map_err(failed))
        }
        "preview" => {
            let preview = start(engine.preview()).await;
            let preview = preview.map(|p| preview_value(&p)).map_err(failed);
            ("previewed", preview)
        }
        "undo" => {
            let undone = start(engine.undo("log".to_owned())).await;
            ("undone", undone.map(|()| Value::Null).map_err(failed))
        }
        "rebuild" => {
            let rebuilt = start(rebuild_hnsw_index(ctx)).await;
            let rebuilt = rebuilt.map(|_| Value::Null);
            (
                "rebuilt",
                rebuilt.map_err(|e| format!("{}: {}", e.name, e.message)),
            )
        }
        _ => {
            let has: HasMarker = Box::new(|_| ready(Ok(false)));
            let set: SetMarker = Box::new(|_, _| ready(Ok(())));
            let options = ReEmbedOptions::default();
            let passed = start(re_embed_hash_entries(ctx, has, set, options)).await;
            let passed = passed.map(|r| Value::Object(r.counts()));
            (
                "reembedded",
                passed.map_err(|e| format!("{}: {}", e.name, e.message)),
            )
        }
    };
    trace.borrow_mut().push(match outcome {
        Ok(value) => arr(vec![s(said), value]),
        Err(error) => arr(vec![s(&format!("{name} failed")), s(&error)]),
    });
}

/// Changes what the calls work on.
fn change(kind: &str, sqlite: &AgentDbSqliteContext) {
    let entry = sqlite.entries.borrow().get("p1");
    let exec = |sql: &'static str| {
        let handle = sqlite.connection().unwrap();
        sqlite
            .db
            .with(&handle, move |c| sb_sqlite::exec(c, sql))
            .unwrap();
    };
    match (kind, entry) {
        ("delete", _) => {
            sqlite.entries.borrow_mut().delete("p1");
        }
        ("replace", Some(entry)) => {
            let copy = entry_ref(entry.borrow().clone());
            sqlite.entries.borrow_mut().delete("p1");
            sqlite.entries.borrow_mut().set("p1", copy);
        }
        ("version", Some(entry)) => entry.borrow_mut().state.version = Some(9.0),
        ("content", Some(entry)) => entry.borrow_mut().base.content = "other words".into(),
        ("refuse", _) => exec(
            "CREATE TRIGGER refuse BEFORE INSERT ON memories BEGIN SELECT RAISE(ABORT, 'refused'); END",
        ),
        ("drop", _) => exec("DROP TABLE consolidation_log"),
        ("finish", _) => exec(
            "CREATE TRIGGER finish BEFORE UPDATE ON consolidation_log WHEN NEW.status = 'completed' BEGIN SELECT RAISE(ABORT, 'not finished'); END",
        ),
        _ => {}
    }
}

pub(super) async fn overlap(world: Value, clock: f64) -> Vec<Value> {
    let trace: Trace = Rc::default();
    let sqlite = open_rows(list(&world, "rows"), clock);
    load_entries_without_hnsw(&sqlite).await;
    let mutex: Rc<HnswWriteMutex> = Rc::default();
    let mut config = provider_config(false);
    if get(&world, "batch").is_some() {
        config.embedding_provider_batch = Some(Rc::new(|texts: Vec<JsString>| {
            ready(Ok(texts
                .iter()
                .map(|_| vec![1.0, -1.0, 1.0, -1.0])
                .collect()))
        }));
    }
    let engine = engine_of(
        &sqlite,
        &trace,
        Answers {
            mutex: Some(mutex.clone()),
            cost: 1.0,
            fail: opt_text(&world, "fail"),
            paces: Some((
                opt_num(&world, "summarize").unwrap(),
                opt_num(&world, "embed").unwrap(),
            )),
        },
    );
    let handle = sqlite.connection().unwrap();
    let db = sqlite.db.clone();
    db.with(&handle, |c| {
        sb_sqlite::exec(
            c,
            r#"UPDATE memories SET consolidated_into = 'gone', consolidated_at = 1 WHERE id = 'p0';
            INSERT INTO consolidation_log VALUES ('log', 'p2', '["p0","none"]', 0.9, 'm', 0, 1, 1, 'completed', NULL)"#,
        )
    })
    .unwrap();
    let store = Near {
        entries: sqlite.entries.clone(),
        trace: trace.clone(),
        fail: opt_text(&world, "fail"),
    };
    let ctx = Rc::new(Ctx {
        sqlite,
        config,
        store: RefCell::new(Some(Rc::new(store))),
        mutex,
        rebuilding: Cell::new(false),
    });

    let mut tasks: Vec<_> = list(&world, "calls")
        .iter()
        .map(|name| start(call(text(name), trace.clone(), engine.clone(), ctx.clone())))
        .collect();
    tasks.push({
        let (trace, ctx, world) = (trace.clone(), ctx.clone(), world.clone());
        start(async move {
            start(after(opt_num(&world, "at").unwrap())).await;
            let line = arr(vec![s("change"), Value::Null]);
            trace.borrow_mut().push(line);
            change(&opt_text(&world, "change").unwrap(), &ctx.sqlite);
        })
    });
    for task in tasks {
        task.await;
    }

    let mut lines = trace.take();
    let held = ctx.sqlite.entries.borrow().values();
    let held = held.iter().map(|e| {
        let e = e.borrow();
        arr(vec![
            s(&e.base.id),
            js(&e.base.content),
            maybe(e.state.version, n),
            maybe(e.state.embedding_provenance.as_deref(), s),
        ])
    });
    lines.push(arr(vec![s("map"), arr(held.collect())]));
    lines.push(arr(vec![
        s("rows"),
        rows(
            &db,
            &handle,
            "SELECT id, value, consolidated_into FROM memories ORDER BY rowid",
        ),
    ]));
    if opt_text(&world, "change").as_deref() != Some("drop") {
        let sql = "SELECT id, summary_entry_id, source_entry_ids, status FROM consolidation_log ORDER BY rowid";
        lines.push(arr(vec![s("logs"), rows(&db, &handle, sql)]));
    }
    lines
}

// --- lists of the task store ------------------------------------------------------------------------

pub(super) fn tasks(world: &Value) -> Value {
    let db = Db::spawn().unwrap();
    let handle = db.open(":memory:").unwrap();
    let store = TaskExecutionStore::new(db, handle).unwrap();
    let items: Vec<JsString> = list(world, "items")
        .iter()
        .map(|i| i.as_str().unwrap().clone())
        .collect();
    let mut joined = Vec::new();
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            joined.push(u16::from(b' '));
        }
        joined.extend_from_slice(item.units());
    }
    let joined = JsString::from_units(joined).to_string_lossy();
    store
        .update_session_summary("s", &joined, &items, &items[1..])
        .unwrap();
    let snapshot = TaskExecutionSnapshot {
        learned_insights: Some(items),
        ..TaskExecutionSnapshot::default()
    };
    memory_value(&store.update_execution_snapshot("s", &snapshot).unwrap())
}

// --- microtasks --------------------------------------------------------------------------------------

/// How many microtasks go by before the promise of `call` has told its first listener.
async fn count(call: impl Future + 'static) -> f64 {
    let done = Rc::new(Cell::new(false));
    let settled = done.clone();
    let task = start(async move { drop(call.await) });
    drop(start(async move {
        task.await;
        settled.set(true);
    }));
    let mut n = 0.0;
    while !done.get() {
        yield_now().await;
        n += 1.0;
    }
    n
}

pub(super) async fn ticks(world: Value, clock: f64) -> Value {
    let trace: Trace = Rc::default();
    let step = opt_text(&world, "step").unwrap();
    let call = opt_text(&world, "call").unwrap_or_default();
    let rows = list(&world, "rows");
    let fail = flag(&world, "fail").then(|| "remove".to_owned());
    let refused = opt_text(&world, "provider").as_deref() == Some("fail");
    n(match step.as_str() {
        "profile" => {
            let db = Db::spawn().unwrap();
            let handle = db.open(":memory:").unwrap();
            let store = UserProfileStore::new(db, handle).unwrap();
            if let Some(prefs) = get(&world, "prefs") {
                let updates = ProfileUpdates {
                    preferences: Some(prefs.clone()),
                    ..ProfileUpdates::default()
                };
                store.upsert_profile("c", &updates).unwrap();
            }
            match call.as_str() {
                "set" => {
                    count(async move { store.set_autonomous_mode("c", true, None).await }).await
                }
                "is" => count(async move { store.is_autonomous_mode("c").await }).await,
                _ => {
                    let defaults = get(&world, "defaults").map(|d| AutonomousDefaultOptions {
                        enabled: flag(d, "enabled"),
                        hours: opt_num(d, "hours").unwrap(),
                        now: None,
                    });
                    count(async move {
                        resolve_autonomous_mode_with_default(&store, "c", defaults).await
                    })
                    .await
                }
            }
        }
        "load" => {
            count(async move { load_entries_without_hnsw(&open_rows(&[], clock)).await }).await
        }
        "embed" => {
            let config = UnifiedMemoryConfig {
                dimensions: 2.0,
                embedding_provider: provider_config(refused)
                    .embedding_provider
                    .filter(|_| opt_text(&world, "provider").as_deref() != Some("none")),
                ..default_memory_config()
            };
            count(embed_with_provenance(config, "x".into())).await
        }
        "rebuild" | "reembed" => {
            let sqlite = open_rows(rows, clock);
            if !flag(&world, "fromDisk") {
                load_entries_without_hnsw(&sqlite).await;
            }
            let mut config = provider_config(refused);
            config.embedding_provider_batch = opt_text(&world, "batch").map(|mode| {
                Rc::new(move |texts: Vec<JsString>| {
                    ready(if mode == "fail" {
                        Err(AppError::new("no"))
                    } else {
                        Ok(texts.iter().map(|_| vec![1.0, -1.0, 1.0, -1.0]).collect())
                    })
                }) as EmbeddingBatchFn
            });
            let store = Near {
                entries: sqlite.entries.clone(),
                trace,
                fail,
            };
            let ctx: Rc<dyn AgentDbVectorContext> = Rc::new(Ctx {
                sqlite,
                config,
                store: RefCell::new(Some(Rc::new(store))),
                mutex: Rc::new(HnswWriteMutex::new()),
                rebuilding: Cell::new(false),
            });
            if step == "rebuild" {
                count(rebuild_hnsw_index(ctx)).await
            } else {
                let has: HasMarker = Box::new(|_| ready(Ok(false)));
                let set: SetMarker = Box::new(|_, _| ready(Ok(())));
                count(re_embed_hash_entries(
                    ctx,
                    has,
                    set,
                    ReEmbedOptions::default(),
                ))
                .await
            }
        }
        "store" => {
            let dir = sb_replay::TempDir::new().unwrap();
            let mut config = Object::new();
            config.insert("dimensions", n(4.0));
            let path = format!("{}/hnsw", dir.path());
            let store = create_hnsw_vector_store(&path, &config).await.unwrap();
            let store: Rc<dyn MemoryVectorStore> = Rc::new(store);
            match call.as_str() {
                "search" => count(store.search(&[1.0, 0.0, 0.0, 0.0], 3.0)).await,
                "remove" => count(store.remove(vec!["none".to_owned()])).await,
                _ => count(store.upsert(Vec::new())).await,
            }
        }
        "engine" => {
            let ctx = open_rows(rows, clock);
            load_entries_without_hnsw(&ctx).await;
            let engine = engine_of(
                &ctx,
                &trace,
                Answers {
                    mutex: flag(&world, "mutex").then(Rc::default),
                    fail,
                    ..Answers::default()
                },
            );
            let find = || engine.clone().find_clusters(MemoryTier::Ephemeral);
            match call.as_str() {
                "find" => count(find()).await,
                "preview" => count(engine.preview()).await,
                "run" => {
                    let signal = AbortController::new().signal().clone();
                    count(engine.run_cycle(signal)).await
                }
                _ => {
                    let cluster = find().await.unwrap().remove(0);
                    let taken = count(engine.clone().process_cluster(cluster)).await;
                    if call == "process" {
                        taken
                    } else {
                        let handle = ctx.connection().unwrap();
                        let id = super::rows(&ctx.db, &handle, "SELECT id FROM consolidation_log");
                        let id = text(&id.as_array().unwrap()[0].as_array().unwrap()[0]);
                        count(engine.undo(id)).await
                    }
                }
            }
        }
        other => panic!("step {other}"),
    })
}
