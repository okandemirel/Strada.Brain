//! The whole boot against the original's, recorded by `fixtures/sb-app/W10-BOOT2/record.ts`: a
//! temporary home, an invented project and a provider answered by a local sink; one chat
//! message, then the shutdown. A child of this test binary runs it, with its own environment.

#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]

// A spawn on Windows finds a program, never a script.
#[cfg(windows)]
#[path = "win_fakes/mod.rs"]
mod win_fakes;

use std::cell::RefCell;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use sb_app::core::bootstrap::compose::host::BootHost;
use sb_app::core::bootstrap::compose::product::{HostOptions, product_host};
use sb_app::core::bootstrap::{BootstrapOptions, bootstrap};
use sb_app::core::shutdown_handlers::system::SystemProcess;
use sb_channels::channels::cli::repl::{ProcessSignals, Readline, ReadlineEvents, Terminal};
use sb_js::json::{Value, parse};
use sb_net::net::{Client, Fetch, RequestInit, Response, Thrown};
use sb_replay::TempDir;
use sb_rt::{Task, sleep};

const CHILD: &str = "SB_BOOT2_RUN";
const SINK: &str = "SB_BOOT2_SINK";
const INSTALL: &str = "SB_BOOT2_INSTALL";

fn repository() -> PathBuf {
    sb_log::node_fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")).unwrap()
}

// ── the child ───────────────────────────────────────────────────────────────

/// `fetch` of the recording: every host is the sink.
struct SinkFetch {
    client: Client,
    origin: String,
}

impl Fetch for SinkFetch {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let path = url
            .split_once("://")
            .and_then(|(_, rest)| rest.find('/').map(|at| rest[at..].to_owned()))
            .unwrap_or_else(|| "/".to_owned());
        self.client.fetch(&format!("{}{path}", self.origin), init)
    }
}

#[derive(Default)]
struct Console {
    printed: RefCell<String>,
    events: RefCell<Option<Rc<ReadlineEvents>>>,
}

impl Console {
    fn put(&self, text: &str) {
        self.printed.borrow_mut().push_str(text);
    }
}

struct Lines(Rc<Console>);

impl Readline for Lines {
    fn close(&self) {}
    fn prompt(&self) {
        self.0.put("you> ");
    }
    fn set_prompt(&self, _: &str) {}
}

struct Screen(Rc<Console>);

impl Terminal for Screen {
    fn log(&self, text: &str) {
        self.0.put(&format!("{text}\n"));
    }
    fn error(&self, _: &str) {}
    fn write(&self, text: &str) {
        self.0.put(text);
    }
    fn create_interface(&self, events: ReadlineEvents) -> Rc<dyn Readline> {
        self.0.events.replace(Some(Rc::new(events)));
        Rc::new(Lines(self.0.clone()))
    }
}

struct Unheard;

impl ProcessSignals for Unheard {
    fn sigint_listener_count(&self) -> usize {
        0
    }
    fn emit_sigint(&self) {}
    fn kill_self_with_sigint(&self) {}
}

async fn until(done: impl Fn() -> bool) -> bool {
    for _ in 0..6000 {
        if done() {
            return true;
        }
        sleep(20.0).await;
    }
    false
}

fn host(console: &Rc<Console>) -> BootHost {
    let root = repository().to_str().unwrap().to_owned();
    let env = sb_log::runtime_paths::process_env();
    let mut host = product_host(HostOptions {
        process: Rc::new(SystemProcess::new(env.clone())),
        env,
        module_dir: format!("{root}/src/core"),
        nodehost_script: format!("{root}/rust/crates/sb-nodehost/nodehost/host.mjs"),
        // The framework vault of this system's own tree indexes the install root, and the
        // checkout is large: a folder that only says it is the package.
        install_root: std::env::var(INSTALL).unwrap(),
        cwd: root,
        http: Rc::new(SinkFetch {
            client: Client::global(),
            origin: std::env::var(SINK).unwrap(),
        }),
    })
    .unwrap();
    let screen = console.clone();
    Rc::get_mut(&mut host.channel_host).unwrap().cli = Rc::new(move || {
        (
            Rc::new(Screen(screen.clone())) as Rc<dyn Terminal>,
            Rc::new(Unheard) as Rc<dyn ProcessSignals>,
        )
    });
    host.tool_host.dotnet_available = Rc::new(|| false);
    host
}

