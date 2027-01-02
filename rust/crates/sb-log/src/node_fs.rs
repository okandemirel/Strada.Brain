//! What Node says when the file system refuses, its recursive `mkdir`, whose errors are not
//! the system's own, and its `copyFile`.

use std::fs::{self, File};
use std::io;
use std::path::Path;

pub use crate::node_fs_system::{
    access, atime, canonicalize, create, create_mode, exists, file_identity, identity, links,
    mode_of, mtime, named, realpath_js, remove_file, rename, set_mode, symlink, times_ns,
};

/// The start of a Node system error, `ENOENT: no such file or directory`.
#[cfg(unix)]
pub fn reason(e: &io::Error) -> String {
    const NAMES: &[(i32, &str)] = &[
        (libc::EACCES, "EACCES: permission denied"),
        (libc::EBADF, "EBADF: bad file descriptor"),
        (libc::EBUSY, "EBUSY: resource busy or locked"),
        (libc::EEXIST, "EEXIST: file already exists"),
        (libc::EFBIG, "EFBIG: file too large"),
        (libc::EINVAL, "EINVAL: invalid argument"),
        (libc::EIO, "EIO: i/o error"),
        (libc::EISDIR, "EISDIR: illegal operation on a directory"),
        (libc::ELOOP, "ELOOP: too many symbolic links encountered"),
        (libc::EMFILE, "EMFILE: too many open files"),
        (libc::EMLINK, "EMLINK: too many links"),
        (libc::ENAMETOOLONG, "ENAMETOOLONG: name too long"),
        (libc::ENFILE, "ENFILE: file table overflow"),
        (libc::ENODEV, "ENODEV: no such device"),
        (libc::ENOENT, "ENOENT: no such file or directory"),
        (libc::ENOMEM, "ENOMEM: not enough memory"),
        (libc::ENOSPC, "ENOSPC: no space left on device"),
        (libc::ENOSYS, "ENOSYS: function not implemented"),
        (libc::ENOTEMPTY, "ENOTEMPTY: directory not empty"),
        (libc::ENOTDIR, "ENOTDIR: not a directory"),
        (libc::ENOTSUP, "ENOTSUP: operation not supported on socket"),
        (libc::ENXIO, "ENXIO: no such device or address"),
        (libc::EPERM, "EPERM: operation not permitted"),
        (libc::EPIPE, "EPIPE: broken pipe"),
        (libc::EROFS, "EROFS: read-only file system"),
        (libc::EXDEV, "EXDEV: cross-device link not permitted"),
    ];
    NAMES
        .iter()
        .find(|(code, _)| e.raw_os_error() == Some(*code))
        .map_or_else(|| format!("UNKNOWN: {e}"), |(_, text)| (*text).to_owned())
}

#[cfg(not(unix))]
pub fn reason(e: &io::Error) -> String {
    let code = code(e);
    format!("{code}: {}", uv_text(code))
}

/// libuv's name for a failure (`err.code`), `UNKNOWN` for one it has no name for.
#[cfg(unix)]
pub fn code(e: &io::Error) -> &'static str {
    let reason = reason(e);
    let name = reason.split(':').next().unwrap_or_default();
    UV.iter()
        .map(|(code, _)| *code)
        .find(|code| *code == name)
        .unwrap_or("UNKNOWN")
}

/// libuv's name for a failure (`err.code`), `UNKNOWN` for one it has no name for.
#[cfg(not(unix))]
pub fn code(e: &io::Error) -> &'static str {
    if let Some(named) = e.get_ref().and_then(|inner| inner.downcast_ref::<Named>()) {
        return named.0;
    }
    e.raw_os_error().map_or("UNKNOWN", code_of_win32)
}

/// A failure that carries a name of libuv's and no number of the system's.
#[cfg(not(unix))]
#[derive(Debug)]
struct Named(&'static str);

#[cfg(not(unix))]
impl std::fmt::Display for Named {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.0, uv_text(self.0))
    }
}

#[cfg(not(unix))]
impl std::error::Error for Named {}

