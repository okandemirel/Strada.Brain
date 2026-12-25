//! The files the analysis reads, by their extension.

use std::path::Path;

use sb_js::glob::{Glob, Ignore, glob};
use sb_js::{ErrorKind, JsError};
use sb_log::node_fs;

use crate::agents::tools::unity::meta_file_utils::cwd;

/// `await glob(pattern, { cwd, absolute: true, ignore })` of a project.
pub(super) fn find(project_path: &str, pattern: &str) -> Result<Vec<String>, JsError> {
    let root = sb_js::path::resolve(&[project_path], cwd);
    // The glob hands its root to `readdir`, which refuses a NUL.
    if root.contains('\0') {
        return Err(JsError {
            kind: ErrorKind::TypeError,
            message: node_fs::null_byte_path("path", &root),
        });
    }
    let mut options = Glob::new(Path::new(&root));
    options.absolute = true;
    options.ignore = Ignore::Patterns(&["**/node_modules/**", "**/Library/**", "**/Temp/**"]);
    glob(&[pattern], &options)
}

pub(super) fn relative(from: &str, to: &str) -> String {
    sb_js::path::relative(from, to, cwd)
}
