//! `src/core/bootstrap-stages/stage-knowledge-ops.test.ts` (COR-17): the listeners started
//! before one that fails are stopped.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod w10_boot1b_support;

use std::cell::Cell;
use std::rc::Rc;

use sb_app::core::bootstrap_channels::{DashboardHost, initialize_dashboard};
use sb_app::core::bootstrap_memory::BootMemory;
use sb_app::core::bootstrap_stages::bootstrap_stages_types::{
    OpsMonitoringStageDeps, StoppableServer,
};
use sb_app::core::bootstrap_stages::stage_knowledge::{
    OpsMonitoringParams, OpsServer, OpsServers, initialize_ops_monitoring_stage,
};
use sb_contracts::AppError;
use sb_extensions::env::{EnvHost, ProcessEnv};
use sb_extensions::skills::World;
use sb_extensions::skills::skill_registry_client::{FetchResponse, RegistryFetch};
use sb_log::runtime_paths::{Env, RuntimePaths};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_rt::{Task, start};
use sb_sqlite::Db;
use sb_web::dashboard::server_types::Machine;
use w10_boot1b_support::{TempDir, config, logger, run};

struct NoRegistry;

impl RegistryFetch for NoRegistry {
    fn fetch(&self, url: &str, _: f64) -> Task<Result<FetchResponse, String>> {
        let message = format!("a test fetched {url}");
        start(async move { Err(message) })
    }
}

#[derive(Default)]
struct Server {
    fails: Option<&'static str>,
    started: Cell<usize>,
    stopped: Cell<usize>,
}

impl StoppableServer for Server {
    fn stop(self: Rc<Self>) -> Task<Result<(), String>> {
        self.stopped.set(self.stopped.get() + 1);
        start(async { Ok(()) })
    }
}

impl OpsServer for Server {
    fn start(self: Rc<Self>) -> Task<Result<(), AppError>> {
        self.started.set(self.started.get() + 1);
        let outcome = self.fails.map_or(Ok(()), |m| Err(AppError::new(m)));
        start(async move { outcome })
    }
}

#[test]
fn initialize_ops_monitoring_stage_cor_17_stops_the_listeners_it_already_started_when_a_later_one_fails_to_start()
 {
    run(async {
        let home = TempDir::new().unwrap();
        let log = logger();
        let ws = Rc::new(Server::default());
        let prom = Rc::new(Server {
            fails: Some("listen EADDRINUSE: 9090"),
            ..Server::default()
        });
        let mut c = config(&[]);
        c.bind_host = "127.0.0.1".to_owned();
        c.websocket_dashboard.enabled = true;
        c.websocket_dashboard.port = 3101.0;
        c.websocket_dashboard.auth_token = Some("t".to_owned());
        c.websocket_dashboard.allowed_origins = None;
        c.prometheus.enabled = true;
        c.prometheus.port = 9090.0;
        c.dashboard.enabled = true;
        c.dashboard.port = 0.0;
        c.memory.db_path = home.join("memory");

        // The real dashboard server on a port of its own: stopped means it listens no more.
        let port: Rc<Cell<u16>> = Rc::default();
        let kept = port.clone();
        let env = Env::from([("HOME".to_owned(), home.path())]);
        let root = home.path();
        let deps = OpsMonitoringStageDeps::<BootMemory> {
            initialize_dashboard: Box::new(move |config, _| {
                let (kept, env, root) = (kept.clone(), env.clone(), root.clone());
                Box::pin(async move {
                    let process = ProcessEnv::from_entries(env.clone().into_iter().collect());
                    let host = DashboardHost {
                        runtime_paths: RuntimePaths {
                            install_root: format!("{root}/install"),
                            config_root: root.clone(),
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
                    };
                    let metrics = Rc::new(MetricsCollector::new());
                    let dashboard =
                        initialize_dashboard(&config, metrics, None, &host, logger()).await?;
                    kept.set(dashboard.as_ref().expect("a dashboard").port());
                    Ok(dashboard)
                })
            }),
            initialize_rate_limiter: Box::new(|_| Ok(None)),
        };
        let (made_ws, made_prom) = (ws.clone(), prom.clone());
        let servers = OpsServers {
            web_socket: Box::new(move |_| Ok(made_ws.clone() as Rc<dyn OpsServer>)),
            prometheus: Box::new(move |_| Ok(made_prom.clone() as Rc<dyn OpsServer>)),
        };

        let outcome = initialize_ops_monitoring_stage(
            OpsMonitoringParams {
                config: Rc::new(c),
                logger: log,
                metrics: Rc::new(MetricsCollector::new()),
                memory_manager: None,
                db: Db::spawn().unwrap(),
            },
            Rc::new(deps),
            Rc::new(servers),
        )
        .await;

        let error = outcome.err().expect("boot fails");
        assert!(error.message.contains("EADDRINUSE"), "{}", error.message);
        assert_eq!(ws.stopped.get(), 1);
        assert_ne!(port.get(), 0);
        let still = std::net::TcpStream::connect(("127.0.0.1", port.get()));
        assert!(still.is_err(), "the dashboard still listens");
    });
}
