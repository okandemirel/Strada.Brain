//! Where things are: the stores, `mcp.json` and the Unity project.

#[cfg(not(windows))]
use std::collections::HashSet;
use std::fs;
use std::io;

use sb_js::path;
use sb_log::node_fs;
use sb_log::runtime_paths::{self, Env};

use super::loader::Host;

const DEFAULT_DIR: &str = ".strada-memory";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryDbPath {
    pub path: String,
    /// The default under the home, when the working directory's older store was kept instead.
    pub legacy_kept: Option<String>,
}

/// `resolveStradaHome(env)` with its default arguments.
fn strada_home(env: &Env, host: &Host) -> String {
    let launch_cwd = env
        .get("STRADA_LAUNCH_CWD")
        .map(|v| sb_js::trim(v))
        .filter(|v| !v.is_empty())
        .unwrap_or(&host.cwd)
        .to_owned();
    runtime_paths::resolve_strada_home(env, &host.home_dir, &launch_cwd, host.platform)
}

/// A path as the file system calls of this process read it: `..` stays, so that it leaves the
/// folder a link leads to.
pub(super) fn absolute(p: &str, host: &Host) -> String {
    if path::is_absolute(p) {
        p.to_owned()
    } else {
        format!("{}/{p}", host.cwd)
    }
}

/// `existsSync(p)`.
pub(super) fn exists(p: &str, host: &Host) -> bool {
    !p.is_empty() && fs::metadata(absolute(p, host)).is_ok()
}

/// Where the databases live: a named path, else `.strada-memory` under an explicit
/// `STRADA_HOME`, unless the working directory already holds a store.
pub fn resolve_memory_db_path(
    configured: Option<&str>,
    env: &Env,
    cwd: &str,
    host: &Host,
) -> MemoryDbPath {
    let found = |path: &str| MemoryDbPath {
        path: path.to_owned(),
        legacy_kept: None,
    };
    if let Some(configured) = configured.filter(|c| !sb_js::trim(c).is_empty()) {
        return found(configured);
    }
    if env
        .get("STRADA_HOME")
        .is_none_or(|home| sb_js::trim(home).is_empty())
    {
        return found(DEFAULT_DIR);
    }
    let legacy = path::join(&[cwd, DEFAULT_DIR]);
    let under_home = path::join(&[&strada_home(env, host), DEFAULT_DIR]);
    if legacy == under_home {
        return found(&under_home);
    }
    if exists(&legacy, host) {
        MemoryDbPath {
            path: legacy,
            legacy_kept: Some(under_home),
        }
    } else {
        found(&under_home)
    }
}

/// Where `mcp.json` lives: `MCP_CONFIG_PATH`, else the app home; a file at the old location is
/// still read.
pub fn resolve_mcp_config_path(env: &Env, host: &Host) -> String {
    if let Some(explicit) = env.get("MCP_CONFIG_PATH") {
        return explicit.clone();
    }
    let current = path::join(&[&strada_home(env, host), "mcp.json"]);
    if exists(&current, host) {
        return current;
    }
    let base = env.get("STRADA_HOME").unwrap_or(&host.home_dir);
    let legacy = path::join(&[base, ".strada", "mcp.json"]);
    if exists(&legacy, host) {
        legacy
    } else {
        current
    }
}

fn failed(e: &io::Error, syscall: &str, path: &str) -> String {
    format!("{}, {syscall} '{path}'", node_fs::reason(e))
}

#[cfg(unix)]
fn is_pipe_or_socket(found: &fs::Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt;
    found.file_type().is_fifo() || found.file_type().is_socket()
}

#[cfg(not(any(unix, windows)))]
fn is_pipe_or_socket(_found: &fs::Metadata) -> bool {
    false
}

/// `realpathSync(p)`: each part of the path is asked in turn, so a failure names the part and
/// the call that failed. `..` is taken from the real path walked so far.
pub fn realpath_sync(p: &str, cwd: &str) -> Result<String, String> {
    #[cfg(windows)]
    return realpath_sync_windows(p, cwd);
    #[cfg(not(windows))]
    realpath_sync_walk(p, cwd)
}