/// The log file's lines as the recording holds them.
fn logged(file: &str) -> Vec<(String, String, Option<Value>)> {
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let value = parse(line).ok()?;
            let text = |key: &str| Some(value.as_object()?.get(key)?.as_str()?.to_string_lossy());
            let message = text("message")?;
            // Of the delegation tiers, also what the line carries.
            let carried = message.starts_with("Delegation tier ").then(|| {
                let held = value.as_object()?;
                let mut out = sb_js::json::Object::new();
                for key in ["reason", "source", "spec", "tier"] {
                    if let Some(value) = held.get(key) {
                        out.insert(key, value.clone());
                    }
                }
                Some(Value::Object(out))
            });
            Some((text("level")?, message, carried.flatten()))
        })
        .collect()
}

#[test]
fn the_boot_child() {
    let Ok(run) = std::env::var(CHILD) else {
        return;
    };
    let out = std::env::var("SB_BOOT2_OUT").unwrap();
    let daemon = run == "daemon" || run == "delegation";
    sb_rt::run(async move {
        let env = sb_log::runtime_paths::process_env();
        let config = sb_config::config::config::load_config(Some(&env)).unwrap();
        let log_file = config.log_file.clone();
        let console = Rc::new(Console::default());
        let answered = bootstrap(
            BootstrapOptions {
                channel_type: "cli".to_owned(),
                config,
                daemon_mode: daemon,
                before_channel_connect: None,
                post_setup_bootstrap: None,
            },
            Rc::new(host(&console)),
        )
        .await;
        let mut marks = Vec::new();
        let error = match answered {
            Err(error) => {
                sleep(1000.0).await;
                Some(error.to_string())
            }
            Ok(app) => {
                let has = |message: &str| logged(&log_file).iter().any(|(_, m, _)| m == message);
                until(|| has("Framework knowledge section trimmed to fit the prompt budget")).await;
                sleep(1000.0).await;
                marks.push(logged(&log_file).len());
                let events = console.events.borrow().clone().unwrap();
                (events.line)("What does this project hold?".to_owned());
                until(|| console.printed.borrow().contains("Recorded reply.")).await;
                let mut count = usize::MAX;
                while count != logged(&log_file).len() {
                    count = logged(&log_file).len();
                    sleep(2000.0).await;
                }
                marks.push(count);
                (app.shutdown)().await.unwrap();
                None
            }
        };
        let report = serde_report(&logged(&log_file), &marks, &console.printed.borrow(), error);
        std::fs::write(&out, report).unwrap();
        Ok::<(), String>(())
    })
    .unwrap()
    .unwrap();
}

fn serde_report(
    lines: &[(String, String, Option<Value>)],
    marks: &[usize],
    printed: &str,
    error: Option<String>,
) -> String {
    let mut all: Vec<Value> = lines
        .iter()
        .map(|(level, message, carried)| {
            let line = [Value::from(level.as_str()), Value::from(message.as_str())];
            Value::Array(line.into_iter().chain(carried.clone()).collect())
        })
        .collect();
    for (at, name) in marks.iter().zip(["message", "shutdown"]).rev() {
        all.insert(
            *at,
            Value::Array(vec![Value::from("mark"), Value::from(name)]),
        );
    }
    let mut report = sb_js::json::Object::new();
    report.insert("lines", Value::Array(all));
    report.insert("printed", Value::from(printed));
    if let Some(error) = error {
        report.insert("error", Value::from(error.as_str()));
    }
    sb_js::json::stringify(&Value::Object(report)).unwrap()
}

// ── the parent ──────────────────────────────────────────────────────────────

/// Answers as the recording's `fetch` does, and keeps what was asked.
fn sink() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let calls: Arc<Mutex<Vec<String>>> = Arc::default();
    let kept = calls.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let kept = kept.clone();
            std::thread::spawn(move || answer(stream, &kept));
        }
    });
    (origin, calls)
}

