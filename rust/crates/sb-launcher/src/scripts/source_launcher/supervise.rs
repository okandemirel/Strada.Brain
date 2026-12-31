//! Running npm and the app: preparing the checkout, and standing in for the child.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use sb_log::runtime_paths::{Env, Platform};

use super::bindings::windows::quote_cmd_double;
use super::context::{Launcher, LauncherError, said};
use super::path;
use super::roots::resolve_launch_cwd;

/// The `path` functions `resolveNpmInvocation` takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathFlavour {
    /// `path.win32`, the default.
    Win32,
    /// The host's `path`.
    Host,
}

impl PathFlavour {
    fn is_absolute(self, p: &str) -> bool {
        match self {
            PathFlavour::Win32 => sb_js::path::win32::is_absolute(p),
            PathFlavour::Host => path::is_absolute(p),
        }
    }

    fn dirname(self, p: &str) -> String {
        match self {
            PathFlavour::Win32 => sb_proc::host::win32_dirname(p),
            PathFlavour::Host => path::dirname(p),
        }
    }

    fn join(self, parts: &[&str]) -> String {
        match self {
            PathFlavour::Win32 => sb_proc::host::win32_join(parts),
            PathFlavour::Host => path::join(parts),
        }
    }
}

/// The options of `resolveNpmInvocation`.
#[derive(Default)]
pub struct NpmOptions<'a> {
    pub platform: Option<Platform>,
    pub env: Option<&'a Env>,
    pub exec_path: Option<&'a str>,
    pub exists: Option<&'a dyn Fn(&str) -> bool>,
    pub path_impl: Option<PathFlavour>,
}

/// How to run npm: `args` go before npm's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NpmInvocation {
    pub command: String,
    pub args: Vec<String>,
    pub shell: bool,
}

/// `resolveNpmInvocation`.
pub fn resolve_npm_invocation(launcher: &Launcher, options: &NpmOptions<'_>) -> NpmInvocation {
    let invocation = |command: &str, args: Vec<String>, shell| NpmInvocation {
        command: command.to_owned(),
        args,
        shell,
    };
    if options.platform.unwrap_or(launcher.platform) != Platform::Win32 {
        return invocation("npm", Vec::new(), false);
    }
    let env = launcher.env_or_own(options.env);
    let exec_path = said(options.exec_path).unwrap_or(&launcher.exec_path);
    let exists = |file: &str| match options.exists {
        Some(exists) => exists(file),
        None => Path::new(file).exists(),
    };
    let flavour = options.path_impl.unwrap_or(PathFlavour::Win32);
    let mut node_dirs: Vec<String> = Vec::new();
    for node in [
        env.get("STRADA_NODE_PATH").map(String::as_str),
        Some(exec_path),
    ]
    .into_iter()
    .flatten()
    .filter(|p| !p.is_empty() && flavour.is_absolute(p))
    {
        let dir = flavour.dirname(node);
        if !node_dirs.contains(&dir) {
            node_dirs.push(dir);
        }
    }
    for dir in &node_dirs {
        let cli = flavour.join(&[dir, "node_modules", "npm", "bin", "npm-cli.js"]);
        if exists(&cli) {
            return invocation(exec_path, vec![cli], false);
        }
    }
    for dir in &node_dirs {
        let stub = flavour.join(&[dir, "npm.cmd"]);
        if exists(&stub) {
            return invocation(&quote_cmd_double(&stub), Vec::new(), true);
        }
    }
    invocation("npm.cmd", Vec::new(), true)
}

/// `buildNpmSpawn`: the call of npm with these arguments.
pub fn build_npm_spawn(
    launcher: &Launcher,
    npm_args: &[&str],
    options: &NpmOptions<'_>,
) -> NpmInvocation {
    let mut invocation = resolve_npm_invocation(launcher, options);
    invocation
        .args
        .extend(npm_args.iter().map(|a| (*a).to_owned()));
    invocation
}