/// Node's own walk, which `sb_log` has: drive roots, `\\` and junctions.
#[cfg(windows)]
fn realpath_sync_windows(p: &str, cwd: &str) -> Result<String, String> {
    let full = path::resolve(&[cwd, p], || cwd.to_owned());
    // Node asks by the namespaced name (`\\?\C:\…`), under which a part that ends in a space
    // or a dot is not there.
    if let ("lstat", at) = failing_part(&full)
        && std::path::Path::new(&at)
            .file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with([' ', '.']))
    {
        return Err(failed(&node_fs::node_error("ENOENT"), "lstat", &at));
    }
    sb_log::node_fs::realpath_js(&full).map_err(|e| {
        let (call, at) = failing_part(&full);
        failed(&e, call, &at)
    })
}

/// The call of Node's walk that failed, and the part of the path it was asked about: a part
/// that is not there fails `lstat`, a link to nothing fails `stat`.
#[cfg(windows)]
fn failing_part(full: &str) -> (&'static str, String) {
    let mut parts: Vec<&std::path::Path> = std::path::Path::new(full).ancestors().collect();
    parts.reverse();
    for part in parts {
        let at = part.to_string_lossy().into_owned();
        let named = if at.as_bytes().get(1) == Some(&b':') {
            std::path::PathBuf::from(format!(r"\\?\{at}"))
        } else {
            part.to_path_buf()
        };
        match fs::symlink_metadata(named) {
            Err(_) => return ("lstat", at),
            Ok(found) if found.is_symlink() && fs::metadata(part).is_err() => return ("stat", at),
            Ok(_) => {}
        }
    }
    ("lstat", full.to_owned())
}

#[cfg(not(windows))]
fn realpath_sync_walk(p: &str, cwd: &str) -> Result<String, String> {
    let mut full = if path::is_absolute(p) {
        p.to_owned()
    } else {
        format!("{cwd}/{p}")
    };
    let mut known = HashSet::new();
    let mut reached_pipe_or_socket = false;
    'resolve: loop {
        let mut rest = full.trim_start_matches('/');
        let mut current: String = full.chars().take_while(|c| *c == '/').collect();
        while !rest.is_empty() {
            let (part, after) = rest.split_once('/').unwrap_or((rest, ""));
            rest = after;
            if part.is_empty() || part == "." {
                continue;
            }
            if part == ".." {
                // Node adds the slash after the root's own too.
                current = format!("{}/", path::dirname(&current));
                continue;
            }
            let base = format!("{current}{part}");
            if known.contains(&base) {
                // Below a link to a pipe or a socket the walk stops.
                if reached_pipe_or_socket {
                    break;
                }
            } else {
                let found = fs::symlink_metadata(&base).map_err(|e| failed(&e, "lstat", &base))?;
                if found.file_type().is_symlink() {
                    let target = fs::metadata(&base).map_err(|e| failed(&e, "stat", &base))?;
                    reached_pipe_or_socket = is_pipe_or_socket(&target);
                    let target = fs::read_link(&base).map_err(|e| failed(&e, "readlink", &base))?;
                    let target = target.to_string_lossy();
                    let before = if path::is_absolute(&target) {
                        ""
                    } else {
                        &current
                    };
                    full = if rest.is_empty() {
                        format!("{before}{target}")
                    } else {
                        format!("{before}{target}/{rest}")
                    };
                    continue 'resolve;
                }
            }
            current = format!("{base}/");
            known.insert(base);
        }
        return Ok(path::resolve(&[&full], || cwd.to_owned()));
    }
}

/// The project path must exist and be a directory; the value is its real path.
pub fn validate_project_path(project_path: &str, host: &Host) -> Result<String, String> {
    let missing =
        |message: &str| format!("UNITY_PROJECT_PATH does not exist: {project_path} ({message})");
    let real = realpath_sync(project_path, &host.cwd).map_err(|m| missing(&m))?;
    let stats = fs::metadata(&real).map_err(|e| missing(&failed(&e, "stat", &real)))?;
    if !stats.is_dir() {
        return Err(format!(
            "UNITY_PROJECT_PATH is not a directory: {project_path}"
        ));
    }
    Ok(real)
}
