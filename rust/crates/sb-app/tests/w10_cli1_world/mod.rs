//! Plays one recorded case against the port: the same home, the same fake dashboard (as the
//! scripted `fetch`), the same fake `git`, and the same seeded `learning.db`.

// Two test binaries use this, each some of it.
#![allow(dead_code)]

#[cfg(windows)]
#[path = "../win_fakes/mod.rs"]
mod win_fakes;

use sb_log::node_fs::{set_mode, symlink};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

use sb_app::daemon::daemon_cli::{self, ClientWorld, Interrupt, JobWaitOptions, ProgressStream};
use sb_app::learning::ledger_cli;
use sb_app::metrics::metrics_cli;
use sb_app::skills::skill_cli::{self, SkillCliDeps};
use sb_app::storage_world::StorageWorld;
use sb_config::preset_cli::Console;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_extensions::env::{EnvHost, ProcessEnv};
use sb_extensions::error::SkillError;
use sb_extensions::skills::World;
use sb_extensions::skills::skill_loader::{LoaderWorld, ToolModule, ToolModuleImporter};
use sb_extensions::skills::skill_registry_client::{FetchResponse as Registry, RegistryFetch};
use sb_instance::core::daemon_dashboard_client::{FetchError, FetchInit, FetchLike, FetchResponse};
use sb_instance::core::operator_credential::operator_credential_path;
use sb_js::json::{Object, Value, parse, stringify, stringify_pretty};
use sb_js::{JsString, Regex};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_learning::learning::storage::migrations::MigrationRunner;
use sb_learning::learning::storage::migrations::cross_session_provenance_001::migration_001_cross_session_provenance;
use sb_log::runtime_paths::Env;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_replay::TempDir;
use sb_rt::{AbortController, AbortReason, Task, set_timeout, start};
use sb_sqlite::Db;
use sb_values::cli::Widths;

