//! A command of the lease's runner, and the two text calls its callers make on the output.

use sb_js::{JsString, is_js_space, trim};

use super::workspace_lease_manager::WorkspaceCommandParams;

/// The parameters of `git <args>` in `cwd`.
pub(crate) fn params(args: &[&str], cwd: &str, timeout_ms: f64) -> WorkspaceCommandParams {
    WorkspaceCommandParams {
        command: "git".to_owned(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        cwd: cwd.to_owned(),
        timeout_ms,
        max_output: None,
        env: None,
    }
}

/// `text.split(/\s+/).filter(Boolean)`.
pub(crate) fn words(text: &str) -> Vec<&str> {
    text.split(is_js_space).filter(|w| !w.is_empty()).collect()
}

/// `text.trim().slice(0, units)`, which may cut a character in half.
pub(crate) fn clip(text: &str, units: i64) -> JsString {
    JsString::from(trim(text)).slice(0, Some(units))
}
