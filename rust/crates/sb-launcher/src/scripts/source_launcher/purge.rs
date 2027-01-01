//! `uninstall --purge-config`: what goes, what stays, and the question before it.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;

use sb_js::Regex;
use sb_log::node_fs;
use sb_log::runtime_paths::{Env, Platform};

use super::bindings::posix::quote_single;
use super::bindings::windows::{quote_cmd_double, quote_powershell_single};
use super::context::{Launcher, LauncherError};
use super::path;
use super::path_env::{is_within, paths_equal, read_text};

/// A runtime file: the `.env` names that move it, the first that says something wins, and where
/// it is otherwise.
const RUNTIME_TARGETS: [(&[&str], &str); 9] = [
    (&["MEMORY_DB_PATH"], ".strada-memory"),
    (&["WHATSAPP_SESSION_PATH"], ".whatsapp-session"),
    (&["LOG_FILE"], "strada-brain.log"),
    (
        &["STRADA_DAEMON_HEARTBEAT_FILE", "DAEMON_HEARTBEAT_FILE"],
        "./HEARTBEAT.md",
    ),
    (&[], "strada-brain-error.log"),
    (&[], "strada-brain-sync.log"),
    (&[], ".strada-update.lock"),
    (&[], "data/tasks.db"),
    (&[], "data/learning.db"),
];

/// What preparing a source checkout leaves in it.
const PREPARED_TARGETS: [&str; 4] = [
    "dist",
    "node_modules",
    "web-portal/dist",
    "web-portal/node_modules",
];

/// `execFileSync`'s `maxBuffer`.
const MAX_BUFFER: usize = 1024 * 1024;

fn uncaught(message: String) -> LauncherError {
    LauncherError::Uncaught(message)
}

/// The text of a failure of `rm`: `EACCES, Permission denied: '/path'`.
fn rm_error(e: &io::Error, path: &str) -> LauncherError {
    let code = node_fs::reason(e);
    let code = code.split(':').next().unwrap_or_default().to_owned();
    let text = e.to_string();
    let text = text.split(" (os error").next().unwrap_or_default();
    uncaught(format!("{code}, {text}: '{path}'"))
}