fn answer(mut stream: TcpStream, calls: &Mutex<Vec<String>>) {
    let mut held = Vec::new();
    let mut chunk = [0_u8; 65536];
    loop {
        let Some(end) = held.windows(4).position(|w| w == b"\r\n\r\n") else {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => return,
                Ok(n) => held.extend_from_slice(&chunk[..n]),
            }
            continue;
        };
        let head = String::from_utf8_lossy(&held[..end]).into_owned();
        let length: usize = head
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(n, _)| n.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, v)| v.trim().parse().ok())
            .unwrap_or(0);
        while held.len() < end + 4 + length {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => return,
                Ok(n) => held.extend_from_slice(&chunk[..n]),
            }
        }
        held.drain(..end + 4 + length);
        let mut request = head.split_whitespace();
        let (method, target) = (request.next().unwrap(), request.next().unwrap());
        let path = target.split('?').next().unwrap();
        calls.lock().unwrap().push(format!("{method} {path}"));
        let message = r#"{"role":"assistant","content":"Recorded reply."}"#;
        let body = if path.contains("chat") {
            format!(
                r#"{{"id":"c1","object":"chat.completion","model":"invented-model","choices":[{{"index":0,"message":{message},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":10,"completion_tokens":3,"total_tokens":13}},"message":{message},"done":true}}"#
            )
        } else {
            r#"{"models":[{"name":"invented-model"}],"data":[{"id":"invented-model"}]}"#.to_owned()
        };
        let written = stream.write_all(
            format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        );
        if written.is_err() {
            return;
        }
    }
}

fn recorded(run: &str) -> Value {
    let file = repository().join(format!("rust/fixtures/sb-app/W10-BOOT2/boot-{run}.json"));
    parse(&std::fs::read_to_string(file).unwrap()).unwrap()
}

fn lines_of(value: &Value, home: &str) -> Vec<String> {
    let Some(Value::Array(lines)) = value.as_object().and_then(|o| o.get("lines")) else {
        return Vec::new();
    };
    lines
        .iter()
        .filter_map(|line| match line {
            Value::Array(pair) => {
                let carried = pair
                    .get(2)
                    .map(|carried| format!(" {}", sb_js::json::stringify(carried).unwrap()))
                    .unwrap_or_default();
                Some(mask(
                    &format!(
                        "{} {}{carried}",
                        pair[0].as_str()?.to_string_lossy(),
                        pair[1].as_str()?.to_string_lossy()
                    ),
                    home,
                ))
            }
            _ => None,
        })
        .collect()
}

/// Vault ids carry a hash of the folder they index.
fn mask(text: &str, home: &str) -> String {
    let mut text = text.replace(home, "<home>");
    for kind in ["generic:", "knowledge:"] {
        let mut from = 0;
        while let Some(at) = text[from..].find(kind) {
            let start = from + at + kind.len();
            let hex = text[start..]
                .bytes()
                .take_while(u8::is_ascii_hexdigit)
                .count();
            if hex == 8 {
                text.replace_range(start..start + 8, "<hash>");
            }
            from = start;
        }
    }
    text
}

/// The boot's lines, without those of work that runs beside it: each such line of work is a
/// list of its own.
#[derive(Debug, PartialEq)]
struct Strands {
    boot: Vec<String>,
    /// The provider's start runs beside the memory's.
    provider: Vec<String>,
    /// The vaults open and index beside the boot, each on its own.
    vault_stores: Vec<String>,
    vault_indexes: Vec<String>,
    /// The framework sync is started and not waited for.
    framework: Vec<String>,
}

