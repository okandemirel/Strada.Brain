//! The server's process and the line transport over its pipes, as the SDK's
//! `StdioClientTransport` has them.

use std::cell::Cell;
use std::collections::HashMap;
use std::process::Stdio;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use rmcp::RoleClient;
use rmcp::service::{ClientInitializeError, RxJsonRpcMessage, TxJsonRpcMessage};
use rmcp::transport::Transport;
use sb_js::number::to_number;
use sb_rt::{Task, race, start};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio::sync::mpsc;

use super::{CONNECTION_CLOSED, SUPPORTED_PROTOCOL_VERSIONS, mcp_error, result_schemas};

/// `STDIO_DEFAULT_MAX_BUFFER_SIZE` of the SDK.
const MAX_LINE: usize = 10 * 1024 * 1024;
/// The id of `initialize`, the first request of a connection.
const INITIALIZE_ID: &str = "0";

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
    /// Why the answer to `initialize` is refused, when it is.
    refused: Option<String>,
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
    /// A second `close` finds no process, and does not wait for the first.
    closing: Cell<bool>,
}

/// The transport rmcp speaks through.
pub(super) struct Wire {
    stdin: Stdin,
    stdout: BufReader<ChildStdout>,
    line: Vec<u8>,
    /// The answers to the server's own requests, written by a task of [`Server`].
    answers: mpsc::UnboundedSender<Vec<u8>>,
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
        let (answers, mut queued) = mpsc::unbounded_channel::<Vec<u8>>();
        let input = stdin.clone();
        drop(start(async move {
            while let Some(line) = queued.recv().await {
                if let Some(input) = input.lock().await.as_mut() {
                    let _ = input.write_all(&line).await;
                    let _ = input.flush().await;
                }
            }
        }));
        let wire = Wire {
            answers,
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
            closing: Cell::new(false),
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

    /// Why the answer to `initialize` is refused, when it is.
    pub(super) fn refused(&self) -> Option<String> {
        lock(&self.shared).refused.clone()
    }

    pub(super) fn initialize_error(&self, error: &ClientInitializeError) -> String {
        match error {
            ClientInitializeError::JsonRpcError(e) => mcp_error(i64::from(e.code.0), &e.message),
            ClientInitializeError::ConnectionClosed(_)
            | ClientInitializeError::TransportError { .. } => CONNECTION_CLOSED.to_owned(),
            other => self.refused().unwrap_or_else(|| other.to_string()),
        }
    }

    /// End of input, then `SIGTERM` after two seconds, then `SIGKILL` after two more.
    pub(super) async fn close(self: Rc<Self>) {
        if self.closing.replace(true) {
            return;
        }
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

/// Why the SDK refuses this answer to `initialize`, if it does.
fn refusal(result: &serde_json::Value) -> Option<String> {
    if let Err(error) = result_schemas::check_initialize_result(result) {
        return Some(error);
    }
    let version = result.get("protocolVersion")?.as_str()?;
    (!SUPPORTED_PROTOCOL_VERSIONS.contains(&version))
        .then(|| format!("Server's protocol version is not supported: {version}"))
}

/// The SDK's answer to a request of the server: `ping` is the only one it takes.
fn answer(message: &serde_json::Value) -> Vec<u8> {
    let id = message.get("id").cloned().unwrap_or_default();
    let answer = if message.get("method") == Some(&"ping".into()) {
        serde_json::json!({ "result": {}, "jsonrpc": "2.0", "id": id })
    } else {
        let error = serde_json::json!({ "code": -32601, "message": "Method not found" });
        serde_json::json!({ "jsonrpc": "2.0", "id": id, "error": error })
    };
    let mut line = answer.to_string().into_bytes();
    line.push(b'\n');
    line
}

impl Wire {
    /// One line, as rmcp is to read it. Only answers go there: a request of the server is
    /// answered here as the SDK answers it, and nothing listens for a notification.
    fn incoming(&self, line: &[u8]) -> Option<RxJsonRpcMessage<RoleClient>> {
        let mut message: serde_json::Value = serde_json::from_slice(line).ok()?;
        // A line that is no message is passed over.
        if !result_schemas::is_message(&message) {
            return None;
        }
        if message.get("method").is_some() {
            if message.get("id").is_some() {
                let _ = self.answers.send(answer(&message));
            }
            return None;
        }
        // `Number(response.id)`.
        if let Some(text) = message.get("id")?.as_str() {
            let id = to_number(text);
            if id.fract() != 0.0 || !(0.0..=9_007_199_254_740_991.0).contains(&id) {
                return None;
            }
            message
                .as_object_mut()?
                .insert("id".to_owned(), (id as u64).into());
        }
        let id = message.get("id")?.to_string();
        if let Some(result) = message.get_mut("result") {
            let mut shared = lock(&self.shared);
            if id == INITIALIZE_ID {
                // Judged here, as the SDK judges it, and not by rmcp.
                shared.refused = refusal(result);
                *result = serde_json::json!({
                    "protocolVersion": "2025-11-25",
                    "capabilities": {},
                    "serverInfo": { "name": "", "version": "" },
                });
            } else {
                // Read as the SDK reads it, from the raw value.
                shared.results.entry(id).or_insert_with(|| result.take());
                *result = serde_json::json!({});
            }
        }
        serde_json::from_value(message).ok()
    }

    /// The next line without its end; `None` at the end of the output, or where a line is longer
    /// than the SDK takes. What was read is kept between polls: a dropped `receive` loses nothing.
    async fn next_line(&mut self) -> Option<Vec<u8>> {
        loop {
            let buffer = self.stdout.fill_buf().await.ok()?;
            if buffer.is_empty() {
                return None;
            }
            let end = buffer.iter().position(|b| *b == b'\n');
            let part = buffer.get(..end.unwrap_or(buffer.len()))?;
            if self.line.len() + part.len() > MAX_LINE {
                return None;
            }
            self.line.extend_from_slice(part);
            let read = part.len() + usize::from(end.is_some());
            self.stdout.consume(read);
            if end.is_some() {
                return Some(std::mem::take(&mut self.line));
            }
        }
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
        // The SDK refuses an answer to `initialize` before it says it is initialized.
        let refused = lock(&self.shared).refused.is_some();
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
        while let Some(line) = self.next_line().await {
            if let Some(message) = self.incoming(&line) {
                return Some(message);
            }
        }
        self.ended.store(true, Ordering::Release);
        None
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        let taken = self.stdin.lock().await.take();
        drop(taken);
        Ok(())
    }
}
