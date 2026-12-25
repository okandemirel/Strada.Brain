//! The `node:fs` and `node:path` calls of the stores.

use std::fs;
use std::io;

use sb_js::path;
use sb_log::node_fs;

use super::error::StoreError;

fn cwd() -> String {
    std::env::current_dir()
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub(crate) fn join(parts: &[&str]) -> String {
    #[cfg(not(windows))]
    return path::join(parts);
    #[cfg(windows)]
    return path::win32::join(parts);
}

/// `existsSync`.
pub(crate) fn exists(file: &str) -> bool {
    fs::metadata(file).is_ok()
}

/// `readFileSync`.
pub(crate) fn read(file: &str) -> Result<Vec<u8>, StoreError> {
    fs::read(file).map_err(|error| {
        let call = if error.kind() == io::ErrorKind::IsADirectory {
            "read".to_owned()
        } else {
            format!("open '{file}'")
        };
        StoreError::fs(&error, &call)
    })
}

/// `readFileSync(file, "utf-8")`: what is no UTF-8 is replaced.
pub(crate) fn read_text(file: &str) -> Result<String, StoreError> {
    read(file).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// `writeFileSync`.
pub(crate) fn write(file: &str, data: &[u8]) -> Result<(), StoreError> {
    fs::write(file, data).map_err(|error| StoreError::fs(&error, &format!("open '{file}'")))
}

/// `mkdirSync(dir, { recursive: true })`.
pub(crate) fn make_dirs(dir: &str) -> Result<(), StoreError> {
    node_fs::make_dirs(std::path::Path::new(dir))
        .map_err(|error| StoreError::fs(&error, &format!("mkdir '{dir}'")))
}

/// `rmSync(file)`.
pub(crate) fn remove(file: &str) -> Result<(), StoreError> {
    fs::remove_file(file)
        .map_err(|error| StoreError::fs(&error, &format!("unlink '{}'", resolve(file))))
}

fn resolve(file: &str) -> String {
    #[cfg(not(windows))]
    return path::resolve(&[file], cwd);
    #[cfg(windows)]
    return path::win32::resolve(&[file], cwd);
}