fn remove_entry(path: &Path, recursive: bool) -> io::Result<()> {
    let removed = match fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() && recursive => fs::remove_dir_all(path),
        // As `rm` unlinks there: a link to a folder too, which `DeleteFile` refuses on Windows.
        Ok(_) => node_fs::remove_file(path),
        Err(e) => Err(e),
    };
    match removed {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// `rmSync(path, { force: true, recursive })`.
pub(crate) fn remove_path(path: &str, recursive: bool) -> Result<(), LauncherError> {
    // A link to a folder, named with a trailing separator: Node empties the folder and then
    // cannot remove the name.
    let bare = path.trim_end_matches('/');
    let is_link = fs::symlink_metadata(bare).is_ok_and(|m| m.file_type().is_symlink());
    if recursive && bare != path && is_link && Path::new(path).is_dir() {
        for entry in fs::read_dir(path).map_err(|e| rm_error(&e, path))? {
            let entry = entry.map_err(|e| rm_error(&e, path))?;
            remove_entry(&entry.path(), true).map_err(|e| rm_error(&e, path))?;
        }
        return Err(uncaught(format!("ENOTDIR, Not a directory: '{path}'")));
    }
    remove_entry(Path::new(path), recursive).map_err(|e| rm_error(&e, path))
}

/// `removeEntryIfExists`.
pub(crate) fn remove_entry_if_exists(target: &str) -> Result<bool, LauncherError> {
    if !Path::new(target).exists() {
        return Ok(false);
    }
    remove_path(target, true)?;
    Ok(true)
}

/// The names of a folder in the order `readdirSync` gives them.
pub(crate) fn read_names(dir: &str) -> io::Result<Vec<String>> {
    let mut names = fs::read_dir(dir)?
        .map(|entry| entry.map(|e| e.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    sb_js::dir::libuv_order(&mut names, Clone::clone);
    Ok(names
        .iter()
        .map(|name| name.to_string_lossy().into_owned())
        .collect())
}

/// `removeDirectoryIfEmpty`.
pub(crate) fn remove_directory_if_empty(dir: &str) -> Result<bool, LauncherError> {
    if !Path::new(dir).exists() {
        return Ok(false);
    }
    let names = read_names(dir)
        .map_err(|e| uncaught(format!("{}, scandir '{dir}'", node_fs::reason(&e))))?;
    if !names.is_empty() {
        return Ok(false);
    }
    remove_path(dir, true)?;
    Ok(true)
}

/// A line's name and value, when it is `NAME=value`.
fn assignment(line: &str) -> Option<(&str, &str)> {
    let (name, value) = line.split_once('=')?;
    let mut letters = name.chars();
    let first = letters.next()?;
    let named = (first.is_ascii_alphabetic() || first == '_')
        && letters.all(|c| c.is_ascii_alphanumeric() || c == '_');
    // `.` stops at these.
    (named && !value.contains(['\r', '\n', '\u{2028}', '\u{2029}'])).then_some((name, value))
}

/// `parseDotenvFile`. Not the reader the app uses.
pub fn parse_dotenv_file(file: &str) -> Result<Env, LauncherError> {
    let mut env = HashMap::new();
    if !Path::new(file).exists() {
        return Ok(env);
    }
    for raw in read_text(file)?.split('\n') {
        let line = sb_js::trim(raw);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, mut value)) = assignment(line) else {
            continue;
        };
        for quote in ['"', '\''] {
            if value.starts_with(quote) && value.ends_with(quote) {
                let inner = value.strip_prefix(quote).unwrap_or(value);
                value = inner.strip_suffix(quote).unwrap_or(inner);
                break;
            }
        }
        env.insert(name.to_owned(), value.to_owned());
    }
    Ok(env)
}

/// `resolveManagedPath`.
fn resolve_managed_path(root: &str, configured: Option<&str>, fallback: &str) -> Option<String> {
    let raw = configured.filter(|c| !c.is_empty()).unwrap_or(fallback);
    let raw = sb_js::trim(raw);
    if raw.is_empty() {
        return None;
    }
    Some(if path::is_absolute(raw) {
        path::normalize(raw)
    } else {
        path::resolve(&[root, raw])
    })
}

/// What git said about a path.
enum Tracked {
    Yes(bool),
    GitError(String),
}

/// What `execFileSync` collects. Once the two streams together pass `maxBuffer` it sends the
/// child `SIGTERM` and closes both, so a child that never stops ends there.
fn bounded_output(mut command: Command) -> io::Result<Output> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let (send, received) = mpsc::sync_channel::<(bool, Vec<u8>)>(1);
    let pipes: [(bool, Option<Box<dyn Read + Send>>); 2] = [
        (false, child.stdout.take().map(|p| Box::new(p) as _)),
        (true, child.stderr.take().map(|p| Box::new(p) as _)),
    ];
    for (is_stderr, pipe) in pipes {
        let send = send.clone();
        // Left to itself when the limit is passed: its next send fails and closes its pipe.
        thread::spawn(move || {
            let Some(mut pipe) = pipe else { return };
            let mut chunk = vec![0; 0x10000];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) => return,
                    Ok(n) => {
                        let part = chunk.iter().take(n).copied().collect();
                        if send.send((is_stderr, part)).is_err() {
                            return;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => return,
                }
            }
        });
    }
    drop(send);
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    while let Ok((is_stderr, part)) = received.recv() {
        if is_stderr {
            stderr.extend(part);
        } else {
            stdout.extend(part);
        }
        if stdout.len() + stderr.len() > MAX_BUFFER {
            terminate(&mut child);
            break;
        }
    }
    drop(received);
    Ok(Output {
        status: child.wait()?,
        stdout,
        stderr,
    })
}

#[cfg(unix)]
fn terminate(child: &mut Child) {
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        // SAFETY: the child has not been waited for, so the number is still its own.
        #[allow(unsafe_code)]
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
}

#[cfg(not(unix))]
fn terminate(child: &mut Child) {
    let _ = child.kill();
}

