//! Node's `execFile` (`lib/child_process.js`) with a UTF-8 encoding: the callback form, its
//! timeout and its 1 MiB `maxBuffer`.

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::JsString;
use sb_rt::TimerHandle;

use super::{
    Child, ChildEnv, ChildEvent, ExitStatus, Host, ProcError, SpawnOptions, Stdio, Utf8Decoder,
};

/// `maxBuffer`, in bytes of the decoded text written as UTF-8 again.
const MAX_BUFFER: usize = 1024 * 1024;

/// `error.code`: a system error's name, the exit code, or `null` for a signal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    Name(String),
    Exit(i64),
    Null,
}

/// The error the callback is given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecError {
    pub message: String,
    pub code: ErrorCode,
    pub killed: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ExecFileOptions {
    pub cwd: Option<String>,
    pub env: Option<Vec<(String, Option<String>)>>,
    /// Milliseconds; 0 for none.
    pub timeout: f64,
    pub windows_hide: bool,
}

type Callback = Box<dyn FnOnce(Option<ExecError>, JsString, JsString)>;

#[derive(Default)]
struct Captured {
    chunks: JsString,
    bytes: usize,
    decoder: Utf8Decoder,
}

#[derive(Default)]
struct State {
    /// `maxBuffer`, per stream.
    max_buffer: usize,
    child: Option<Rc<dyn Child>>,
    stdout: Captured,
    stderr: Captured,
    timer: Option<TimerHandle>,
    /// The output was destroyed.
    destroyed: bool,
    /// `killed`: `kill()` ran.
    killed: bool,
    /// `ex`.
    error: Option<ExecError>,
    callback: Option<Callback>,
    command: String,
}

/// The `kill()` of `execFile`: the pipes are destroyed, the direct child is signalled once.
fn kill(state: &Rc<RefCell<State>>) {
    let child = {
        let mut state = state.borrow_mut();
        state.destroyed = true;
        state.killed = true;
        state.child.clone()
    };
    if let Some(child) = child {
        child.destroy_output();
        child.kill("SIGTERM");
    }
}

fn exit_handler(state: &Rc<RefCell<State>>, status: ExitStatus) {
    let (callback, error, stdout, stderr) = {
        let mut state = state.borrow_mut();
        // The callback is taken once: `exited`.
        let Some(callback) = state.callback.take() else {
            return;
        };
        if let Some(timer) = state.timer.take() {
            timer.clear();
        }
        let stdout = std::mem::take(&mut state.stdout.chunks);
        let stderr = std::mem::take(&mut state.stderr.chunks);
        let error = state.error.take().or_else(|| {
            if status.code == Some(0) && status.signal.is_none() {
                return None;
            }
            Some(ExecError {
                message: format!(
                    "Command failed: {}\n{}",
                    state.command,
                    stderr.to_string_lossy()
                ),
                code: status.code.map_or(ErrorCode::Null, ErrorCode::Exit),
                killed: state.killed,
            })
        });
        (callback, error, stdout, stderr)
    };
    callback(error, stdout, stderr);
}

fn data(state: &Rc<RefCell<State>>, to_stderr: bool, chunk: Option<&[u8]>) {
    let overflowed = {
        let mut guard = state.borrow_mut();
        let state = &mut *guard;
        let max_buffer = state.max_buffer;
        if state.destroyed {
            return;
        }
        let (captured, name) = if to_stderr {
            (&mut state.stderr, "stderr")
        } else {
            (&mut state.stdout, "stdout")
        };
        let text = match chunk {
            Some(chunk) => captured.decoder.write(chunk),
            None => captured.decoder.end(),
        };
        if text.is_empty() {
            return;
        }
        // `Buffer.byteLength` of the decoded text: bytes, not UTF-16 units.
        #[allow(clippy::disallowed_methods)]
        let length = text.len();
        captured.bytes += length;
        let mut units = JsString::new();
        units.push_str(&text);
        if captured.bytes > max_buffer {
            // Bytes left, taken as a count of UTF-16 units.
            let room = max_buffer.saturating_sub(captured.bytes - length);
            captured
                .chunks
                .push(&units.slice(0, i64::try_from(room).ok()));
            state.error = Some(ExecError {
                message: format!("{name} maxBuffer length exceeded"),
                code: ErrorCode::Name("ERR_CHILD_PROCESS_STDIO_MAXBUFFER".to_owned()),
                killed: false,
            });
            true
        } else {
            captured.chunks.push(&units);
            false
        }
    };
    if overflowed {
        kill(state);
    }
}

/// `execFile(file, args, options, callback)`. An `Err` is what the call throws.
pub fn exec_file(
    host: &dyn Host,
    file: &str,
    args: &[String],
    options: ExecFileOptions,
    callback: impl FnOnce(Option<ExecError>, JsString, JsString) + 'static,
) -> Result<(), ProcError> {
    let command = joined(file, args);
    run(
        host, file, args, command, false, MAX_BUFFER, options, callback,
    )
}

/// [`exec_file`] with the caller's `maxBuffer`.
///
/// # Errors
///
/// As [`exec_file`].
pub fn exec_file_buffered(
    host: &dyn Host,
    file: &str,
    args: &[String],
    options: ExecFileOptions,
    max_buffer: usize,
    callback: impl FnOnce(Option<ExecError>, JsString, JsString) + 'static,
) -> Result<(), ProcError> {
    let command = joined(file, args);
    run(
        host, file, args, command, false, max_buffer, options, callback,
    )
}