/// An error of this name, as Node makes one up itself (`ENOTDIR` of a recursive `mkdir`).
#[cfg(unix)]
pub fn node_error(code: &'static str) -> io::Error {
    let number = match code {
        "EACCES" => libc::EACCES,
        "EEXIST" => libc::EEXIST,
        "EINVAL" => libc::EINVAL,
        "EISDIR" => libc::EISDIR,
        "ENOENT" => libc::ENOENT,
        "ENOTDIR" => libc::ENOTDIR,
        "ENOTSUP" => libc::ENOTSUP,
        "EPERM" => libc::EPERM,
        _ => libc::EIO,
    };
    io::Error::from_raw_os_error(number)
}

/// An error of this name, as Node makes one up itself (`ENOTDIR` of a recursive `mkdir`).
#[cfg(not(unix))]
pub fn node_error(code: &'static str) -> io::Error {
    io::Error::other(Named(code))
}

/// `UV_ERRNO_MAP`: the names and their texts.
const UV: &[(&str, &str)] = &[
    ("E2BIG", "argument list too long"),
    ("EACCES", "permission denied"),
    ("EADDRINUSE", "address already in use"),
    ("EADDRNOTAVAIL", "address not available"),
    ("EAFNOSUPPORT", "address family not supported"),
    ("EAGAIN", "resource temporarily unavailable"),
    ("EALREADY", "connection already in progress"),
    ("EBADF", "bad file descriptor"),
    ("EBUSY", "resource busy or locked"),
    ("ECANCELED", "operation canceled"),
    ("ECHARSET", "invalid Unicode character"),
    ("ECONNABORTED", "software caused connection abort"),
    ("ECONNREFUSED", "connection refused"),
    ("ECONNRESET", "connection reset by peer"),
    ("EEXIST", "file already exists"),
    ("EFAULT", "bad address in system call argument"),
    ("EFBIG", "file too large"),
    ("EFTYPE", "inappropriate file type or format"),
    ("EHOSTUNREACH", "host is unreachable"),
    ("EINVAL", "invalid argument"),
    ("EIO", "i/o error"),
    ("EISCONN", "socket is already connected"),
    ("EISDIR", "illegal operation on a directory"),
    ("ELOOP", "too many symbolic links encountered"),
    ("EMFILE", "too many open files"),
    ("EMLINK", "too many links"),
    ("EMSGSIZE", "message too long"),
    ("ENAMETOOLONG", "name too long"),
    ("ENETUNREACH", "network is unreachable"),
    ("ENFILE", "file table overflow"),
    ("ENOBUFS", "no buffer space available"),
    ("ENODEV", "no such device"),
    ("ENOENT", "no such file or directory"),
    ("ENOMEM", "not enough memory"),
    ("ENOSPC", "no space left on device"),
    ("ENOSYS", "function not implemented"),
    ("ENOTCONN", "socket is not connected"),
    ("ENOTDIR", "not a directory"),
    ("ENOTEMPTY", "directory not empty"),
    ("ENOTSOCK", "socket operation on non-socket"),
    ("ENOTSUP", "operation not supported on socket"),
    ("ENXIO", "no such device or address"),
    ("EOF", "end of file"),
    ("EPERM", "operation not permitted"),
    ("EPIPE", "broken pipe"),
    ("EPROTONOSUPPORT", "protocol not supported"),
    ("EROFS", "read-only file system"),
    ("ESOCKTNOSUPPORT", "socket type not supported"),
    ("ETIMEDOUT", "connection timed out"),
    ("EXDEV", "cross-device link not permitted"),
    ("UNKNOWN", "unknown error"),
];

/// `uv_strerror` of a name.
pub fn uv_text(code: &str) -> &'static str {
    UV.iter()
        .find(|(name, _)| *name == code)
        .map_or("unknown error", |(_, text)| text)
}

