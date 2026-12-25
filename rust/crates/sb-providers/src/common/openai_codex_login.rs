//! `common/openai-codex-login.ts`: the official Codex CLI login, driven for the setup wizard.
//! `codex login` runs the browser OAuth flow and writes `~/.codex/auth.json`.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use sb_js::json::{self, Value};
use sb_js::{JsString, number, trim, trim_units};
use sb_rt::{Task, TimerHandle, date_now, set_timeout};

use super::cli_process::{
    LoginChild, LoginEvent, LoginSpawn, LoginSpawnOptions, OutputStream, SpawnSync, SyncOptions,
    SyncStdio, SystemLoginSpawn, SystemSpawnSync, process_platform,
};
use super::host_path::{dirname, join};
use crate::re::{fixed, units};

const CODEX_BIN: &str = "codex";

/// The platform's `codex` launcher: npm installs `codex.cmd` on Windows.
fn codex_bin(platform: &str) -> &'static str {
    if platform == "win32" {
        "codex.cmd"
    } else {
        CODEX_BIN
    }
}

// A URL that whitespace or a quote has ended, so a chunk boundary cannot cut it short.
fixed!(ENDED_URL_RE, r#"https?:\/\/[^\s"'<>]+(?=[\s"'<>])"#, "g");

/// Bounds a runaway stream before the sign-in URL.
const MAX_LOGIN_OUTPUT_CHARS: usize = 16_384;
/// A login attempt is "in flight" for this long before a new one is spawned.
const LOGIN_DEDUP_MS: f64 = 300_000.0;

/// The fallback of the `codex_cli_rs/<version>` User-Agent.
pub const CODEX_CLI_FALLBACK_VERSION: &str = "0.132.0";

thread_local! {
    /// Resolved at most once per process.
    static CACHED_CODEX_CLI_VERSION: RefCell<Option<String>> = const { RefCell::new(None) };
    /// `startedAtMs` of the login in flight.
    static ACTIVE_LOGIN: Cell<Option<f64>> = const { Cell::new(None) };
}

/// The installed Codex CLI version, or [`CODEX_CLI_FALLBACK_VERSION`]; memoized.
pub fn resolve_codex_cli_version(spawn_sync: Option<&dyn SpawnSync>, force: bool) -> String {
    if !force && let Some(cached) = CACHED_CODEX_CLI_VERSION.with_borrow(Clone::clone) {
        return cached;
    }
    let version = read_codex_package_version(spawn_sync.unwrap_or(&SystemSpawnSync))
        .unwrap_or_else(|| CODEX_CLI_FALLBACK_VERSION.to_owned());
    CACHED_CODEX_CLI_VERSION.set(Some(version.clone()));
    version
}

fn read_codex_package_version(spawn_sync: &dyn SpawnSync) -> Option<String> {
    let locator = if cfg!(windows) { "where" } else { "which" };
    let located = spawn_sync
        .spawn_sync(
            locator,
            &[CODEX_BIN],
            SyncOptions {
                stdio: SyncStdio::Pipe,
                utf8: true,
                shell: None,
                timeout: 5000.0,
            },
        )
        .ok()?;
    if located.status != Some(0) {
        return None;
    }
    let stdout = located.stdout?;
    let first = stdout.split('\n').next()?;
    let bin_path = trim(first);
    if bin_path.is_empty() {
        return None;
    }
    // Follow any symlink, then walk up to the package.json that owns the file.
    let real = std::fs::canonicalize(bin_path).ok()?;
    let mut dir = dirname(&real.to_string_lossy());
    for _ in 0..6 {
        let package = join(&[&dir, "package.json"]);
        if Path::new(&package).exists() {
            let bytes = std::fs::read(&package).ok()?;
            let parsed = json::parse(&String::from_utf8_lossy(&bytes)).ok()?;
            return parsed
                .get("version")
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .map(JsString::to_string_lossy);
        }
        let parent = dirname(&dir);
        if parent == dir {
            break;
        }
        dir = parent;
    }
    None
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CodexLoginStart {
    pub started: bool,
    /// The auth URL `codex login` printed, best effort.
    pub url: Option<JsString>,
    pub error: Option<JsString>,
}

/// Whether the `codex` CLI is callable on this machine.
pub fn is_codex_cli_available(spawn_sync: &dyn SpawnSync, platform: &str) -> bool {
    spawn_sync
        .spawn_sync(
            codex_bin(platform),
            &["--version"],
            SyncOptions {
                stdio: SyncStdio::Ignore,
                utf8: false,
                shell: Some(platform == "win32"),
                timeout: 5000.0,
            },
        )
        .is_ok_and(|result| result.status == Some(0))
}

/// Instructions for installing the Codex CLI.
pub fn get_codex_install_hint(platform: &str) -> String {
    let npm = "npm install -g @openai/codex";
    if platform == "darwin" {
        return format!(
            "Codex CLI not found. Install it with `brew install codex` or `{npm}`, then sign in again."
        );
    }
    format!("Codex CLI not found. Install it with `{npm}`, then sign in again.")
}

fn is_loopback_host(hostname: &str) -> bool {
    let host = hostname.strip_prefix('[').unwrap_or(hostname);
    let host = sb_js::to_lower_case(host.strip_suffix(']').unwrap_or(host));
    host == "localhost" || host == "::1" || host == "0.0.0.0" || host.starts_with("127.")
}

/// `new URL(text)`. Node takes an ASCII host as it stands, without decoding its `xn--` labels;
/// `url` refuses one that does not decode, so such a host is read with those labels neutral.
fn parse_url(text: &str) -> Option<url::Url> {
    if let Ok(parsed) = url::Url::parse(text) {
        return Some(parsed);
    }
    let after_scheme = text.split_once(':')?.1.trim_start_matches(['/', '\\']);
    let authority = after_scheme.split(['/', '\\', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    if !host.is_ascii() || !host.to_ascii_lowercase().contains("xn--") {
        return None;
    }
    let neutral = host.to_ascii_lowercase().replace("xn--", "xnzz");
    let parsed = url::Url::parse(&format!("http://{neutral}/")).ok()?;
    // A percent-encoded character that is not ASCII is decoded after all.
    let decoded = parsed.host_str().is_some_and(|host| host.contains("xn--"));
    (!decoded).then_some(parsed)
}

/// The sign-in page in what `codex login` has printed so far: the first ended URL whose host is
/// not a loopback one (codex prints its own callback server first).
fn find_sign_in_url(output: &JsString) -> Option<JsString> {
    let mut re = ENDED_URL_RE.clone();
    re.last_index = 0;
    let text = output.units();
    while let Ok(Some(found)) = re.try_exec(text) {
        let mut candidate = found.group(text, 0)?;
        while let Some((last, rest)) = candidate.split_last()
            && ".,;:!?)]".encode_utf16().any(|c| c == *last)
        {
            candidate = rest;
        }
        if let Some(parsed) = parse_url(&String::from_utf16_lossy(candidate))
            && !is_loopback_host(parsed.host_str().unwrap_or_default())
        {
            return Some(JsString::from_units(candidate.to_vec()));
        }
    }
    None
}

#[derive(Default)]
pub struct StartCodexLoginOptions {
    pub spawn: Option<Rc<dyn LoginSpawn>>,
    pub is_available: Option<Box<dyn FnOnce() -> bool>>,
    /// How long to wait for the auth URL before resolving anyway.
    pub grace_ms: Option<f64>,
    pub now_ms: Option<f64>,
    pub platform: Option<String>,
}

struct Attempt {
    result: Task<CodexLoginStart>,
    child: Option<Rc<dyn LoginChild>>,
    settled: bool,
    listening: bool,
    url: Option<JsString>,
    output: JsString,
    timer: Option<TimerHandle>,
}

/// Marks the attempt settled; `None` when it already was.
fn settle(attempt: &Rc<RefCell<Attempt>>) -> Option<Task<CodexLoginStart>> {
    let mut a = attempt.borrow_mut();
    if a.settled {
        return None;
    }
    a.settled = true;
    if let Some(timer) = a.timer.take() {
        timer.clear();
    }
    Some(a.result.clone())
}

fn finish(attempt: &Rc<RefCell<Attempt>>) {
    let Some(result) = settle(attempt) else {
        return;
    };
    let (child, url) = {
        let mut a = attempt.borrow_mut();
        a.listening = false;
        (a.child.clone(), a.url.clone())
    };
    if let Some(child) = child {
        child.remove_data_listeners(OutputStream::Stdout);
        child.remove_data_listeners(OutputStream::Stderr);
        child.unref();
    }
    result.settle(CodexLoginStart {
        started: true,
        url,
        error: None,
    });
}

/// Rust writes codex's message in pieces, so one chunk can hold half a URL: the output so far is
/// read, not the chunk.
fn on_data(attempt: &Rc<RefCell<Attempt>>, chunk: &[u8]) {
    let found = {
        let mut a = attempt.borrow_mut();
        if !a.listening || a.url.is_some() || a.output.len() >= MAX_LOGIN_OUTPUT_CHARS {
            return;
        }
        let mut output = std::mem::take(&mut a.output).into_units();
        output.extend(units(&String::from_utf8_lossy(chunk)));
        output.truncate(MAX_LOGIN_OUTPUT_CHARS);
        a.output = JsString::from_units(output);
        a.url = find_sign_in_url(&a.output);
        a.url.is_some()
    };
    if found {
        finish(attempt);
    }
}

fn on_error(attempt: &Rc<RefCell<Attempt>>, message: &str) {
    ACTIVE_LOGIN.set(None);
    let Some(result) = settle(attempt) else {
        return;
    };
    result.settle(CodexLoginStart {
        started: false,
        url: None,
        error: Some(js(message)),
    });
}

fn js(text: &str) -> JsString {
    JsString::from_units(units(text))
}

fn on_exit(attempt: &Rc<RefCell<Attempt>>, code: Option<i32>) {
    ACTIVE_LOGIN.set(None);
    let failed = {
        let mut a = attempt.borrow_mut();
        if a.url.is_none() {
            let mut ended = a.output.clone();
            ended.push_str("\n");
            a.url = find_sign_in_url(&ended);
        }
        // A login that failed before it showed a page is not one in progress.
        match code {
            Some(code) if !a.settled && a.url.is_none() && code != 0 => {
                let said = trim_units(a.output.units());
                let error = if said.is_empty() {
                    js(&format!(
                        "codex login exited with code {}",
                        number::number_to_string(f64::from(code))
                    ))
                } else {
                    let from = said.len().saturating_sub(500);
                    JsString::from_units(said.get(from..).unwrap_or_default().to_vec())
                };
                Some(error)
            }
            _ => None,
        }
    };
    let Some(error) = failed else {
        return finish(attempt);
    };
    if let Some(result) = settle(attempt) {
        result.settle(CodexLoginStart {
            started: false,
            url: None,
            error: Some(error),
        });
    }
}

fn resolved(start: CodexLoginStart) -> Task<CodexLoginStart> {
    let task = Task::pending();
    task.settle(start);
    task
}

fn not_started(error: &str) -> Task<CodexLoginStart> {
    resolved(CodexLoginStart {
        started: false,
        url: None,
        error: Some(js(error)),
    })
}

/// Spawns `codex login` detached, at the call, and resolves once the auth URL is captured or the
/// grace window elapses. The child keeps running.
pub fn start_codex_login(options: StartCodexLoginOptions) -> Task<CodexLoginStart> {
    let spawner = options
        .spawn
        .unwrap_or_else(|| Rc::new(SystemLoginSpawn) as Rc<dyn LoginSpawn>);
    let platform = options.platform.unwrap_or_else(process_platform);
    let grace_ms = options.grace_ms.unwrap_or(4000.0);
    let now_ms = options.now_ms.unwrap_or_else(date_now);

    let available = match options.is_available {
        Some(is_available) => is_available(),
        None => is_codex_cli_available(&SystemSpawnSync, &platform),
    };
    if !available {
        return not_started(&get_codex_install_hint(&platform));
    }

    if ACTIVE_LOGIN
        .get()
        .is_some_and(|started| now_ms - started < LOGIN_DEDUP_MS)
    {
        return resolved(CodexLoginStart {
            started: true,
            ..CodexLoginStart::default()
        });
    }

    let attempt = Rc::new(RefCell::new(Attempt {
        result: Task::pending(),
        child: None,
        settled: false,
        listening: true,
        url: None,
        output: JsString::new(),
        timer: None,
    }));
    let heard = attempt.clone();
    let spawned = spawner.spawn(
        codex_bin(&platform),
        &["login"],
        LoginSpawnOptions {
            detached: true,
            shell: platform == "win32",
        },
        Rc::new(move |event| match event {
            LoginEvent::Data(_, chunk) => on_data(&heard, &chunk),
            LoginEvent::Error(message) => on_error(&heard, &message),
            LoginEvent::Exit(code) => on_exit(&heard, code),
        }),
    );
    let result = attempt.borrow().result.clone();
    match spawned {
        Ok(child) => attempt.borrow_mut().child = Some(child),
        Err(error) => {
            ACTIVE_LOGIN.set(None);
            return not_started(&error.message);
        }
    }
    ACTIVE_LOGIN.set(Some(now_ms));
    let at_grace = attempt.clone();
    let timer = set_timeout(grace_ms, move || finish(&at_grace));
    timer.unref();
    attempt.borrow_mut().timer = Some(timer);
    result
}
