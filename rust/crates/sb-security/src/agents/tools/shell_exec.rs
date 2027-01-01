//! `redirectSourceProjectPath` and `redirectSourceWorkingDirectory` of
//! `src/agents/tools/shell-exec.ts`.

use sb_js::path::{self, win32};

use crate::security::path_guard::{PathApi, normalize_tool_path_input};

/// The command as `shell_exec` runs it in `project_root`: the source project's path, named
/// inside it, is pointed at the workspace.
pub fn redirect_source_project_path(
    command: &str,
    source_root: Option<&str>,
    project_root: &str,
) -> String {
    match source_root.filter(|s| !s.is_empty() && *s != project_root) {
        Some(source) => command.replace(source, project_root),
        None => command.to_owned(),
    }
}

/// `working_directory` as `shell_exec` reads it: an absolute path into the source project names
/// the workspace's twin.
pub fn redirect_source_working_directory(
    requested: &str,
    source_root: Option<&str>,
    project_root: &str,
    paths: PathApi,
) -> String {
    let absolute = match paths {
        PathApi::Posix => path::posix::is_absolute(requested),
        PathApi::Win32 => win32::is_absolute(requested),
    };
    let source = source_root.filter(|s| !s.is_empty() && *s != project_root);
    match source {
        Some(source) if !requested.is_empty() && absolute => {
            normalize_tool_path_input(source, requested, paths)
                .unwrap_or_else(|_| requested.to_owned())
        }
        _ => requested.to_owned(),
    }
}