/// `gitTracksPath`.
fn git_tracks_path(launcher: &Launcher, repo_root: &str, target: &str) -> Tracked {
    let relative = path::relative(repo_root, target).replace(path::SEP, "/");
    let args = [
        "--literal-pathspecs",
        "-C",
        repo_root,
        "ls-files",
        "-z",
        "--",
        &relative,
    ];
    let mut command = launcher.command("git");
    command.args(args).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = match bounded_output(command) {
        Ok(output) => output,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Tracked::GitError("git is not installed or not on PATH".to_owned());
        }
        Err(e) => {
            let reason = node_fs::reason(&e);
            let code = reason.split(':').next().unwrap_or_default();
            return Tracked::GitError(format!("spawnSync git {code}"));
        }
    };
    let overflowed = output.stdout.len() + output.stderr.len() > MAX_BUFFER;
    if !overflowed && output.status.success() {
        return Tracked::Yes(!output.stdout.is_empty());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let first_line = stderr
        .split('\n')
        .map(sb_js::trim)
        .find(|line| !line.is_empty());
    Tracked::GitError(match first_line {
        Some(line) => line.to_owned(),
        None if overflowed => "spawnSync git ENOBUFS".to_owned(),
        None => {
            let tail = if stderr.is_empty() {
                String::new()
            } else {
                format!("\n{stderr}")
            };
            format!("Command failed: git {}{tail}", args.join(" "))
        }
    })
}

/// `storedPath`: the path spelled as the file system stores its last name.
fn stored_path(target: &str) -> String {
    let stored = || -> io::Result<String> {
        let parent = path::real(&path::dirname(target))?;
        let name = path::basename(target);
        let names = read_names(&parent)?;
        let stored = if names.iter().any(|n| n == name) {
            name
        } else {
            let lower = sb_js::to_lower_case(name);
            names
                .iter()
                .find(|n| sb_js::to_lower_case(n) == lower)
                .map_or(name, String::as_str)
        };
        Ok(path::join(&[&parent, stored]))
    };
    stored().unwrap_or_else(|_| target.to_owned())
}

fn real_directory(dir: &str) -> String {
    path::real(dir).unwrap_or_else(|_| dir.to_owned())
}

fn is_directory_entry(target: &str) -> bool {
    fs::symlink_metadata(target).is_ok_and(|m| m.is_dir())
}

struct Candidate {
    path: String,
    named_by: Option<&'static str>,
}

struct Refusal {
    reason: String,
    git_error: Option<String>,
}

/// `purgeRefusal`: why a candidate must survive.
fn refusal(
    launcher: &Launcher,
    candidate: &Candidate,
    root: &str,
    source_checkout: bool,
) -> Option<Refusal> {
    let kept = |reason: &str| {
        Some(Refusal {
            reason: reason.to_owned(),
            git_error: None,
        })
    };
    if let Some(named_by) = candidate.named_by
        && is_directory_entry(&candidate.path)
    {
        return kept(&format!(
            "folder named by {named_by} in .env is not a Strada default location"
        ));
    }
    if !source_checkout {
        return None;
    }
    let real_root = real_directory(root);
    let stored = stored_path(&candidate.path);
    if !is_within(&stored, &real_root) {
        return kept("resolves outside the checkout through a symlink");
    }
    if is_within(&stored, &path::join(&[&real_root, ".git"])) {
        return kept("git metadata is never removed");
    }
    match git_tracks_path(launcher, &real_root, &stored) {
        Tracked::GitError(git_error) => Some(Refusal {
            reason: "could not ask git whether it is tracked".to_owned(),
            git_error: Some(git_error),
        }),
        Tracked::Yes(true) => kept("tracked by git; never removed"),
        Tracked::Yes(false) => None,
    }
}

/// What a purge would delete, what it keeps and says so, and git's reason when it gave none.
#[derive(Debug, Default)]
pub(crate) struct Plan {
    pub targets: Vec<String>,
    pub skipped: Vec<String>,
    pub git_error: Option<String>,
}

