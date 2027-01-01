//! The boot stages against cases recorded from the original
//! (`fixtures/sb-app/W10-BOOT1/record.ts`).

#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use sb_app::core::bootstrap_memory::{EmbeddingIdentitySource, embedding_provider_identity};
use sb_app::core::bootstrap_providers::is_transient_embedding_verification_error;
use sb_app::core::bootstrap_stages::bootstrap_stages_types::*;
use sb_app::core::bootstrap_stages::stage_knowledge::*;
use sb_app::core::bootstrap_stages::stage_providers::*;
use sb_app::core::model_selection_boot::*;
use sb_config::config::config::load_config;
use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::EmbeddingBatch;
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_log::logger::{Logger, LoggerConfig};
use sb_net::net::{Fetch, RequestInit, Response, Thrown};
use sb_replay::{Case, Outcome, TempDir};
use sb_rt::sleep;

#[derive(Clone)]
enum Event {
    Text(String),
    Json(Value),
    /// The next line the logger wrote.
    Line,
}

#[derive(Clone, Default)]
struct Events(Arc<Mutex<Vec<Event>>>);

impl Write for Events {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().push(Event::Line);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Events {
    fn add(&self, text: impl Into<String>) {
        self.0.lock().unwrap().push(Event::Text(text.into()));
    }
    fn json(&self, value: Value) {
        self.0.lock().unwrap().push(Event::Json(value));
    }
    fn logger(&self, temp: &TempDir) -> &'static Logger {
        let mut config = LoggerConfig::new("debug", temp.join("log").into());
        config.console = Box::new(self.clone());
        Box::leak(Box::new(Logger::new(config).unwrap()))
    }
    fn take(&self, logger: &Logger) -> Value {
        let mut lines = logger.ring_buffer().into_iter();
        let events = std::mem::take(&mut *self.0.lock().unwrap());
        Value::Array(
            events
                .into_iter()
                .map(|event| match event {
                    Event::Text(text) => Value::from(text),
                    Event::Json(value) => value,
                    Event::Line => {
                        let line = lines.next().unwrap();
                        let mut out =
                            vec![Value::from(line.level.name()), Value::String(line.message)];
                        out.extend(line.meta.map(Value::Object));
                        Value::Array(out)
                    }
                })
                .collect(),
        )
    }
}

fn object<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    let mut out = Object::new();
    for (key, value) in pairs {
        if value != Value::Undefined {
            out.insert(key, value);
        }
    }
    Value::Object(out)
}

fn cases(op: &str) -> Vec<Case> {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/W10-BOOT1/boot.json");
    let found: Vec<Case> = sb_replay::load(&path)
        .unwrap()
        .into_iter()
        .filter(|case| case.op == op)
        .collect();
    assert!(!found.is_empty());
    found
}

fn expect(case: &Case, got: Value) {
    let Outcome::Ok(expected) = &case.expect else {
        panic!("{}: recorded a throw", case.name);
    };
    assert_eq!(
        stringify(&got).unwrap(),
        stringify(expected).unwrap(),
        "{}",
        case.name
    );
}

fn config(env: &[(&str, &str)]) -> Config {
    let temp = std::env::temp_dir().to_string_lossy().into_owned();
    let key = "invented".to_owned() + "-anthropic";
    let mut map = sb_log::runtime_paths::Env::new();
    for (name, value) in [
        ("ANTHROPIC_API_KEY", key.as_str()),
        ("UNITY_PROJECT_PATH", temp.as_str()),
    ]
    .into_iter()
    .chain(env.iter().copied())
    {
        map.insert(name.into(), value.into());
    }
    (*load_config(Some(&map)).unwrap()).clone()
}

fn flag(input: &Value, key: &str) -> Option<String> {
    input
        .get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
}

// ---- the provider runtime stage -------------------------------------------------------------

#[derive(Clone)]
struct Fake {
    events: Events,
    name: &'static str,
    throws: bool,
}

impl Fake {
    fn dispose(&self) -> Result<(), AppError> {
        self.events.add(format!("dispose {}", self.name));
        if self.throws {
            return Err(AppError::new(format!("{} would not close", self.name)));
        }
        Ok(())
    }
}

