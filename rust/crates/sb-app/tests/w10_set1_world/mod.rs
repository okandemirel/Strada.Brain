//! What the tests of the setup wizard share: a home of invented files, a provider sink, stand-ins
//! for what would start a program, and a client that speaks to the listening wizard.

// Helpers of a test file are test code, which may unwrap; not every file uses all of them.
#![allow(
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::string_slice,
    dead_code
)]

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sb_app::core::response_provider_preflight::{PreflightDeps, preflight_with};
use sb_app::core::setup_doctor::DoctorDeps;
use sb_app::core::setup_wizard::{SetupWizard, SetupWizardOptions, WizardDeps};
use sb_config::config::strada_deps::DepsHost;
use sb_contracts::AppError;
use sb_log::runtime_paths::{Env, Platform};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_proc::host::SystemHost;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::common::cli_process::{SpawnSync, SyncOptions, SyncResult};
use sb_replay::TempDir;
use sb_rt::Task;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const TOKEN: &str = "11111111-2222-4333-8444-555555555555";

pub fn settled<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

pub struct Once(RefCell<Option<Vec<u8>>>);

impl Once {
    /// A body of one chunk.
    pub fn of(text: &str) -> Rc<Self> {
        Rc::new(Self(RefCell::new(Some(text.as_bytes().to_vec()))))
    }
}

impl BodyStream for Once {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        settled(Ok(self.0.borrow_mut().take()))
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        self.0.borrow_mut().take();
        settled(Ok(()))
    }
}

/// The local sink: what every provider call gets, and the calls it got.
#[derive(Default)]
pub struct Sink {
    pub requests: RefCell<Vec<(String, String)>>,
}

impl Fetch for Sink {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        self.requests.borrow_mut().push((
            url.to_owned(),
            init.method.unwrap_or_else(|| "GET".to_owned()),
        ));
        let (status, body) = if url.contains("deepseek") {
            (401.0, r#"{"error":{"message":"bad key"}}"#)
        } else {
            (
                200.0,
                r#"{"data":[{"id":"kimi-for-coding"},{"id":"live-only-model"}]}"#,
            )
        };
        let body = Once::of(body);
        settled(Ok(Response::new(status, Headers::new(), Some(body))))
    }
}

/// No program that signs in is started: every command fails.
struct NoPrograms;

impl SpawnSync for NoPrograms {
    fn spawn_sync(
        &self,
        _command: &str,
        _args: &[&str],
        _options: SyncOptions,
    ) -> Result<SyncResult, AppError> {
        Ok(SyncResult {
            status: Some(1),
            ..SyncResult::default()
        })
    }
}

pub struct World {
    pub temp: TempDir,
    pub home: String,
    pub env: Env,
    pub sink: Rc<Sink>,
    pub printed: Rc<RefCell<Vec<String>>>,
}

