//! The venv's interpreter and identity, and what the model subprocesses may read.

use std::collections::HashSet;

use sb_js::number::number_to_string;
use sb_js::path;
use sb_proc::agents::tools::shell_env_policy::{
    PASSTHROUGH_VAR, SHELL_ENV_ALLOWLIST, build_shell_env,
};
use sb_proc::host::object_order;

use super::layout;
use crate::assets_local::machine;
use crate::assets_local::model_catalog::LocalModelSpec;
use crate::fsx;

/// What identifies this venv: the interpreter link and pyvenv.cfg as they were created. Empty
/// when there is no venv.
#[must_use]
pub fn venv_identity() -> String {
    let Ok(py) = std::fs::symlink_metadata(venv_python()) else {
        return String::new();
    };
    #[cfg(unix)]
    let ino = {
        use std::os::unix::fs::MetadataExt as _;
        py.ino()
    };
    #[cfg(not(unix))]
    let ino = 0_u64;
    let cfg = fsx::modified(&path::join(&[&layout::venv(), "pyvenv.cfg"]))
        .map(number_to_string)
        .unwrap_or_default();
    identity(fsx::mtime_ms(&py), ino, &cfg)
}

/// `${py.mtimeMs}:${py.ino}:${cfg}`: the inode is a number there, so one past 2^53 is rounded.
#[allow(clippy::cast_precision_loss)]
fn identity(mtime_ms: f64, ino: u64, cfg: &str) -> String {
    format!(
        "{}:{}:{cfg}",
        number_to_string(mtime_ms),
        number_to_string(ino as f64)
    )
}

/// Read by pip, git and the Hugging Face / torch stack for their own configuration.
const MODEL_ENV_PREFIXES: [&str; 3] = ["HF_", "PIP_", "PYTORCH_"];
const MODEL_ENV_NAMES: [&str; 11] = [
    "HUGGING_FACE_HUB_TOKEN",
    "XDG_CACHE_HOME",
    "CUDA_VISIBLE_DEVICES",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "REQUESTS_CA_BUNDLE",
    "CURL_CA_BUNDLE",
    "GIT_SSL_CAINFO",
    "GIT_SSL_CAPATH",
    "PYTHONIOENCODING",
    "PYTHONUTF8",
];

fn set(env: &mut Vec<(String, String)>, key: &str, value: &str) {
    match env.iter_mut().find(|(own, _)| own == key) {
        Some((_, own)) => value.clone_into(own),
        None => env.push((key.to_owned(), value.to_owned())),
    }
}

/// The shell tool's default-deny environment, without its operator passthrough, plus what the
/// model stack reads for its own configuration, plus `overrides`.
#[must_use]
pub fn model_subprocess_env(
    source: &[(String, String)],
    overrides: &[(&str, &str)],
    platform: &str,
) -> Vec<(String, String)> {
    let base: Vec<(String, Option<String>)> = source
        .iter()
        .filter(|(key, _)| key != PASSTHROUGH_VAR)
        .map(|(key, value)| (key.clone(), Some(value.clone())))
        .collect();
    let mut env = build_shell_env(&base, &[]).env;
    let mut held: HashSet<String> = env.iter().map(|(key, _)| key.clone()).collect();
    let windows: HashSet<String> = SHELL_ENV_ALLOWLIST
        .iter()
        .map(|k| sb_js::to_lower_case(k))
        .collect();
    for (key, value) in object_order(source) {
        if held.contains(key) {
            continue;
        }
        let model_setting = MODEL_ENV_NAMES.contains(&key.as_str())
            || MODEL_ENV_PREFIXES.iter().any(|p| key.starts_with(p));
        // Windows names are case-insensitive (`Path`, `SYSTEMROOT`): match them so.
        let windows_basic = platform == "win32" && windows.contains(&sb_js::to_lower_case(key));
        if model_setting || windows_basic {
            held.insert(key.clone());
            env.push((key.clone(), value.clone()));
        }
    }
    for (key, value) in overrides {
        set(&mut env, key, value);
    }
    // An override may be named like an index, and those stand first.
    object_order(&env)
        .into_iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

pub(super) fn venv_python() -> String {
    path::join(&[&layout::venv(), "bin", "python3"])
}

pub(super) fn env_with_weights() -> Vec<(String, String)> {
    model_subprocess_env(
        &machine::env(),
        &[("HF_HOME", &layout::weights())],
        machine::platform(),
    )
}

pub(super) fn env_for_repo(spec: &LocalModelSpec) -> Vec<(String, String)> {
    let mut env = env_with_weights();
    let repo = path::join(&[&layout::root_dir(), "src", &spec.id]);
    set(&mut env, "PYTHONPATH", &repo);
    env
}

#[cfg(test)]
mod tests {
    use super::identity;

    #[test]
    fn an_inode_past_the_safe_integers_is_the_number_node_reads() {
        assert_eq!(identity(1.5, 42, "7"), "1.5:42:7");
        assert_eq!(
            identity(1.5, 9_007_199_254_740_993, ""),
            "1.5:9007199254740992:"
        );
    }
}
