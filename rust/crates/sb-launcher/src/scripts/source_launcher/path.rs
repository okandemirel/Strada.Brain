//! Node's `path` as the script's host has it.

use sb_log::runtime_paths::safe_current_working_directory;

#[cfg(not(windows))]
mod host {
    pub use sb_js::path::{basename, dirname, is_absolute, join, normalize};

    pub const SEP: char = '/';

    pub fn resolve(parts: &[&str]) -> String {
        sb_js::path::resolve(parts, super::cwd)
    }

    pub fn relative(from: &str, to: &str) -> String {
        sb_js::path::relative(from, to, super::cwd)
    }
}

#[cfg(windows)]
mod host {
    pub use sb_js::path::win32::is_absolute;
    pub use sb_proc::host::{win32_dirname as dirname, win32_join as join};

    pub const SEP: char = '\\';

    pub fn normalize(p: &str) -> String {
        if p.is_empty() {
            ".".to_owned()
        } else {
            join(&[p])
        }
    }

    pub fn resolve(parts: &[&str]) -> String {
        sb_js::path::win32::resolve(parts, super::cwd)
    }

    pub fn relative(from: &str, to: &str) -> String {
        sb_js::path::win32::relative(from, to, super::cwd)
    }

    pub fn basename(p: &str) -> &str {
        let p = p.trim_end_matches(['/', '\\']);
        let name = p.rsplit(['/', '\\']).next().unwrap_or(p);
        match name.split_once(':') {
            Some((drive, rest)) if sb_js::len16(drive) == 1 && p == name => rest,
            _ => name,
        }
    }
}

pub use host::*;

/// `realpathSync.native`.
pub fn real(p: &str) -> std::io::Result<String> {
    sb_log::node_fs::canonicalize(p).map(|real| without_verbatim_prefix(&real.to_string_lossy()))
}

/// Windows names a real path `\\?\C:\x` or `\\?\UNC\server\share`; Node takes the prefix off.
pub fn without_verbatim_prefix(real: &str) -> String {
    if let Some(share) = real.strip_prefix("\\\\?\\UNC\\") {
        return format!("\\\\{share}");
    }
    real.strip_prefix("\\\\?\\").unwrap_or(real).to_owned()
}

/// `process.cwd()`.
fn cwd() -> String {
    safe_current_working_directory("/")
}
