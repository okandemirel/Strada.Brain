//! How many turns the stages take to give things back, which projects a process table names, the
//! memory statistics the dashboards show and a roster that cannot learn of a refusal, against the
//! original's (`fixtures/sb-app/W10-BOOT1/record-check.ts`).

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod w10_boot1b_support;

use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use sb_app::core::bootstrap_channels::{
    ChannelHost, DashboardHost, initialize_channel, initialize_dashboard,
};
use sb_app::core::bootstrap_memory::*;
use sb_app::core::bootstrap_stages::bootstrap_stages_types::*;
use sb_app::core::bootstrap_stages::stage_knowledge::*;
use sb_app::core::bootstrap_stages::stage_providers::*;
use sb_app::core::model_selection_boot::*;
use sb_app::core::runtime_unity_project::{
    RuntimeUnityProjectDeps, detect_active_unity_project_paths,
};
use sb_channels::channels::discord::bot::DiscordDeps;
use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{ProviderCapabilities, ServedModel};
use sb_contracts::memory::memory_interface::*;
use sb_contracts::memory::unified::unified_memory_interface::*;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::EmbeddingBatch;
use sb_extensions::env::{EnvHost, ProcessEnv};
use sb_extensions::skills::World;
use sb_extensions::skills::skill_registry_client::{FetchResponse, RegistryFetch};
use sb_js::JsString;
use sb_js::json::{Value, parse, stringify};
use sb_log::logger::{Logger, LoggerConfig};
use sb_log::runtime_paths::{Env, RuntimePaths};
use sb_memory::memory::file_memory_manager::FileMemoryManager;
use sb_memory::memory::unified::agentdb_adapter::AgentDbAdapter;
use sb_memory::memory::unified::agentdb_memory::AgentDbMemory;
use sb_memory::memory::unified::agentdb_vector::ReEmbedResult;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::provider_registry::ProbeProvider;
use sb_providers::agents::providers::selection::model_roster::{ModelRosterStore, ProbeVerdict};
use sb_providers::agents::providers::selection::model_shape::{
    CapabilityCell, note_response_format_refused, overlay_model_shape, was_response_format_refused,
};
use sb_providers::agents::providers::selection::probe_scheduler::ServedCatalog;
use sb_providers::agents::providers::selection::probe_seats::{ConfiguredSeat, ProbeSeats};
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncResult};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_replay::{Case, Outcome};
use sb_retrieval::rag::hnsw::hnsw_vector_store::create_hnsw_vector_store;
use sb_rt::{Task, start, yield_now};
use sb_security::security::auth::{AuthManager, AuthOptions};
use sb_sqlite::Db;
use sb_web::channels::web::channel::WebChannelDeps;
use sb_web::dashboard::server_types::Machine;
use w10_boot1b_support::{TempDir, config, logger, run};

fn cases(op: &str) -> Vec<Case> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-app/W10-BOOT1/check.json"
    );
    let mut found = sb_replay::load(Path::new(path)).unwrap();
    found.retain(|case| case.op == op);
    assert!(!found.is_empty());
    found
}

fn expect(case: &Case, got: &Value) {
    let Outcome::Ok(expected) = &case.expect else {
        panic!("{}: recorded a throw", case.name);
    };
    let (got, expected) = (stringify(got).unwrap(), stringify(expected).unwrap());
    assert_eq!(got, expected, "{}", case.name);
}

/// The recorder's `turns`: how many turns until `work` settles, and at which each event came.
struct Turns {
    now: Cell<f64>,
    events: RefCell<Vec<(&'static str, f64)>>,
}

impl Turns {
    fn new() -> Rc<Self> {
        Rc::new(Turns {
            now: Cell::new(0.0),
            events: RefCell::default(),
        })
    }

    fn mark(&self, event: &'static str) {
        self.events.borrow_mut().push((event, self.now.get()));
    }

