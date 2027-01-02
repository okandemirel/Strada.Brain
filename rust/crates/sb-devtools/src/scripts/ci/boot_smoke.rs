//! `scripts/ci/boot-smoke.mjs`: starts the built program in a throwaway home with a stub
//! Ollama, waits for `/health`, sends `SIGTERM` and expects a clean exit.

use std::cell::RefCell;
use std::fs;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use sb_js::json::Value;
use sb_log::runtime_paths::Env;
use sb_net::net::{Client, Fetch, RequestInit, Response};
use sb_replay::sink::{Reply, Sink};
use sb_rt::AbortSignal;

use crate::scripts::support;

/// The checkout the script belongs to: what it boots when nothing else is named.
pub struct Checkout {
    pub repo_root: String,
    /// The `strada` binary.
    pub binary: String,
}

struct Daemon {
    child: Child,
    output: Arc<Mutex<Vec<String>>>,
    readers: Vec<JoinHandle<()>>,
    exited: Option<(Option<i32>, Option<String>)>,
    /// The daemon was ended by this run: Windows reports a number, Node the signal it sent.
    #[cfg(not(unix))]
    killed: bool,
}

impl Daemon {
    fn keep(
        output: &Arc<Mutex<Vec<String>>>,
        mut from: impl Read + Send + 'static,
    ) -> JoinHandle<()> {
        let output = Arc::clone(output);
        std::thread::spawn(move || {
            let mut chunk = [0_u8; 65536];
            loop {
                let n = match from.read(&mut chunk) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => n,
                };
                let text = String::from_utf8_lossy(chunk.get(..n).unwrap_or_default()).into_owned();
                let mut output = output.lock().unwrap_or_else(PoisonError::into_inner);
                output.push(text);
                while output.iter().map(|c| sb_js::len16(c)).sum::<usize>() > 20_000 {
                    output.remove(0);
                }
            }
        })
    }

    fn poll(&mut self) -> Option<&(Option<i32>, Option<String>)> {
        if self.exited.is_none()
            && let Ok(Some(status)) = self.child.try_wait()
        {
            self.exited = Some(support::exit_of(status));
            #[cfg(not(unix))]
            if self.killed {
                self.exited = Some((None, Some("SIGTERM".to_owned())));
            }
        }
        self.exited.as_ref()
    }

    fn tail(&mut self) -> String {
        // What an ended child wrote is read to its end before it is printed.
        if self.exited.is_some() {
            let started = std::time::Instant::now();
            while !self.readers.iter().all(JoinHandle::is_finished)
                && started.elapsed().as_millis() < 500
            {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        let output = self.output.lock().unwrap_or_else(PoisonError::into_inner);
        support::last_units(&output.concat(), 8000).to_string_lossy()
    }
}

/// `${x}` of a property of the health body.
fn shown(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_owned(),
        Some(value) => sb_js::template_string(value, &mut sb_js::DepthGuard::new(512))
            .unwrap_or_else(|e| e.message),
    }
}

async fn get_health(client: &Client, url: &str, timeout_ms: f64) -> Option<Response> {
    let signal = AbortSignal::timeout(timeout_ms).ok()?;
    let init = RequestInit {
        method: None,
        headers: Vec::new(),
        body: None,
        signal: Some(signal),
        manual_redirect: false,
    };
    client.fetch(url, init).await.ok()
}

/// What the script prints, and where.
pub trait Console {
    fn log(&self, text: &str);
    fn error(&self, text: &str);
}

