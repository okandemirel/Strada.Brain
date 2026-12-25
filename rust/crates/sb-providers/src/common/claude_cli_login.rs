//! `common/claude-cli-login.ts`: the official Claude CLI login, driven for the setup wizard.
//!
//! Two steps: `claude auth login --claudeai` signs the CLI in, `claude setup-token` mints the
//! token Strada takes. The argv is fixed; no user input reaches a shell.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_rt::{Task, TimerHandle, date_now, set_timeout};

use super::cli_process::{
    LoginChild, LoginEvent, LoginSpawn, LoginSpawnOptions, OutputStream, SpawnSync, SyncOptions,
    SyncStdio, SystemLoginSpawn, SystemSpawnSync, process_platform,
};
use crate::re::{fixed, units};

fixed!(AUTH_URL_RE, r#"(https?:\/\/[^\s"']+)"#, "");

/// A login attempt is "in flight" for this long before a new one is spawned.
const LOGIN_DEDUP_MS: f64 = 300_000.0;

/// The platform's `claude` binary name.
fn claude_bin(platform: &str) -> &'static str {
    if platform == "win32" {
        "claude.cmd"
    } else {
        "claude"
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClaudeLoginStart {
    pub started: bool,
    /// The auth URL `claude auth login` printed, best effort.
    pub url: Option<String>,
    pub error: Option<String>,
}

/// Whether the `claude` CLI is callable on this machine.
pub fn is_claude_cli_available(spawn_sync: &dyn SpawnSync, platform: &str) -> bool {
    spawn_sync
        .spawn_sync(
            claude_bin(platform),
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

/// Instructions for installing the Claude CLI.
pub fn get_claude_install_hint(platform: &str) -> String {
    let npm = "npm install -g @anthropic-ai/claude-code";
    if platform == "darwin" {
        return format!(
            "Claude CLI not found. Install it with `brew install claude` or `{npm}`, then sign in again."
        );
    }
    format!("Claude CLI not found. Install it with `{npm}`, then sign in again.")
}

thread_local! {
    /// `startedAtMs` of the login in flight.
    static ACTIVE_LOGIN: Cell<Option<f64>> = const { Cell::new(None) };
}

#[derive(Default)]
pub struct StartClaudeLoginOptions {
    pub spawn: Option<Rc<dyn LoginSpawn>>,
    pub is_available: Option<Box<dyn FnOnce() -> bool>>,
    /// How long to wait for the auth URL before resolving anyway.
    pub grace_ms: Option<f64>,
    pub now_ms: Option<f64>,
    pub platform: Option<String>,
}

struct Attempt {
    result: Task<ClaudeLoginStart>,
    child: Option<Rc<dyn LoginChild>>,
    settled: bool,
    listening: bool,
    url: Option<String>,
    timer: Option<TimerHandle>,
}

fn finish(attempt: &Rc<RefCell<Attempt>>) {
    let (child, url, result) = {
        let mut a = attempt.borrow_mut();
        if a.settled {
            return;
        }
        a.settled = true;
        a.listening = false;
        if let Some(timer) = a.timer.take() {
            timer.clear();
        }
        (a.child.clone(), a.url.clone(), a.result.clone())
    };
    if let Some(child) = child {
        child.remove_data_listeners(OutputStream::Stdout);
        child.remove_data_listeners(OutputStream::Stderr);
        child.unref();
    }
    result.settle(ClaudeLoginStart {
        started: true,
        url,
        error: None,
    });
}

fn on_data(attempt: &Rc<RefCell<Attempt>>, chunk: &[u8]) {
    {
        let a = attempt.borrow();
        if !a.listening || a.url.is_some() {
            return;
        }
    }
    let text = units(&String::from_utf8_lossy(chunk));
    let found = AUTH_URL_RE.clone().try_exec(&text);
    let url = found
        .ok()
        .flatten()
        .and_then(|m| m.group(&text, 1).map(String::from_utf16_lossy));
    if let Some(url) = url {
        attempt.borrow_mut().url = Some(url);
        finish(attempt);
    }
}

fn on_error(attempt: &Rc<RefCell<Attempt>>, message: String) {
    ACTIVE_LOGIN.set(None);
    let result = {
        let mut a = attempt.borrow_mut();
        if a.settled {
            return;
        }
        a.settled = true;
        if let Some(timer) = a.timer.take() {
            timer.clear();
        }
        a.result.clone()
    };
    result.settle(ClaudeLoginStart {
        started: false,
        url: None,
        error: Some(message),
    });
}

fn resolved(start: ClaudeLoginStart) -> Task<ClaudeLoginStart> {
    let task = Task::pending();
    task.settle(start);
    task
}

/// Spawns `claude auth login --claudeai` detached, at the call, and resolves once the auth URL
/// is captured or the grace window elapses. The child keeps running.
pub fn start_claude_login(options: StartClaudeLoginOptions) -> Task<ClaudeLoginStart> {
    let spawner = options
        .spawn
        .unwrap_or_else(|| Rc::new(SystemLoginSpawn) as Rc<dyn LoginSpawn>);
    let platform = options.platform.unwrap_or_else(process_platform);
    let grace_ms = options.grace_ms.unwrap_or(4000.0);
    let now_ms = options.now_ms.unwrap_or_else(date_now);

    let available = match options.is_available {
        Some(is_available) => is_available(),
        None => is_claude_cli_available(&SystemSpawnSync, &platform),
    };
    if !available {
        return resolved(ClaudeLoginStart {
            started: false,
            url: None,
            error: Some(get_claude_install_hint(&platform)),
        });
    }

    if ACTIVE_LOGIN
        .get()
        .is_some_and(|started| now_ms - started < LOGIN_DEDUP_MS)
    {
        return resolved(ClaudeLoginStart {
            started: true,
            ..ClaudeLoginStart::default()
        });
    }

    let attempt = Rc::new(RefCell::new(Attempt {
        result: Task::pending(),
        child: None,
        settled: false,
        listening: true,
        url: None,
        timer: None,
    }));
    let heard = attempt.clone();
    let spawned = spawner.spawn(
        claude_bin(&platform),
        &["auth", "login", "--claudeai"],
        LoginSpawnOptions {
            detached: true,
            shell: platform == "win32",
        },
        Rc::new(move |event| match event {
            LoginEvent::Data(_, chunk) => on_data(&heard, &chunk),
            LoginEvent::Error(message) => on_error(&heard, message),
            LoginEvent::Exit(_) => {
                ACTIVE_LOGIN.set(None);
                finish(&heard);
            }
        }),
    );
    let result = attempt.borrow().result.clone();
    match spawned {
        Ok(child) => attempt.borrow_mut().child = Some(child),
        Err(error) => {
            ACTIVE_LOGIN.set(None);
            return resolved(ClaudeLoginStart {
                started: false,
                url: None,
                error: Some(error.message),
            });
        }
    }
    ACTIVE_LOGIN.set(Some(now_ms));
    let at_grace = attempt.clone();
    let timer = set_timeout(grace_ms, move || finish(&at_grace));
    timer.unref();
    attempt.borrow_mut().timer = Some(timer);
    result
}