fn strands(lines: Vec<String>, failed: bool) -> Strands {
    let mut all = Strands {
        boot: Vec::new(),
        provider: Vec::new(),
        vault_stores: Vec::new(),
        vault_indexes: Vec::new(),
        framework: Vec::new(),
    };
    let mut providers_up = false;
    for line in lines {
        providers_up |=
            line.ends_with("ProviderManager initialized with per-chat switching support");
        let provider = [
            "info Provider ready: ollama",
            "info AI provider chain initialized",
            "info AI provider health check passed",
            "info Ollama verified as reachable",
        ];
        if !providers_up && provider.contains(&line.as_str()) {
            all.provider.push(line);
        } else if line.ends_with("no embeddings are computed or stored") {
            all.vault_stores.push(line);
        } else if line.starts_with("info [vault] async init complete for ") {
            all.vault_indexes.push(line);
        } else if line.contains("Framework knowledge")
            || line.contains("Framework Knowledge")
            // What the same sync says when the teardown has closed its store under it. The
            // teardown lasts as long as the index of the checkout it waits for.
            || (failed && line.starts_with("warn Framework sync failed for "))
        {
            // The teardown of a failed boot does not wait for the sync.
            if !failed {
                all.framework.push(line);
            }
        } else if line != "warn [chunker] per-file chunk cap exceeded; truncating" {
            // How large the files of the indexed tree are.
            all.boot.push(line);
        }
    }
    all.vault_stores.sort();
    all.vault_indexes.sort();
    all.vault_indexes.dedup();
    all
}

fn text_of(value: &Value, key: &str) -> Option<String> {
    Some(value.as_object()?.get(key)?.as_str()?.to_string_lossy())
}

/// One boot at a time: a debug build's boot is heavy.
static ONE_BOOT: Mutex<()> = Mutex::new(());

/// The terminal's text without the progress lines a slow turn shows, each between two erasures.
fn settled_text(value: &Value) -> String {
    let printed = text_of(value, "printed").unwrap_or_default();
    printed
        .split("\r\x1b[K")
        .step_by(2)
        .collect::<Vec<_>>()
        .join("")
}

fn asked(value: &Value) -> Vec<String> {
    let Some(Value::Array(calls)) = value.as_object().and_then(|o| o.get("calls")) else {
        return Vec::new();
    };
    calls
        .iter()
        .filter_map(|call| Some(call.as_str()?.to_string_lossy()))
        .collect()
}