/// `execFile(file, args, { shell: true })` on Windows: one unquoted line for the command
/// processor, which `error.message` also names in place of it. A `comspec` that is not `cmd`
/// is given it as other shells are.
///
/// # Errors
///
/// As [`exec_file`].
pub fn exec_file_shell(
    host: &dyn Host,
    file: &str,
    args: &[String],
    options: ExecFileOptions,
    callback: impl FnOnce(Option<ExecError>, JsString, JsString) + 'static,
) -> Result<(), ProcError> {
    let line = joined(file, args);
    let comspec = host
        .env()
        .into_iter()
        .find(|(name, value)| name.eq_ignore_ascii_case("comspec") && !value.is_empty())
        .map_or_else(|| "cmd.exe".to_owned(), |(_, value)| value);
    // `/^(?:.*\\)?cmd(?:\.exe)?$/i`
    let name = comspec.rsplit('\\').next().unwrap_or_default();
    let cmd = ["cmd", "cmd.exe"]
        .iter()
        .any(|known| name.eq_ignore_ascii_case(known));
    let shelled = if cmd {
        ["/d", "/s", "/c"]
            .map(str::to_owned)
            .into_iter()
            .chain([format!("\"{line}\"")])
            .collect::<Vec<_>>()
    } else {
        vec!["-c".to_owned(), line.clone()]
    };
    run(
        host, &comspec, &shelled, line, cmd, MAX_BUFFER, options, callback,
    )
}

fn joined(file: &str, args: &[String]) -> String {
    let mut command = file.to_owned();
    if !args.is_empty() {
        command.push(' ');
        command.push_str(&args.join(" "));
    }
    command
}

#[allow(clippy::too_many_arguments)]
fn run(
    host: &dyn Host,
    file: &str,
    args: &[String],
    command: String,
    verbatim: bool,
    max_buffer: usize,
    options: ExecFileOptions,
    callback: impl FnOnce(Option<ExecError>, JsString, JsString) + 'static,
) -> Result<(), ProcError> {
    validate_timeout(options.timeout)?;
    let state = Rc::new(RefCell::new(State {
        max_buffer,
        callback: Some(Box::new(callback)),
        command,
        ..State::default()
    }));
    let heard = state.clone();
    let child = super::spawn_as(
        host,
        file,
        args,
        SpawnOptions {
            cwd: options.cwd,
            env: options.env.map_or(ChildEnv::Inherit, ChildEnv::Object),
            detached: false,
            windows_hide: options.windows_hide,
            stdio: Stdio::All,
        },
        verbatim,
        Rc::new(move |event| match event {
            ChildEvent::Stdout(chunk) => data(&heard, false, Some(&chunk)),
            ChildEvent::Stderr(chunk) => data(&heard, true, Some(&chunk)),
            ChildEvent::StdoutEnd => data(&heard, false, None),
            ChildEvent::StderrEnd => data(&heard, true, None),
            ChildEvent::Exit(_) => {}
            ChildEvent::Close(status) => exit_handler(&heard, status),
            ChildEvent::Error(error) => {
                let child = {
                    let mut state = heard.borrow_mut();
                    state.destroyed = true;
                    state.error = Some(ExecError {
                        code: ErrorCode::Name(error.code().unwrap_or_default().to_owned()),
                        message: error.to_string(),
                        killed: false,
                    });
                    state.child.clone()
                };
                if let Some(child) = child {
                    child.destroy_output();
                }
                exit_handler(&heard, ExitStatus::default());
            }
        }),
    )?;
    state.borrow_mut().child = Some(child);
    if options.timeout > 0.0 {
        let timed = state.clone();
        let timer = sb_rt::set_timeout(options.timeout, move || {
            timed.borrow_mut().timer = None;
            kill(&timed);
        });
        state.borrow_mut().timer = Some(timer);
    }
    Ok(())
}

/// `validateInteger(timeout, "timeout", 0)`.
fn validate_timeout(timeout: f64) -> Result<(), ProcError> {
    let range = if !timeout.is_finite() || timeout.fract() != 0.0 {
        "an integer"
    } else if !(0.0..=9_007_199_254_740_991.0).contains(&timeout) {
        ">= 0 && <= 9007199254740991"
    } else {
        return Ok(());
    };
    Err(ProcError::OutOfRange(format!(
        "The value of \"timeout\" is out of range. It must be {range}. Received {}",
        received(timeout)
    )))
}

/// The number as Node's range errors print it: a whole one over 2**32 with `_` by thousands.
fn received(value: f64) -> String {
    let text = sb_js::number::number_to_string(value);
    if value.fract() != 0.0 || !value.is_finite() || value.abs() <= 4_294_967_296.0 {
        return text;
    }
    let start = usize::from(text.starts_with('-'));
    let chars: Vec<char> = text.chars().collect();
    let mut end = chars.len();
    let mut groups = Vec::new();
    while end >= start + 4 {
        groups.push(chars.get(end - 3..end).unwrap_or_default().iter().collect());
        end -= 3;
    }
    let mut out: String = chars.get(..end).unwrap_or_default().iter().collect();
    for group in groups.iter().rev() {
        let group: &String = group;
        out.push('_');
        out.push_str(group);
    }
    out
}
