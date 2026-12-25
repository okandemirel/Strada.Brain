//! Absolute paths taken out of an error message before it leaves the process.

use std::sync::OnceLock;

use sb_log::runtime_paths::home_dir;

static HOME: OnceLock<String> = OnceLock::new();

/// `os.homedir()`, read once.
fn redact_home() -> &'static str {
    HOME.get_or_init(home_dir)
}

/// Fixes the home folder for a test, before the first redaction.
#[cfg(any(test, feature = "test-hooks"))]
pub fn set_redact_home(home: &str) {
    let _ = HOME.set(home.to_owned());
}

/// The root (and its real path, when given and different) becomes `<vault>`, the home
/// directory `<home>`.
pub fn redact_paths_in_message(msg: &str, root_path: &str, realpath_root: Option<&str>) -> String {
    let mut out = msg.to_owned();
    if msg.is_empty() {
        return out;
    }
    if !root_path.is_empty() {
        out = out.replace(root_path, "<vault>");
        if let Some(real) = realpath_root
            && !real.is_empty()
            && real != root_path
        {
            out = out.replace(real, "<vault>");
        }
    }
    let home = redact_home();
    if !home.is_empty() && home != "/" && home != root_path {
        out = out.replace(home, "<home>");
    }
    out
}