/// The process `spawnSync` makes of an invocation.
pub fn npm_command(launcher: &Launcher, invocation: &NpmInvocation) -> Command {
    if !invocation.shell {
        let mut command = launcher.command(&invocation.command);
        command.args(&invocation.args);
        return command;
    }
    // `shell: true`: the file and the arguments joined with blanks, for the shell to read.
    let line = std::iter::once(&invocation.command)
        .chain(&invocation.args)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" ");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let shell = said(launcher.var("ComSpec")).unwrap_or("cmd.exe");
        let mut command = launcher.command(shell);
        command.raw_arg(format!("/d /s /c \"{line}\""));
        command
    }
    #[cfg(not(windows))]
    {
        let mut command = launcher.command("/bin/sh");
        command.args(["-c", &line]);
        command
    }
}

/// The exit status of a `spawnSync`, or nothing for a signal or a process that never ran.
fn run_to_end(mut command: Command) -> Option<i32> {
    #[cfg(unix)]
    default_signals(&mut command);
    command.status().ok().and_then(|status| status.code())
}

/// libuv gives a child every signal at its default.
#[cfg(unix)]
fn default_signals(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: only async-signal-safe calls between the fork and the exec.
    #[allow(unsafe_code)]
    unsafe {
        command.pre_exec(|| {
            for signal in 1..32 {
                if signal != libc::SIGKILL && signal != libc::SIGSTOP {
                    libc::signal(signal, libc::SIG_DFL);
                }
            }
            Ok(())
        });
    }
}

fn run_npm(launcher: &Launcher, args: &[&str]) -> Result<(), LauncherError> {
    let invocation = build_npm_spawn(launcher, args, &NpmOptions::default());
    let mut command = npm_command(launcher, &invocation);
    command.current_dir(&launcher.root_dir);
    match run_to_end(command) {
        Some(0) => Ok(()),
        status => Err(LauncherError::Exit(status.unwrap_or(1))),
    }
}

/// `ensureSourceCheckout`, with `ensureRepositoryRoot` before it.
pub(crate) fn ensure_source_checkout(launcher: &Launcher) -> Result<(), LauncherError> {
    let root = &launcher.root_dir;
    let console = &launcher.console;
    if !Path::new(&path::join(&[root, "package.json"])).exists() {
        console.error(&format!("Could not find package.json in {root}"));
        console.error("Run this launcher from the Strada.Brain repository root.");
        return Err(LauncherError::Exit(1));
    }
    let invocation = build_npm_spawn(launcher, &["--version"], &NpmOptions::default());
    let mut version = npm_command(launcher, &invocation);
    version
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if run_to_end(version) != Some(0) {
        console.error("Strada requires npm so it can prepare the local checkout.");
        console.error(
            "npm usually ships with Node.js. Ensure your Node.js installation includes npm,",
        );
        console.error(
            "or re-run the Strada launcher (strada.cmd / strada.ps1) to trigger the automatic Node.js setup.",
        );
        return Err(LauncherError::Exit(1));
    }
    if !Path::new(&path::join(&[root, "node_modules"])).exists() {
        console.log("Preparing Strada dependencies...");
        run_npm(launcher, &["install"])?;
    }
    Ok(())
}

/// `stat.mtimeMs`, computed as Node computes it.
fn mtime_ms(found: &fs::Metadata) -> f64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        found.mtime() as f64 * 1e3 + found.mtime_nsec() as f64 / 1e6
    }
    #[cfg(not(unix))]
    {
        use std::time::UNIX_EPOCH;
        match found.modified() {
            Ok(at) => match at.duration_since(UNIX_EPOCH) {
                Ok(since) => since.as_secs() as f64 * 1e3 + f64::from(since.subsec_nanos()) / 1e6,
                Err(before) => -(before.duration().as_secs_f64() * 1e3),
            },
            Err(_) => 0.0,
        }
    }
}

