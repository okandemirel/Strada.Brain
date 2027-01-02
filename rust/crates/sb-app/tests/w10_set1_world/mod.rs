//! What the tests of the setup wizard share: a home of invented files, a provider sink, stand-ins
//! for what would start a program, and a client that speaks to the listening wizard.

// Helpers of a test file are test code, which may unwrap; not every file uses all of them.
#![allow(
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::string_slice,
    dead_code
)]

#[cfg(windows)]
#[path = "../win_fakes/mod.rs"]
pub mod win_fakes;

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU16, Ordering};

use sb_app::core::response_provider_preflight::{
    ResponseProviderPreflightFailure, ResponseProviderPreflightResult, preflight_with,
};
use sb_app::core::setup_doctor::DoctorDeps;
use sb_app::core::setup_wizard::{SetupWizard, SetupWizardOptions, WizardDeps};
use sb_config::config::strada_deps::DepsHost;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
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
pub struct NoPrograms;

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
        let home = sb_log::node_fs::canonicalize(temp.path()).unwrap();
        let home = home.to_str().unwrap().to_owned();
        let bin = sb_js::path::join(&[&home, "bin"]);
        for name in ["claude", "codex", "npm", "git", "gh"] {
            write(format!("{bin}/{name}"), "#!/bin/sh\nexit 1\n");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(format!("{bin}/{name}"), fs::Permissions::from_mode(0o755))
                    .unwrap();
            }
            // There a spawn finds an `.exe` or, through the command processor, a `.cmd`.
            #[cfg(windows)]
            win_fakes::program(Path::new(&format!("{bin}/{name}")));
        }
        #[cfg_attr(unix, allow(unused_mut))]
        let mut env = Env::from([
            ("HOME".to_owned(), home.clone()),
            ("PATH".to_owned(), format!("{bin}:/usr/bin:/bin")),
            ("STRADA_SOURCE_CHECKOUT".to_owned(), "false".to_owned()),
            (
                "STRADA_HOME".to_owned(),
                sb_js::path::join(&[&home, ".strada"]),
            ),
            (
                "STRADA_INSTALL_ROOT".to_owned(),
                sb_js::path::join(&[&home, "install"]),
            ),
        ]);
        #[cfg(windows)]
        {
            env.insert("PATH".to_owned(), bin.clone());
            env.insert("USERPROFILE".to_owned(), home.clone());
            for name in ["SystemRoot", "ComSpec", "PATHEXT"] {
                if let Ok(value) = std::env::var(name) {
                    env.insert(name.to_owned(), value);
                }
            }
        }
        Self {
            temp,
            home,
            env,
            sink: Rc::default(),
            printed: Rc::default(),
        }
    }

    /// The folder the `.env` is written in, for a test that writes none before a save.
    pub fn configuration_folder(&self) {
        fs::create_dir_all(format!("{}/.strada", self.home)).unwrap();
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
        // A test that signs in says what the sign-in answers; none starts the real tool.
        deps.start_codex_login = Rc::new(|| panic!("this test starts no codex sign-in"));
        deps.start_claude_login = Rc::new(|| panic!("this test starts no claude sign-in"));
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
            preflight: preflight_with(Rc::new(providers)),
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
            install_root: sb_js::path::join(&[&self.home, "install"]),
            platform: if cfg!(windows) {
                Platform::Win32
            } else {
                Platform::Posix
            },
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

/// A free port of four digits, so that a body naming it is as long as a recorded one. One
/// counter for the process: tests of one binary run side by side and must not be given the same.
/// It stays clear of the ports the tests write into a `.env` by hand.
pub fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let seed = 4200 + (std::process::id() % 4000) as u16;
    let _ = NEXT.compare_exchange(0, seed, Ordering::SeqCst, Ordering::SeqCst);
    loop {
        let port = 4200 + (NEXT.fetch_add(1, Ordering::SeqCst) - 4200) % 5800;
        if !recorded(port) && std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

/// Whether a recording holds these digits: the replays turn the port back into the recorded one,
/// which must change nothing else.
fn recorded(port: u16) -> bool {
    static FIXTURES: OnceLock<String> = OnceLock::new();
    let fixtures = FIXTURES.get_or_init(|| {
        let folder = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/sb-app/W10-SET1"
        );
        fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|e| e == "json"))
            .map(|path| fs::read_to_string(path).unwrap())
            .collect()
    });
    fixtures.contains(&port.to_string())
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