const PORT: &str = "4100";
const CLOSED: &str = "1999";
const DAY: f64 = 86_400_000.0;
/// The operator token of the recordings' credential.
fn token() -> String {
    "t".repeat(43)
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

fn entries(value: Option<&Value>) -> Vec<(String, Value)> {
    let Some(Value::Object(found)) = value else {
        return Vec::new();
    };
    found
        .iter()
        .map(|(k, v)| (k.to_string_lossy(), v.clone()))
        .collect()
}

fn flag(setup: &Value, name: &str) -> bool {
    setup.get(name) == Some(&Value::Bool(true))
}

fn repository() -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    sb_log::node_fs::canonicalize(root)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

/// `{NOW-3d}` and `{WEEK-1}` as of now.
fn ago(content: &str) -> String {
    let now = sb_rt::date_now();
    let mut days = Regex::new(r"\{NOW-(\d+(?:\.\d+)?)d\}", "g").unwrap();
    let mut out = content.to_owned();
    while let Some(found) = days.exec(&out).unwrap() {
        let group = |i: usize| found.groups[i].clone().unwrap();
        let amount: f64 = group(1).parse().unwrap();
        let at = (now - amount * DAY).round();
        out = out.replacen(&group(0), &sb_js::number::number_to_string(at), 1);
    }
    for weeks in 0..5_u32 {
        let start = ((now / (7.0 * DAY)).floor() - f64::from(weeks)) * 7.0 * DAY;
        out = out.replace(
            &format!("{{WEEK-{weeks}}}"),
            &sb_js::number::number_to_string(start),
        );
    }
    out
}

struct Home {
    home: String,
    port: &'static str,
    credential: String,
    repository: String,
}

impl Home {
    fn fill(&self, content: &str) -> String {
        ago(content)
            .replace("<home>", &self.home)
            .replace("<port>", self.port)
            .replace("<credential>", &self.credential)
    }

    fn clean(&self, content: &str) -> String {
        if cfg!(windows) {
            let named = |content: &str, folder: &str, by: &str| {
                let escaped = folder.replace('\\', r"\\");
                content.replace(&escaped, by).replace(folder, by)
            };
            let content = named(content, &self.credential, "<credential>");
            let content = named(&content, &self.repository, "<repository>");
            let content = named(&content, &self.home, "<home>");
            let content = below_with_slashes(&content, "<repository>");
            return below_with_slashes(&content, "<home>")
                .replace(&format!("127.0.0.1:{}", self.port), "127.0.0.1:<port>");
        }
        content
            .replace(&self.credential, "<credential>")
            .replace(&self.repository, "<repository>")
            .replace(&self.home, "<home>")
            .replace(&format!("127.0.0.1:{}", self.port), "127.0.0.1:<port>")
    }

    fn place(&self, path: &str, content: &str, mode: u32) {
        let full = format!("{}/{path}", self.home);
        fs::create_dir_all(Path::new(&full).parent().unwrap()).unwrap();
        if content == "dir" {
            fs::create_dir_all(&full).unwrap();
        } else if let Some(target) = content.strip_prefix("-> ") {
            symlink(&self.fill(target), &full).unwrap();
        } else {
            fs::write(&full, self.fill(content)).unwrap();
            set_mode(&full, mode).unwrap();
        }
    }
}

/// The fake dashboard: the answers of each route in order, the last one for good.
fn dashboard(
    routes: Option<&Value>,
    port: &'static str,
    log: Rc<RefCell<Vec<Value>>>,
) -> FetchLike {
    let routes: Vec<(String, VecDeque<Value>)> = entries(routes)
        .into_iter()
        .map(|(k, v)| (k, v.as_array().unwrap().to_vec().into()))
        .collect();
    let routes = Rc::new(RefCell::new(routes));
    let serves = !routes.borrow().is_empty() || port == PORT;
    Rc::new(move |url: String, init: FetchInit| {
        let answered = answer(&url, &init, port, serves, &routes, &log);
        start(async move { answered })
    })
}

fn network_error(code: &str) -> FetchError {
    FetchError::Error {
        name: "TypeError".to_owned(),
        message: "fetch failed".to_owned(),
        cause_code: Some(code.to_owned()),
    }
}

type Routes = Rc<RefCell<Vec<(String, VecDeque<Value>)>>>;

fn answer(
    url: &str,
    init: &FetchInit,
    port: &str,
    serves: bool,
    routes: &Routes,
    log: &Rc<RefCell<Vec<Value>>>,
) -> Result<FetchResponse, FetchError> {
    let path = url
        .strip_prefix(&format!("http://127.0.0.1:{port}"))
        .filter(|_| serves);
    let Some(path) = path else {
        return Err(network_error("ECONNREFUSED"));
    };
    let header = |wanted: &str| {
        init.headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
            .map_or(Value::Null, |(_, value)| Value::String(value.clone()))
    };
    let key = format!("{} {path}", init.method);
    log.borrow_mut().push(Value::Array(vec![
        key.as_str().into(),
        header("authorization"),
        header("x-strada-operator-token"),
        header("content-type"),
        init.body.clone().unwrap_or_default().into(),
    ]));
    let mut routes = routes.borrow_mut();
    let found = routes.iter_mut().find(|(route, _)| *route == key);
    let answer = match found {
        Some((_, answers)) if answers.len() > 1 => answers.pop_front().unwrap(),
        Some((_, answers)) => answers.front().unwrap().clone(),
        None => parse(r#"{"status":404,"body":{"error":"not found"}}"#).unwrap(),
    };
    if flag(&answer, "drop") {
        return Err(network_error("UND_ERR_SOCKET"));
    }
    let status = answer
        .get("status")
        .and_then(Value::as_number)
        .unwrap_or(200.0);
    let body = match answer.get("body") {
        Some(Value::String(text)) => text.to_string_lossy(),
        Some(value) => stringify(value).unwrap(),
        None => String::new(),
    };
    Ok(FetchResponse {
        ok: (200.0..300.0).contains(&status),
        status,
        text: Rc::new(move || {
            let body = body.clone();
            start(async move { Ok(body) })
        }),
    })
}

/// Presses Ctrl-C once the job has been looked at `wanted` times.
fn raise_after_looks(wanted: usize, log: Rc<RefCell<Vec<Value>>>) {
    drop(set_timeout(1.0, move || {
        if looks(&log) >= wanted {
            // SAFETY: the command has its own handler installed while it waits.
            #[allow(unsafe_code)]
            unsafe {
                libc::raise(libc::SIGINT);
            }
        } else {
            raise_after_looks(wanted, log);
        }
    }));
}

fn looks(log: &RefCell<Vec<Value>>) -> usize {
    log.borrow()
        .iter()
        .filter_map(Value::as_array)
        .filter(|line| text(&line[0]).starts_with("GET "))
        .count()
}

/// Ctrl-C once the job has been looked at `wanted` times.
fn after_looks(controller: AbortController, wanted: usize, log: Rc<RefCell<Vec<Value>>>) {
    drop(set_timeout(1.0, move || {
        if looks(&log) >= wanted {
            controller.abort(AbortReason::Aborted);
        } else {
            after_looks(controller, wanted, log);
        }
    }));
}

/// The progress stream of a case that captures it.
struct Captured {
    tty: bool,
    writes: RefCell<Vec<String>>,
}

impl ProgressStream for Captured {
    fn is_tty(&self) -> bool {
        self.tty
    }

    fn write(&self, text: &str) {
        self.writes.borrow_mut().push(text.to_owned());
    }
}

struct NoModules;

impl ToolModuleImporter for NoModules {
    fn import(&self, _entry_path: &str, _nonce: u64) -> Task<Result<ToolModule, SkillError>> {
        start(async {
            Ok(ToolModule {
                default: None::<Vec<Rc<dyn ITool>>>,
                tools: None,
            })
        })
    }
}

struct Catalogue(Option<Value>);

impl RegistryFetch for Catalogue {
    fn fetch(&self, _url: &str, _timeout_ms: f64) -> Task<Result<Registry, String>> {
        let found = self.0.as_ref().map(|r| Registry {
            status: r.get("status").and_then(Value::as_number).unwrap() as u16,
            status_text: text(r.get("statusText").unwrap()),
            body: text(r.get("body").unwrap()).into_bytes(),
        });
        start(async move { found.ok_or_else(|| "fetch failed".to_owned()) })
    }
}

/// The original's `learning.db` with the case's rows: made by the ported stores.
fn seed(db_path: &str, setup: &Value, home: &str) {
    fs::create_dir_all(Path::new(db_path).parent().unwrap()).unwrap();
    let learning =
        LearningStorage::with_strada_home(Db::spawn().unwrap(), db_path, home.to_owned());
    learning.initialize().unwrap();
    if flag(setup, "migrated") {
        let (db, handle) = learning.get_database().unwrap();
        MigrationRunner::new(db, handle, db_path.to_owned())
            .run(vec![migration_001_cross_session_provenance()])
            .unwrap();
    }
    learning.close().unwrap();
    let metrics =
        MetricsStorage::new(Db::spawn().unwrap(), db_path).with_strada_home(home.to_owned());
    metrics.initialize().unwrap();
    metrics.close().unwrap();
    let db = sb_sqlite::Connection::open(db_path).unwrap();
    for sql in setup
        .get("seed")
        .and_then(Value::as_array)
        .unwrap_or_default()
    {
        sb_sqlite::exec(&db, &ago(&text(sql))).unwrap();
    }
}

fn queried(db_path: &str, queries: &[Value]) -> Value {
    let db = sb_sqlite::Connection::open(db_path).unwrap();
    queries
        .iter()
        .map(|sql| {
            let rows = sb_sqlite::all(&db, &text(sql), &[]).unwrap();
            Value::Array(rows.into_iter().map(Value::Object).collect())
        })
        .collect::<Vec<_>>()
        .into()
}

/// The paths below `mark` with the recording's separator, where `path.join` gave them `\`,
/// written as it is or as JSON text escapes it.
fn below_with_slashes(text: &str, mark: &str) -> String {
    let mut parts = text.split(mark);
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let end =
            part.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '|' | ')' | ','));
        let (path, rest) = end.map_or((part, ""), |end| part.split_at(end));
        out.push_str(mark);
        out.push_str(&path.replace(r"\\", "/").replace('\\', "/"));
        out.push_str(rest);
    }
    out
}