/// `hasFileNewerThan`.
fn has_file_newer_than(dir: &str, threshold: f64) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    sb_js::dir::libuv_order(&mut entries, fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || name == "node_modules" || name == "dist" {
            continue;
        }
        let full = path::join(&[dir, &name]);
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            if has_file_newer_than(&full, threshold) {
                return true;
            }
        } else if fs::metadata(&full).is_ok_and(|m| mtime_ms(&m) > threshold) {
            return true;
        }
    }
    false
}

/// The options of `isServedPortalStale`.
#[derive(Clone, Debug, Default)]
pub struct PortalOptions {
    pub env: Option<Env>,
    pub portal_src_dir: Option<String>,
    pub served_marker: Option<String>,
}

/// `isServedPortalStale`.
pub fn is_served_portal_stale(launcher: &Launcher, options: &PortalOptions) -> bool {
    let env = launcher.env_or_own(options.env.as_ref());
    let root = &launcher.root_dir;
    let source = said(options.portal_src_dir.as_deref())
        .map_or_else(|| path::join(&[root, "web-portal", "src"]), str::to_owned);
    let marker = said(options.served_marker.as_deref()).map_or_else(
        || path::join(&[root, "dist", "channels", "web", "static", "index.html"]),
        str::to_owned,
    );
    if said(env.get("STRADA_SKIP_STALE_REBUILD").map(String::as_str)).is_some() {
        return false;
    }
    if !Path::new(&source).exists() {
        return false;
    }
    match fs::metadata(&marker) {
        Ok(served) => has_file_newer_than(&source, mtime_ms(&served)),
        Err(_) => true,
    }
}

/// `ensurePrepared`.
pub(crate) fn ensure_prepared(launcher: &Launcher) -> Result<(), LauncherError> {
    ensure_source_checkout(launcher)?;
    let root = &launcher.root_dir;
    if !Path::new(&path::join(&[root, "dist", "index.js"])).exists() {
        launcher.console.log("Preparing Strada build...");
        return run_npm(launcher, &["run", "bootstrap"]);
    }
    if is_served_portal_stale(launcher, &PortalOptions::default()) {
        let modules = path::join(&[root, "web-portal", "node_modules"]);
        let script = if Path::new(&modules).exists() {
            "build:portal-static"
        } else {
            "bootstrap"
        };
        launcher.console.log("Web portal source changed since the last build; rebuilding it so the latest UI is served...");
        launcher
            .console
            .log("(set STRADA_SKIP_STALE_REBUILD=1 to skip this check)");
        run_npm(launcher, &["run", script])?;
    }
    Ok(())
}

/// `runNode`: runs the app as a child, stands in for it, and gives the code to leave with. A
/// child that died of a signal takes this process with it.
pub(crate) fn run_node(
    launcher: &Launcher,
    entry_args: &[String],
    extra: &[(&str, &str)],
) -> Result<i32, LauncherError> {
    let launch_cwd = resolve_launch_cwd(&launcher.env, &launcher.root_dir);
    let mut command = launcher.command(&launcher.exec_path);
    command
        .args(entry_args)
        .current_dir(&launcher.root_dir)
        .env("STRADA_NODE_PATH", &launcher.exec_path)
        .env("STRADA_LAUNCH_CWD", launch_cwd)
        .envs(extra.iter().copied());
    wait::stand_in(launcher, command)
}

fn could_not_start(launcher: &Launcher, e: &std::io::Error) -> i32 {
    let reason = sb_log::node_fs::reason(e);
    let code = reason.split(':').next().unwrap_or_default();
    launcher.console.error(&format!(
        "Could not start Strada: spawn {} {code}",
        launcher.exec_path
    ));
    1
}

#[cfg(unix)]
mod wait {
    use std::os::unix::process::ExitStatusExt;
    use std::process::Command;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::time::Duration;

    use super::{Launcher, LauncherError, could_not_start, default_signals};

    /// The child while it has not ended.
    static CHILD: AtomicI32 = AtomicI32::new(0);