fn boots(run: &str) {
    let _one = ONE_BOOT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let home = TempDir::new().unwrap();
    let root = sb_log::node_fs::canonicalize(PathBuf::from(home.path())).unwrap();
    let at = |part: &str| root.join(part).to_str().unwrap().to_owned();
    let project = at("InventedGame");
    std::fs::create_dir_all(format!("{project}/Assets")).unwrap();
    std::fs::create_dir_all(format!("{project}/ProjectSettings")).unwrap();
    std::fs::write(
        format!("{project}/ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.1f1\n",
    )
    .unwrap();
    if run == "failure" {
        std::fs::create_dir_all(at("memory/tasks.db")).unwrap();
    }
    let fakes = at("fakes");
    std::fs::create_dir_all(&fakes).unwrap();
    // The framework sync's clone is answered by an invented package, not by the network.
    let git =
        std::fs::read_to_string(repository().join("rust/fixtures/sb-app/W10-BOOT2/fake-git.sh"))
            .unwrap();
    for name in ["claude", "codex", "gh", "npm", "dotnet", "git"] {
        let fake = format!("{fakes}/{name}");
        let script = if name == "git" {
            git.as_str()
        } else {
            "#!/bin/sh\nexit 1\n"
        };
        std::fs::write(&fake, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let install = at("brain");
    std::fs::create_dir_all(format!("{install}/.git")).unwrap();
    std::fs::write(
        format!("{install}/package.json"),
        std::fs::read(repository().join("package.json")).unwrap(),
    )
    .unwrap();
    #[cfg(windows)]
    win_fakes::lay(Path::new(&fakes));
    let (origin, calls) = sink();
    let path = std::env::join_paths(std::iter::once(PathBuf::from(&fakes)).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();
    let out = at("report.json");
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args(["--exact", "the_boot_child", "--nocapture"])
        // What is named relative to the working folder lands under the temporary home, so no
        // run finds another's stores.
        .current_dir(&root)
        .env_clear()
        .envs(system_root())
        .env("PATH", path)
        .env(CHILD, run)
        .env(SINK, &origin)
        .env(INSTALL, &install)
        .env("SB_BOOT2_OUT", &out)
        .env("HOME", at(""))
        .env("USERPROFILE", at(""))
        .env("STRADA_HOME", at(".strada"))
        .env("TMPDIR", at(""))
        .env("TZ", "UTC")
        .env("LANG", "en_US.UTF-8")
        .env("UNITY_PROJECT_PATH", &project)
        .env("PROVIDER_CHAIN", "ollama")
        .env("OLLAMA_BASE_URL", "http://127.0.0.1:11434")
        .env("OLLAMA_MODEL", "invented-model")
        .env("EMBEDDING_PROVIDER", "ollama")
        .env("RAG_ENABLED", "false")
        .env("DASHBOARD_ENABLED", "false")
        .env("LOG_LEVEL", "info")
        .env("LOG_FILE", at("boot.log"))
        .env("MEMORY_DB_PATH", at("memory"))
        .env("STRADA_VAULT_SELF_ENABLED", "false")
        .env("FRAMEWORK_PROMPT_MAX_CHARS", "2000");
    if run == "delegation" {
        child
            .env("MULTI_AGENT_ENABLED", "true")
            .env("TASK_DELEGATION_ENABLED", "true");
    }
    let ran = child.output().unwrap();
    assert!(
        ran.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    if run != "failure" {
        // What the framework sync cloned is the invented package: nothing came from the network.
        let cloned = root.join(".strada/framework-cache/core/Runtime/Bell60.cs");
        assert!(cloned.exists());
    }
    let ours = parse(&std::fs::read_to_string(&out).unwrap()).unwrap();
    let theirs = recorded(run);
    let home = root.to_str().unwrap();
    let (got, want) = (lines_of(&ours, home), lines_of(&theirs, home));
    if std::env::var_os("SB_BOOT2_KEEP").is_some() {
        let kept = std::env::temp_dir().join(format!("boot2-{run}.txt"));
        std::fs::copy(
            at("boot.log"),
            std::env::temp_dir().join(format!("boot2-{run}.log")),
        )
        .unwrap();
        let calls = calls.lock().unwrap().join("\n");
        std::fs::write(
            kept,
            format!(
                "{}\n---\n{}\n---\n{calls}\n---\n{:?}\n---\n{:?}\n",
                got.join("\n"),
                want.join("\n"),
                text_of(&ours, "printed"),
                text_of(&theirs, "printed")
            ),
        )
        .unwrap();
    }
    let failed = run == "failure";
    let (got, want) = (strands(got, failed), strands(want, failed));
    assert_eq!(got.boot, want.boot);
    assert_eq!(got.provider, want.provider);
    assert_eq!(got.vault_stores, want.vault_stores);
    assert_eq!(got.framework, want.framework);
    // The original's tree of this system is the whole checkout, whose index does not finish
    // before the shutdown.
    for done in &want.vault_indexes {
        assert!(got.vault_indexes.contains(done), "{done}");
    }
    assert_eq!(text_of(&ours, "error"), text_of(&theirs, "error"));
    assert_eq!(settled_text(&ours), settled_text(&theirs));
    assert_eq!(*calls.lock().unwrap(), asked(&theirs));
}

#[test]
fn boots_answers_and_stops_like_the_original() {
    boots("cli");
}

#[test]
fn the_daemon_boots_and_stops_like_the_original() {
    boots("daemon");
}

/// Also what the lines of the delegation tiers carry: an unresolved tier has no `spec` key.
#[test]
fn the_daemon_with_agents_and_delegation_boots_and_stops_like_the_original() {
    boots("delegation");
}

#[test]
fn a_failure_in_the_middle_of_the_boot_tears_down_like_the_original() {
    boots("failure");
}

/// Windows' sockets need this one of the environment that is otherwise cleared.
fn system_root() -> Option<(&'static str, std::ffi::OsString)> {
    let value = std::env::var_os("SystemRoot").filter(|_| cfg!(windows));
    value.map(|value| ("SystemRoot", value))
}