    async fn count(self: &Rc<Self>, work: impl Future<Output = ()> + 'static) {
        let settled = Rc::new(Cell::new(false));
        let (work, done) = (start(work), settled.clone());
        drop(start(async move {
            work.await;
            done.set(true);
        }));
        while !settled.get() {
            yield_now().await;
            self.now.set(self.now.get() + 1.0);
        }
    }
}

// ---- turns ----------------------------------------------------------------------------------

struct Part(Rc<Turns>);

impl StageProviders for Part {
    fn shutdown_providers(&self) -> Result<(), AppError> {
        self.0.mark("close provider");
        Ok(())
    }
}
impl StageMemory for Part {
    async fn shutdown_memory(self: Rc<Self>) -> Result<(), AppError> {
        self.0.mark("close memory");
        Ok(())
    }
}
impl StageChannel for Part {
    async fn disconnect_channel(self: Rc<Self>) -> Result<(), AppError> {
        self.0.mark("close channel");
        Ok(())
    }
}

struct NoEmbedder;

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for NoEmbedder {
    fn name(&self) -> String {
        unreachable!()
    }
    fn dimensions(&self) -> f64 {
        unreachable!()
    }
    async fn embed(&self, _: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        unreachable!()
    }
}

impl VerifiedEmbedder for NoEmbedder {
    fn adopt_measured_dimensions(&self, _: f64) {}
}

fn stage_deps(
    turns: &Rc<Turns>,
    breaks: &[String],
) -> ProviderRuntimeStageDeps<Part, Part, Part, NoEmbedder> {
    let make = |what: &'static str, event: &'static str| {
        let (turns, breaks) = (turns.clone(), breaks.iter().any(|b| b == what));
        move || {
            turns.mark(event);
            if breaks {
                return Err(AppError::new(format!("{what} broke")));
            }
            Ok(Rc::new(Part(turns.clone())))
        }
    };
    let provider = make("provider", "make provider");
    let memory = make("memory", "make memory");
    let channel = make("channel", "make channel");
    ProviderRuntimeStageDeps {
        initialize_auth: Box::new(|_, _| Ok(Rc::new(AuthManager::new(&[], Default::default())))),
        resolve_and_cache_embeddings: Box::new(|_| {
            Box::pin(async {
                Ok(EmbeddingResolutionResult {
                    cached_provider: None,
                    notice: None,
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
                        notice: None,
                    },
                })
            })
        }),
        initialize_ai_provider: Box::new(move |_| {
            let provider = provider.clone();
            Box::pin(async move {
                Ok(ProviderInitResult {
                    manager: provider()?,
                    notices: Vec::new(),
                    health_check_passed: None,
                    served: None,
                    chain_readiness: None,
                })
            })
        }),
        initialize_memory: Box::new(move |_, _| {
            let memory = memory.clone();
            Box::pin(async move { memory().map(Some) })
        }),
        initialize_channel: Box::new(move |_, _, _| {
            let channel = channel.clone();
            Box::pin(async move { channel() })
        }),
        is_transient_embedding_verification_error: Box::new(|_| false),
    }
}

#[test]
fn the_provider_stage_settles_and_disposes_in_the_original_s_turns() {
    for case in cases("provider-turns") {
        let breaks: Vec<String> = case.input.get("breaks").unwrap().as_array().unwrap()[..]
            .iter()
            .map(|b| b.as_str().unwrap().to_string_lossy())
            .collect();
        let got = run(async move {
            let turns = Turns::new();
            let deps = Rc::new(stage_deps(&turns, &breaks));
            let config = Rc::new(config(&[]));
            let log = logger();
            turns
                .count(async move {
                    let stage = initialize_provider_runtime_stage("web".into(), config, log, deps);
                    drop(stage.await);
                })
                .await;
            let events = turns.events.borrow();
            let events = events
                .iter()
                .map(|(event, at)| Value::Array(vec![(*event).into(), (*at).into()]))
                .collect();
            let mut out = sb_js::json::Object::new();
            out.insert("events", Value::Array(events));
            out.insert("turns", turns.now.get());
            Value::Object(out)
        });
        expect(&case, &got);
    }
}

struct Listener {
    turns: Rc<Turns>,
    fails: bool,
    stopping: Task<()>,
}

impl StoppableServer for Listener {
    fn stop(self: Rc<Self>) -> Task<Result<(), String>> {
        self.stopping.settle(());
        self.turns.mark("stop");
        start(async { Ok(()) })
    }
}

impl OpsServer for Listener {
    fn start(self: Rc<Self>) -> Task<Result<(), AppError>> {
        let fails = self.fails;
        start(async move {
            if fails {
                return Err(AppError::new("listen EADDRINUSE"));
            }
            Ok(())
        })
    }
}

