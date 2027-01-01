//! The `node:path` and `node:fs` calls of the vault.

use std::fs;
use std::io;

use super::error::VaultError;

pub(crate) fn cwd() -> String {
    std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(not(windows))]
mod native {
    use sb_js::path;

    pub(crate) const SEP: char = '/';

    pub(crate) fn is_absolute(p: &str) -> bool {
        path::is_absolute(p)
    }

    pub(crate) fn join(parts: &[&str]) -> String {
        path::join(parts)
    }

    pub(crate) fn resolve(parts: &[&str]) -> String {
        path::resolve(parts, super::cwd)
    }

    pub(crate) fn relative(from: &str, to: &str) -> String {
        path::relative(from, to, super::cwd)
    }

    pub(crate) fn dirname(p: &str) -> String {
        path::dirname(p)
    }

    pub(crate) fn basename(p: &str) -> &str {
        path::basename(p)
    }

    pub(crate) fn extname(p: &str) -> &str {
        path::extname(p)
    }
}

#[cfg(windows)]
mod native {
    use sb_js::path::win32;

    pub(crate) const SEP: char = '\\';

    pub(crate) fn is_absolute(p: &str) -> bool {
        win32::is_absolute(p)
    }

    pub(crate) fn join(parts: &[&str]) -> String {
        win32::join(parts)
    }

    pub(crate) fn resolve(parts: &[&str]) -> String {
        win32::resolve(parts, super::cwd)
    }

    pub(crate) fn relative(from: &str, to: &str) -> String {
        win32::relative(from, to, super::cwd)
    }

    pub(crate) fn dirname(p: &str) -> String {
        win32::dirname(p)
    }

    pub(crate) fn basename(p: &str) -> &str {
        win32::basename(p)
    }

    pub(crate) fn extname(p: &str) -> &str {
        win32::extname(p)
    }
}

pub(crate) use native::*;

/// What Node's `fs` throws for a path with a NUL in it, before it asks the system.
fn checked(file: &str) -> Result<&str, VaultError> {
    if file.contains('\0') {
        return Err(VaultError::Fs {
            code: "ERR_INVALID_ARG_VALUE".to_owned(),
            message: sb_log::node_fs::null_byte_path("path", file),
        });
    }
    Ok(file)
}

fn fail(file: &str, syscall: &str) -> impl FnOnce(io::Error) -> VaultError {
    move |error| VaultError::fs(&error, &format!("{syscall} '{file}'"))
}

pub(crate) fn lstat(file: &str) -> Result<fs::Metadata, VaultError> {
    fs::symlink_metadata(checked(file)?).map_err(fail(file, "lstat"))
}

pub(crate) fn stat(file: &str) -> Result<fs::Metadata, VaultError> {
    fs::metadata(checked(file)?).map_err(fail(file, "stat"))
}

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static REALPATHS: std::cell::RefCell<std::collections::BTreeMap<String, String>> =
        std::cell::RefCell::default();
}

/// Makes `realpath` of exactly `path` answer `answer` on this thread; `None` takes it back.
#[cfg(any(test, feature = "test-hooks"))]
pub fn set_realpath_answer(path: &str, answer: Option<&str>) {
    REALPATHS.with_borrow_mut(|all| match answer {
        Some(answer) => all.insert(path.to_owned(), answer.to_owned()),
        None => all.remove(path),
    });
}

pub(crate) fn realpath(file: &str) -> Result<String, VaultError> {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(answer) = REALPATHS.with_borrow(|all| all.get(file).cloned()) {
        return Ok(answer);
    }
    sb_log::node_fs::canonicalize(checked(file)?)
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(fail(file, "realpath"))
}

/// `mkdir(dir, { recursive: true })`.
pub(crate) fn make_dirs(dir: &str) -> Result<(), VaultError> {
    sb_log::node_fs::make_dirs(std::path::Path::new(checked(dir)?)).map_err(fail(dir, "mkdir"))
}

/// `stats.mtimeMs`: seconds and nanoseconds in one double.
#[cfg(unix)]
pub(crate) fn mtime_ms(metadata: &fs::Metadata) -> f64 {
    use std::os::unix::fs::MetadataExt;
    metadata.mtime() as f64 * 1e3 + metadata.mtime_nsec() as f64 / 1e6
}

#[cfg(not(unix))]
pub(crate) fn mtime_ms(metadata: &fs::Metadata) -> f64 {
    metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |d| {
            d.as_secs() as f64 * 1e3 + f64::from(d.subsec_nanos()) / 1e6
        })
}

/// `path.extname(p).toLowerCase()`.
pub(crate) fn lower_extname(p: &str) -> String {
    sb_js::to_lower_case(extname(p))
}

/// `readFile(file)` and `readFileSync(file)`.
pub(crate) fn read_file(file: &str) -> Result<Vec<u8>, VaultError> {
    use std::io::Read;
    let mut handle = fs::File::open(checked(file)?).map_err(|error| {
        if crate::rag::fsx::is_directory_refusal(&error, file) {
            VaultError::fs(&sb_log::node_fs::node_error("EISDIR"), "read")
        } else {
            fail(file, "open")(error)
        }
    })?;
    let mut bytes = Vec::new();
    handle
        .read_to_end(&mut bytes)
        .map_err(|error| VaultError::fs(&error, "read"))?;
    Ok(bytes)
}

/// `readFile(file, 'utf8')`.
pub(crate) fn read_utf8(file: &str) -> Result<String, VaultError> {
    Ok(match String::from_utf8(read_file(file)?) {
        Ok(text) => text,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    })
}

/// `writeFile(file, data, 'utf8')`.
pub(crate) fn write_file(file: &str, data: &[u8]) -> Result<(), VaultError> {
    use std::io::Write;
    let mut handle = fs::File::create(checked(file)?).map_err(|error| {
        // Of a directory Node says `EISDIR` on every system.
        let error = if crate::rag::fsx::is_directory_refusal(&error, file) {
            sb_log::node_fs::node_error("EISDIR")
        } else {
            error
        };
        fail(file, "open")(error)
    })?;
    handle
        .write_all(data)
        .map_err(|error| VaultError::fs(&error, "write"))
}
