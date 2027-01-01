//! `core/runtime-lifecycle.ts`: which local processes are this install's runtimes, how they are
//! stopped, and whether the web ports are free for a restart.

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, ToSocketAddrs};
use std::rc::Rc;

use sb_contracts::core::auto_updater::{LocalRuntimeInspection, RuntimeProcessInfo};
use sb_js::{Regex, path};
use sb_rt::{Task, date_now, next_tick, sleep, start};
use sb_values::channels::channel_spec::{
    format_channel_spec, is_valid_channel_spec, names_removed_channel, parse_channel_spec,
};
use sb_values::common::constants::SupportedChannelType;

use super::runtime_lock::{RuntimeLockHolder, STALE_AFTER_MS, UnidentifiedHolderReason};
use super::shutdown_exit_code::SHUTDOWN_TIMEOUT_MS;

/// The second argument of `process.kill` as these functions use it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    /// `0`: only asks whether the process is there.
    Probe,
    Term,
    Kill,
}

/// What `process.kill` threw: its `code`, when it has one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignalError {
    pub code: Option<String>,
}

pub type SignalProcess = Rc<dyn Fn(f64, Signal) -> Result<(), SignalError>>;
/// `delayMs`; calling it starts the wait.
pub type Delay = Rc<dyn Fn(f64) -> Task<()>>;

#[derive(Clone, Default)]
pub struct StopRuntimeProcessesOptions {
    pub force: bool,
    pub timeout_ms: Option<f64>,
    pub poll_ms: Option<f64>,
    pub signal_process: Option<SignalProcess>,
    pub delay_ms: Option<Delay>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StopRuntimeProcessesResult {
    pub stopped: Vec<RuntimeProcessInfo>,
    pub failed: Vec<RuntimeProcessInfo>,
    pub already_stopped: Vec<RuntimeProcessInfo>,
}

/// SIGKILL only after the runtime's own shutdown budget has run out, plus time to exit.
pub const DEFAULT_STOP_TIMEOUT_MS: f64 = SHUTDOWN_TIMEOUT_MS + 5_000.0;
const DEFAULT_POLL_MS: f64 = 200.0;

fn own_pid() -> f64 {
    f64::from(std::process::id())
}

fn resolve(path: &str) -> String {
    path::resolve(&[path], || {
        std::env::current_dir()
            .map(|dir| dir.to_string_lossy().into_owned())
            .unwrap_or_default()
    })
}

/// This install's runtime processes: those the scan found in the install root, and the lock's
/// holder.
pub fn get_matching_local_runtime_processes(
    inspection: &LocalRuntimeInspection,
    current_pid: Option<f64>,
    lock_holder: Option<&RuntimeLockHolder>,
) -> Vec<RuntimeProcessInfo> {
    let current_pid = current_pid.unwrap_or_else(own_pid);
    let install_root = resolve(&inspection.install_root);
    // Only a holder whose pid means something here, and still names the process that wrote the
    // lock, can be signalled from here.
    let holder = lock_holder
        .filter(|h| h.local && h.identified && h.holder.pid != current_pid)
        .map(|h| &h.holder);
    let mut matching: Vec<RuntimeProcessInfo> = inspection
        .runtimes
        .iter()
        .filter(|runtime| {
            runtime.pid != current_pid
                && (runtime
                    .cwd
                    .as_ref()
                    .is_some_and(|cwd| resolve(cwd) == install_root)
                    || holder.is_some_and(|h| h.pid == runtime.pid))
        })
        .cloned()
        .collect();
    if let Some(holder) = holder
        && !matching.iter().any(|runtime| runtime.pid == holder.pid)
    {
        let command = if holder.channel.is_empty() {
            "start".to_owned()
        } else {
            format!("start --channel {}", holder.channel.to_string_lossy())
        };
        matching.push(RuntimeProcessInfo {
            pid: holder.pid,
            cwd: None,
            command,
        });
    }
    matching
}

fn unidentified_because(reason: UnidentifiedHolderReason) -> &'static str {
    match reason {
        UnidentifiedHolderReason::NoStartRecorded => {
            "the lock records no start time to confirm that process by"
        }
        UnidentifiedHolderReason::StartUnreadable => {
            "that process's start time could not be read here"
        }
        UnidentifiedHolderReason::StartedAtAnotherTime => {
            "the process there started at another time than the lock's writer (after a crash its pid can pass to another process)"
        }
    }
}

