//! Where things are: the stores, `mcp.json` and the Unity project.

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

/// A path as the file system calls of this process read it.
pub(super) fn absolute(p: &str, host: &Host) -> String {
    path::resolve(&[&host.cwd, p], || host.cwd.clone())
}

/// `existsSync(p)`.
pub(super) fn exists(p: &str, host: &Host) -> bool {
    if p.is_empty() {
        return false;
    }
    let p = if path::is_absolute(p) {
        p.to_owned()
    } else {
        format!("{}/{p}", host.cwd)
    };
    fs::metadata(p).is_ok()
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

/// `realpathSync(p)`: each part of the resolved path is asked in turn, so a failure names the
/// part and the call that failed.
fn realpath_sync(p: &str, host: &Host) -> Result<String, String> {
    let mut full = absolute(p, host);
    'resolve: loop {
        let mut current = String::new();
        let mut rest = full.as_str();
        while let Some(part_and_rest) = rest.strip_prefix('/') {
            let (part, after) = part_and_rest.find('/').map_or((part_and_rest, ""), |at| {
                part_and_rest.split_at_checked(at).unwrap_or_default()
            });
            rest = after;
            if part.is_empty() {
                continue;
            }
            let base = format!("{current}/{part}");
            let found = fs::symlink_metadata(&base).map_err(|e| failed(&e, "lstat", &base))?;
            if found.file_type().is_symlink() {
                fs::metadata(&base).map_err(|e| failed(&e, "stat", &base))?;
                let target = fs::read_link(&base).map_err(|e| failed(&e, "readlink", &base))?;
                let parent = if current.is_empty() { "/" } else { &current };
                let target = target.to_string_lossy();
                let remaining = rest.trim_start_matches('/');
                full = path::resolve(&[parent, &target, remaining], || host.cwd.clone());
                continue 'resolve;
            }
            current = base;
        }
        return Ok(if current.is_empty() {
            "/".to_owned()
        } else {
            current
        });
    }
}

/// The project path must exist and be a directory; the value is its real path.
pub fn validate_project_path(project_path: &str, host: &Host) -> Result<String, String> {
    let missing =
        |message: &str| format!("UNITY_PROJECT_PATH does not exist: {project_path} ({message})");
    let real = realpath_sync(project_path, host).map_err(|m| missing(&m))?;
    let stats = fs::metadata(&real).map_err(|e| missing(&failed(&e, "stat", &real)))?;
    if !stats.is_dir() {
        return Err(format!(
            "UNITY_PROJECT_PATH is not a directory: {project_path}"
        ));
    }
    Ok(real)
}
