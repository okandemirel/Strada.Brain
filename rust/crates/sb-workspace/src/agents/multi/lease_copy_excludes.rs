//! `agents/multi/lease-copy-excludes.ts`: the directory names a lease leaves out.

use sb_js::trim;

use super::workspace_lease_manager::DEFAULT_WORKSPACE_COPY_EXCLUDES;

/// `WORKSPACE_COPY_EXCLUDES` of `env` when it is set, else the default list.
pub fn workspace_copy_excludes(env: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    match env("WORKSPACE_COPY_EXCLUDES").filter(|value| !value.is_empty()) {
        Some(value) => value
            .split(',')
            .map(trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect(),
        None => DEFAULT_WORKSPACE_COPY_EXCLUDES.map(str::to_owned).to_vec(),
    }
}

/// `process.env[name]`.
pub fn process_env(name: &str) -> Option<String> {
    std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
}
