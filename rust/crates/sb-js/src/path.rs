//! Node's `path` module: the functions here are `path` itself, so the system's kind, as Node
//! picks it by `process.platform`; [`posix`] and [`win32`] are those of either kind, whatever the
//! system. Node's own is not the system's: `join` and `resolve` fold `..` as text, without looking
//! at links.

/// `path.isAbsolute(p)`.
#[doc(hidden)]
pub fn is_absolute_posix(p: &str) -> bool {
    p.starts_with('/')
}

/// The segments of `p` with `.` and empty ones dropped and `..` folded into the one before. A
/// `..` with nothing before it stays when `above_root`.
fn fold(p: &str, above_root: bool) -> String {
    let mut out: Vec<&str> = Vec::new();
    for segment in p.split('/') {
        match segment {
            "" | "." => {}
            ".." if out.last().is_some_and(|last| *last != "..") => {
                out.pop();
            }
            ".." if above_root => out.push(".."),
            ".." => {}
            name => out.push(name),
        }
    }
    out.join("/")
}

/// `path.normalize(p)`: a trailing separator stays.
#[doc(hidden)]
pub fn normalize_posix(p: &str) -> String {
    if p.is_empty() {
        return ".".to_owned();
    }
    let absolute = is_absolute_posix(p);
    let trailing = p.ends_with('/');
    let mut out = fold(p, !absolute);
    if out.is_empty() {
        return match (absolute, trailing) {
            (true, _) => "/",
            (false, true) => "./",
            (false, false) => ".",
        }
        .to_owned();
    }
    if trailing {
        out.push('/');
    }
    if absolute {
        out.insert(0, '/');
    }
    out
}

/// `path.join(...parts)`.
#[doc(hidden)]
pub fn join_posix(parts: &[&str]) -> String {
    let joined = parts
        .iter()
        .filter(|part| !part.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("/");
    normalize_posix(&joined)
}

/// `path.resolve(...parts)` for a process standing in `cwd()`, which is asked only when no part
/// is absolute.
#[doc(hidden)]
pub fn resolve_posix(parts: &[&str], cwd: impl FnOnce() -> String) -> String {
    let mut resolved = String::new();
    let mut absolute = false;
    for part in parts.iter().rev().filter(|part| !part.is_empty()) {
        resolved = format!("{part}/{resolved}");
        absolute = is_absolute_posix(part);
        if absolute {
            break;
        }
    }
    if !absolute {
        let mut cwd = cwd();
        // `path.posix` on Windows: the current folder with `/`, without its drive.
        if cfg!(windows) {
            cwd = cwd.replace('\\', "/");
            if let Some(root) = cwd.find('/') {
                cwd.drain(..root);
            }
        }
        if !cwd.is_empty() {
            resolved = format!("{cwd}/{resolved}");
            absolute = is_absolute_posix(&cwd);
        }
    }
    let out = fold(&resolved, !absolute);
    match (absolute, out.is_empty()) {
        (true, _) => format!("/{out}"),
        (false, true) => ".".to_owned(),
        (false, false) => out,
    }
}

/// `path.relative(from, to)` for a process standing in `cwd()`.
#[doc(hidden)]
pub fn relative_posix(from: &str, to: &str, cwd: impl Fn() -> String) -> String {
    if from == to {
        return String::new();
    }
    let (from, to) = (resolve_posix(&[from], &cwd), resolve_posix(&[to], &cwd));
    let names = |p: &str| -> Vec<String> {
        p.split('/')
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let (from, to) = (names(&from), names(&to));
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut steps = vec![".."; from.len() - common];
    steps.extend(to.iter().skip(common).map(String::as_str));
    steps.join("/")
}

pub mod win32;

/// `path.posix`, for the callers of the original that name it.
pub mod posix {
    pub use super::{
        basename_posix as basename, dirname_posix as dirname, extname_posix as extname,
        is_absolute_posix as is_absolute, join_posix as join, normalize_posix as normalize,
        relative_posix as relative, resolve_posix as resolve,
    };
    /// `path.posix.sep`.
    pub const SEP: char = '/';
    /// `path.posix.delimiter`.
    pub const DELIMITER: char = ':';
}

#[cfg(not(windows))]
pub use posix::{
    DELIMITER, SEP, basename, dirname, extname, is_absolute, join, normalize, relative, resolve,
};

/// `path.sep`.
#[cfg(windows)]
pub const SEP: char = '\\';
/// `path.delimiter`.
#[cfg(windows)]
pub const DELIMITER: char = ';';
#[cfg(windows)]
pub use win32::{basename, dirname, extname, is_absolute, join, normalize, relative, resolve};

/// `p` without its trailing separators.
fn trimmed(p: &str) -> &str {
    p.trim_end_matches('/')
}

/// `path.dirname(p)`.
#[doc(hidden)]
pub fn dirname_posix(p: &str) -> String {
    if p.is_empty() {
        return ".".to_owned();
    }
    let rooted = is_absolute_posix(p);
    // The separator that ends the parent: the last one before the last name, the first
    // character excepted.
    let mut after_first = p.chars();
    let skipped = after_first.next().map_or(0, char::len_utf8);
    match trimmed(after_first.as_str())
        .rfind('/')
        .map(|at| at + skipped)
    {
        None if rooted => "/".to_owned(),
        None => ".".to_owned(),
        Some(1) if rooted => "//".to_owned(),
        Some(end) => p.get(..end).unwrap_or_default().to_owned(),
    }
}

/// `path.basename(p)`, without a suffix argument.
#[doc(hidden)]
pub fn basename_posix(p: &str) -> &str {
    let p = trimmed(p);
    p.rsplit('/').next().unwrap_or(p)
}

/// `path.extname(p)`: from the last dot of the last name, unless that dot starts the name, and
/// nothing for `..`.
#[doc(hidden)]
pub fn extname_posix(p: &str) -> &str {
    let name = basename_posix(p);
    match name.rfind('.') {
        Some(at) if at > 0 && name != ".." => name.get(at..).unwrap_or_default(),
        _ => "",
    }
}

/// `p` as Node hands it to the system. On Windows that is `path.toNamespacedPath(p)`: `a.` and
/// `a ` are names of their own there and not other ways to write `a`, `nul` is no device, and a
/// separator at the end says nothing.
#[cfg(not(windows))]
pub fn named(p: &(impl AsRef<std::path::Path> + ?Sized)) -> &std::path::Path {
    p.as_ref()
}

/// `p` as Node hands it to the system. On Windows that is `path.toNamespacedPath(p)`: `a.` and
/// `a ` are names of their own there and not other ways to write `a`, `nul` is no device, and a
/// separator at the end says nothing.
#[cfg(windows)]
pub fn named(p: &(impl AsRef<std::path::Path> + ?Sized)) -> std::path::PathBuf {
    let p = p.as_ref();
    let Some(text) = p.to_str() else {
        return p.to_owned();
    };
    std::path::PathBuf::from(win32::to_namespaced_path(text, || {
        std::env::current_dir()
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default()
    }))
}