/// What to tell an operator when the runtime lock names a live process that kill and restart
/// will not signal, or nothing when there is none.
pub fn describe_unsignalled_lock_holder(
    lock_holder: Option<&RuntimeLockHolder>,
    current_pid: Option<f64>,
) -> Option<[String; 2]> {
    let lock_holder = lock_holder?;
    let current_pid = current_pid.unwrap_or_else(own_pid);
    let RuntimeLockHolder {
        holder, lock_file, ..
    } = lock_holder;
    let pid = sb_js::number::number_to_string(holder.pid);
    if !lock_holder.local {
        let host = holder
            .host
            .as_ref()
            .map_or_else(|| "another host".to_owned(), |h| h.to_string_lossy());
        let seconds = sb_js::number::number_to_string((STALE_AFTER_MS / 1000.0).round());
        return Some([
            format!(
                "The runtime lock ({lock_file}) is held by PID {pid} on {host}, in another container or host; it cannot be stopped from here."
            ),
            format!(
                "Stop it where it runs. If it crashed, its lock is taken over once it has gone {seconds}s without a refresh."
            ),
        ]);
    }
    if lock_holder.identified || holder.pid == current_pid {
        return None;
    }
    let because = unidentified_because(
        lock_holder
            .unidentified_because
            .unwrap_or(UnidentifiedHolderReason::NoStartRecorded),
    );
    Some([
        format!(
            "The runtime lock ({lock_file}) names PID {pid}, but {because}, so kill and restart leave it alone."
        ),
        format!("If PID {pid} is not a Strada runtime, delete {lock_file} and start again."),
    ])
}

fn first_group(source: &str, input: &str) -> Option<Option<String>> {
    // Both patterns are fixed and compile; a match that V8 would give up on is no match here.
    let mut re = Regex::new(source, "i").ok()?;
    let found = re.exec(input).ok()??;
    Some(found.groups.get(1).cloned().flatten())
}

/// `/\s--(teams)(?:\s|$)/`, which unlike the others is case sensitive.
fn teams_flag(command: &str) -> Option<String> {
    let mut re = Regex::new(r"\s--(teams)(?:\s|$)", "").ok()?;
    let found = re.exec(command).ok()??;
    found.groups.get(1).cloned().flatten()
}

pub fn infer_channel_from_runtime_command(command: &str, default_channel: &str) -> String {
    // "--channel web" or "--channel web,telegram": a spec, not just one type.
    let explicit = first_group(r"--channel\s+([a-z,+]+)", command)
        .flatten()
        .map(|channel| sb_js::to_lower_case(&channel));
    if let Some(explicit) = &explicit
        && is_valid_channel_spec(Some(explicit))
    {
        return format_channel_spec(&parse_channel_spec(Some(explicit)));
    }

    // A runtime started on a removed channel is reported as it is, so that a restart refuses it
    // instead of starting the default without it.
    let removed = explicit.or_else(|| teams_flag(command));
    if let Some(removed) = removed
        && names_removed_channel(&removed)
    {
        return removed;
    }

    if first_group(r"\bcli\b", command).is_some() {
        return "cli".to_owned();
    }

    default_channel.to_owned()
}

/// Whether a restart into `channel_spec` must first wait for the web ports: any spec that
/// includes web.
pub fn restart_needs_web_ports(channel_spec: &str) -> bool {
    is_valid_channel_spec(Some(channel_spec))
        && parse_channel_spec(Some(channel_spec)).contains(&SupportedChannelType::Web)
}

/// What `server.listen` threw or emitted.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ListenError {
    pub code: String,
    pub message: String,
}

