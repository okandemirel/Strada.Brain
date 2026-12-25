//! Which directories a call's file tools may reach.

use sb_js::path::resolve;
use sb_log::runtime_paths::safe_current_working_directory;

/// Keeps `allowedPaths` consistent with the project the call actually runs against: the call's
/// `projectPath` is added only when the configured list does not already cover it.
pub fn resolve_allowed_paths(
    configured: Option<&[String]>,
    project_path: &str,
) -> Option<Vec<String>> {
    let configured = configured?;
    if configured.is_empty() {
        return Some(Vec::new());
    }
    let cwd = || safe_current_working_directory("/");
    // Both sides resolved.
    let project = resolve(&[project_path], cwd);
    let covered = configured.iter().any(|allowed| {
        let normalized = resolve(&[allowed], cwd);
        project == normalized
            || project.starts_with(&format!("{normalized}{}", std::path::MAIN_SEPARATOR))
    });
    let mut out = configured.to_vec();
    if !covered {
        out.push(project_path.to_owned());
    }
    Some(out)
}
