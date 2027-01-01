//! `goals/decomposition-failure-archive.ts`: a decomposition reply the parser could not read is
//! kept whole on disk, one file per failure, up to a cap.

use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};

use sb_js::JsString;
use sb_js::date::to_iso_string;
use sb_log::runtime_paths::Env;

pub const DECOMPOSITION_FAILURE_CAP: usize = 200;

/// `os.homedir()` and `os.tmpdir()` read the process, whatever `env` holds. A `HOME` that is set
/// and empty is the home.
fn home_dir() -> String {
    if !cfg!(windows) {
        return sb_log::runtime_paths::home_dir();
    }
    std::env::home_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn tmp_dir() -> String {
    if cfg!(windows) {
        return sb_log::node_process::windows_tmpdir(sb_log::runtime_paths::env_var);
    }
    let dir = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(|name| sb_log::runtime_paths::env_var_os(name).filter(|v| !v.is_empty()))
        .map_or_else(|| "/tmp".to_owned(), |v| v.to_string_lossy().into_owned());
    match dir.strip_suffix('/') {
        Some(cut) if !cut.is_empty() => cut.to_owned(),
        _ => dir,
    }
}

pub fn decomposition_failure_root(env: &Env) -> String {
    let set = |name: &str| env.get(name).filter(|v| !v.is_empty());
    if let Some(dir) = set("STRADA_DECOMPOSITION_FAILURE_DIR") {
        return dir.clone();
    }
    if set("VITEST").is_some() {
        return sb_js::path::join(&[&tmp_dir(), "strada-decomposition-failures"]);
    }
    let home = env.get("STRADA_HOME").cloned().unwrap_or_else(home_dir);
    sb_js::path::join(&[&home, ".strada", "analysis", "decomposition-failures"])
}

/// The path of the archived reply, or `None` when nothing could be written. `at` is now when not
/// given.
pub fn archive_decomposition_failure(
    text: &JsString,
    root: &str,
    at: Option<f64>,
) -> Option<String> {
    std::fs::create_dir_all(root).ok()?;
    let mut entries = 0;
    for entry in std::fs::read_dir(root).ok()? {
        entry.ok()?;
        entries += 1;
    }
    if entries >= DECOMPOSITION_FAILURE_CAP {
        return None;
    }
    // A time `toISOString` refuses is caught with the rest.
    let stamp = to_iso_string(at.unwrap_or_else(sb_rt::date_now))?.replace([':', '.'], "-");
    for n in 0..50 {
        let suffix = if n == 0 {
            String::new()
        } else {
            format!("-{n}")
        };
        let file = sb_js::path::join(&[root, &format!("{stamp}{suffix}.txt")]);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        match options.open(&file) {
            Ok(mut handle) => {
                handle.write_all(text.to_string_lossy().as_bytes()).ok()?;
                return Some(file);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
    }
    None
}
