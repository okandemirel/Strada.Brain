//! The file calls both extractors make: `realpath`, `glob` and `relative`.

use std::io::ErrorKind;
use std::path::Path;

use sb_js::JsError;
use sb_js::glob::{Glob, Ignore, glob};
use sb_log::node_fs;

use crate::agents::tools::unity::meta_file_utils::cwd;

/// `await realpath(resolve(path))`.
pub(super) fn real_path(source_path: &str) -> Result<String, JsError> {
    let path = sb_js::path::resolve(&[source_path], cwd);
    if path.contains('\0') {
        return Err(JsError {
            kind: sb_js::ErrorKind::TypeError,
            message: node_fs::null_byte_path("path", &path),
        });
    }
    sb_log::node_fs::canonicalize(&path)
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| JsError {
            kind: sb_js::ErrorKind::TypeError,
            message: format!("{}, realpath '{path}'", node_fs::reason(&e)),
        })
}

/// `await glob(pattern, { cwd, absolute: true, ignore })`.
pub(super) fn find(root: &str, pattern: &str, ignore: &[String]) -> Result<Vec<String>, JsError> {
    let ignore: Vec<&str> = ignore.iter().map(String::as_str).collect();
    let mut options = Glob::new(Path::new(root));
    options.absolute = true;
    options.ignore = Ignore::Patterns(&ignore);
    glob(&[pattern], &options)
}

pub(super) fn relative(from: &str, to: &str) -> String {
    sb_js::path::relative(from, to, cwd)
}

fn node_error(e: &std::io::Error, call: &str) -> JsError {
    JsError {
        kind: sb_js::ErrorKind::TypeError,
        message: format!("{}, {call}", node_fs::reason(e)),
    }
}

/// `rmSync(path, { recursive: true, force: true })`.
pub(crate) fn remove_dir(path: &str) -> Result<(), JsError> {
    // On Windows neither is one through a link that never ends (`ERROR_CANT_RESOLVE_FILENAME`).
    let absent = |e: &std::io::Error| {
        matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
            || (cfg!(windows) && e.raw_os_error() == Some(1921))
    };
    let text = |e: &std::io::Error| {
        let text = e.to_string();
        text.split(" (os error")
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    let failed = |message: String| JsError {
        kind: sb_js::ErrorKind::TypeError,
        message,
    };
    let removed = match std::fs::symlink_metadata(path) {
        Ok(kind) if kind.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => node_fs::remove_file(path),
        // A path below a file is no more there than one that is missing.
        Err(e) if absent(&e) => return Ok(()),
        Err(e) if e.kind() != ErrorKind::PermissionDenied => {
            return Err(failed(format!(", Unknown error: {} '{path}'", text(&e))));
        }
        Err(e) => Err(e),
    };
    match removed {
        Err(e) if e.kind() != ErrorKind::NotFound => {
            let reason = node_fs::reason(&e);
            let code = reason.split(':').next().unwrap_or_default();
            Err(failed(format!("{code}, {}: '{path}'", text(&e))))
        }
        _ => Ok(()),
    }
}

/// `renameSync(from, to)`.
pub(crate) fn rename(from: &str, to: &str) -> Result<(), JsError> {
    sb_log::node_fs::rename(from, to)
        .map_err(|e| node_error(&e, &format!("rename '{from}' -> '{to}'")))
}