fn plan_targets(
    launcher: &Launcher,
    root: &str,
    candidates: &[Candidate],
    source_checkout: bool,
    root_label: &str,
) -> Plan {
    let host: Platform = launcher.platform;
    let mut plan = Plan::default();
    for candidate in candidates {
        if paths_equal(&candidate.path, root, host) {
            plan.skipped.push(format!(
                "{} ({root_label} is never removed)",
                candidate.path
            ));
            continue;
        }
        if !is_within(&candidate.path, root) {
            plan.skipped
                .push(format!("{} (outside {root_label})", candidate.path));
            continue;
        }
        if !Path::new(&candidate.path).exists()
            || plan
                .targets
                .iter()
                .any(|t| paths_equal(t, &candidate.path, host))
        {
            continue;
        }
        if let Some(refusal) = refusal(launcher, candidate, root, source_checkout) {
            plan.skipped
                .push(format!("{} ({})", candidate.path, refusal.reason));
            plan.git_error = plan.git_error.or(refusal.git_error);
            continue;
        }
        plan.targets.push(candidate.path.clone());
    }
    plan
}

/// `planRuntimePurge`.
pub(crate) fn plan_runtime_purge(
    launcher: &Launcher,
    config_root: &str,
    source_checkout: bool,
) -> Result<Plan, LauncherError> {
    let env_path = path::join(&[config_root, ".env"]);
    let env = parse_dotenv_file(&env_path)?;
    let mut candidates = Vec::new();
    for (keys, fallback) in RUNTIME_TARGETS {
        let named = keys.iter().find_map(|key| {
            let value = sb_js::trim(env.get(*key)?);
            (!value.is_empty()).then_some((*key, value))
        });
        let configured = named.map(|(_, value)| value);
        let Some(resolved) = resolve_managed_path(config_root, configured, fallback) else {
            continue;
        };
        let default = resolve_managed_path(config_root, None, fallback).unwrap_or_default();
        let named_by = named
            .filter(|_| !paths_equal(&resolved, &default, launcher.platform))
            .map(|(key, _)| key);
        candidates.push(Candidate {
            path: resolved,
            named_by,
        });
    }
    candidates.push(Candidate {
        path: env_path,
        named_by: None,
    });
    Ok(plan_targets(
        launcher,
        config_root,
        &candidates,
        source_checkout,
        "runtime root",
    ))
}

/// `planSourcePreparedPurge`.
pub(crate) fn plan_prepared_purge(launcher: &Launcher, install_root: &str) -> Plan {
    let candidates: Vec<Candidate> = PREPARED_TARGETS
        .iter()
        .filter_map(|fallback| resolve_managed_path(install_root, None, fallback))
        .map(|path| Candidate {
            path,
            named_by: None,
        })
        .collect();
    plan_targets(launcher, install_root, &candidates, true, "install root")
}

/// `checkoutLauncherCommand`: the checkout's own launcher, as a command line.
pub(crate) fn checkout_launcher_command(
    install_root: &str,
    wrapper_kind: Option<&str>,
    platform: Platform,
    args: &str,
) -> String {
    let kind = wrapper_kind
        .filter(|k| !k.is_empty())
        .unwrap_or(if platform == Platform::Win32 {
            "powershell"
        } else {
            "posix"
        });
    let file = |name| path::join(&[install_root, name]);
    match kind {
        "powershell" => format!("& {} {args}", quote_powershell_single(&file("strada.ps1"))),
        "cmd" => format!("{} {args}", quote_cmd_double(&file("strada.cmd"))),
        _ => format!("{} {args}", quote_single(&file("strada"))),
    }
}

/// `askOnTerminal`: anything but a yes is a no, and so is having no terminal.
pub(crate) fn ask_on_terminal(launcher: &Launcher, question: &str) -> bool {
    if !launcher.console.is_tty() {
        return false;
    }
    launcher.console.write(question);
    let mut buffer = [0_u8; 256];
    let mut answer = String::new();
    while !answer.contains('\n') {
        match launcher.console.read(&mut buffer) {
            Ok(0) => break,
            Ok(bytes) => {
                answer.push_str(&String::from_utf8_lossy(
                    buffer.get(..bytes).unwrap_or_default(),
                ));
            }
            Err(_) => return false,
        }
    }
    let first = answer.split('\n').next().unwrap_or_default();
    Regex::new("^y(?:es)?$", "iu")
        .and_then(|mut yes| yes.test(sb_js::trim(first)))
        .unwrap_or(false)
}