/// `server.listen(port, host)` and the close of what listened: whether the port was busy.
fn probe(port: f64, host: &str) -> Result<bool, ListenError> {
    if !(0.0..=65_535.0).contains(&port) || port.fract() != 0.0 {
        return Err(ListenError {
            code: "ERR_SOCKET_BAD_PORT".to_owned(),
            message: format!(
                "options.port should be >= 0 and < 65536. Received type number ({}).",
                sb_js::number::number_to_string(port)
            ),
        });
    }
    let port = port as u16;
    // An empty host is no host: Node listens on every address, over IPv4 where there is no
    // IPv6. No lookup happens.
    let (address, bound) = if host.is_empty() {
        let any = SocketAddr::from((Ipv6Addr::UNSPECIFIED, port));
        match TcpListener::bind(any) {
            Err(error) if no_such_family(&error) => {
                let any = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
                (any, TcpListener::bind(any))
            }
            bound => (any, bound),
        }
    } else {
        let address = lookup(host, port)?;
        (address, TcpListener::bind(address))
    };
    match bound {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => Ok(true),
        Err(error) => {
            let reason = listen_reason(&error);
            let at = if port > 0 {
                format!("{}:{port}", address.ip())
            } else {
                address.ip().to_string()
            };
            Err(ListenError {
                code: reason.0.to_owned(),
                message: format!("listen {}: {} {at}", reason.0, reason.1),
            })
        }
    }
}

fn no_such_family(error: &std::io::Error) -> bool {
    #[cfg(unix)]
    return error.raw_os_error() == Some(libc::EAFNOSUPPORT);
    #[cfg(not(unix))]
    return sb_log::node_fs::code(error) == "EAFNOSUPPORT";
}

/// `dns.lookup`: the first address.
fn lookup(host: &str, port: u16) -> Result<SocketAddr, ListenError> {
    // libuv refuses a name that does not fit its buffer before it asks anybody.
    let code = if sb_js::len16(host) >= 256 {
        "EINVAL"
    } else {
        let found = (host, port).to_socket_addrs().ok();
        if let Some(address) = found.and_then(|mut found| found.next()) {
            return Ok(address);
        }
        "ENOTFOUND"
    };
    Err(ListenError {
        code: code.to_owned(),
        message: format!("getaddrinfo {code} {host}"),
    })
}

/// libuv's name and text for why a socket could not listen.
fn listen_reason(error: &std::io::Error) -> (&'static str, &'static str) {
    #[cfg(windows)]
    {
        let code = sb_log::node_fs::code(error);
        (code, sb_log::node_fs::uv_text(code))
    }
    #[cfg(not(windows))]
    match error.raw_os_error() {
        #[cfg(unix)]
        Some(libc::EACCES) => ("EACCES", "permission denied"),
        #[cfg(unix)]
        Some(libc::EADDRNOTAVAIL) => ("EADDRNOTAVAIL", "address not available"),
        #[cfg(unix)]
        Some(libc::EAFNOSUPPORT) => ("EAFNOSUPPORT", "address family not supported"),
        #[cfg(unix)]
        Some(libc::EINVAL) => ("EINVAL", "invalid argument"),
        _ => ("UNKNOWN", "unknown error"),
    }
}

pub async fn is_tcp_port_busy(port: f64, host: Option<String>) -> Result<bool, ListenError> {
    let host = host.unwrap_or_else(|| "127.0.0.1".to_owned());
    // Node answers from its queue: the lookup's turn, then the event's.
    next_tick().await;
    let answer = probe(port, &host);
    next_tick().await;
    answer
}

/// Wait until a TCP port becomes free. True if it is free (or the probe fails), false if it is
/// still busy when the deadline passes.
pub async fn wait_for_port_free(port: f64, timeout_ms: Option<f64>, poll_ms: Option<f64>) -> bool {
    let deadline = date_now() + timeout_ms.unwrap_or(5_000.0);
    let poll_ms = poll_ms.unwrap_or(250.0);
    while date_now() < deadline {
        if !matches!(start(is_tcp_port_busy(port, None)).await, Ok(true)) {
            return true;
        }
        sleep(poll_ms).await;
    }
    false
}