struct Stats(Rc<dyn IMemoryManager>);

impl StatsMemory for Stats {
    fn memory_manager(&self) -> Rc<dyn IMemoryManager> {
        self.0.clone()
    }
}

fn listeners_config(home: &TempDir) -> Config {
    let mut c = config(&[]);
    c.bind_host = "127.0.0.1".to_owned();
    c.websocket_dashboard.enabled = true;
    c.prometheus.enabled = true;
    c.memory.db_path = home.join("ops");
    c
}

fn no_dashboard() -> Rc<OpsMonitoringStageDeps<Stats>> {
    Rc::new(OpsMonitoringStageDeps {
        initialize_dashboard: Box::new(|_, _| Box::pin(async { Ok(None) })),
        initialize_rate_limiter: Box::new(|_| Ok(None)),
    })
}

#[test]
fn a_boot_that_fails_waits_for_the_listeners_stop_as_long_as_the_original() {
    let case = cases("stop-turns").remove(0);
    let got = run(async {
        let home = TempDir::new().unwrap();
        let turns = Turns::new();
        let stopping: Task<()> = Task::pending();
        let make = |fails| {
            Rc::new(Listener {
                turns: turns.clone(),
                fails,
                stopping: stopping.clone(),
            })
        };
        let (web, prometheus) = (make(false), make(true));
        let servers = OpsServers {
            web_socket: Box::new(move |_| Ok(web.clone() as Rc<dyn OpsServer>)),
            prometheus: Box::new(move |_| Ok(prometheus.clone() as Rc<dyn OpsServer>)),
        };
        let params = OpsMonitoringParams {
            config: Rc::new(listeners_config(&home)),
            logger: logger(),
            metrics: Rc::new(MetricsCollector::new()),
            memory_manager: None,
            db: Db::spawn().unwrap(),
        };
        let failing: Task<bool> = start(async move {
            let stage = initialize_ops_monitoring_stage(params, no_dashboard(), Rc::new(servers));
            stage.await.is_err()
        });
        turns
            .count(async move {
                stopping.await;
                assert!(failing.await);
            })
            .await;
        let from = turns.events.borrow()[0].1;
        Value::from(turns.now.get() - from)
    });
    expect(&case, &got);
}

/// Notes the turn at which the fallback is announced.
#[derive(Clone, Default)]
struct Announced {
    now: Arc<AtomicU64>,
    at: Arc<AtomicU64>,
}

