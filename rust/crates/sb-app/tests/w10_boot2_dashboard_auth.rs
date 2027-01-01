//! `bootstrap-dashboard-auth.test.ts`: the dashboard token is in force from the first request of
//! a server that `initializeDashboard` returns already listening.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod w10_boot1_support;

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::rc::Rc;
use std::sync::{Mutex, PoisonError, mpsc};
use std::time::Duration;

use sb_app::core::bootstrap_channels::{DashboardHost, initialize_dashboard};
use sb_extensions::env::{EnvHost, ProcessEnv};
use sb_extensions::skills::World;
use sb_extensions::skills::skill_registry_client::{FetchResponse, RegistryFetch};
use sb_log::logger::{create_logger, get_log_ring_buffer, get_logger};
use sb_log::runtime_paths::{Env, RuntimePaths};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_replay::TempDir;
use sb_web::dashboard::server_types::Machine;
use w10_boot1_support::{base_config, resolved};

const TOKEN: &str = "invented-dashboard-token";

fn warned_no_token() -> usize {
    get_log_ring_buffer()
        .iter()
        .filter(|entry| {
            entry
                .message
                .to_string_lossy()
                .contains("WITHOUT an auth token")
        })
        .count()
}

/// The request's status, sent at once and never retried.
async fn status(port: u16, request: String) -> String {
    let (sent, answered) = mpsc::channel();
    let asking = std::thread::spawn(move || {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(60)))
            .unwrap();
        socket.write_all(request.as_bytes()).unwrap();
        let mut reply = Vec::new();
        socket.read_to_end(&mut reply).unwrap();
        sent.send(String::from_utf8_lossy(&reply).into_owned())
            .unwrap();
    });
    let reply = loop {
        match answered.try_recv() {
            Ok(reply) => break reply,
            Err(mpsc::TryRecvError::Empty) => sb_rt::sleep(10.0).await,
            Err(gone) => panic!("{gone}"),
        }
    };
    asking.join().unwrap();
    reply.split_whitespace().nth(1).unwrap().to_owned()
}

fn read(port: u16, authorization: &str) -> String {
    format!(
        "GET /api/vaults HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{authorization}Connection: close\r\n\r\n"
    )
}

/// Starts it the way the boot does, and hands the case its port, with the folder of the case.
fn started<F>(token: Option<&str>, case: impl FnOnce(u16, String, usize) -> F + 'static)
where
    F: Future<Output = ()>,
{
    // One server at a time: the cases count lines in the process's one log.
    static ONE_CASE: Mutex<()> = Mutex::new(());
    let _one = ONE_CASE.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = TempDir::new().unwrap();
    let home = resolved(&folder);
    static LOGS: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    let logs = LOGS.get_or_init(|| TempDir::new().unwrap());
    create_logger("warn", &format!("{}/log.txt", logs.path())).unwrap();
    let mut config = base_config(&home);
    config.dashboard.enabled = true;
    // Any free port.
    config.dashboard.port = 0.0;
    config.web.port = 3000.0;
    config.bind_host = "127.0.0.1".to_owned();
    config.websocket_dashboard.auth_token = token.map(str::to_owned);
    let env = Env::from([
        ("HOME".to_owned(), home.clone()),
        ("PATH".to_owned(), format!("{home}/bin")),
    ]);
    let process = ProcessEnv::from_entries(env.clone().into_iter().collect());
    let host = DashboardHost {
        runtime_paths: RuntimePaths {
            install_root: format!("{home}/install"),
            config_root: home.clone(),
            source_checkout: false,
        },
        env: Rc::new(env),
        machine: Rc::new(move || Machine {
            world: World {
                host: EnvHost::system(process.clone()),
                env: process.clone(),
                db: sb_sqlite::Db::spawn().unwrap(),
            },
            registry_fetch: Rc::new(NoRegistry),
        }),
    };
    let before = warned_no_token();
    sb_rt::run(async move {
        let dashboard = initialize_dashboard(
            &config,
            Rc::new(MetricsCollector::new()),
            None,
            &host,
            get_logger().unwrap(),
        )
        .await
        .unwrap()
        .expect("the dashboard listens on loopback");
        case(dashboard.port(), home, before).await;
        dashboard.stop().await;
    })
    .unwrap();
}

struct NoRegistry;

impl RegistryFetch for NoRegistry {
    fn fetch(&self, _: &str, _: f64) -> sb_rt::Task<Result<FetchResponse, String>> {
        unreachable!("no registry is asked")
    }
}

#[test]
fn refuses_an_unauthenticated_api_read_as_soon_as_it_returns() {
    started(Some(TOKEN), |port, _, _| async move {
        assert_eq!(status(port, read(port, "")).await, "401");
        let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
        assert_ne!(status(port, read(port, &bearer)).await, "401");
    });
}

#[test]
fn refuses_a_mutation_that_carries_only_a_forged_loopback_origin() {
    started(Some(TOKEN), |port, home, _| async move {
        let body = format!("{{\"rootPath\":\"{home}\"}}");
        let length = body.len();
        let request = format!(
            "POST /api/vaults HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
        );
        assert_eq!(status(port, request).await, "401");
    });
}

#[test]
fn does_not_log_that_it_started_without_a_token_when_one_is_configured() {
    started(Some(TOKEN), |_, _, before| async move {
        assert_eq!(warned_no_token(), before);
    });
}

#[test]
fn still_serves_tokenless_and_says_so_when_no_token_is_configured() {
    started(None, |port, _, before| async move {
        assert_eq!(warned_no_token(), before + 1);
        assert_ne!(status(port, read(port, "")).await, "401");
    });
}