/// `process.kill(pid, signal)`.
#[cfg(unix)]
fn system_signal(pid: f64, signal: Signal) -> Result<(), SignalError> {
    let coded = |code: &str| SignalError {
        code: Some(code.to_owned()),
    };
    // Node refuses a pid that is not a 32-bit integer before it asks anybody.
    if pid != f64::from(pid as i32) {
        return Err(coded("ERR_INVALID_ARG_TYPE"));
    }
    let number = match signal {
        Signal::Probe => 0,
        Signal::Term => libc::SIGTERM,
        Signal::Kill => libc::SIGKILL,
    };
    // SAFETY: the call takes two integers and reports failure in `errno`.
    #[allow(unsafe_code)]
    let sent = unsafe { libc::kill(pid as i32, number) };
    if sent == 0 {
        return Ok(());
    }
    Err(match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::ESRCH) => coded("ESRCH"),
        Some(libc::EPERM) => coded("EPERM"),
        _ => coded("EINVAL"),
    })
}

/// `process.kill(pid, signal)`, as libuv ends a process on Windows.
#[cfg(windows)]
fn system_signal(pid: f64, signal: Signal) -> Result<(), SignalError> {
    let coded = |code: &str| SignalError {
        code: Some(code.to_owned()),
    };
    if pid != f64::from(pid as i32) {
        return Err(coded("ERR_INVALID_ARG_TYPE"));
    }
    let number = match signal {
        Signal::Probe => 0,
        Signal::Term => 15,
        Signal::Kill => 9,
    };
    sb_log::node_process::kill(pid as i32, number).map_err(coded)
}

/// Unlike the lock's probe, every failure but "no such process" leaves it alive.
fn is_process_alive(pid: f64, signal_process: &SignalProcess) -> bool {
    match signal_process(pid, Signal::Probe) {
        Ok(()) => true,
        Err(error) => error.code.as_deref() != Some("ESRCH"),
    }
}

async fn wait_for_process_exit(
    pid: f64,
    timeout_ms: f64,
    poll_ms: f64,
    signal_process: SignalProcess,
    delay_ms: Option<Delay>,
) -> bool {
    let deadline = date_now() + timeout_ms;
    while date_now() < deadline {
        if !is_process_alive(pid, &signal_process) {
            return true;
        }
        match &delay_ms {
            Some(delay) => delay(poll_ms).await,
            None => sleep(poll_ms).await,
        }
    }
    !is_process_alive(pid, &signal_process)
}

fn is_gone(error: &SignalError) -> bool {
    error.code.as_deref() == Some("ESRCH")
}

pub async fn stop_runtime_processes(
    runtimes: Vec<RuntimeProcessInfo>,
    options: StopRuntimeProcessesOptions,
) -> StopRuntimeProcessesResult {
    let signal_process = options
        .signal_process
        .unwrap_or_else(|| Rc::new(system_signal));
    let delay_ms = options.delay_ms;
    let timeout_ms = options.timeout_ms.unwrap_or(DEFAULT_STOP_TIMEOUT_MS);
    let poll_ms = options.poll_ms.unwrap_or(DEFAULT_POLL_MS);
    let force = options.force;

    let mut result = StopRuntimeProcessesResult::default();

    for runtime in runtimes {
        if !is_process_alive(runtime.pid, &signal_process) {
            result.already_stopped.push(runtime);
            continue;
        }

        let signal = if force { Signal::Kill } else { Signal::Term };
        if let Err(error) = signal_process(runtime.pid, signal) {
            if is_gone(&error) {
                result.already_stopped.push(runtime);
            } else {
                result.failed.push(runtime);
            }
            continue;
        }

        let exit = |timeout_ms| {
            start(wait_for_process_exit(
                runtime.pid,
                timeout_ms,
                poll_ms,
                signal_process.clone(),
                delay_ms.clone(),
            ))
        };
        let mut stopped = exit(timeout_ms).await;
        if !stopped && !force {
            if let Err(error) = signal_process(runtime.pid, Signal::Kill)
                && is_gone(&error)
            {
                result.already_stopped.push(runtime);
                continue;
            }
            // `Math.min`, which keeps a NaN.
            let grace = if timeout_ms > 2_000.0 {
                2_000.0
            } else {
                timeout_ms
            };
            stopped = exit(grace).await;
        }

        if stopped {
            result.stopped.push(runtime);
        } else {
            result.failed.push(runtime);
        }
    }

    result
}