/// `uv_translate_sys_error`: the name libuv gives an error number of Windows.
pub fn code_of_win32(error: i32) -> &'static str {
    match error {
        10013 | 740 | 1920 => "EACCES",
        1227 | 10048 => "EADDRINUSE",
        10049 => "EADDRNOTAVAIL",
        10047 => "EAFNOSUPPORT",
        10035 | 232 => "EAGAIN",
        10037 => "EALREADY",
        1004 | 6 => "EBADF",
        33 | 231 | 32 => "EBUSY",
        995 | 10004 => "ECANCELED",
        1113 => "ECHARSET",
        1236 | 10053 => "ECONNABORTED",
        1225 | 10061 => "ECONNREFUSED",
        64 | 10054 => "ECONNRESET",
        183 | 80 => "EEXIST",
        998 | 10014 => "EFAULT",
        1232 | 10065 => "EHOSTUNREACH",
        122 | 13 | 87 | 1464 | 10022 | 10046 => "EINVAL",
        1102 | 1111 | 23 | 1166 | 1165 | 1393 | 1129 | 1101 | 31 | 1106 | 1117 | 1104 | 205
        | 110 | 1103 | 156 => "EIO",
        10056 => "EISCONN",
        1921 => "ELOOP",
        4 | 10024 => "EMFILE",
        10040 => "EMSGSIZE",
        111 | 206 => "ENAMETOOLONG",
        1231 | 10051 => "ENETUNREACH",
        10055 => "ENOBUFS",
        161 | 267 | 203 | 2 | 123 | 15 | 4392 | 126 | 3 | 11001 | 11004 => "ENOENT",
        8 | 14 => "ENOMEM",
        82 | 112 | 277 | 1100 | 39 => "ENOSPC",
        2250 | 10057 => "ENOTCONN",
        145 => "ENOTEMPTY",
        10038 => "ENOTSOCK",
        50 => "ENOTSUP",
        109 => "EOF",
        5 | 1314 => "EPERM",
        230 | 233 | 10058 => "EPIPE",
        10043 => "EPROTONOSUPPORT",
        19 => "EROFS",
        121 | 10060 => "ETIMEDOUT",
        17 => "EXDEV",
        1 => "EISDIR",
        208 => "E2BIG",
        10044 => "ESOCKTNOSUPPORT",
        193 => "EFTYPE",
        _ => "UNKNOWN",
    }
}

/// A failed call as Node's message ends, given as the caller wrote the paths: `open 'a/b'`. On
/// Windows Node names a path by what it asked the system for, so `open 'C:\here\a\b'`; only
/// `scandir` keeps a separator at the end, and `mkdtemp` the path as it was given.
#[cfg(not(windows))]
pub fn call(at: &str) -> std::borrow::Cow<'_, str> {
    at.into()
}

/// A failed call as Node's message ends, given as the caller wrote the paths: `open 'a/b'`. On
/// Windows Node names a path by what it asked the system for, so `open 'C:\here\a\b'`; only
/// `scandir` keeps a separator at the end, and `mkdtemp` the path as it was given.
#[cfg(windows)]
pub fn call(at: &str) -> std::borrow::Cow<'_, str> {
    let quoted = at
        .split_once(" '")
        .and_then(|(name, rest)| Some((name, rest.strip_suffix('\'')?)));
    let Some((name, paths)) = quoted.filter(|(name, _)| *name != "mkdtemp") else {
        return at.into();
    };
    let shown = |path: &str| {
        let asked = crate::node_fs_system::plain(named(path))
            .to_string_lossy()
            .into_owned();
        let open = name == "scandir" && path.ends_with(['/', '\\']) && !asked.ends_with('\\');
        if open { asked + "\\" } else { asked }
    };
    let paths: Vec<String> = paths.split("' -> '").map(shown).collect();
    format!("{name} '{}'", paths.join("' -> '")).into()
}

/// What Node's `fs` says of a path with a NUL in it, before it asks the system. `argument` is
/// what Node calls the parameter.
pub fn null_byte_path(argument: &str, path: &str) -> String {
    const SHOWN: i64 = 128;
    let mut given = sb_js::inspect_str(path);
    if sb_js::len16(&given) > SHOWN as usize {
        given = format!("{}...", sb_js::slice16(&given, 0, Some(SHOWN)));
    }
    format!(
        "The argument '{argument}' must be a string, Uint8Array, or URL without null bytes. \
         Received {given}"
    )
}

/// `mkdirSync(dir, { recursive: true })`.
pub fn make_dirs(dir: &Path) -> io::Result<()> {
    make_dirs_with_mode(dir, 0o777)
}

/// `mkdirSync(dir, { recursive: true, mode })`, the mode for every directory it makes: step for
/// step as Node's `MKDirpSync` goes, because the error it gives is often that of a later `stat`
/// and not of the `mkdir` that failed.
///
/// A directory that still says `ENOENT` after its parent was seen to is reported so: under
/// `/proc` the parent is there and the child cannot be made.
pub fn make_dirs_with_mode(dir: &Path, mode: u32) -> io::Result<()> {
    walk(dir, mode, false).map_err(|(error, _)| error)
}

