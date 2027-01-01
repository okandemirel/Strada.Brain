//! `src/security/open-no-follow.ts`: opening a path without following a link in its final
//! component.

use std::fs::{self, File, OpenOptions};
use std::future::ready;
use std::io;
use std::rc::Rc;

use sb_log::node_fs;
use sb_rt::common::rename::FsError;

use crate::Error;

/// Test observer: the moment between the check of a path and its open.
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub mod observers {
    use std::cell::RefCell;

    type Hook = Box<dyn FnOnce()>;

    thread_local! {
        static BEFORE_OPEN: RefCell<Option<Hook>> = const { RefCell::new(None) };
        static WITHOUT_NOFOLLOW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Runs `hook` once, right before the next open made on this thread.
    pub fn before_next_open(hook: impl FnOnce() + 'static) {
        BEFORE_OPEN.set(Some(Box::new(hook)));
    }

    /// Opens on this thread leave `O_NOFOLLOW` out, as on a platform without it.
    pub fn set_without_nofollow(without: bool) {
        WITHOUT_NOFOLLOW.set(without);
    }

    pub(super) fn nofollow() -> i32 {
        if let Some(hook) = BEFORE_OPEN.take() {
            hook();
        }
        if WITHOUT_NOFOLLOW.get() {
            0
        } else {
            super::O_NOFOLLOW
        }
    }
}

/// `fs.constants.O_NOFOLLOW`; Windows has none, and the original then adds nothing.
#[cfg(unix)]
const O_NOFOLLOW: i32 = libc::O_NOFOLLOW;
#[cfg(not(unix))]
const O_NOFOLLOW: i32 = 0;

/// `fs.constants.O_NOFOLLOW`, for a caller that opens a file itself.
pub fn nofollow_flag() -> i32 {
    #[cfg(not(any(test, feature = "test-hooks")))]
    let flag = O_NOFOLLOW;
    #[cfg(any(test, feature = "test-hooks"))]
    let flag = observers::nofollow();
    flag
}

fn refused(full_path: &str) -> Error {
    Error::FollowRefusal {
        path: full_path.to_owned(),
    }
}

fn failed(error: &io::Error, call: &str) -> Error {
    Error::Fs(FsError::new(error, call))
}

/// What Node says of a path with a NUL in it.
pub(crate) fn null_byte(path: &str) -> Error {
    Error::Fs(FsError {
        code: "ERR_INVALID_ARG_VALUE".to_owned(),
        message: node_fs::null_byte_path("path", path),
    })
}

/// `open(path, flags, mode)` with the flags as numbers.
#[cfg(unix)]
fn open(full_path: &str, flags: i32, mode: u32) -> Result<File, Error> {
    use std::os::unix::fs::OpenOptionsExt;

    if full_path.contains('\0') {
        return Err(null_byte(full_path));
    }
    let access = flags & libc::O_ACCMODE;
    OpenOptions::new()
        .read(access != libc::O_WRONLY)
        .write(access != libc::O_RDONLY)
        .custom_flags(flags & !libc::O_ACCMODE)
        .mode(mode)
        .open(full_path)
        .map_err(|e| failed(&e, &format!("open '{full_path}'")))
}

/// `open(path, flags, mode)` with the flags as numbers, as libuv reads them for `CreateFileW`:
/// a directory can be opened, and a file made without the owner's write bit is read-only.
#[cfg(windows)]
fn open(full_path: &str, flags: i32, mode: u32) -> Result<File, Error> {
    use std::os::windows::fs::OpenOptionsExt;

    /// `FILE_FLAG_BACKUP_SEMANTICS`.
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    if full_path.contains('\0') {
        return Err(null_byte(full_path));
    }
    let access = flags & 3;
    let mut options = OpenOptions::new();
    options
        .read(access != libc::O_WRONLY)
        .write(access != libc::O_RDONLY)
        .append(flags & libc::O_APPEND != 0)
        .custom_flags(BACKUP_SEMANTICS);
    if flags & libc::O_CREAT != 0 {
        if flags & libc::O_EXCL != 0 {
            options.create_new(true);
        } else {
            options.create(true);
        }
        node_fs::create_mode(&mut options, mode);
    }
    options.truncate(flags & libc::O_TRUNC != 0);
    options
        .open(node_fs::named(full_path))
        .map_err(|e| failed(&e, &format!("open '{full_path}'")))
}

/// Open `full_path` without following a symbolic link in its final component: the path is
/// lstat'ed first, the file opened must be the entry that is then at the path, and `O_TRUNC`
/// waits for that check. `flags` are `open(2)`'s.
pub async fn open_no_follow(
    full_path: String,
    flags: i32,
    mode: Option<u32>,
) -> Result<Rc<File>, Error> {
    let full_path = full_path.as_str();
    let before = ready(fs::symlink_metadata(node_fs::named(full_path)).ok()).await;
    if before.is_some_and(|m| m.is_symlink()) {
        return Err(refused(full_path));
    }

    let truncate = flags & libc::O_TRUNC != 0;
    #[cfg(not(any(test, feature = "test-hooks")))]
    let nofollow = O_NOFOLLOW;
    #[cfg(any(test, feature = "test-hooks"))]
    let nofollow = observers::nofollow();
    let handle = ready(open(
        full_path,
        (flags & !libc::O_TRUNC) | nofollow,
        mode.unwrap_or(0o666),
    ))
    .await?;
    let checked = async {
        let (opened, at_path) = ready((
            handle.metadata().map_err(|e| failed(&e, "fstat")),
            fs::symlink_metadata(node_fs::named(full_path))
                .map_err(|e| failed(&e, &format!("lstat '{full_path}'"))),
        ))
        .await;
        let (opened, at_path) = (opened?, at_path?);
        let same = || -> io::Result<bool> {
            Ok(node_fs::file_identity(&handle)? == node_fs::identity(&at_path, full_path)?)
        };
        #[cfg(unix)]
        let same = {
            use std::os::unix::fs::MetadataExt;
            let _ = same;
            opened.dev() == at_path.dev() && opened.ino() == at_path.ino()
        };
        #[cfg(not(unix))]
        let same = {
            let _ = &opened;
            same().map_err(|e| failed(&e, "fstat"))?
        };
        if at_path.is_symlink() || !same {
            return Err(refused(full_path));
        }
        if truncate {
            ready(handle.set_len(0).map_err(|e| failed(&e, "ftruncate"))).await?;
        }
        Ok(())
    }
    .await;
    match checked {
        Ok(()) => Ok(Rc::new(handle)),
        Err(error) => {
            drop(handle);
            ready(()).await; // close
            Err(error)
        }
    }
}