/// A recording of `fixtures/sb-app/W10-SET1`: on Windows the original's own, where one is laid
/// beside it.
pub fn fixture(name: &str) -> Value {
    let base = format!(
        "{}/../../fixtures/sb-app/W10-SET1/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    let own = format!("{base}.windows.json");
    let laid = Path::new(&own).exists() || Path::new(&format!("{own}.zst")).exists();
    let path = if cfg!(windows) && laid {
        own
    } else {
        format!("{base}.json")
    };
    parsed(&sb_replay::read_to_string(path).unwrap())
}

/// `home` as the text of a JSON string holds it.
pub fn in_json(home: &str) -> String {
    home.replace('\\', r"\\")
}

/// `encodeURIComponent`.
pub fn encoded(text: &str) -> String {
    sb_js::uri::encode_uri_component(&JsString::from(text)).unwrap()
}

/// A key that looks like one of a provider only once it is put together.
pub const KIMI: &str = concat!("s", "k-kimi");

/// An object of texts, in this order.
pub fn object(pairs: &[(&str, &str)]) -> Object {
    let mut out = Object::new();
    for (key, value) in pairs {
        out.insert(*key, *value);
    }
    out
}

pub fn parsed(text: &str) -> Value {
    json::parse(text).unwrap()
}

/// The member at `path`, its names split by dots; `None` where there is none.
pub fn at<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.')
        .try_fold(value, |value, name| value.as_object()?.get(name))
}

/// Every member `expected` names is in `actual` with that value: `toMatchObject`.
pub fn assert_matches(actual: &Value, expected: &str) {
    fn holds(actual: &Value, expected: &Value) -> bool {
        match (actual, expected) {
            (Value::Object(actual), Value::Object(expected)) => expected
                .iter()
                .all(|(key, value)| actual.get(key.clone()).is_some_and(|a| holds(a, value))),
            _ => actual == expected,
        }
    }
    assert!(
        holds(actual, &parsed(expected)),
        "{} does not match {expected}",
        json::stringify(actual).unwrap()
    );
}

/// The whole of `actual` is `expected`: `toEqual`, the order of the members aside.
pub fn assert_json(actual: &Value, expected: &str) {
    fn equal(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Object(a), Value::Object(b)) => {
                a.iter().count() == b.iter().count()
                    && b.iter()
                        .all(|(key, b)| a.get(key.clone()).is_some_and(|a| equal(a, b)))
            }
            (Value::Array(a), Value::Array(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equal(a, b))
            }
            _ => a == b,
        }
    }
    assert!(
        equal(actual, &parsed(expected)),
        "{} is not {expected}",
        json::stringify(actual).unwrap()
    );
}

/// One response: the status, the head and the body with its chunks put together.
pub struct Reply {
    pub status: u16,
    pub head: String,
    pub body: String,
}

impl Reply {
    pub fn json(&self) -> Value {
        parsed(&self.body)
    }
}

/// The bytes of a chunked body.
fn dechunk(body: &str) -> String {
    let mut rest = body;
    let mut out = String::new();
    while let Some((size, after)) = rest.split_once("\r\n") {
        let size = usize::from_str_radix(size, 16).unwrap();
        if size == 0 {
            break;
        }
        out.push_str(&after[..size]);
        rest = after[size..].strip_prefix("\r\n").unwrap();
    }
    out
}