pub fn write(path: impl AsRef<Path>, text: &str) {
    fs::create_dir_all(path.as_ref().parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// The folder of the original's module: its static files are found from here.
pub fn module_dir() -> String {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repository = manifest
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    repository.join("src/core").to_str().unwrap().to_owned()
}

impl World {
    pub fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let home = fs::canonicalize(temp.path()).unwrap();
        let home = home.to_str().unwrap().to_owned();
        let bin = format!("{home}/bin");
        for name in ["claude", "codex", "npm", "git", "gh"] {
            write(format!("{bin}/{name}"), "#!/bin/sh\nexit 1\n");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(format!("{bin}/{name}"), fs::Permissions::from_mode(0o755))
                    .unwrap();
            }
        }
        let env = Env::from([
            ("HOME".to_owned(), home.clone()),
            ("PATH".to_owned(), format!("{bin}:/usr/bin:/bin")),
            ("STRADA_SOURCE_CHECKOUT".to_owned(), "false".to_owned()),
            ("STRADA_HOME".to_owned(), format!("{home}/.strada")),
            ("STRADA_INSTALL_ROOT".to_owned(), format!("{home}/install")),
        ]);
        Self {
            temp,
            home,
            env,
            sink: Rc::default(),
            printed: Rc::default(),
        }
    }

    /// Writes the `.env` and lays it under the environment, as loading the configuration does.
    pub fn dotenv(&mut self, text: &str) {
        write(format!("{}/.strada/.env", self.home), text);
        for (key, value) in sb_config::dotenv::parse(text).unwrap().iter() {
            let value = value.as_str().unwrap().to_string_lossy();
            self.env.entry(key.to_string_lossy()).or_insert(value);
        }
    }

    pub fn env_file(&self) -> String {
        fs::read_to_string(format!("{}/.strada/.env", self.home)).unwrap()
    }

    pub fn deps(&self) -> WizardDeps {
        let mut deps = WizardDeps::process(self.env.clone(), module_dir());
        deps.home_dir.clone_from(&self.home);
        deps.spawn_sync = Rc::new(NoPrograms);
        deps.use_providers(self.sink.clone());
        deps.deps_host = self.deps_host();
        deps.uuid = Rc::new(|| TOKEN.to_owned());
        let printed = self.printed.clone();
        deps.log = Rc::new(move |line| printed.borrow_mut().push(line.to_owned()));
        deps
    }

    pub fn doctor_deps(&self, node: &str, printed: Rc<RefCell<Vec<String>>>) -> DoctorDeps {
        let providers = ProviderDeps {
            http: self.sink.clone(),
            env: self.env.clone(),
            spawn_sync: Rc::new(NoPrograms),
        };
        DoctorDeps {
            env: self.env.clone(),
            module_dir: module_dir(),
            node_version: node.to_owned(),
            host: Rc::new(SystemHost::default()),
            pid: f64::from(std::process::id()),
            preflight: preflight_with(Rc::new(PreflightDeps::new(providers))),
            deps_host: self.deps_host(),
            spawn_sync: Rc::new(NoPrograms),
            fetch: self.sink.clone(),
            log: Rc::new(move |line| printed.borrow_mut().push(line.to_string_lossy())),
        }
    }

    pub fn deps_host(&self) -> Rc<DepsHost> {
        Rc::new(DepsHost {
            env: self.env.clone(),
            cwd: self.home.clone(),
            install_root: format!("{}/install", self.home),
            platform: Platform::Posix,
        })
    }

    pub fn wizard(&self, deps: WizardDeps, port: u16) -> SetupWizard {
        SetupWizard::new(
            SetupWizardOptions {
                port: Some(port),
                allowed_hosts: None,
            },
            deps,
        )
    }
}

/// A free port of four digits, so that a body naming it is as long as a recorded one.
pub fn free_port() -> u16 {
    thread_local!(static NEXT: Cell<u16> = const { Cell::new(0) });
    let mut port = NEXT.get();
    if port == 0 {
        port = 4000 + (std::process::id() % 4000) as u16;
    }
    loop {
        port = if port >= 9999 { 4000 } else { port + 1 };
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            NEXT.set(port);
            return port;
        }
    }
}

/// Sends `request` and reads one response, its `date` header dropped.
pub async fn exchange(port: u16, request: &str) -> String {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let head_only = request.starts_with("HEAD ");
    let mut got = Vec::new();
    let mut buffer = [0_u8; 4096];
    loop {
        let read = stream.read(&mut buffer).await.unwrap_or(0);
        got.extend_from_slice(&buffer[..read]);
        let text = String::from_utf8_lossy(&got);
        let whole = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
            let head = head.to_ascii_lowercase();
            !head.contains("connection: close")
                && (head_only || head.contains("chunked") && body.ends_with("0\r\n\r\n"))
        });
        if read == 0 || whole {
            break;
        }
    }
    String::from_utf8_lossy(&got)
        .split_inclusive("\r\n")
        .filter(|line| !line.to_ascii_lowercase().starts_with("date: "))
        .collect()
}
