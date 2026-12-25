//! The file calls both extractors make: `realpath`, `glob` and `relative`.

use std::path::Path;

use sb_js::glob::{Glob, Ignore, glob};
use sb_js::{ErrorKind, JsError};
use sb_log::node_fs;

use crate::agents::tools::unity::meta_file_utils::cwd;

/// `await realpath(resolve(path))`.
pub(super) fn real_path(source_path: &str) -> Result<String, JsError> {
    let path = sb_js::path::resolve(&[source_path], cwd);
    if path.contains('\0') {
        return Err(JsError {
            kind: ErrorKind::TypeError,
            message: node_fs::null_byte_path("path", &path),
        });
    }
    std::fs::canonicalize(&path)
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| JsError {
            kind: ErrorKind::TypeError,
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
        kind: ErrorKind::TypeError,
        message: format!("{}, {call}", node_fs::reason(e)),
    }
}

/// `rmSync(path, { recursive: true, force: true })`.
pub(crate) fn remove_dir(path: &str) -> Result<(), JsError> {
    let found = std::fs::symlink_metadata(path);
    let removed = match found {
        Ok(kind) if kind.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(e) => Err(e),
    };
    match removed {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(node_error(&e, &format!("rm '{path}'")))
        }
        _ => Ok(()),
    }
}

/// `renameSync(from, to)`.
pub(crate) fn rename(from: &str, to: &str) -> Result<(), JsError> {
    std::fs::rename(from, to).map_err(|e| node_error(&e, &format!("rename '{from}' -> '{to}'")))
}
