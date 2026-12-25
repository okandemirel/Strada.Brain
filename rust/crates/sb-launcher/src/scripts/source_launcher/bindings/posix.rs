//! The `sh` wrappers.

use sb_log::runtime_paths::Env;

use super::super::context::said;
use super::super::path;

pub fn quote_single(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// `getPosixInstallDir`.
pub fn install_dir(env: &Env, home_dir: &str) -> String {
    said(env.get("XDG_BIN_HOME").map(String::as_str))
        .map_or_else(|| path::join(&[home_dir, ".local", "bin"]), str::to_owned)
}

/// `buildPosixWrapper({ wrapperPath })`.
pub fn wrapper(root_dir: &str, wrapper_path: &str) -> String {
    let launcher = quote_single(&path::join(&[root_dir, "scripts", "source-launcher.mjs"]));
    let wrapper_path = quote_single(wrapper_path);
    format!(
        "#!/bin/sh\nNODE_BIN=\"${{STRADA_NODE_PATH:-node}}\"\nexec \"$NODE_BIN\" {launcher} --wrapper-kind posix --wrapper-path {wrapper_path} \"$@\"\n"
    )
}