/// What moves with the clock or the machine, in a recorded and in a replayed result alike.
fn normalized(result: &Value, timed: bool) -> String {
    let mut out = stringify_pretty(result, "  ").unwrap();
    let mut replace = |pattern: &str, with: &str| {
        let mut re = Regex::new(pattern, "g").unwrap();
        out = re.replace(&out, with).unwrap();
    };
    // The time a progress line says it has waited.
    replace(r"\([0-9][^;()]*; Ctrl-C", "(<t>; Ctrl-C");
    // How long an agent has been up, which counts from a fixed start.
    // The column is padded to its width, which the figure decides.
    replace(r"\b\d+d \d+h\b *", "<up>");
    replace(r#"uptimeMs\\": \d+"#, r#"uptimeMs\": <ms>"#);
    if timed {
        replace(r"\b1[789]\d{11}\b", "<now>");
        replace(
            r"\b20(2[6-9]|[3-9]\d)-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+Z)?",
            "<time>",
        );
        replace(
            r#"((?:msWrongAndStillInEffect|msFromFirstNegativeTo\w+)\\": |since\\": -)\d+"#,
            "$1<ms>",
        );
        replace(
            r"since (?:1\d{3}|-\d{6})-\d\d-\d\dT[\d:.]+Z( \(last|\))",
            "since <time>$1",
        );
        replace(r"for \d+\.\d days", "for <days> days");
        // To a retirement made just now, from evidence of a fixed time.
        replace(
            r"((?:to the retirement|every carrier stopped\)): )\d+\.\d days",
            "$1<days> days",
        );
    }
    out
}

/// The result of the case as the port gives it; the recorded one where they differ only in
/// what [`normalized`] takes out.
pub fn run(setup: &Value, expected: &Value) -> Value {
    let result = observe(setup, |_| {});
    compared(setup, expected, result)
}

/// Runs one case and says what it did; `inspect` sees the home before it goes.
pub fn observe(setup: &Value, inspect: impl FnOnce(&str)) -> Value {
    // A command reads its configuration from the working directory, which the process has one of.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let repository = repository();
    let made = TempDir::new().unwrap();
    let home_path = sb_log::node_fs::canonicalize(made.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let routes = setup.get("dashboard");
    let closed = routes.and_then(Value::as_str).is_some();
    let port = if closed || routes.is_none() {
        CLOSED
    } else {
        PORT
    };
    let config_root = format!("{home_path}/.strada");
    let home = Home {
        credential: operator_credential_path(&config_root, &repository),
        home: home_path.clone(),
        port,
        repository: repository.clone(),
    };
    let scratch = TempDir::new().unwrap();
    fs::create_dir_all(&config_root).unwrap();
    fs::create_dir_all(format!("{home_path}/unity/Assets")).unwrap();
    fs::create_dir_all(format!("{home_path}/bin")).unwrap();

    let extra = setup.get("env");
    if extra != Some(&Value::Null) {
        let dashboard = if routes.is_some() {
            format!("DASHBOARD_ENABLED=true\nDASHBOARD_PORT={port}\n")
        } else {
            String::new()
        };
        let more = extra.map(text).unwrap_or_default();
        let dotenv = format!(
            "ANTHROPIC_API_KEY=made-up-key\nUNITY_PROJECT_PATH=<home>/unity\n{dashboard}{more}"
        );
        home.place(".strada/.env", &dotenv, 0o600);
    }
    for (path, content) in entries(setup.get("files")) {
        home.place(&path, &text(&content), 0o644);
    }
    for (path, content) in entries(setup.get("programs")) {
        home.place(&path, &text(&content), 0o755);
        // A spawn on Windows finds a program, never a script.
        #[cfg(windows)]
        win_fakes::beside(Path::new(&format!("{home_path}/{path}")));
    }
    if let Some(credential) = setup.get("credential").map(text) {
        let content = if credential == "ok" {
            format!(
                "{{\"baseUrl\":\"http://127.0.0.1:<port>\",\"pid\":4242,\"token\":\"{}\"}}\n",
                token()
            )
        } else {
            credential
        };
        fs::create_dir_all(Path::new(&home.credential).parent().unwrap()).unwrap();
        if content == "dir" {
            fs::create_dir(&home.credential).unwrap();
        } else {
            fs::write(&home.credential, home.fill(&content)).unwrap();
        }
    }
    let db_path = format!("{config_root}/.strada-memory/learning.db");
    if setup.get("seed").is_some() || setup.get("queries").is_some() {
        let (path, setup, root) = (db_path.clone(), setup.clone(), config_root.clone());
        sb_rt::run(async move { seed(&path, &setup, &root) }).unwrap();
    }

    // `process.env` with the `.env` laid over it.
    let mut env: Env = [
        ("PATH", format!("{home_path}/bin:/usr/bin:/bin")),
        ("HOME", home_path.clone()),
        ("TMPDIR", scratch.path()),
        ("TZ", "UTC".to_owned()),
        ("LANG", "en_US.UTF-8".to_owned()),
        ("STRADA_SOURCE_CHECKOUT", "false".to_owned()),
        ("STRADA_LAUNCH_CWD", home_path.clone()),
        ("STRADA_INSTALL_ROOT", repository.clone()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    // `os.homedir()` and the state root of a packaged install, as Windows reads them.
    if cfg!(windows) {
        env.insert("USERPROFILE".to_owned(), home_path.clone());
        env.insert("LOCALAPPDATA".to_owned(), home_path.clone());
        env.insert("STRADA_HOME".to_owned(), format!("{home_path}/.strada"));
        if let Some(root) = std::env::var_os("SystemRoot") {
            env.insert("SystemRoot".to_owned(), root.to_string_lossy().into_owned());
        }
    }
    // The same folders as Windows writes a PATH: the stand-ins, then git.
    #[cfg(windows)]
    {
        let path = std::env::var_os("PATH").unwrap();
        let git = std::env::split_paths(&path).find(|dir| dir.join("git.exe").is_file());
        let bin = std::path::PathBuf::from(sb_js::path::join(&[&home_path, "bin"]));
        let path = std::env::join_paths(std::iter::once(bin).chain(git)).unwrap();
        env.insert("PATH".to_owned(), path.into_string().unwrap());
    }
    for (key, value) in entries(setup.get("processEnv")) {
        env.insert(key, home.fill(&text(&value)));
    }
    if let Ok(dotenv) = fs::read_to_string(format!("{config_root}/.env")) {
        for (key, value) in sb_config::dotenv::parse(&dotenv).unwrap().iter() {
            let value = value.as_str().map(JsString::to_string_lossy).unwrap();
            env.entry(key.to_string_lossy()).or_insert(value);
        }
    }
    std::env::set_current_dir(&config_root).unwrap();
    sb_config::config::config::reset_config_cache();

    let argv: Vec<String> = setup
        .get("argv")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(|a| home.fill(&text(a)))
        .collect();
    let widths = Widths {
        stdout: setup
            .get("columns")
            .and_then(Value::as_number)
            .map(|w| w as u16),
        stderr: setup
            .get("errColumns")
            .and_then(Value::as_number)
            .map(|w| w as u16),
    };
    let before: Vec<Vec<String>> = setup
        .get("before")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .map(|argv| {
            let argv = argv.as_array().unwrap();
            argv.iter().map(|a| home.fill(&text(a))).collect()
        })
        .collect();
    // `progress`, where the case captures the indicator; how often Ctrl-C was let go.
    let progress = setup.get("progressTty").map(|tty| {
        Rc::new(Captured {
            tty: *tty == Value::Bool(true),
            writes: RefCell::default(),
        })
    });
    let captured = progress.clone();
    let disposed = Rc::new(Cell::new(0_u32));
    let disposals = disposed.clone();
    let log = Rc::new(RefCell::new(Vec::new()));
    let fetch = dashboard(routes, port, log.clone());
    let interrupted = flag(setup, "interrupt");
    let looks = setup
        .get("interruptAfterLooks")
        .and_then(Value::as_number)
        .map(|n| (n as usize, log.clone()));
    // A real SIGINT to this process once the job has been looked at so often.
    let raise = setup
        .get("raiseAfterLooks")
        .and_then(Value::as_number)
        .map(|n| (n as usize, log.clone()));
    let registry = setup.get("registry").cloned();
    let group = argv.first().cloned().unwrap();
    let rest = argv[1..].to_vec();
    let world_home = home_path.clone();
    let root = repository.clone();
    let program_env = env.clone();

    let (code, stdout, stderr) = sb_rt::run(async move {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = {
            let mut console = Console::new(&mut out, &mut err);
            let storage = StorageWorld {
                env: &program_env,
                home: &world_home,
            };
            match group.as_str() {
                "daemon" => {
                    let job_wait = JobWaitOptions {
                        progress: captured.map(|c| c as Rc<dyn ProgressStream>),
                        poll_interval_ms: Some(if interrupted { 60_000.0 } else { 1.0 }),
                        interrupt: (interrupted || looks.is_some()).then(|| {
                            let looks = looks.clone();
                            let disposals = disposals.clone();
                            Rc::new(move || {
                                let controller = AbortController::new();
                                let signal = controller.signal().clone();
                                match looks.clone() {
                                    Some((wanted, log)) => after_looks(controller, wanted, log),
                                    None => drop(set_timeout(1.0, move || {
                                        controller.abort(AbortReason::Aborted)
                                    })),
                                }
                                let disposals = disposals.clone();
                                Interrupt {
                                    signal,
                                    dispose: Box::new(move || disposals.set(disposals.get() + 1)),
                                }
                            }) as Rc<dyn Fn() -> Interrupt>
                        }),
                    };
                    let deps = daemon_cli::client_deps(
                        ClientWorld {
                            env: program_env.clone(),
                            home: world_home.clone(),
                            config_root: format!("{world_home}/.strada"),
                            install_root: root.clone(),
                            fetch,
                        },
                        job_wait,
                    );
                    if let Some((wanted, log)) = raise {
                        raise_after_looks(wanted, log);
                    }
                    daemon_cli::run(&rest, widths, &mut console, &deps).await
                }
                "learning" => ledger_cli::run(&rest, widths, &mut console, &storage),
                "metrics" => metrics_cli::run_metrics(&rest, widths, &mut console, &storage),
                "cross-session" => {
                    metrics_cli::run_cross_session(&rest, widths, &mut console, &storage)
                }
                "skill" => {
                    let env = ProcessEnv::from_entries(
                        program_env
                            .iter()
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect(),
                    );
                    let deps = SkillCliDeps {
                        loader: LoaderWorld {
                            world: World {
                                host: EnvHost::system(env.clone()),
                                env,
                                db: Db::spawn().unwrap(),
                            },
                            bundled_dir: format!("{root}/src/skills/bundled"),
                            importer: Rc::new(NoModules),
                        },
                        fetch: Rc::new(Catalogue(registry)),
                    };
                    for argv in &before {
                        let (mut out, mut err) = (Vec::new(), Vec::new());
                        let mut unseen = Console::new(&mut out, &mut err);
                        skill_cli::run(&argv[1..], widths, &mut unseen, &deps).await;
                    }
                    skill_cli::run(&rest, widths, &mut console, &deps).await
                }
                other => panic!("no command {other}"),
            }
        };
        (code, out, err)
    })
    .unwrap();

    let said = |bytes: Vec<u8>| Value::from(home.clean(&String::from_utf8_lossy(&bytes)));
    let mut result = Object::new();
    result.insert("stdout", said(stdout));
    result.insert("stderr", said(stderr));
    result.insert("code", f64::from(code));
    let requests: Vec<Value> = log
        .borrow()
        .iter()
        .map(|line| parse(&home.clean(&stringify(line).unwrap())).unwrap())
        .collect();
    result.insert("requests", requests);
    if let Some(queries) = setup.get("queries").and_then(Value::as_array) {
        result.insert("queried", queried(&db_path, queries));
    }
    if let Some(shows) = setup.get("shows").and_then(Value::as_array) {
        let shown: Vec<Value> = shows
            .iter()
            .map(|path| {
                let path = format!("{home_path}/{}", text(path));
                match fs::read(&path) {
                    Ok(bytes) => home.clean(&String::from_utf8_lossy(&bytes)).into(),
                    // Windows refuses to read a folder as a file is refused.
                    Err(_) if Path::new(&path).is_dir() => "dir".into(),
                    Err(_) => Value::Null,
                }
            })
            .collect();
        result.insert("shown", shown);
    }
    if let Some(progress) = &progress {
        let writes: Vec<Value> = progress
            .writes
            .borrow()
            .iter()
            .map(|w| Value::from(w.as_str()))
            .collect();
        result.insert("progress", writes);
        result.insert("disposed", f64::from(disposed.get()));
    }
    inspect(&home_path);
    Value::Object(result)
}

fn compared(setup: &Value, expected: &Value, result: Value) -> Value {
    let argv = setup.get("argv").and_then(Value::as_array).unwrap();
    let timed = argv.first().is_some_and(|c| text(c) != "daemon");
    if normalized(&result, timed) == normalized(expected, timed) {
        expected.clone()
    } else {
        if std::env::var_os("SB_DUMP").is_some() {
            eprintln!(
                "@@ {}",
                setup
                    .get("argv")
                    .map(|a| stringify(a).unwrap())
                    .unwrap_or_default()
            );
            for key in ["stdout", "stderr", "code", "requests", "queried", "shown"] {
                let show = |v: &Value| {
                    v.get(key)
                        .map_or_else(String::new, |v| stringify(v).unwrap())
                };
                let (want, got) = (show(expected), show(&result));
                if normalized(&Value::from(want.as_str()), timed)
                    != normalized(&Value::from(got.as_str()), timed)
                {
                    let (want, got) = (
                        normalized(&Value::from(want.as_str()), timed),
                        normalized(&Value::from(got.as_str()), timed),
                    );
                    let at = want
                        .chars()
                        .zip(got.chars())
                        .take_while(|(a, b)| a == b)
                        .count();
                    let cut = |t: &str| {
                        t.chars()
                            .skip(at.saturating_sub(40))
                            .take(200)
                            .collect::<String>()
                    };
                    eprintln!(
                        "  {key}@{at}\n   want {}\n   got  {}",
                        cut(&want),
                        cut(&got)
                    );
                }
            }
        }
        result
    }
}
