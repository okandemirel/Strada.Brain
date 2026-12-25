//! The server's process and the line transport over its pipes, as the SDK's
//! `StdioClientTransport` has them.

use std::collections::HashMap;
use std::process::Stdio;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use rmcp::RoleClient;
use rmcp::service::{ClientInitializeError, RxJsonRpcMessage, TxJsonRpcMessage};
use rmcp::transport::Transport;
use sb_rt::{Task, race, start};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout, Command};

use super::{CONNECTION_CLOSED, SUPPORTED_PROTOCOL_VERSIONS, mcp_error, result_schemas};

#[cfg(not(windows))]
const DEFAULT_INHERITED_ENV_VARS: [&str; 6] = ["HOME", "LOGNAME", "PATH", "SHELL", "TERM", "USER"];
#[cfg(windows)]
const DEFAULT_INHERITED_ENV_VARS: [&str; 12] = [
    "APPDATA",
    "HOMEDRIVE",
    "HOMEPATH",
    "LOCALAPPDATA",
    "PATH",
    "PROCESSOR_ARCHITECTURE",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "TEMP",
    "USERNAME",
    "USERPROFILE",
    "PROGRAMFILES",
];

/// `getDefaultEnvironment()`.
pub(super) fn default_environment(source: &[(String, Option<String>)]) -> Vec<(String, String)> {
    DEFAULT_INHERITED_ENV_VARS
        .iter()
        .filter_map(|key| {
            let value = source.iter().find(|(k, _)| k == key)?.1.as_ref()?;
            // Shell functions are a security risk.
            (!value.starts_with("()")).then(|| ((*key).to_owned(), value.clone()))
        })
        .collect()
}

#[derive(Default)]
struct Shared {
    /// The raw `result` of each answer, by request id.
    results: HashMap<String, serde_json::Value>,
    server_version: Option<String>,
}

fn lock(shared: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

type Stdin = Arc<tokio::sync::Mutex<Option<ChildStdin>>>;

pub(super) struct Server {
    stdin: Stdin,
    shared: Arc<Mutex<Shared>>,
    ended: Arc<AtomicBool>,
    pid: Option<u32>,
    /// Settles when the process has exited; the value says whether it has an exit code.
    exited: Task<bool>,
}

/// The transport rmcp speaks through.
pub(super) struct Wire {
    stdin: Stdin,
    stdout: BufReader<ChildStdout>,
    line: Vec<u8>,
    shared: Arc<Mutex<Shared>>,
    ended: Arc<AtomicBool>,
}

#[allow(unsafe_code)]
fn signal(pid: Option<u32>, signal: libc::c_int) {
    if let Some(pid) = pid.and_then(|p| libc::pid_t::try_from(p).ok()) {
        // SAFETY: a signal to a child that has not been reaped.
        unsafe {
            libc::kill(pid, signal);
        }
    }
}

fn spawn_error(command: &str, error: &std::io::Error) -> String {
    let code = match error.raw_os_error() {
        Some(libc::ENOENT) => "ENOENT",
        Some(libc::EACCES) => "EACCES",
        Some(libc::ENOTDIR) => "ENOTDIR",
        Some(libc::E2BIG) => "E2BIG",
        Some(libc::EPERM) => "EPERM",
        Some(libc::ENOEXEC) => "ENOEXEC",
        _ => return format!("spawn {command} {error}"),
    };
    format!("spawn {command} {code}")
}

impl Server {
    pub(super) fn spawn(
        command: &str,
        args: &[String],
        env: &[(String, String)],
    ) -> Result<(Rc<Server>, Wire), String> {
        let mut child = Command::new(command)
            .args(args)
            .env_clear()
            .envs(env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| spawn_error(command, &e))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(format!("spawn {command} EPIPE"));
        };
        let pid = child.id();
        let exited = start(async move {
            child
                .wait()
                .await
                .is_ok_and(|status| status.code().is_some())
        });
        let stdin: Stdin = Arc::new(tokio::sync::Mutex::new(Some(stdin)));
        let shared: Arc<Mutex<Shared>> = Arc::default();
        let ended: Arc<AtomicBool> = Arc::default();
        let wire = Wire {
            stdin: stdin.clone(),
            stdout: BufReader::new(stdout),
            line: Vec::new(),
            shared: shared.clone(),
            ended: ended.clone(),
        };
        let server = Rc::new(Server {
            stdin,
            shared,
            ended,
            pid,
            exited,
        });
        Ok((server, wire))
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub(super) fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// The server's output is at its end.
    pub(super) fn output_ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }

    pub(super) fn take_result(&self, id: &str) -> Option<serde_json::Value> {
        lock(&self.shared).results.remove(id)
    }

    pub(super) fn server_version(&self) -> Option<String> {
        lock(&self.shared).server_version.clone()
    }

    pub(super) fn initialize_error(&self, error: &ClientInitializeError) -> String {
        match error {
            ClientInitializeError::JsonRpcError(e) => mcp_error(i64::from(e.code.0), &e.message),
            ClientInitializeError::ConnectionClosed(_)
            | ClientInitializeError::TransportError { .. } => CONNECTION_CLOSED.to_owned(),
            other => match self.server_version() {
                Some(version) => format!("Server's protocol version is not supported: {version}"),
                None => other.to_string(),
            },
        }
    }

    /// End of input, then `SIGTERM` after two seconds, then `SIGKILL` after two more.
    pub(super) async fn close(self: Rc<Self>) {
        let stdin = self.stdin.clone();
        let taken = stdin.lock().await.take();
        drop(taken);
        for kill in [libc::SIGTERM, libc::SIGKILL] {
            let waited: Task<Option<bool>> = Task::pending();
            let (exit, timeout) = (waited.clone(), waited.clone());
            self.exited.react(move |code| exit.settle(Some(*code)));
            let timer = sb_rt::set_timeout(2_000.0, move || {
                if !timeout.is_settled() {
                    timeout.settle(None);
                }
            });
            timer.unref();
            let outcome = race(vec![waited]).await.value;
            timer.clear();
            // Exited: nothing is left to signal.
            if outcome.is_some() {
                return;
            }
            signal(self.pid, kill);
        }
    }
}

