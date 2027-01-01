//! `src/daemon/deployment/validate-script-path.ts`.

use sb_config::config::config::realpath_sync;
use sb_js::path;

use super::deployment_types::DeployError;

pub(crate) fn current_dir() -> String {
    std::env::current_dir()
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `path.resolve(...parts)` of this platform.
pub(crate) fn resolve(parts: &[&str]) -> String {
    if cfg!(windows) {
        path::win32::resolve(parts, current_dir)
    } else {
        path::resolve(parts, current_dir)
    }
}

const SEP: char = if cfg!(windows) { '\\' } else { '/' };

fn inside(path: &str, root: &str) -> bool {
    path.starts_with(&format!("{root}{SEP}")) || path == root
}

/// `accessSync(path, X_OK)`; on Windows Node asks only whether the name is there
/// (`GetFileAttributesW`, which does not follow a link).
#[cfg(unix)]
fn executable(path: &str) -> bool {
    let Ok(name) = std::ffi::CString::new(path) else {
        return false;
    };
    // SAFETY: `name` is a C string that lives for the call.
    #[allow(unsafe_code)]
    let allowed = unsafe { libc::access(name.as_ptr(), libc::X_OK) } == 0;
    allowed
}

#[cfg(not(unix))]
fn executable(path: &str) -> bool {
    std::fs::symlink_metadata(sb_log::node_fs::named(path)).is_ok()
}

/// The resolved, link-free path of a script inside `project_root` that may be executed.
pub fn validate_script_path(script_path: &str, project_root: &str) -> Result<String, DeployError> {
    let normalized_root = resolve(&[project_root]);
    let resolved = resolve(&[&normalized_root, script_path]);

    if !inside(&resolved, &normalized_root) {
        return Err(DeployError::new(format!(
            "Script path traversal detected: \"{script_path}\" resolves outside project root"
        )));
    }

    if !executable(&resolved) {
        return Err(DeployError::new(format!(
            "Script not found or not executable: \"{resolved}\""
        )));
    }

    let cwd = current_dir();
    match realpath_sync(&resolved, &cwd) {
        Ok(real) => {
            let real_root = realpath_sync(&normalized_root, &cwd).unwrap_or(normalized_root);
            if !inside(&real, &real_root) {
                return Err(DeployError::new(format!(
                    "Script path traversal via symlink: \"{script_path}\" resolves to \"{real}\" outside project root"
                )));
            }
            Ok(real)
        }
        // The original tells its own error from a failed `realpathSync` by the message.
        Err(message) if message.contains("traversal via symlink") => Err(DeployError::new(message)),
        Err(_) => Ok(resolved),
    }
}
