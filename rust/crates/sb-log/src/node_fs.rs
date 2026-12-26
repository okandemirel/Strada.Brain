//! What Node says when the file system refuses, its recursive `mkdir`, whose errors are not
//! the system's own, and its `copyFile`.

use std::fs::{self, File};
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
