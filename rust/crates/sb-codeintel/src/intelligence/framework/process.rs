//! `execFileSync` for `git`: the whole process waits, and the error says what Node's says.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// `maxBuffer` of `execFileSync`.
const MAX_BUFFER: usize = 1024 * 1024;

/// `execFileSync(program, args, { cwd, timeout })`: its standard output, or `error.message`.
///
/// `pipe_errors` is a `stderr` of `"pipe"`: a failed command then says what it wrote there.
/// Otherwise the stream is dropped. `env` is set over this process's environment.
pub fn exec_file_sync(
    program: &str,
    args: &[&str],
    cwd: Option<&str>,
    timeout_ms: u64,
    pipe_errors: bool,
    env: &[(&str, &str)],
) -> Result<String, String> {
    let spawn_error = |code: &str| format!("spawnSync {program} {code}");
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut command = Command::new(program);
    sb_log::runtime_paths::apply_env(&mut command);
    command
        .args(args)
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(if pipe_errors {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command.spawn().map_err(|e| {
        let reason = sb_log::node_fs::reason(&e);
        spawn_error(reason.split(':').next().unwrap_or_default())
    })?;
    let out = drain(child.stdout.take());
    let err = drain(child.stderr.take());
    let left = || deadline.saturating_duration_since(Instant::now());
    let output = out.recv_timeout(left()).ok();
    let errors = err.recv_timeout(left()).ok();
    let mut status = None;
    while output.is_some() && errors.is_some() && status.is_none() && Instant::now() < deadline {
        status = child.try_wait().map_err(|_| spawn_error("UNKNOWN"))?;
        if status.is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let (Some(output), Some(errors), Some(status)) = (output, errors, status) else {
        terminate(&mut child);
        let _ = child.wait();
        return Err(spawn_error("ETIMEDOUT"));
    };
    if output.len() > MAX_BUFFER || errors.len() > MAX_BUFFER {
        return Err(spawn_error("ENOBUFS"));
    }
    if status.success() {
        return Ok(String::from_utf8_lossy(&output).into_owned());
    }
    let mut message = format!("Command failed: {program} {}", args.join(" "));
    if !errors.is_empty() {
        message.push('\n');
        message.push_str(&String::from_utf8_lossy(&errors));
    }
    Err(message)
}

/// Reads a pipe on a thread of its own, so that neither a full pipe nor one that a grandchild
/// keeps open holds the call past its time.
fn drain(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    match pipe {
        Some(pipe) => {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                let _ = pipe.take(MAX_BUFFER as u64 + 1).read_to_end(&mut bytes);
                let _ = send.send(bytes);
            });
        }
        None => {
            let _ = send.send(Vec::new());
        }
    }
    receive
}

/// What the timeout sends.
#[cfg(unix)]
#[allow(unsafe_code)]
pub fn terminate(child: &mut Child) {
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        // SAFETY: the child has not been waited for, so the pid is still its own.
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
}

#[cfg(not(unix))]
pub fn terminate(child: &mut Child) {
    let _ = child.kill();
}