impl StageProviders for Fake {
    fn shutdown_providers(&self) -> Result<(), AppError> {
        self.dispose()
    }
}
impl StageMemory for Fake {
    async fn shutdown_memory(self: Rc<Self>) -> Result<(), AppError> {
        self.dispose()
    }
}
impl StageChannel for Fake {
    async fn disconnect_channel(self: Rc<Self>) -> Result<(), AppError> {
        self.dispose()
    }
}

struct Embedder {
    events: Events,
    mode: String,
}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Embedder {
    fn name(&self) -> String {
        "Invented".into()
    }
    fn dimensions(&self) -> f64 {
        8.0
    }
    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        let texts = texts.into_iter().map(Value::String).collect();
        self.events
            .json(Value::Array(vec!["embed".into(), Value::Array(texts)]));
        let embeddings = match self.mode.as_str() {
            "transient" => return Err(AppError::new("API error 503: try later")),
            "permanent" => return Err(AppError::new("API error 401: no")),
            "empty" => Vec::new(),
            "adopt" => vec![vec![0.0; 12]],
            _ => vec![vec![0.0; 8]],
        };
        Ok(EmbeddingBatch {
            embeddings,
            usage: sb_contracts::rag::types::EmbeddingUsage {
                total_tokens: 0.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

impl VerifiedEmbedder for Embedder {
    fn adopt_measured_dimensions(&self, dimensions: f64) {
        self.events.add(format!("adopt {dimensions}"));
    }
}

fn provider_stage(case: &Case) -> Value {
    let input = &case.input;
    let events = Events::default();
    let temp = TempDir::new().unwrap();
    let logger = events.logger(&temp);
    let embedding = flag(input, "embedding").unwrap_or_else(|| "ok".into());
    let resolution_notice = flag(input, "resolutionNotice");
    let order: Vec<String> = match input.get("order").and_then(Value::as_array) {
        Some(order) => order
            .iter()
            .map(|v| v.as_str().unwrap().to_string_lossy())
            .collect(),
        None => ["provider", "memory", "channel"].map(String::from).to_vec(),
    };
    let delay =
        move |name: &str| 10.0 * (order.iter().position(|n| n == name).unwrap() as f64 + 1.0);
    let throwing: Vec<String> = input
        .get("throwing")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|v| v.as_str().unwrap().to_string_lossy())
                .collect()
        })
        .unwrap_or_default();
    let fake = {
        let events = events.clone();
        move |name: &'static str| {
            Rc::new(Fake {
                events: events.clone(),
                name,
                throws: throwing.iter().any(|n| n == name),
            })
        }
    };
    let (provider, memory, channel) = (
        flag(input, "provider"),
        flag(input, "memory"),
        flag(input, "channel"),
    );
    let auth_throws = input.get("authThrows").is_some();

    let deps = ProviderRuntimeStageDeps::<Fake, Fake, Fake, Embedder> {
        initialize_auth: Box::new({
            let events = events.clone();
            move |_, _| {
                events.add("auth");
                if auth_throws {
                    return Err(AppError::new("no auth"));
                }
                Ok(Rc::new(sb_security::security::auth::AuthManager::new(
                    &[],
                    Default::default(),
                )))
            }
        }),
        resolve_and_cache_embeddings: Box::new({
            let events = events.clone();
            move |_| {
                let events = events.clone();
                let notice = resolution_notice.clone();
                let embedding = embedding.clone();
                Box::pin(async move {
                    events.add("embeddings");
                    Ok(EmbeddingResolutionResult {
                        cached_provider: (embedding != "none").then(|| {
                            Rc::new(Embedder {
                                events: events.clone(),
                                mode: embedding.clone(),
                            })
                        }),
                        status: BootstrapEmbeddingStatus {
                            state: EmbeddingState::Active,
                            rag_enabled: true,
                            configured_provider: "auto".into(),
                            configured_model: None,
                            configured_dimensions: None,
                            resolved_provider_name: None,
                            resolution_source: None,
                            active_dimensions: None,
                            verified: false,
                            using_hash_fallback: false,
                            notice: notice.clone(),
                        },
                        notice,
                    })
                })
            }
        }),
        initialize_ai_provider: Box::new({
            let (events, fake, delay) = (events.clone(), fake.clone(), delay.clone());
            move |_| {
                let (events, fake) = (events.clone(), fake.clone());
                let (wait, fails) = (delay("provider"), provider.is_some());
                Box::pin(async move {
                    events.add("start provider");
                    sleep(wait).await;
                    events.add("end provider");
                    if fails {
                        return Err(AppError::new("provider broke"));
                    }
                    Ok(ProviderInitResult {
                        manager: fake("provider"),
                        notices: vec!["provider notice".into()],
                        health_check_passed: None,
                        served: None,
                        chain_readiness: None,
                    })
                })
            }
        }),
        initialize_memory: Box::new({
            let (events, fake, delay) = (events.clone(), fake.clone(), delay.clone());
            move |_, _| {
                let (events, fake) = (events.clone(), fake.clone());
                let (wait, mode) = (delay("memory"), memory.clone());
                Box::pin(async move {
                    events.add("start memory");
                    sleep(wait).await;
                    events.add("end memory");
                    match mode.as_deref() {
                        Some("reject") => Err(AppError::new("memory broke")),
                        Some(_) => Ok(None),
                        None => Ok(Some(fake("memory"))),
                    }
                })
            }
        }),
        initialize_channel: Box::new({
            let (events, fake, delay) = (events.clone(), fake.clone(), delay.clone());
            move |_, _, _| {
                let (events, fake) = (events.clone(), fake.clone());
                let (wait, fails) = (delay("channel"), channel.is_some());
                Box::pin(async move {
                    events.add("start channel");
                    sleep(wait).await;
                    events.add("end channel");
                    if fails {
                        return Err(AppError::new("channel broke"));
                    }
                    Ok(fake("channel"))
                })
            }
        }),
        is_transient_embedding_verification_error: Box::new(|message| {
            is_transient_embedding_verification_error(message)
        }),
    };
    let config = Rc::new(config(&[]));
    let out = sb_rt::run(async move {
        initialize_provider_runtime_stage("web".into(), config, logger, Rc::new(deps))
            .await
            .map(|out| {
                let status = out.embedding_status;
                let text = |v: Option<String>| v.map_or(Value::Undefined, Value::from);
                object([
                    (
                        "notices",
                        Value::Array(out.startup_notices.into_iter().map(Value::from).collect()),
                    ),
                    ("memory", out.memory_manager.is_some().into()),
                    ("embedder", out.cached_embedding_provider.is_some().into()),
                    (
                        "status",
                        object([
                            ("state", status.state.as_str().into()),
                            ("ragEnabled", status.rag_enabled.into()),
                            ("configuredProvider", status.configured_provider.into()),
                            ("verified", status.verified.into()),
                            ("usingHashFallback", status.using_hash_fallback.into()),
                            ("notice", text(status.notice)),
                            (
                                "activeDimensions",
                                status
                                    .active_dimensions
                                    .map_or(Value::Undefined, Value::from),
                            ),
                        ]),
                    ),
                ])
            })
    })
    .unwrap();
    let result = out.unwrap_or_else(|error| object([("threw", error.message.into())]));
    object([("events", events.take(logger)), ("result", result)])
}