impl Write for Announced {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if String::from_utf8_lossy(bytes).contains("AgentDB initialization failed") {
            self.at
                .store(self.now.load(Ordering::SeqCst), Ordering::SeqCst);
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Abandoned {
    now: Arc<AtomicU64>,
    from: Rc<Cell<u64>>,
}

impl BootAgentDb for Abandoned {
    fn initialize(&self) -> Task<Result<(), AppError>> {
        start(async { Err(AppError::new("corrupt")) })
    }
    fn shutdown(&self) -> Task<Result<(), AppError>> {
        self.from.set(self.now.load(Ordering::SeqCst));
        start(async { Ok(()) })
    }
    fn start_auto_tiering(&self, _: f64, _: f64, _: f64) -> Result<(), AppError> {
        unreachable!()
    }
    fn set_decay_config(&self, _: MemoryDecayConfig) {}
    fn start_decay(&self, _: f64) {}
    fn re_embed_hash_entries(&self) -> Option<Task<Result<ReEmbedResult, AppError>>> {
        None
    }
    fn run_migration(&self, _: String) -> Task<Result<Option<MigrationStatus>, AppError>> {
        unreachable!()
    }
    fn boot_memory(&self) -> BootMemory {
        unreachable!()
    }
}

#[test]
fn an_abandoned_memory_is_shut_down_in_the_original_s_turns() {
    let case = cases("shutdown-turns").remove(0);
    let got = run(async {
        let home = TempDir::new().unwrap();
        let announced = Announced::default();
        let mut log = LoggerConfig::new("debug", home.join("log").into());
        log.console = Box::new(announced.clone());
        let log: &'static Logger = Box::leak(Box::new(Logger::new(log).unwrap()));
        let from = Rc::new(Cell::new(0));
        let (now, kept) = (announced.now.clone(), from.clone());
        let file = home.join("file");
        let deps = MemoryBootDeps {
            create_agentdb: Box::new(move |_| {
                Rc::new(Abandoned {
                    now: now.clone(),
                    from: kept.clone(),
                }) as Rc<dyn BootAgentDb>
            }),
            open_file_memory: Box::new(move |_| {
                let memory: Rc<dyn IMemoryManager> = Rc::new(FileMemoryManager::new(&file, None));
                start(async move { Ok(memory) })
            }),
            hnsw_available: Box::new(|| true),
        };
        let mut c = config(&[]);
        c.memory.enabled = true;
        c.memory.db_path = home.join("memory");
        c.memory.backend = sb_config::config::config_types::types::memory::MemoryBackend::Agentdb;
        let done = Rc::new(Cell::new(false));
        let settled = done.clone();
        drop(start(async move {
            assert!(
                initialize_memory(Rc::new(c), log, None, Rc::new(deps))
                    .await
                    .is_some()
            );
            settled.set(true);
        }));
        while !done.get() {
            yield_now().await;
            announced.now.fetch_add(1, Ordering::SeqCst);
        }
        Value::from((announced.at.load(Ordering::SeqCst) - from.get()) as f64)
    });
    expect(&case, &got);
}

// ---- the process table ----------------------------------------------------------------------

struct Table(String);

impl SpawnSync for Table {
    fn spawn_sync(&self, _: &str, _: &[&str], _: SyncOptions) -> Result<SyncResult, AppError> {
        Ok(SyncResult {
            status: Some(0),
            stdout: Some(self.0.clone()),
            error: None,
        })
    }
}

#[test]
fn a_process_table_s_last_line_keeps_a_carriage_return_no_line_feed_follows() {
    for case in cases("projects") {
        let found = detect_active_unity_project_paths(&RuntimeUnityProjectDeps {
            spawn_sync: Rc::new(Table(case.input.as_str().unwrap().to_string_lossy())),
            platform: Some("darwin".to_owned()),
            exists_sync: Some(Rc::new(|_| true)),
            is_directory: Some(Rc::new(|_| true)),
        });
        let found = found.into_iter().map(Value::from).collect();
        expect(&case, &Value::Array(found));
    }
}

// ---- memory statistics ----------------------------------------------------------------------

struct NoRegistry;

impl RegistryFetch for NoRegistry {
    fn fetch(&self, url: &str, _: f64) -> Task<Result<FetchResponse, String>> {
        let message = format!("a test fetched {url}");
        start(async move { Err(message) })
    }
}

fn dashboard_host(root: &str) -> DashboardHost {
    let env = Env::from([("HOME".to_owned(), root.to_owned())]);
    let process = ProcessEnv::from_entries(env.clone().into_iter().collect());
    DashboardHost {
        runtime_paths: RuntimePaths {
            install_root: format!("{root}/install"),
            config_root: root.to_owned(),
            source_checkout: false,
        },
        env: Rc::new(env),
        machine: Rc::new(move || Machine {
            world: World {
                host: EnvHost::system(process.clone()),
                env: process.clone(),
                db: Db::spawn().unwrap(),
            },
            registry_fetch: Rc::new(NoRegistry),
        }),
    }
}

async fn get(port: u16, path: &str) -> Value {
    let request =
        format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    let (said, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        said.send(reply).unwrap();
    });
    let reply = loop {
        if let Ok(reply) = heard.try_recv() {
            break reply;
        }
        sb_rt::sleep(10.0).await;
    };
    // The body may come in chunks, each with its length on a line of its own.
    let from = reply.find('{').unwrap_or_else(|| panic!("{reply}"));
    let to = reply.rfind('}').unwrap();
    parse(reply.get(from..=to).unwrap()).unwrap()
}

#[test]
fn both_dashboards_show_every_member_of_the_memory_s_statistics() {
    for case in cases("stats") {
        let kind = case.input.as_str().unwrap().to_string_lossy();
        run(async move {
            let home = TempDir::new().unwrap();
            let memory: Rc<dyn IMemoryManager> = if kind == "agentdb" {
                let mut settings = default_memory_config();
                settings.db_path = home.join("stats");
                settings.dimensions = 12.0;
                let memory = AgentDbMemory::new(settings, Db::spawn().unwrap());
                Rc::new(AgentDbAdapter::new(memory))
            } else {
                Rc::new(FileMemoryManager::new(&home.join("file-stats"), None))
            };

            let shown: Rc<RefCell<Option<Value>>> = Rc::default();
            let kept = shown.clone();
            let turns = Turns::new();
            let quiet = Rc::new(Listener {
                turns,
                fails: false,
                stopping: Task::pending(),
            });
            let other = quiet.clone();
            let servers = OpsServers {
                web_socket: Box::new(move |options| {
                    *kept.borrow_mut() = (options.get_memory_stats)().unwrap();
                    Ok(quiet.clone() as Rc<dyn OpsServer>)
                }),
                prometheus: Box::new(move |_| Ok(other.clone() as Rc<dyn OpsServer>)),
            };
            let params = OpsMonitoringParams {
                config: Rc::new(listeners_config(&home)),
                logger: logger(),
                metrics: Rc::new(MetricsCollector::new()),
                memory_manager: Some(Rc::new(Stats(memory.clone()))),
                db: Db::spawn().unwrap(),
            };
            let stage = initialize_ops_monitoring_stage(params, no_dashboard(), Rc::new(servers));
            assert!(stage.await.is_ok());
            expect(&case, &shown.take().unwrap());

            let mut c = config(&[]);
            c.bind_host = "127.0.0.1".to_owned();
            c.dashboard.enabled = true;
            c.dashboard.port = 0.0;
            let metrics = Rc::new(MetricsCollector::new());
            let host = dashboard_host(&home.path());
            let dashboard = initialize_dashboard(&c, metrics, Some(memory), &host, logger())
                .await
                .unwrap()
                .unwrap();
            let port = dashboard.port();
            let metrics = get(port, "/api/metrics").await;
            expect(&case, metrics.get("memoryStats").unwrap());
            let answer = get(port, "/api/memory").await;
            let mut members = answer.get("memory").unwrap().as_object().unwrap().clone();
            assert!(members.remove("health").is_some());
            expect(&case, &Value::Object(members));
            StoppableServer::stop(dashboard).await.unwrap();
        });
    }
}

// ---- a roster that cannot be written --------------------------------------------------------

struct Nothing;

impl ServedCatalog for Nothing {
    fn get_provider_models(&self, _: &str) -> Vec<ServedModel> {
        Vec::new()
    }
    fn on_refresh(&self, _: Rc<dyn Fn()>) -> Box<dyn Fn()> {
        Box::new(|| {})
    }
}

impl SelectionCatalog for Nothing {
    fn refresh_seat(self: Rc<Self>, _: String) {}
}

impl ProbeSeats for Nothing {
    fn list(&self) -> Vec<ConfiguredSeat> {
        Vec::new()
    }
    fn sends_schema(&self, _: &str) -> bool {
        true
    }
    fn create(&self, _: &str, _: &str) -> Option<ProbeProvider> {
        None
    }
}

#[test]
fn noting_a_refusal_the_roster_cannot_take_throws() {
    let case = cases("roster").remove(0);
    let got = run(async {
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let path = dir.join("model-roster.db");
        let earlier = ModelRosterStore::new(db.clone(), &path).unwrap();
        earlier
            .sync("opencode", &["probed-free".to_owned()], 0.0)
            .unwrap();
        let verdict = ProbeVerdict::Passed {
            response_format: Some(true),
        };
        earlier
            .record("opencode", "probed-free", &verdict, 1.0)
            .unwrap();
        earlier.close();

        let mut c = config(&[]);
        c.model_selection.probes_per_day = 0.0;
        c.model_intelligence.db_path = dir.join("intelligence.db");
        let running = start_model_selection(ModelSelectionParams {
            config: Rc::new(c),
            served: Some(SelectionServed {
                catalog: Rc::new(Nothing),
                seats: Rc::new(Nothing),
            }),
            budget: None,
            price: None,
            logger: logger(),
            router: None,
            db,
            health: ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
        })
        .expect("wired");
        let second = sb_sqlite::open_existing_database(&path, false).unwrap();
        for (name, when) in [("refuse", "INSERT"), ("refuse_update", "UPDATE")] {
            let sql = format!(
                "CREATE TRIGGER {name} BEFORE {when} ON roster BEGIN SELECT RAISE(ABORT, 'no room'); END"
            );
            sb_sqlite::exec(&second, &sql).unwrap();
        }
        drop(second);

        let provider = CapabilityCell::new(ProviderCapabilities::default());
        overlay_model_shape(&provider, "opencode", "probed-free", false).unwrap();
        let threw = note_response_format_refused(&provider).err();
        let mut out = sb_js::json::Object::new();
        out.insert(
            "threw",
            threw.map_or(Value::Null, |error| error.message.into()),
        );
        out.insert("refused", was_response_format_refused(&provider));
        running.stop();
        Value::Object(out)
    });
    expect(&case, &got);
}

// ---- the channels ---------------------------------------------------------------------------

/// The original imports each channel's module where it builds the channel, so nothing is refused
/// in the turn of the call.
#[test]
fn a_slack_or_teams_channel_is_refused_a_turn_after_the_call() {
    for kind in ["slack", "teams"] {
        let refused = run(async move {
            let home = TempDir::new().unwrap();
            let host = ChannelHost {
                telegram: Rc::new(|_| unreachable!()),
                discord: DiscordDeps::process(Some("127.0.0.1:9".to_owned())),
                slack: Rc::new(|| unreachable!()),
                cli: Rc::new(|| unreachable!()),
                web: WebChannelDeps::new(
                    Db::spawn().unwrap(),
                    Env::new(),
                    Vec::new(),
                    home.join(".strada"),
                ),
                env: Env::new(),
                hub_owners: Rc::new(|| unreachable!()),
            };
            let mut c = config(&[]);
            c.slack.bot_token = None;
            let auth = Rc::new(AuthManager::new(&[], AuthOptions::default()));
            let answer = Rc::new(Cell::new(None));
            let kept = answer.clone();
            drop(start(async move {
                let made = initialize_channel(kind, &c, &auth, &host).await;
                kept.set(Some(made.is_err()));
            }));
            assert_eq!(answer.get(), None, "{kind}");
            yield_now().await;
            answer.get()
        });
        assert_eq!(refused, Some(true), "{kind}");
    }
}

// ---- statistics that throw ------------------------------------------------------------------

/// An AgentDB memory whose index holds a chunk without its text, so `getStats()` throws.
async fn broken_statistics(home: &TempDir) -> Rc<dyn IMemoryManager> {
    let index = home.join("index");
    std::fs::create_dir_all(&index).unwrap();
    std::fs::write(
        Path::new(&index).join("chunks.json"),
        r#"[{"id":"a","filePath":"a.ts"}]"#,
    )
    .unwrap();
    std::fs::write(Path::new(&index).join("vectors.bin"), [0_u8; 48]).unwrap();
    let mut settings = sb_js::json::Object::new();
    settings.insert("dimensions", 12.0);
    let store = create_hnsw_vector_store(&index, &settings).await.unwrap();
    assert!(store.get_hnsw_stats().is_err(), "the chunk has a text");

    let mut settings = default_memory_config();
    settings.db_path = home.join("memory");
    settings.dimensions = 12.0;
    let memory = AgentDbMemory::new(settings, Db::spawn().unwrap());
    memory.set_store(Some(Rc::new(store)));
    Rc::new(AgentDbAdapter::new(memory))
}

#[test]
fn a_memory_that_cannot_count_itself_fails_the_dashboard_s_requests() {
    run(async {
        let home = TempDir::new().unwrap();
        let memory = broken_statistics(&home).await;
        let mut c = config(&[]);
        c.bind_host = "127.0.0.1".to_owned();
        c.dashboard.enabled = true;
        c.dashboard.port = 0.0;
        let metrics = Rc::new(MetricsCollector::new());
        let host = dashboard_host(&home.path());
        let dashboard = initialize_dashboard(&c, metrics, Some(memory), &host, logger())
            .await
            .unwrap()
            .unwrap();
        for path in ["/api/memory", "/api/metrics", "/api/tools"] {
            let answer = get(dashboard.port(), path).await;
            assert_eq!(
                stringify(&answer).unwrap(),
                r#"{"error":"Internal Server Error"}"#,
                "{path}"
            );
        }
        StoppableServer::stop(dashboard).await.unwrap();
    });
}
