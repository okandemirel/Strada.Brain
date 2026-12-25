//! The host's `node:path`, for the files the CLIs keep.

use sb_js::path;

pub(crate) fn join(parts: &[&str]) -> String {
    if cfg!(windows) {
        sb_proc::host::win32_join(parts)
    } else {
        path::join(parts)
    }
}

pub(crate) fn dirname(p: &str) -> String {
    if cfg!(windows) {
        sb_proc::host::win32_dirname(p)
    } else {
        path::dirname(p)
    }
}

pub(crate) fn resolve(p: &str) -> String {
    let cwd = || {
        std::env::current_dir()
            .map(|dir| dir.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    if cfg!(windows) {
        path::win32::resolve(&[p], cwd)
    } else {
        path::resolve(&[p], cwd)
    }
}