/// What is sent, without what the SDK does not send.
fn outgoing(item: &TxJsonRpcMessage<RoleClient>) -> Option<Vec<u8>> {
    let mut message = serde_json::to_value(item).ok()?;
    let method = message
        .get("method")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    if let Some(params) = message
        .get_mut("params")
        .and_then(serde_json::Value::as_object_mut)
    {
        // A progress token nobody asked for.
        params.remove("_meta");
        if let Some(arguments) = params.shift_remove("arguments") {
            params.insert("arguments".to_owned(), arguments);
        }
        if params.is_empty() && method.as_deref() != Some("initialize") {
            message.as_object_mut()?.remove("params");
        }
    }
    // The SDK writes `{ ...request, jsonrpc, id }`: the same bytes go to the server.
    // The cancellation alone is written `jsonrpc` first.
    let cancel = method.as_deref() == Some("notifications/cancelled");
    let members = message.as_object_mut()?;
    for key in ["jsonrpc", "id"].into_iter().filter(|_| !cancel) {
        if let Some(value) = members.shift_remove(key) {
            members.insert(key.to_owned(), value);
        }
    }
    let mut line = serde_json::to_vec(&message).ok()?;
    line.push(b'\n');
    Some(line)
}

impl Wire {
    /// One line, as rmcp is to read it.
    fn incoming(&self, line: &[u8]) -> Option<RxJsonRpcMessage<RoleClient>> {
        let mut message: serde_json::Value = serde_json::from_slice(line).ok()?;
        let id = message.get("id").map(|id| match id {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        });
        // A result that is no object, or has a `_meta` it cannot have, is no message to the SDK.
        if message
            .get("result")
            .is_some_and(|r| !r.is_object() || !result_schemas::is_response(r))
        {
            return None;
        }
        if let (Some(id), Some(result)) = (id, message.get_mut("result").filter(|r| r.is_object()))
        {
            let mut shared = lock(&self.shared);
            match result
                .get("protocolVersion")
                .and_then(serde_json::Value::as_str)
            {
                // The answer to `initialize`: the version is judged here, not by rmcp.
                Some(version) => {
                    shared.server_version = Some(version.to_owned());
                    if let Some(object) = result.as_object_mut() {
                        object.insert("protocolVersion".to_owned(), "2025-11-25".into());
                    }
                }
                // Read as the SDK reads it, from the raw value.
                None => {
                    shared.results.insert(id, result.take());
                    *result = serde_json::json!({});
                }
            }
        }
        serde_json::from_value(message).ok()
    }
}

impl Transport<RoleClient> for Wire {
    type Error = std::io::Error;

    fn send(
        &mut self,
        item: TxJsonRpcMessage<RoleClient>,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        let stdin = self.stdin.clone();
        let line = outgoing(&item);
        // The SDK refuses a protocol version it does not know before it says it is initialized.
        let refused = lock(&self.shared)
            .server_version
            .as_ref()
            .is_some_and(|v| !SUPPORTED_PROTOCOL_VERSIONS.contains(&v.as_str()));
        async move {
            if refused {
                return Ok(());
            }
            let not_connected = || std::io::Error::other("Not connected");
            let line = line.ok_or_else(not_connected)?;
            let mut stdin = stdin.lock().await;
            let stdin = stdin.as_mut().ok_or_else(not_connected)?;
            stdin.write_all(&line).await?;
            stdin.flush().await
        }
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleClient>> {
        loop {
            // The line is kept between polls: a dropped `receive` loses nothing.
            match self.stdout.read_until(b'\n', &mut self.line).await {
                Ok(0) | Err(_) => {
                    self.ended.store(true, Ordering::Release);
                    return None;
                }
                Ok(_) if self.line.last() != Some(&b'\n') => continue,
                Ok(_) => {}
            }
            let line = std::mem::take(&mut self.line);
            // A line that is no message is passed over.
            if let Some(message) = self.incoming(&line) {
                return Some(message);
            }
        }
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        let taken = self.stdin.lock().await.take();
        drop(taken);
        Ok(())
    }
}
