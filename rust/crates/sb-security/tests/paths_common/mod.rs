//! Helpers of the path tests. Each test binary uses some of them.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;

use sb_log::node_fs::symlink;

use sb_security::security::path_guard::{PathValidationResult, ValidatePathOptions, validate_path};

pub const PLAIN: ValidatePathOptions = ValidatePathOptions {
    allow_missing_parents: false,
    write: false,
};
pub const ALLOW_MISSING: ValidatePathOptions = ValidatePathOptions {
    allow_missing_parents: true,
    write: false,
};
pub const WRITE: ValidatePathOptions = ValidatePathOptions {
    allow_missing_parents: false,
    write: true,
};
pub const WRITE_ALLOW_MISSING: ValidatePathOptions = ValidatePathOptions {
    allow_missing_parents: true,
    write: true,
};

pub const SENSITIVE: &str = "Access to sensitive files is not permitted";

pub fn on_spine<T: Clone + 'static>(future: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(future).expect("a runtime")
}

pub fn validate(root: &str, path: &str, options: ValidatePathOptions) -> PathValidationResult {
    let (root, path) = (root.to_owned(), path.to_owned());
    on_spine(async move { validate_path(&root, &path, options).await.unwrap() })
}

pub fn mkdirs(path: &str) {
    fs::create_dir_all(path).unwrap();
}

pub fn write(path: &str, content: &str) {
    fs::write(path, content).unwrap();
}

pub fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap()
}

pub fn link(target: &str, at: &str) {
    symlink(target, at).unwrap();
}

pub fn exists(path: &str) -> bool {
    fs::metadata(path).is_ok()
}

pub fn real(path: &str) -> String {
    sb_log::node_fs::canonicalize(path)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

/// The text of the lease's owner file that names `project_root`.
pub fn owner_record(project_root: &str) -> String {
    let mut record = sb_js::json::Object::new();
    record.insert("pid", 1.0);
    record.insert("startedAt", 0.0);
    record.insert(
        "projectRoot",
        sb_js::json::Value::String(sb_js::JsString::from(project_root)),
    );
    sb_js::json::stringify(&sb_js::json::Value::Object(record)).unwrap()
}

/// An owner file that holds `projectRoot` alone.
pub fn root_record(project_root: &str) -> String {
    let mut record = sb_js::json::Object::new();
    record.insert(
        "projectRoot",
        sb_js::json::Value::String(sb_js::JsString::from(project_root)),
    );
    sb_js::json::stringify(&sb_js::json::Value::Object(record)).unwrap()
}

/// `path.normalize(p)`: the separators of this system.
pub fn native(p: &str) -> String {
    sb_js::path::normalize(p)
}

/// `path.resolve(p)`: on Windows a rooted `/a/b` is on the current drive.
pub fn resolved(p: &str) -> String {
    sb_js::path::resolve(&[p], || {
        std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    })
}