/// Both sides as sorted objects: the key order of the returned status is not behaviour.
fn sorted(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
        Value::Object(object) => {
            let mut entries: Vec<_> = object.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            let mut out = Object::new();
            for (key, value) in entries {
                out.insert(key.clone(), sorted(value));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

#[test]
fn the_provider_runtime_stage_starts_and_disposes_in_the_original_order() {
    for mut case in cases("provider-stage") {
        let got = sorted(&provider_stage(&case));
        let Outcome::Ok(expected) = &case.expect else {
            panic!()
        };
        case.expect = Outcome::Ok(sorted(expected));
        expect(&case, got);
    }
}

// ---- knowledge stage ------------------------------------------------------------------------

#[test]
fn the_knowledge_stage_builds_retrieval_before_learning() {
    for case in cases("knowledge-stage") {
        let events = Events::default();
        let temp = TempDir::new().unwrap();
        let logger = events.logger(&temp);
        let rag_throws = case.input.get("rag").is_some();
        let learning_throws = case.input.get("learning").is_some();
        let notice = flag(&case.input, "notice");
        let deps = KnowledgeStageDeps::<Embedder> {
            initialize_rag: Box::new({
                let events = events.clone();
                move |_, _| {
                    let (events, notice) = (events.clone(), notice.clone());
                    Box::pin(async move {
                        events.add("rag");
                        if rag_throws {
                            return Err(AppError::new("rag broke"));
                        }
                        Ok(RagResult {
                            pipeline: None,
                            cached_provider: None,
                            notice,
                        })
                    })
                }
            }),
            initialize_learning: Box::new({
                let events = events.clone();
                move |_, _, _| {
                    let events = events.clone();
                    Box::pin(async move {
                        events.add("learning");
                        if learning_throws {
                            return Err(AppError::new("learning broke"));
                        }
                        Ok(LearningResult {
                            notices: vec!["learning notice".into()],
                            ..LearningResult::default()
                        })
                    })
                }
            }),
        };
        let config = Rc::new(config(&[]));
        let out = sb_rt::run(async move {
            initialize_knowledge_stage(config, None, vec!["earlier".into()], None, Rc::new(deps))
                .await
                .map(|out| {
                    let notices = out.startup_notices.into_iter().map(Value::from).collect();
                    object([("notices", Value::Array(notices))])
                })
        })
        .unwrap();
        let result = out.unwrap_or_else(|error| object([("threw", error.message.into())]));
        expect(
            &case,
            object([("events", events.take(logger)), ("result", result)]),
        );
    }
}

// ---- embedding provider identity ------------------------------------------------------------

struct NoNetwork;

impl Fetch for NoNetwork {
    fn fetch(&self, url: &str, _init: RequestInit) -> sb_rt::Task<Result<Response, Thrown>> {
        panic!("no request is expected: {url}")
    }
}

#[test]
fn an_embedding_provider_keeps_the_identity_the_original_persists() {
    for case in cases("identity") {
        let provider = flag(&case.input, "provider").unwrap();
        let model = flag(&case.input, "model");
        let key = "invented".to_owned() + "-value";
        let key_name = format!("{}_API_KEY", provider.to_ascii_uppercase());
        let mut env = vec![("EMBEDDING_PROVIDER", provider.as_str())];
        if provider != "ollama" {
            env.push((key_name.as_str(), key.as_str()));
        }
        if let Some(model) = &model {
            env.push(("EMBEDDING_MODEL", model));
        }
        let config = config(&env);
        let events = Events::default();
        let temp = TempDir::new().unwrap();
        let logger = events.logger(&temp);
        let cache = temp.join("cache");
        let got = sb_rt::run(async move {
            use sb_retrieval::rag::embeddings::embedding_cache::{
                CachedEmbeddingProvider, CachedEmbeddingProviderOptions,
            };
            use sb_retrieval::rag::embeddings::embedding_resolver::resolve_embedding_provider;
            let Some(resolved) = resolve_embedding_provider(&config, Rc::new(NoNetwork)) else {
                return object([("resolved", false.into())]);
            };
            let cached = CachedEmbeddingProvider::new(
                resolved.provider.into_provider(),
                CachedEmbeddingProviderOptions {
                    persist_path: Some(cache),
                    ..Default::default()
                },
            );
            let source: &dyn EmbeddingIdentitySource = &cached;
            let id = embedding_provider_identity(source, Some(logger));
            object([
                ("resolved", true.into()),
                ("name", IEmbeddingProvider::name(&cached).into()),
                ("id", id.into()),
                ("events", events.take(logger)),
            ])
        })
        .unwrap();
        expect(&case, got);
    }
}

// ---- model selection ------------------------------------------------------------------------

struct NothingServed;

impl sb_providers::agents::providers::selection::probe_scheduler::ServedCatalog for NothingServed {
    fn get_provider_models(
        &self,
        _provider: &str,
    ) -> Vec<sb_contracts::agents::providers::provider_core_interface::ServedModel> {
        Vec::new()
    }
    fn on_refresh(&self, _listener: Rc<dyn Fn()>) -> Box<dyn Fn()> {
        Box::new(|| {})
    }
}

impl SelectionCatalog for NothingServed {
    fn refresh_seat(self: Rc<Self>, _seat: String) {}
}

impl sb_providers::agents::providers::selection::probe_seats::ProbeSeats for NothingServed {
    fn list(&self) -> Vec<sb_providers::agents::providers::selection::probe_seats::ConfiguredSeat> {
        Vec::new()
    }
    fn sends_schema(&self, _seat: &str) -> bool {
        false
    }
    fn create(
        &self,
        _seat: &str,
        _model: &str,
    ) -> Option<sb_providers::agents::providers::provider_registry::ProbeProvider> {
        None
    }
}

#[test]
fn model_selection_boot_logs_what_the_original_logs() {
    for case in cases("selection") {
        let temp = TempDir::new().unwrap();
        let events = Events::default();
        let logger = events.logger(&temp);
        let env: Vec<(String, String)> = case
            .input
            .get("env")
            .and_then(Value::as_object)
            .unwrap()
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), v.as_str().unwrap().to_string_lossy()))
            .collect();
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (&**k, &**v)).collect();
        let mut config = config(&env);
        let mut dir = temp.join("selection");
        if case.input.get("unopenable") == Some(&Value::Bool(true)) {
            std::fs::write(temp.join("a-file"), "").unwrap();
            dir = temp.join("a-file");
        }
        config.model_intelligence.db_path = format!("{dir}/intelligence.db");
        let served =
            (case.input.get("served") == Some(&Value::Bool(true))).then(|| SelectionServed {
                catalog: Rc::new(NothingServed),
                seats: Rc::new(NothingServed),
            });
        let got = sb_rt::run({
            let events = events.clone();
            async move {
                let handle = start_model_selection(ModelSelectionParams {
                    config: Rc::new(config),
                    served,
                    budget: None,
                    price: None,
                    logger,
                    router: None,
                    db: sb_sqlite::Db::spawn().unwrap(),
                    health: sb_providers::agents::providers::provider_health::ProviderHealthRegistry::new(
                        Default::default(),
                        Default::default(),
                    ),
                });
                events.add(if handle.is_some() { "started" } else { "nothing" });
                if let Some(handle) = &handle {
                    handle.stop();
                    handle.stop();
                }
                let mut lines = events.take(logger).as_array().unwrap().to_vec();
                // The reason the roster gives is the system's.
                for line in &mut lines {
                    if let Value::Array(parts) = line
                        && parts.first() == Some(&Value::from("warn"))
                    {
                        parts.truncate(2);
                    }
                }
                object([("events", Value::Array(lines))])
            }
        })
        .unwrap();
        expect(&case, got);
    }
}

