//! What the dashboard server tests share: identities, a server that reaches nothing of the
//! machine, a client, and stand-ins for what is registered with it.

#![allow(dead_code, clippy::unwrap_used, clippy::disallowed_methods)]

pub mod daemon;
pub mod fakes;
pub mod memory;
pub mod operator;

use std::rc::Rc;

use sb_contracts::AppError;
use sb_extensions::env::ProcessEnv;
use sb_extensions::skills::World;
use sb_extensions::skills::skill_registry_client::{FetchResponse, RegistryFetch};
use sb_log::runtime_paths::Env;
use sb_proc::host::{Child, Host, Listener, ProcError, SpawnSpec};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_rt::{Task, start};
use sb_security::channels::web::instance_authorization::{
    InstanceIdentityStoreView, set_instance_identity_store,
};
use sb_web::dashboard::server::{DashboardServer, DashboardServerOptions};
use sb_web::dashboard::server_types::Machine;

use crate::common::TempDir;
pub use crate::common::web::{Reply, http};

pub const OWNER: &str = "owner-profile";
pub const GUEST: &str = "guest-profile";

/// An instance that issued these, the first of them its owner; each token is `token-<id>`.
pub struct Identities(pub &'static [&'static str]);

impl InstanceIdentityStoreView for Identities {
    fn verify(&self, profile_id: &str, profile_token: &str) -> Result<bool, AppError> {
        Ok(self.0.contains(&profile_id) && profile_token == format!("token-{profile_id}"))
    }
    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        Ok(self.0.first().map(|p| (*p).to_owned()))
    }
    fn has(&self, profile_id: &str) -> Result<bool, AppError> {
        Ok(self.0.contains(&profile_id))
    }
    fn count(&self) -> Result<f64, AppError> {
        Ok(self.0.len() as f64)
    }
}

/// An identity store that cannot be read.
pub struct Broken;

fn broken<T>() -> Result<T, AppError> {
    Err(AppError::new(
        "SQLITE_CORRUPT: database disk image is malformed",
    ))
}

impl InstanceIdentityStoreView for Broken {
    fn verify(&self, _: &str, _: &str) -> Result<bool, AppError> {
        broken()
    }
    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        broken()
    }
    fn has(&self, _: &str) -> Result<bool, AppError> {
        broken()
    }
    fn count(&self) -> Result<f64, AppError> {
        broken()
    }
}

/// Owner and one guest: a shared instance.
pub fn shared_instance() {
    set_instance_identity_store(Some(Rc::new(Identities(&[OWNER, GUEST]))));
}

/// An instance that issued no web identity, so that the machine's database is never read.
pub fn no_identities() {
    set_instance_identity_store(Some(Rc::new(Identities(&[]))));
}

pub fn as_profile(profile: &str) -> Vec<(String, String)> {
    vec![
        ("x-strada-profile-id".to_owned(), profile.to_owned()),
        (
            "x-strada-profile-token".to_owned(),
            format!("token-{profile}"),
        ),
    ]
}

/// No program runs in these tests.
pub struct NoHost;

impl Host for NoHost {
    fn platform(&self) -> String {
        "linux".to_owned()
    }
    fn env(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn exec_path(&self) -> String {
        String::new()
    }
    fn exists(&self, _: &str) -> bool {
        false
    }
    fn now(&self) -> f64 {
        sb_rt::date_now()
    }
    fn spawn(&self, _: SpawnSpec, _: Listener) -> Result<Rc<dyn Child>, ProcError> {
        Err(ProcError::Type(
            "no program is started in a test".to_owned(),
        ))
    }
    fn kill(&self, _: f64, _: &str) -> bool {
        false
    }
}

pub struct NoFetch;

impl RegistryFetch for NoFetch {
    fn fetch(&self, _: &str, _: f64) -> Task<Result<FetchResponse, String>> {
        start(async { Err("no registry in a test".to_owned()) })
    }
}

/// How one server differs from the default.
#[derive(Default)]
pub struct Setup {
    pub port: u16,
    pub trusted_browser_ports: Vec<f64>,
    pub bind_host: Option<String>,
    pub allowed_hosts: Option<Vec<String>>,
    pub operator_credential_file: Option<String>,
    pub dashboard_token: Option<String>,
    pub env: Vec<(String, String)>,
    pub metrics: Option<Rc<MetricsCollector>>,
}

pub struct Server {
    pub server: DashboardServer,
    pub metrics: Rc<MetricsCollector>,
    /// The home of the machine the server reaches.
    pub home: TempDir,
}

impl Setup {
    pub fn build(self) -> Server {
        let home = TempDir::new("web3-server-home-");
        let metrics = self
            .metrics
            .unwrap_or_else(|| Rc::new(MetricsCollector::new()));
        let env: Env = self.env.into_iter().collect();
        let machine = Machine {
            world: World {
                env: ProcessEnv::from_entries(vec![("HOME".to_owned(), home.path())]),
                host: Rc::new(NoHost),
                db: sb_sqlite::Db::spawn().unwrap(),
            },
            registry_fetch: Rc::new(NoFetch),
        };
        let server = DashboardServer::new(DashboardServerOptions {
            port: self.port,
            metrics: metrics.clone(),
            get_memory_stats: Rc::new(|| Ok(None)),
            trusted_browser_ports: self.trusted_browser_ports,
            bind_host: self.bind_host,
            allowed_hosts: self.allowed_hosts,
            operator_credential_file: self.operator_credential_file,
            dashboard_token: self.dashboard_token,
            env: Rc::new(env),
            machine,
        })
        .unwrap();
        Server {
            server,
            metrics,
            home,
        }
    }
}

pub fn server() -> Server {
    Setup::default().build()
}

impl Server {
    pub async fn listen(&self) -> u16 {
        self.server.start().await.unwrap();
        self.server.port()
    }

    pub async fn stop(&self) {
        self.server.stop().await;
    }
}

/// `fetch("http://localhost:port/path", …)`.
pub async fn send(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    body: &str,
) -> Reply {
    let host = format!("localhost:{port}");
    let mut all: Vec<(&str, &str)> = Vec::new();
    if !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("host")) {
        all.push(("Host", &host));
    }
    all.extend(headers.iter().map(|(n, v)| (n.as_str(), v.as_str())));
    http(port, method, path, &all, body.as_bytes()).await
}

pub async fn get(port: u16, path: &str) -> Reply {
    send(port, "GET", path, &[], "").await
}

pub fn headers(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
        .collect()
}

/// A page of the server's own posting JSON, as `profile` when one is named.
pub async fn post_as(port: u16, path: &str, profile: Option<&str>, body: &str) -> Reply {
    let mut all = headers(&[
        ("Origin", &format!("http://localhost:{port}")),
        ("Content-Type", "application/json"),
    ]);
    if let Some(profile) = profile {
        all.extend(as_profile(profile));
    }
    send(port, "POST", path, &all, body).await
}

/// Waits for what an answer does not wait for.
pub async fn until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..3000 {
        if done() {
            return;
        }
        sb_rt::sleep(5.0).await;
    }
    panic!("timed out waiting for {what}");
}