async fn smoke(env: Env, checkout: Checkout, console: Rc<dyn Console>) -> Result<u8, String> {
    let named = env.get("BOOT_SMOKE_ENTRY").cloned();
    let mut entry = named.clone().unwrap_or_else(|| checkout.binary.clone());
    // The binary runs the built `dist/`, so the default boot needs both.
    let dist = sb_js::path::join(&[&checkout.repo_root, "dist", "index.js"]);
    let missing = if !support::exists(&entry) {
        Some(entry.clone())
    } else if named.is_none() && !support::exists(&dist) {
        Some(dist)
    } else {
        None
    };
    if let Some(missing) = missing {
        console.error(&if named.is_some_and(|n| !n.is_empty()) {
            format!("boot-smoke: BOOT_SMOKE_ENTRY {missing} does not exist")
        } else {
            format!("boot-smoke: {missing} missing — run `npm run build` first")
        });
        return Ok(2);
    }

    let number = |name: &str, default: f64| {
        env.get(name)
            .map_or(default, |v| sb_js::number::to_number(v))
    };
    let timeout_s = number("BOOT_SMOKE_TIMEOUT_S", 120.0);
    let port = number("BOOT_SMOKE_PORT", 3910.0);
    let text = sb_js::number::number_to_string;
    let dashboard_port = port + 1.0;

    let root = support::make_temp(&env, "strada-boot-smoke-")?;
    let home = env
        .get("BOOT_SMOKE_HOME")
        .cloned()
        .unwrap_or_else(|| sb_js::path::join(&[&root, "home"]));
    let install_root = env
        .get("BOOT_SMOKE_INSTALL_ROOT")
        .cloned()
        .unwrap_or_else(|| sb_js::path::join(&[&root, "install"]));
    let unity = sb_js::path::join(&[&root, "UnityProject"]);
    for dir in [
        home.clone(),
        install_root.clone(),
        sb_js::path::join(&[&unity, "Assets"]),
        sb_js::path::join(&[&unity, "ProjectSettings"]),
    ] {
        support::make_dirs(&dir)?;
    }
    // Only the tree this run created is its to delete: an overridden home or install root
    // carries what the next acceptance scenario reads.
    let cleanup = || support::remove_all(&root);
    let version = sb_js::path::join(&[&unity, "ProjectSettings", "ProjectVersion.txt"]);
    fs::write(&version, "m_EditorVersion: 6000.0.0f1\n")
        .map_err(|e| support::fs_error(&e, "open", &version))?;

    if named.is_none() {
        let into = sb_js::path::join(&[&root, "app"]);
        entry = support::stage_install(&checkout.repo_root, &checkout.binary, &into)?;
    }

    // Stub Ollama: a reachable endpoint with no models is the smallest honest provider.
    let ollama = Sink::start(Box::new(|request| {
        Some(if request.target == "/api/tags" {
            Reply::json(200, r#"{"models":[]}"#)
        } else {
            Reply {
                status: 404,
                headers: Vec::new(),
                body: sb_replay::sink::Body::Whole(Vec::new()),
            }
        })
    }))
    .map_err(|e| e.to_string())?;

    let mut child_env: Vec<(String, String)> = vec![
        ("PATH".into(), env.get("PATH").cloned().unwrap_or_default()),
        ("HOME".into(), home.clone()),
        ("USERPROFILE".into(), home.clone()),
        ("STRADA_HOME".into(), sb_js::path::join(&[&home, ".strada"])),
        ("STRADA_INSTALL_ROOT".into(), install_root.clone()),
        ("STRADA_SOURCE_CHECKOUT".into(), "false".into()),
        (
            "MEMORY_DB_PATH".into(),
            sb_js::path::join(&[&home, ".strada", "memory"]),
        ),
        ("UNITY_PROJECT_PATH".into(), unity.clone()),
        ("PROVIDER_CHAIN".into(), "ollama".into()),
        ("OLLAMA_BASE_URL".into(), ollama.origin()),
        ("WEB_CHANNEL_PORT".into(), text(port)),
        ("DASHBOARD_PORT".into(), text(dashboard_port)),
        ("STRADA_AUTO_UPDATE".into(), "false".into()),
        ("AUTO_UPDATE_ENABLED".into(), "false".into()),
        ("LOG_LEVEL".into(), "info".into()),
        ("NODE_ENV".into(), "production".into()),
        ("CI".into(), "1".into()),
    ];
    if named.is_none() {
        // The source launcher would rebuild a stale `dist/` before it started the program.
        child_env.push(("STRADA_SKIP_STALE_REBUILD".into(), "1".into()));
    }
    let program = support::is_program(&entry);
    // Where the binary finds the Node it hands the command to.
    if let Some(node) = env.get("STRADA_NODE_PATH").filter(|_| program) {
        child_env.push(("STRADA_NODE_PATH".into(), node.clone()));
    }

    // Nothing may already answer on the port: a stale daemon's /health would pass.
    let client = Client::global();
    let health_url = format!("http://127.0.0.1:{}/health", text(port));
    if let Some(pre) = get_health(&client, &health_url, 1500.0).await {
        console.error(&format!(
            "boot-smoke FAILED: something already answers on port {} (HTTP {}) — pick another BOOT_SMOKE_PORT",
            text(port),
            text(pre.status)
        ));
        cleanup();
        return Ok(1);
    }

    let mut command = if program {
        Command::new(&entry)
    } else {
        let mut command = Command::new(support::node_program(&env));
        command.arg(&entry);
        command
    };
    let mut child = command
        .args(["start", "--channel", "web"])
        .current_dir(&install_root)
        .env_clear()
        .envs(support::node_child_env(child_env))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn {entry}: {}", sb_log::node_fs::reason(&e)))?;
    let output = Arc::new(Mutex::new(Vec::new()));
    let mut readers = Vec::new();
    if let Some(out) = child.stdout.take() {
        readers.push(Daemon::keep(&output, out));
    }
    if let Some(err) = child.stderr.take() {
        readers.push(Daemon::keep(&output, err));
    }
    let daemon = Rc::new(RefCell::new(Daemon {
        child,
        output,
        readers,
        exited: None,
        #[cfg(not(unix))]
        killed: false,
    }));

    let fail = |why: &str| {
        let mut daemon = daemon.borrow_mut();
        console.error(&format!("boot-smoke FAILED: {why}"));
        console.error("--- daemon output (tail) ---");
        console.error(&daemon.tail());
        if daemon.exited.is_none() {
            let _ = daemon.child.kill();
        }
        cleanup();
        Ok(1)
    };

    let started = sb_rt::date_now();
    let seconds = |since: f64| {
        sb_js::number::to_fixed((sb_rt::date_now() - since) / 1000.0, 1).unwrap_or_default()
    };
    let deadline = sb_rt::date_now() + timeout_s * 1000.0;
    let mut why = None;
    let mut health = None;
    while sb_rt::date_now() < deadline {
        if let Some((code, signal)) = daemon.borrow_mut().poll() {
            why = Some(format!(
                "daemon exited before health (code {}, signal {})",
                support::or_null(code.as_ref()),
                support::or_null(signal.as_ref())
            ));
            break;
        }
        if let Some(response) = get_health(&client, &health_url, 2000.0).await
            && response.ok()
            && let Ok(body) = response.text().await
            && let Ok(body) = sb_js::json::parse(&body)
            && body
                .get("status")
                .and_then(Value::as_str)
                .is_some_and(|s| s.to_string_lossy() == "ok")
        {
            health = Some(body);
            break;
        }
        sb_rt::sleep(1000.0).await;
    }
    let Some(health) = health else {
        let why = why.unwrap_or_else(|| format!("no ok /health within {} s", text(timeout_s)));
        return fail(&why);
    };
    let uptime = health
        .get("uptime")
        .and_then(Value::as_number)
        .and_then(|n| sb_js::number::to_fixed(n, 1).ok())
        .unwrap_or_else(|| "undefined".to_owned());
    console.log(&format!(
        "boot-smoke: /health ok after {} s (uptime {uptime} s, clients {})",
        seconds(started),
        shown(health.get("clients"))
    ));

    #[cfg(unix)]
    if daemon.borrow_mut().poll().is_none() {
        support::send_signal(daemon.borrow().child.id(), libc::SIGTERM);
    }
    #[cfg(not(unix))]
    {
        let mut daemon = daemon.borrow_mut();
        if daemon.poll().is_none() {
            daemon.killed = daemon.child.kill().is_ok();
        }
    }
    let shutdown = sb_rt::date_now() + 30_000.0;
    while daemon.borrow_mut().poll().is_none() && sb_rt::date_now() < shutdown {
        sb_rt::sleep(250.0).await;
    }
    let exited = daemon.borrow().exited.clone();
    let Some((code, signal)) = exited else {
        return fail("daemon did not exit within 30 s of SIGTERM");
    };
    let (code_text, signal_text) = (
        support::or_null(code.as_ref()),
        support::or_null(signal.as_ref()),
    );
    // A graceful shutdown ends in exit code 0: dying of the signal ran no shutdown path.
    if code != Some(0) {
        return fail(&format!(
            "daemon did not shut down gracefully after SIGTERM (code {code_text}, signal {signal_text})"
        ));
    }
    console.log(&format!(
        "boot-smoke: clean shutdown (code {code_text}, signal {signal_text}) in {} s total",
        seconds(started)
    ));
    cleanup();
    Ok(0)
}

/// The script, from its environment to its exit code.
pub fn main(env: Env, checkout: Checkout, console: Rc<dyn Console>) -> u8 {
    let printed = Rc::clone(&console);
    let result = sb_rt::run(smoke(env, checkout, printed));
    match result {
        Ok(Ok(code)) => code,
        Ok(Err(e)) => {
            console.error(&format!("Error: {e}"));
            1
        }
        Err(e) => {
            console.error(&format!("Error: {e}"));
            1
        }
    }
}