// ---- ops monitoring stage -------------------------------------------------------------------

struct Listener {
    events: Events,
    name: &'static str,
    port: f64,
}

impl StoppableServer for Listener {
    fn stop(self: Rc<Self>) -> sb_rt::Task<Result<(), String>> {
        self.events.add(format!("stop {}", self.name));
        sb_rt::start(std::future::ready(Ok(())))
    }
}

impl OpsServer for Listener {
    fn start(self: Rc<Self>) -> sb_rt::Task<Result<(), AppError>> {
        self.events.add(format!("start {}", self.name));
        sb_rt::start(std::future::ready(if self.port == 1.0 {
            Err(AppError::new(format!("listen EADDRINUSE: {}", self.name)))
        } else {
            Ok(())
        }))
    }
}

struct NoMemory;

impl StatsMemory for NoMemory {
    fn memory_manager(&self) -> Rc<dyn sb_contracts::memory::memory_interface::IMemoryManager> {
        Rc::new(sb_memory::memory::file_memory_manager::FileMemoryManager::new("unused", None))
    }
}

#[test]
fn the_ops_stage_starts_and_stops_its_listeners_in_the_original_order() {
    for mut case in cases("ops-stage") {
        let temp = TempDir::new().unwrap();
        let events = Events::default();
        let logger = events.logger(&temp);
        let db_path = sb_js::path::join(&[&temp.join(""), "memory"]);
        let mut config = config(&[]);
        config.bind_host = "127.0.0.1".into();
        config.memory.db_path = db_path.clone();
        let web = flag(&case.input, "web");
        let prometheus = flag(&case.input, "prometheus");
        let port = |kind: &Option<String>| {
            if kind.as_deref() == Some("busy") {
                1.0
            } else {
                9100.0
            }
        };
        config.websocket_dashboard.enabled = web.is_some();
        config.websocket_dashboard.port = port(&web);
        config.websocket_dashboard.auth_token =
            case.input.get("token").map(|_| "invented-token".to_owned());
        config.prometheus.enabled = prometheus.is_some();
        config.prometheus.port = port(&prometheus);
        let listener = |events: Events, name: &'static str, port: f64| {
            Rc::new(Listener { events, name, port }) as Rc<dyn OpsServer>
        };
        let servers = OpsServers {
            web_socket: Box::new({
                let events = events.clone();
                move |options| Ok(listener(events.clone(), "web socket", options.port))
            }),
            prometheus: Box::new({
                let events = events.clone();
                move |options| Ok(listener(events.clone(), "prometheus", options.port))
            }),
        };
        // The recording's dashboard is a stand-in; the port's type is the real server, so its
        // two events are taken out of what is expected.
        let deps = OpsMonitoringStageDeps::<NoMemory> {
            initialize_dashboard: Box::new(|_, _| Box::pin(async { Ok(None) })),
            initialize_rate_limiter: Box::new({
                let events = events.clone();
                move |_| {
                    events.add("rate limiter");
                    Ok(None)
                }
            }),
        };
        let out = sb_rt::run({
            let config = Rc::new(config);
            async move {
                let out = initialize_ops_monitoring_stage(
                    OpsMonitoringParams {
                        config: config.clone(),
                        logger,
                        metrics: Rc::new(Default::default()),
                        memory_manager: None,
                        db: sb_sqlite::Db::spawn().unwrap(),
                    },
                    Rc::new(deps),
                    Rc::new(servers),
                )
                .await;
                match out {
                    Ok(out) => {
                        let result = object([
                            ("servers", (out.stoppable_servers.len() as f64).into()),
                            ("storage", out.metrics_storage.is_some().into()),
                            ("recorder", out.metrics_recorder.is_some().into()),
                        ]);
                        for server in out.stoppable_servers {
                            server.stop().await.unwrap();
                        }
                        result
                    }
                    Err(error) => object([("threw", error.message.into())]),
                }
            }
        })
        .unwrap();
        let seen = stringify(&events.take(logger))
            .unwrap()
            .replace(&db_path.replace('\\', r"\\"), "<db>");
        // `path.join` below the masked folder, written with the recording's separator.
        let seen = match cfg!(windows) {
            true => seen.replace(r"<db>\\", "<db>/"),
            false => seen,
        };
        let got = object([
            ("events", sb_js::json::parse(&seen).unwrap()),
            ("result", out),
        ]);
        let Outcome::Ok(expected) = &case.expect else {
            panic!()
        };
        let recorded = expected.get("events").and_then(Value::as_array).unwrap();
        let without_dashboard = recorded
            .iter()
            .filter(|e| {
                !matches!(
                    e.as_str().map(|s| s.to_string_lossy()).as_deref(),
                    Some("dashboard" | "stop dashboard")
                )
            })
            .cloned()
            .collect();
        case.expect = Outcome::Ok(object([
            ("events", Value::Array(without_dashboard)),
            ("result", expected.get("result").unwrap().clone()),
        ]));
        expect(&case, got);
    }
}