/// `mkdir(dir, { recursive: true, mode })` of `fs/promises`, Node's `MKDirpAsync`. Its error
/// names the directory it stopped at, and a parent that is a link to nothing is `ENOTDIR`.
pub fn make_dirs_promised(dir: &str, mode: u32) -> Result<(), (io::Error, String)> {
    walk(Path::new(dir), mode, true).map_err(|(error, at)| {
        let at = String::from_utf8_lossy(&at).into_owned();
        #[cfg(windows)]
        let at = crate::node_fs_system::plain(at.into())
            .to_string_lossy()
            .into_owned();
        (error, at)
    })
}

/// The error comes with the directory it is about.
fn walk(dir: &Path, mode: u32, promised: bool) -> Result<(), (io::Error, Vec<u8>)> {
    let mut pending = vec![named(dir).as_os_str().as_encoded_bytes().to_vec()];
    // Those whose parent has been asked for: each only once, so the loop ends.
    let mut asked: Vec<Vec<u8>> = Vec::new();
    while let Some(next) = pending.pop() {
        // SAFETY of the text: cut from an OS string at an ASCII separator only.
        let next_path = as_path(&next);
        let Err(mut error) = make_one(next_path, mode) else {
            continue;
        };
        match code(&error) {
            "EACCES" | "ENOSPC" | "ENOTDIR" | "EPERM" => {
                return Err((error, next));
            }
            "ENOENT" => {
                let parent = next
                    .iter()
                    .rposition(|b| *b == b'/' || (cfg!(windows) && *b == b'\\'));
                let parent = parent.and_then(|at| next.get(..at)).map(<[u8]>::to_vec);
                match parent {
                    Some(parent) => {
                        if asked.contains(&next) {
                            return Err((error, next));
                        }
                        asked.push(next.clone());
                        pending.push(next);
                        pending.push(parent);
                        continue;
                    }
                    None if pending.is_empty() => error = node_error("EEXIST"),
                    None => continue,
                }
            }
            _ => {}
        }
        let in_a_parent = code(&error) == "EEXIST" && !pending.is_empty();
        let refused = match std::fs::metadata(next_path) {
            Ok(found) if found.is_dir() => continue,
            Ok(_) if in_a_parent => node_error("ENOTDIR"),
            Ok(_) => node_error("EEXIST"),
            Err(_) if in_a_parent && promised => node_error("ENOTDIR"),
            // libuv's `stat` says `ENOENT` of a path below a link to itself, and `ELOOP` only of
            // the link.
            Err(stat)
                if cfg!(windows)
                    && code(&stat) == "ELOOP"
                    && std::fs::symlink_metadata(next_path).is_err() =>
            {
                node_error("ENOENT")
            }
            Err(stat) => stat,
        };
        return Err((refused, next));
    }
    Ok(())
}

#[cfg(unix)]
fn as_path(bytes: &[u8]) -> &Path {
    use std::os::unix::ffi::OsStrExt;
    Path::new(std::ffi::OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
fn as_path(bytes: &[u8]) -> &Path {
    // A path cut at an ASCII separator stays text; a name with a lone surrogate has no bytes
    // that are text, and is taken as far as it is.
    Path::new(std::str::from_utf8(bytes).unwrap_or_else(|e| {
        std::str::from_utf8(bytes.get(..e.valid_up_to()).unwrap_or_default()).unwrap_or_default()
    }))
}

/// One `mkdir`. Windows takes no mode, and says `EINVAL` of a name it cannot have.
fn make_one(dir: &Path, mode: u32) -> io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(mode);
    }
    #[cfg(not(unix))]
    let _ = mode;
    let made = builder.create(dir);
    #[cfg(windows)]
    if let Err(e) = &made
        && matches!(e.raw_os_error(), Some(123 | 267))
    {
        return Err(node_error("EINVAL"));
    }
    made
}

