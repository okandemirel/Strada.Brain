//! Which folder the install is, and which holds its state.

use std::path::Path;

use sb_log::runtime_paths::{self, Env, Platform};

use super::context::{Launcher, said};
use super::{bindings, path};

/// `resolveLaunchCwd(env, fallback)`.
pub use sb_log::runtime_paths::resolve_launch_cwd;

/// `resolveStradaHome(env, homeDir, cwd, platform)`. Not the one of `runtime-paths.ts`: an
/// absolute value is normalised here.
pub fn resolve_strada_home(env: &Env, home_dir: &str, cwd: &str, platform: Platform) -> String {
    if let Some(configured) = env
        .get("STRADA_HOME")
        .map(|v| sb_js::trim(v))
        .filter(|v| !v.is_empty())
    {
        return if path::is_absolute(configured) {
            path::normalize(configured)
        } else {
            path::resolve(&[cwd, configured])
        };
    }
    if platform == Platform::Win32 {
        return path::join(&[&bindings::windows::local_app_data(env, home_dir), "Strada"]);
    }
    path::join(&[home_dir, ".strada"])
}

/// `sourceCheckoutFlagForChild(env)`.
pub fn source_checkout_flag_for_child(env: &Env) -> &'static str {
    if runtime_paths::explicit_source_checkout(env) == Some(false) {
        "false"
    } else {
        "true"
    }
}

/// The options of `resolveRuntimeRoots`.
#[derive(Clone, Debug, Default)]
pub struct RootsOptions {
    pub platform: Option<Platform>,
    pub env: Option<Env>,
    pub home_dir: Option<String>,
    pub root_dir: Option<String>,
    pub cwd: Option<String>,
    pub source_checkout: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeRoots {
    pub install_root: String,
    pub source_checkout: bool,
    pub config_root: String,
}

/// `resolveRuntimeRoots(options)`.
pub fn resolve_runtime_roots(launcher: &Launcher, options: &RootsOptions) -> RuntimeRoots {
    let platform = options.platform.unwrap_or(launcher.platform);
    let env = launcher.env_or_own(options.env.as_ref());
    let home_dir = said(options.home_dir.as_deref()).unwrap_or(&launcher.home_dir);
    let install_root = said(options.root_dir.as_deref())
        .unwrap_or(&launcher.root_dir)
        .to_owned();
    let cwd = said(options.cwd.as_deref())
        .map_or_else(|| resolve_launch_cwd(env, home_dir), str::to_owned);
    let source_checkout = options
        .source_checkout
        .or_else(|| runtime_paths::explicit_source_checkout(env))
        .unwrap_or_else(|| Path::new(&path::join(&[&install_root, ".git"])).exists());
    let config_root = if source_checkout {
        install_root.clone()
    } else {
        resolve_strada_home(env, home_dir, &cwd, platform)
    };
    RuntimeRoots {
        install_root,
        source_checkout,
        config_root,
    }
}