    extern "C" fn forward(_signal: libc::c_int) {
        let child = CHILD.load(Ordering::SeqCst);
        if child > 0 {
            // SAFETY: `kill` may be called from a signal handler.
            #[allow(unsafe_code)]
            unsafe {
                libc::kill(child, libc::SIGTERM);
            }
        }
    }

    extern "C" fn wait_out(_signal: libc::c_int) {}

    fn handle(signal: libc::c_int, handler: libc::sighandler_t) {
        // SAFETY: the action is zeroed and then filled; the handlers only do what a handler
        // may.
        #[allow(unsafe_code)]
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = handler;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&raw mut action.sa_mask);
            libc::sigaction(signal, &raw const action, std::ptr::null_mut());
        }
    }

    /// Returns when the child has ended, leaving it unreaped so that its pid stays its own.
    fn wait_without_reaping(pid: u32) {
        loop {
            // SAFETY: `info` is written by the call and not read.
            #[allow(unsafe_code)]
            let done = unsafe {
                let mut info: libc::siginfo_t = std::mem::zeroed();
                libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &raw mut info,
                    libc::WEXITED | libc::WNOWAIT,
                )
            };
            if done == 0
                || std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted
            {
                return;
            }
        }
    }

    pub(super) fn stand_in(
        launcher: &Launcher,
        mut command: Command,
    ) -> Result<i32, LauncherError> {
        default_signals(&mut command);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(e) => return Ok(could_not_start(launcher, &e)),
        };
        CHILD.store(child.id().cast_signed(), Ordering::SeqCst);
        handle(libc::SIGTERM, forward as *const () as libc::sighandler_t);
        for signal in [libc::SIGINT, libc::SIGHUP] {
            handle(signal, wait_out as *const () as libc::sighandler_t);
        }
        wait_without_reaping(child.id());
        CHILD.store(0, Ordering::SeqCst);
        let status = child.wait();
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            handle(signal, libc::SIG_DFL);
        }
        let status = status.map_err(|e| LauncherError::Uncaught(e.to_string()))?;
        match status.signal() {
            None => Ok(status.code().unwrap_or(1)),
            // Node has no name for a real-time signal, and takes it for a clean exit.
            Some(signal) if signal >= 32 => Ok(0),
            Some(signal) => Ok(die_of(signal)),
        }
    }

    /// `exitLikeChild` for a signal: death by it, or after a second the code a shell would
    /// report.
    fn die_of(signal: libc::c_int) -> i32 {
        // Node ignores the first two, and answers the third by opening its debugger.
        if ![libc::SIGPIPE, libc::SIGXFSZ, libc::SIGUSR1].contains(&signal) {
            handle(signal, libc::SIG_DFL);
            // SAFETY: a signal to this process.
            #[allow(unsafe_code)]
            unsafe {
                libc::kill(libc::getpid(), signal);
            }
        }
        std::thread::sleep(Duration::from_secs(1));
        128 + signal
    }
}

#[cfg(not(unix))]
mod wait {
    use std::process::Command;

    use super::{Launcher, LauncherError, could_not_start};

    #[cfg(windows)]
    #[allow(unsafe_code)]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
    }

    /// Ctrl+C, Ctrl+Break and a closing console reach the child too; this process waits.
    #[cfg(windows)]
    #[allow(unsafe_code)]
    unsafe extern "system" fn wait_out(_event: u32) -> i32 {
        1
    }

    pub(super) fn stand_in(
        launcher: &Launcher,
        mut command: Command,
    ) -> Result<i32, LauncherError> {
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(e) => return Ok(could_not_start(launcher, &e)),
        };
        // SAFETY: the handler stays for as long as the process does.
        #[cfg(windows)]
        #[allow(unsafe_code)]
        unsafe {
            SetConsoleCtrlHandler(Some(wait_out), 1);
        }
        let status = child
            .wait()
            .map_err(|e| LauncherError::Uncaught(e.to_string()))?;
        Ok(status.code().unwrap_or(1))
    }
}
