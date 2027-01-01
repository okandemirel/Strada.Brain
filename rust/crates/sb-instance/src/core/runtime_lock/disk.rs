//! The `node:fs` calls of the runtime lock. The `fs/promises` ones are ready at once until
//! `sb_rt` can run them off the spine; they are awaited where the original awaits.

use std::fs::{self, File, OpenOptions};
use std::future::{Ready, ready};
use std::io::{self, Read, Write};

use sb_log::node_fs;
use sb_rt::common::rename::FsError;

#[cfg(feature = "test-hooks")]
fn refused(syscall: &str, path: &str) -> Result<(), FsError> {
    super::hooks::refusal(syscall, path)
}

#[cfg(not(feature = "test-hooks"))]
fn refused(_syscall: &str, _path: &str) -> Result<(), FsError> {
    Ok(())
}

fn failed(error: &io::Error, at: &str) -> FsError {
    FsError::new(error, at)
}

fn bytes_of(path: &str) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(node_fs::named(path))?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// `readFile(path, "utf-8")`, or nothing when it fails.
pub(super) fn read_text(path: &str) -> Ready<Option<String>> {
    ready(
        bytes_of(path)
            .ok()
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
    )
}

/// `(await stat(path)).mtimeMs`.
#[cfg(unix)]
pub(super) fn mtime_ms(path: &str) -> Ready<Option<f64>> {
    use std::os::unix::fs::MetadataExt;
    ready(
        fs::metadata(node_fs::named(path))
            .ok()
            .map(|m| m.mtime() as f64 * 1e3 + m.mtime_nsec() as f64 / 1e6),
    )
}

#[cfg(not(unix))]
pub(super) fn mtime_ms(path: &str) -> Ready<Option<f64>> {
    // `sec * 1e3 + nsec / 1e6`, as Node rounds it.
    ready(fs::metadata(node_fs::named(path)).ok().map(|m| {
        let (seconds, nanos) = node_fs::mtime(&m);
        seconds as f64 * 1e3 + nanos as f64 / 1e6
    }))
}

/// `mkdir(dir, { recursive: true })`.
pub(super) fn make_dirs(dir: &str) -> Ready<Result<(), FsError>> {
    ready(refused("mkdir", dir).and_then(|()| {
        node_fs::make_dirs_promised(dir, 0o777)
            .map_err(|(e, at)| failed(&e, &format!("mkdir '{at}'")))
    }))
}

fn exclusive(path: &str, no_follow: bool) -> Result<File, FsError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o644);
        if no_follow {
            options.custom_flags(libc::O_NOFOLLOW);
        }
    }
    #[cfg(not(unix))]
    let _ = no_follow;
    refused("open", path)?;
    options
        .open(node_fs::named(path))
        .map_err(|e| failed(&e, &format!("open '{path}'")))
}

/// `writeFile(path, body, { mode: 0o644, flag: "wx" })`.
pub(super) fn write_new(path: &str, body: &str) -> Ready<Result<(), FsError>> {
    ready(exclusive(path, false).and_then(|mut file| {
        file.write_all(body.as_bytes())
            .map_err(|e| failed(&e, "write"))
    }))
}

/// `open(path, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, 0o644)`.
pub(super) fn open_exclusive(path: &str) -> Ready<Result<File, FsError>> {
    ready(exclusive(path, true))
}

/// `handle.writeFile(body)`.
pub(super) fn write_to(file: &mut File, body: &str) -> Ready<Result<(), FsError>> {
    ready(
        file.write_all(body.as_bytes())
            .map_err(|e| failed(&e, "write")),
    )
}

/// `handle.close()`.
pub(super) fn close(file: File) -> Ready<()> {
    drop(file);
    ready(())
}

/// `link(from, to)`.
pub(super) fn link(from: &str, to: &str) -> Ready<Result<(), FsError>> {
    ready(refused("link", to).and_then(|()| {
        fs::hard_link(node_fs::named(from), node_fs::named(to))
            .map_err(|e| failed(&e, &format!("link '{from}' -> '{to}'")))
    }))
}

/// `unlink(path).catch(() => undefined)`.
pub(super) fn unlink_quietly(path: &str) -> Ready<()> {
    if refused("unlink", path).is_ok() {
        let _ = node_fs::remove_file(path);
    }
    ready(())
}

/// `utimes(path, now, now)` with the time in milliseconds.
#[cfg(unix)]
pub(super) fn set_times(path: &str, now_ms: f64) -> Ready<()> {
    let micros = (now_ms * 1e3) as i64;
    let stamp = libc::timeval {
        tv_sec: (micros / 1_000_000) as libc::time_t,
        tv_usec: (micros % 1_000_000) as libc::suseconds_t,
    };
    if let Ok(path) = std::ffi::CString::new(path) {
        let times = [stamp, stamp];
        // SAFETY: the path is NUL-terminated and `times` holds the two values the call reads;
        // both outlive it. A failure changes nothing, which is what the caller expects.
        #[allow(unsafe_code)]
        unsafe {
            libc::utimes(path.as_ptr(), times.as_ptr());
        }
    }
    ready(())
}

#[cfg(not(unix))]
pub(super) fn set_times(path: &str, now_ms: f64) -> Ready<()> {
    let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs_f64(now_ms / 1e3);
    if let Ok(file) = OpenOptions::new().write(true).open(node_fs::named(path)) {
        let _ = file.set_times(fs::FileTimes::new().set_accessed(at).set_modified(at));
    }
    ready(())
}
