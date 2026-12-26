//! `unity-cli-path.ts`: where the Unity Hub CLI (`unity`) lives on this machine.

use sb_js::path;

use crate::assets_local::machine;

pub const UNITY_CLI_ENV: &str = "STRADA_UNITY_CLI";

/// The path to try: the override when set, else `~/.unity/bin/unity`.
#[must_use]
pub fn resolve_unity_cli_path_in(env: &[(String, String)], home: &str) -> String {
    let set = env
        .iter()
        .find(|(key, _)| key == UNITY_CLI_ENV)
        .map(|(_, value)| sb_js::trim(value))
        .filter(|value| !value.is_empty());
    match set {
        Some(path) => path.to_owned(),
        None => path::join(&[home, ".unity", "bin", "unity"]),
    }
}

/// [`resolve_unity_cli_path_in`] this process.
#[must_use]
pub fn resolve_unity_cli_path() -> String {
    resolve_unity_cli_path_in(&machine::env(), &machine::homedir())
}

/// The sentence a caller appends when the CLI is not where it looked.
#[must_use]
pub fn unity_cli_missing_help() -> String {
    format!("Set {UNITY_CLI_ENV} to the Unity Hub CLI binary if it is installed elsewhere.")
}
