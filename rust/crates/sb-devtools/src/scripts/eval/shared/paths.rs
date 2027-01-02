//! `defaultPaths`: where the runtime keeps its log and databases.

use sb_log::runtime_paths::Env;

use super::sqlite_ro::{cwd, exists};

/// What `STRADA_SOURCE_CHECKOUT` says, or `None` when it says nothing.
fn explicit_source_checkout(env: &Env) -> Option<bool> {
    let raw = sb_js::to_lower_case(sb_js::trim(env.get("STRADA_SOURCE_CHECKOUT")?));
    match raw.as_str() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultPaths {
    pub home: String,
    pub memory_dir: String,
    pub log: String,
    pub source_checkout: bool,
}

/// `defaultPaths`: where the runtime keeps its log and databases.
#[must_use]
pub fn default_paths(
    env: &Env,
    home_dir: &str,
    install_root: &str,
    platform: &str,
) -> DefaultPaths {
    let install_root = env
        .get("STRADA_INSTALL_ROOT")
        .map_or(install_root, String::as_str);
    let trimmed = |name: &str| {
        env.get(name)
            .map(|v| sb_js::trim(v))
            .filter(|v| !v.is_empty())
    };
    let source_checkout = explicit_source_checkout(env)
        .unwrap_or_else(|| exists(&sb_js::path::join(&[install_root, ".git"])));
    let home = if source_checkout {
        install_root.to_owned()
    } else if let Some(strada_home) = trimmed("STRADA_HOME") {
        let base = trimmed("STRADA_LAUNCH_CWD").map_or_else(cwd, str::to_owned);
        sb_js::path::resolve(&[&base, strada_home], cwd)
    } else if platform == "win32" {
        let local = env
            .get("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map_or_else(
                || sb_js::path::join(&[home_dir, "AppData", "Local"]),
                String::clone,
            );
        sb_js::path::join(&[&local, "Strada"])
    } else {
        sb_js::path::join(&[home_dir, ".strada"])
    };
    let under = |value: &str| sb_js::path::resolve(&[&home, value], cwd);
    DefaultPaths {
        memory_dir: under(trimmed("MEMORY_DB_PATH").unwrap_or(".strada-memory")),
        log: under(trimmed("LOG_FILE").unwrap_or("strada-brain.log")),
        source_checkout,
        home,
    }
}