/// `copyFileSync(from, to)` and `fsp.copyFile(from, to)`, as libuv does both: a new file takes
/// the source's mode, a file that is the source is left alone, and a copy that fails once the
/// target is open takes the target away. The target gets the source's times before its bytes, so
/// an empty copy keeps them, and the source's owner and group where the system allows it. The
/// caller words the failure.
///
/// # Errors
///
/// What the system refused.
pub fn copy_file(from: &str, to: &str) -> io::Result<()> {
    // libuv copies with `CopyFileW` there, which keeps attributes and times itself; a file that
    // is busy because it is the source is left alone.
    #[cfg(windows)]
    return fs::copy(named(from), named(to))
        .map(drop)
        .or_else(|refused| {
            let same = || -> io::Result<bool> {
                Ok(file_identity(&File::open(named(from))?)?
                    == file_identity(&File::open(named(to))?)?)
            };
            match code(&refused) == "EBUSY" && same().unwrap_or(false) {
                true => Ok(()),
                false => Err(refused),
            }
        });
    #[cfg(not(windows))]
    copy_file_bytes(from, to)
}

#[cfg(not(windows))]
fn copy_file_bytes(from: &str, to: &str) -> io::Result<()> {
    let mut source = File::open(from)?;
    let found = source.metadata()?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
        options.mode(found.mode());
    }
    let mut target = options.open(to)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let there = target.metadata()?;
        if (found.dev(), found.ino()) == (there.dev(), there.ino()) {
            return Ok(());
        }
    }
    let filled = target
        .set_len(0)
        .and_then(|()| {
            let _ = found.accessed().and_then(|accessed| {
                let times = fs::FileTimes::new().set_accessed(accessed);
                target.set_times(times.set_modified(found.modified()?))
            });
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt as _;
                let _ = std::os::unix::fs::fchown(&target, Some(found.uid()), Some(found.gid()));
            }
            target.set_permissions(found.permissions())
        })
        .and_then(|()| match cfg!(target_os = "macos") && found.is_dir() {
            // The copyfile(3) that libuv calls there says this of a folder.
            true => Err(io::Error::from_raw_os_error(libc::ENOTSUP)),
            false => io::copy(&mut source, &mut target),
        });
    if filled.is_err() {
        let _ = fs::remove_file(to);
    }
    filled.map(drop)
}

#[cfg(test)]
mod win32_names {
    #[test]
    fn names_windows_errors_as_libuv_does() {
        let named: Vec<&str> = [
            1, 2, 3, 5, 17, 19, 32, 33, 80, 145, 183, 206, 1314, 1921, 87654,
        ]
        .into_iter()
        .map(super::code_of_win32)
        .collect();
        assert_eq!(
            named,
            [
                "EISDIR",
                "ENOENT",
                "ENOENT",
                "EPERM",
                "EXDEV",
                "EROFS",
                "EBUSY",
                "EBUSY",
                "EEXIST",
                "ENOTEMPTY",
                "EEXIST",
                "ENAMETOOLONG",
                "EPERM",
                "ELOOP",
                "UNKNOWN"
            ]
        );
        assert_eq!(super::uv_text("EBUSY"), "resource busy or locked");
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::io;

    /// The two the system tells apart and `io::ErrorKind` does not; no test can make either
    /// without writing into the system's own folders.
    #[test]
    fn names_the_code_the_system_gave() {
        let reason = |code| super::reason(&io::Error::from_raw_os_error(code));
        assert_eq!(reason(libc::EPERM), "EPERM: operation not permitted");
        assert_eq!(reason(libc::EACCES), "EACCES: permission denied");
        assert_eq!(reason(libc::ENOSYS), "ENOSYS: function not implemented");
    }

    /// libuv puts the source's times on the target before the bytes, so a copy of nothing keeps
    /// them.
    #[test]
    fn an_empty_copy_keeps_the_times_of_the_source() {
        let dir = sb_replay::TempDir::new().unwrap();
        let (from, to) = (dir.join("from"), dir.join("to"));
        std::fs::write(&from, "").unwrap();
        let then = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        std::fs::File::options()
            .write(true)
            .open(&from)
            .unwrap()
            .set_modified(then)
            .unwrap();
        super::copy_file(&from, &to).unwrap();
        assert_eq!(std::fs::metadata(&to).unwrap().modified().unwrap(), then);
    }

    /// `mkdir("", { recursive: true })` of `fs/promises` is refused, as Node 26 refuses it.
    #[test]
    fn a_folder_without_a_name_is_not_made() {
        let (error, at) = super::make_dirs_promised("", 0o777).unwrap_err();
        assert_eq!(super::reason(&error), "ENOENT: no such file or directory");
        assert_eq!(at, "");
    }
}