pub async fn send(
    port: u16,
    method: &str,
    path: &str,
    host: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> Reply {
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    if let Some(token) = token {
        request.push_str(&format!("x-csrf-token: {token}\r\n"));
    }
    if method == "POST" {
        let length = body.map_or(0, str::len);
        request.push_str(&format!("Content-Length: {length}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body.unwrap_or_default());
    let got = exchange(port, &request).await;
    let (head, body) = got.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    let body = if head.to_ascii_lowercase().contains("chunked") {
        dechunk(body)
    } else {
        body.to_owned()
    };
    Reply {
        status,
        head: head.to_owned(),
        body,
    }
}

/// The local browser of a listening wizard. It sends the token unless told otherwise.
#[derive(Clone, Copy)]
pub struct Browser {
    pub port: u16,
}

impl Browser {
    async fn request(
        self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<&str>,
    ) -> Reply {
        let host = format!("127.0.0.1:{}", self.port);
        send(self.port, method, path, &host, token, body).await
    }

    pub async fn get(self, path: &str) -> Reply {
        self.request("GET", path, Some(TOKEN), None).await
    }

    pub async fn get_without_token(self, path: &str) -> Reply {
        self.request("GET", path, None, None).await
    }

    pub async fn post(self, path: &str, body: &str) -> Reply {
        self.request("POST", path, Some(TOKEN), Some(body)).await
    }

    pub async fn post_without_token(self, path: &str, body: &str) -> Reply {
        self.request("POST", path, None, Some(body)).await
    }

    /// `POST /api/setup` with these answers.
    pub async fn save(self, answers: &[(&str, &str)]) -> Reply {
        let body = json::stringify(&Value::Object(object(answers))).unwrap();
        self.post("/api/setup", &body).await
    }
}

/// What the preflight was called with.
#[derive(Clone)]
pub struct PreflightCall {
    pub names: Vec<String>,
    pub models: Vec<(String, String)>,
    pub base_urls: Vec<(String, String)>,
}

/// A preflight that records its calls and answers what the test says.
#[derive(Clone)]
pub struct Mock {
    pub calls: Rc<RefCell<Vec<PreflightCall>>>,
    result: Rc<RefCell<ResponseProviderPreflightResult>>,
}

impl Default for Mock {
    fn default() -> Self {
        let mock = Self {
            calls: Rc::default(),
            result: Rc::default(),
        };
        mock.answer(&["kimi"], &[]);
        mock
    }
}

impl Mock {
    /// `failures` are provider id, provider name and detail.
    pub fn answer(&self, passed: &[&str], failures: &[(&str, &str, &str)]) {
        *self.result.borrow_mut() = ResponseProviderPreflightResult {
            passed_provider_ids: passed.iter().map(|p| (*p).to_owned()).collect(),
            failures: failures
                .iter()
                .map(|(id, name, detail)| ResponseProviderPreflightFailure {
                    provider_id: (*id).to_owned(),
                    provider_name: (*name).to_owned(),
                    detail: (*detail).to_owned(),
                })
                .collect(),
        };
    }

    pub fn preflight(&self) -> sb_app::core::response_provider_preflight::Preflight {
        let mock = self.clone();
        Rc::new(move |names, _credentials, models, base_urls| {
            mock.calls.borrow_mut().push(PreflightCall {
                names,
                models,
                base_urls,
            });
            let result = mock.result.borrow().clone();
            Box::pin(async move { Ok(result) })
        })
    }
}

/// Listens, lets `run` speak to the wizard, then shuts it down.
pub fn serve<T: Clone + 'static, F: Future<Output = T> + 'static>(
    wizard: &SetupWizard,
    port: u16,
    run: impl FnOnce(Browser) -> F + 'static,
) -> T {
    let wizard = wizard.clone();
    sb_rt::run(async move {
        wizard.listen().await.unwrap();
        let out = run(Browser { port }).await;
        wizard.shutdown().await;
        Ok::<_, ()>(out)
    })
    .unwrap()
    .unwrap()
}

/// A provider that only lists these models.
pub struct Listing(pub Vec<String>);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Listing {
    fn name(&self) -> String {
        "listing".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn chat(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Err(AppError::new("the probe does not chat"))
    }

    fn list_models(&self) -> Option<LocalFuture<'_, Result<Vec<String>, AppError>>> {
        let models = self.0.clone();
        Some(Box::pin(async move { Ok(models) }))
    }
}

/// Starts the fake programs of `<home>/bin` and no others.
pub struct Programs {
    bin: String,
    home: String,
}

impl Programs {
    pub fn of(home: &str) -> Self {
        Self {
            bin: format!("{home}/bin"),
            home: home.to_owned(),
        }
    }
}

impl SpawnSync for Programs {
    fn spawn_sync(
        &self,
        command: &str,
        args: &[&str],
        _options: SyncOptions,
    ) -> Result<SyncResult, AppError> {
        #[cfg(unix)]
        let sh = "/bin/sh";
        #[cfg(windows)]
        let sh = win_fakes::sh();
        // On Windows the CLIs are asked for as `<name>.cmd`; the script stands under the name.
        let command = command.strip_suffix(".cmd").unwrap_or(command);
        let out = std::process::Command::new(sh)
            .arg(format!("{}/{command}", self.bin))
            .args(args)
            .env("HOME", &self.home)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        Ok(SyncResult {
            status: out.status.code(),
            stdout: Some(String::from_utf8_lossy(&out.stdout).into_owned()),
            error: None,
        })
    }
}

/// Provider answers by address, and the calls that asked for them.
pub struct Providers {
    /// A part of the address, the status and the body; `404` where no part is in the address.
    pub answers: Vec<(String, f64, String)>,
    /// The address, the method and the key.
    pub called: RefCell<Vec<(String, String, String)>>,
}

impl Fetch for Providers {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let headers = match Headers::from_init(&init.headers) {
            Ok(headers) => headers,
            Err(error) => return settled(Err(error)),
        };
        let units = |value: &str| value.encode_utf16().any(|unit| unit > 255);
        if init.headers.iter().any(|(_, value)| units(value)) {
            return settled(Err(Thrown::type_error("no ByteString")));
        }
        let key = headers
            .get("authorization")
            .or_else(|| headers.get("x-api-key"));
        self.called.borrow_mut().push((
            url.to_owned(),
            init.method.unwrap_or_else(|| "GET".to_owned()),
            key.unwrap_or_default(),
        ));
        let found = self.answers.iter().find(|(part, ..)| url.contains(part));
        let (status, body) = found.map_or((404.0, "{}"), |(_, s, b)| (*s, b.as_str()));
        let mut headers = Headers::new();
        if found.is_some() {
            headers.push("content-type", "application/json");
        }
        settled(Ok(Response::new(status, headers, Some(Once::of(body)))))
    }
}
