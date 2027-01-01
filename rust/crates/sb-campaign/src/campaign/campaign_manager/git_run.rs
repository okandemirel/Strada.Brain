//! `execFileSync("git", …)`: the blocking calls of the milestone commit and its readers, with
//! the messages Node throws.

use std::io::{Read as _, Write as _};
use std::process::Stdio;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use sb_codeintel::intelligence::framework::terminate;
use sb_js::JsString;

/// What of the child's stderr the call keeps.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorOutput {
    /// The default: written on to this process's stderr, and part of the message.
    Passed,
    /// `stdio: ["ignore", "pipe", "ignore"]`.
    Ignored,
}

pub(crate) struct GitCall<'a> {
    pub cwd: Option<&'a str>,
    pub timeout_ms: u64,
    pub max_buffer: usize,
    pub stderr: ErrorOutput,
}

impl Default for GitCall<'_> {
    fn default() -> Self {
        GitCall {
            cwd: None,
            timeout_ms: 0,
            max_buffer: 1024 * 1024,
            stderr: ErrorOutput::Passed,
        }
    }
}

/// Reads a pipe on a thread of its own, as far as one byte past `maxBuffer`.
fn drain(pipe: impl std::io::Read + Send + 'static, max: usize) -> mpsc::Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.take(max as u64 + 1).read_to_end(&mut bytes);
        let _ = send.send(bytes);
    });
    receive
}

/// The output of `git <args>`, or the message of the error the original throws.
pub(crate) fn git_sync(args: &[&str], call: &GitCall<'_>) -> Result<String, String> {
    let failed = || {
        let mut command = String::from("Command failed: git");
        for arg in args {
            command.push(' ');
            command.push_str(arg);
        }
        command
    };
    let deadline = Instant::now() + Duration::from_millis(call.timeout_ms);
    // Found where libuv looks for it, which is not where `std` does.
    #[cfg(windows)]
    let mut command = {
        let path = sb_log::runtime_paths::env_var("PATH");
        sb_proc::host::std_command("git", call.cwd, path.as_deref())
            .map_err(|_| "spawnSync git ENOENT".to_owned())?
    };
    #[cfg(not(windows))]
    let mut command = std::process::Command::new("git");
    sb_log::runtime_paths::apply_env(&mut command);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(match call.stderr {
            ErrorOutput::Passed => Stdio::piped(),
            ErrorOutput::Ignored => Stdio::null(),
        });
    if let Some(cwd) = call.cwd {
        command.current_dir(cwd);
    }
    let mut child = command.spawn().map_err(|e| {
        let code = match e.kind() {
            std::io::ErrorKind::NotFound => "ENOENT",
            std::io::ErrorKind::PermissionDenied => "EACCES",
            _ => "UNKNOWN",
        };
        format!("spawnSync git {code}")
    })?;
    let output = child.stdout.take().map(|p| drain(p, call.max_buffer));
    let errors = child.stderr.take().map(|p| drain(p, call.max_buffer));
    let read = |pipe: Option<&mpsc::Receiver<Vec<u8>>>| match pipe {
        Some(pipe) => pipe
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok(),
        None => Some(Vec::new()),
    };
    let output = read(output.as_ref());
    let errors = read(errors.as_ref());
    if let Some(errors) = &errors {
        let _ = std::io::stderr().write_all(&errors[..errors.len().min(call.max_buffer)]);
    }
    let over = |bytes: &Option<Vec<u8>>| bytes.as_ref().is_some_and(|b| b.len() > call.max_buffer);
    let overflowed = over(&output) || over(&errors);
    let mut status = None;
    if !overflowed && output.is_some() && errors.is_some() {
        while status.is_none() && Instant::now() < deadline {
            status = child
                .try_wait()
                .map_err(|_| "spawnSync git UNKNOWN".to_owned())?;
            if status.is_none() {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
    let Some(status) = status else {
        terminate(&mut child);
        let _ = child.wait();
        return Err(format!(
            "spawnSync git {}",
            if overflowed { "ENOBUFS" } else { "ETIMEDOUT" }
        ));
    };
    let errors = errors.unwrap_or_default();
    if !status.success() {
        let mut message = failed();
        if !errors.is_empty() {
            message.push('\n');
            message.push_str(&String::from_utf8_lossy(&errors));
        }
        return Err(message);
    }
    Ok(String::from_utf8_lossy(&output.unwrap_or_default()).into_owned())
}

/// `message.slice(0, units)`, which may cut a character in half.
pub(crate) fn clip(text: &str, units: i64) -> JsString {
    JsString::from(text).slice(0, Some(units))
}
