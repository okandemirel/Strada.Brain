//! What Node says when the file system refuses, and its recursive `mkdir`, whose errors are not
//! the system's own.

use std::io;
use std::path::Path;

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
    format!("UNKNOWN: {e}")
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
#[cfg(unix)]
pub fn make_dirs(dir: &Path) -> io::Result<()> {
    make_dirs_with_mode(dir, 0o777)
}

/// `mkdirSync(dir, { recursive: true, mode })`, the mode for every directory it makes: step for
/// step as Node's `MKDirpSync` goes, because the error it gives is often that of a later `stat`
/// and not of the `mkdir` that failed.
///
/// A directory that still says `ENOENT` after its parent was seen to is reported so: under
/// `/proc` the parent is there and the child cannot be made.
#[cfg(unix)]
pub fn make_dirs_with_mode(dir: &Path, mode: u32) -> io::Result<()> {
    walk(dir, mode, false).map_err(|(error, _)| error)
}

/// `mkdir(dir, { recursive: true, mode })` of `fs/promises`, Node's `MKDirpAsync`. Its error
/// names the directory it stopped at, and a parent that is a link to nothing is `ENOTDIR`.
#[cfg(unix)]
pub fn make_dirs_promised(dir: &str, mode: u32) -> Result<(), (io::Error, String)> {
    walk(Path::new(dir), mode, true)
        .map_err(|(error, at)| (error, String::from_utf8_lossy(&at).into_owned()))
}

#[cfg(not(unix))]
pub fn make_dirs_promised(dir: &str, _mode: u32) -> Result<(), (io::Error, String)> {
    make_dirs(Path::new(dir)).map_err(|error| (error, dir.to_owned()))
}

/// The error comes with the directory it is about.
#[cfg(unix)]
fn walk(dir: &Path, mode: u32, promised: bool) -> Result<(), (io::Error, Vec<u8>)> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::DirBuilderExt;

    let errno = io::Error::from_raw_os_error;
    let mut pending = vec![dir.as_os_str().as_encoded_bytes().to_vec()];
    // Those whose parent has been asked for: each only once, so the loop ends.
    let mut asked: Vec<Vec<u8>> = Vec::new();
    while let Some(next) = pending.pop() {
        let next_path = Path::new(OsStr::from_bytes(&next));
        let Err(mut error) = std::fs::DirBuilder::new().mode(mode).create(next_path) else {
            continue;
        };
        match error.raw_os_error() {
            Some(libc::EACCES | libc::ENOSPC | libc::ENOTDIR | libc::EPERM) => {
                return Err((error, next));
            }
            Some(libc::ENOENT) => {
                let parent = next.iter().rposition(|b| *b == b'/');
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
                    None if pending.is_empty() => error = errno(libc::EEXIST),
                    None => continue,
                }
            }
            _ => {}
        }
        let in_a_parent = error.raw_os_error() == Some(libc::EEXIST) && !pending.is_empty();
        let refused = match std::fs::metadata(next_path) {
            Ok(found) if found.is_dir() => continue,
            Ok(_) if in_a_parent => errno(libc::ENOTDIR),
            Ok(_) => errno(libc::EEXIST),
            Err(_) if in_a_parent && promised => errno(libc::ENOTDIR),
            Err(stat) => stat,
        };
        return Err((refused, next));
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn make_dirs(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)
}

/// `fsp.mkdir(dir, { recursive: true })`, or its failure and the folder it stopped at, which the
/// synchronous call does not name; a link to nothing on the way is not a folder.
#[cfg(unix)]
pub fn make_dirs_async(dir: &str) -> Result<(), (io::Error, &str)> {
    let mut pending = vec![dir];
    // Those whose parent has been asked for: under `/proc` it is there and the child is not made.
    let mut asked: Vec<&str> = Vec::new();
    while let Some(next) = pending.pop() {
        let Err(e) = std::fs::create_dir(next) else {
            continue;
        };
        let stopped = |code: i32| Err((io::Error::from_raw_os_error(code), next));
        let code = e.raw_os_error().unwrap_or_default();
        match code {
            libc::EACCES | libc::ENOSPC | libc::ENOTDIR | libc::EPERM => return stopped(code),
            libc::ENOENT if asked.contains(&next) => return stopped(code),
            libc::ENOENT => {
                asked.push(next);
                if let Some((up, _)) = next.rsplit_once('/') {
                    pending.extend([next, up]);
                }
                continue;
            }
            _ => {}
        }
        match std::fs::metadata(next) {
            Ok(found) if found.is_dir() => {}
            _ if code == libc::EEXIST && !pending.is_empty() => return stopped(libc::ENOTDIR),
            Ok(_) => return stopped(libc::EEXIST),
            Err(e) => return stopped(e.raw_os_error().unwrap_or_default()),
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn make_dirs_async(dir: &str) -> Result<(), (io::Error, &str)> {
    std::fs::create_dir_all(dir).map_err(|e| (e, dir))
}

#[cfg(all(test, unix))]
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
}
