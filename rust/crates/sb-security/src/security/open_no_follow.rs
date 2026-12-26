//! `src/security/open-no-follow.ts`: opening a path without following a link in its final
//! component.

use std::fs::{self, File, OpenOptions};
use std::future::ready;
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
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
            libc::O_NOFOLLOW
        }
    }
}

/// `fs.constants.O_NOFOLLOW`, for a caller that opens a file itself.
pub fn nofollow_flag() -> i32 {
    #[cfg(not(any(test, feature = "test-hooks")))]
    let flag = libc::O_NOFOLLOW;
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
fn open(full_path: &str, flags: i32, mode: u32) -> Result<File, Error> {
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

/// Open `full_path` without following a symbolic link in its final component: the path is
/// lstat'ed first, the file opened must be the entry that is then at the path, and `O_TRUNC`
/// waits for that check. `flags` are `open(2)`'s.
pub async fn open_no_follow(
    full_path: String,
    flags: i32,
    mode: Option<u32>,
) -> Result<Rc<File>, Error> {
    let full_path = full_path.as_str();
    let before = ready(fs::symlink_metadata(full_path).ok()).await;
    if before.is_some_and(|m| m.is_symlink()) {
        return Err(refused(full_path));
    }

    let truncate = flags & libc::O_TRUNC != 0;
    #[cfg(not(any(test, feature = "test-hooks")))]
    let nofollow = libc::O_NOFOLLOW;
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
            fs::symlink_metadata(full_path)
                .map_err(|e| failed(&e, &format!("lstat '{full_path}'"))),
        ))
        .await;
        let (opened, at_path) = (opened?, at_path?);
        if at_path.is_symlink() || opened.dev() != at_path.dev() || opened.ino() != at_path.ino() {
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
