//! `common/atomic-file.ts`: crash-safe whole-file replacement, shared by the stores that
//! rewrite a file in one go. The bytes go to a uniquely named sibling, are fsync'd and renamed
//! over the target: a reader sees the old file or the new one, never a mix. A rename that fails
//! because another process holds the target (Windows) is tried again briefly.
//!
//! The `fs/promises` calls are ready at once until `sb_rt` can run them off the spine; they are
//! awaited where the original awaits.

use std::fs::{File, OpenOptions};
use std::future::ready;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};

use sb_js::date;
use sb_log::node_fs;

use super::rename::{self, FsError};
use crate::{sleep, start};

const TRANSIENT_RENAME_CODES: [&str; 3] = ["EPERM", "EACCES", "EBUSY"];
/// Attempts in total; the waits between them grow 20, 40, 80, 160, 320 ms.
const RENAME_ATTEMPTS: i32 = 6;
const RENAME_BASE_DELAY_MS: f64 = 20.0;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, thiserror::Error)]
pub enum AtomicFileError {
    #[error("{0}")]
    Fs(#[from] FsError),
    /// The system gave no random bytes.
    #[error("{0}")]
    Random(String),
}

impl AtomicFileError {
    /// `error.code`.
    pub fn code(&self) -> Option<&str> {
        match self {
            AtomicFileError::Fs(error) => Some(&error.code),
            AtomicFileError::Random(_) => None,
        }
    }
}

fn temp_path_for(target: &str) -> Result<String, AtomicFileError> {
    let counter = TMP_COUNTER.fetch_add(1, Ordering::Relaxed) + 1;
    let mut bytes = [0_u8; 4];
    getrandom::fill(&mut bytes).map_err(|e| AtomicFileError::Random(e.to_string()))?;
    let random = u32::from_be_bytes(bytes);
    Ok(format!(
        "{target}.{}.{counter}.{random:08x}.tmp",
        std::process::id()
    ))
}

fn is_transient(error: &FsError) -> bool {
    TRANSIENT_RENAME_CODES.contains(&error.code.as_str())
}

fn retry_delay_ms(attempt: i32) -> f64 {
    RENAME_BASE_DELAY_MS * 2_f64.powi(attempt - 1)
}

/// For the crash matrix of a test build: a say before and after each rename that puts a file in
/// place, with its phase and the file's name. The first hook stays.
#[cfg(any(test, feature = "test-hooks"))]
pub fn on_rename(hook: fn(&str, &str)) {
    let _ = RENAME_HOOK.set(hook);
}

#[cfg(any(test, feature = "test-hooks"))]
static RENAME_HOOK: std::sync::OnceLock<fn(&str, &str)> = std::sync::OnceLock::new();

#[cfg_attr(not(any(test, feature = "test-hooks")), allow(unused_variables))]
fn renaming(phase: &str, to: &str) {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(hook) = RENAME_HOOK.get() {
        hook(phase, to.rsplit('/').next().unwrap_or(to));
    }
}

/// The paths are owned so that it can be [`start`]ed, as each call of it is.
async fn rename_with_retry(from: String, to: String) -> Result<(), FsError> {
    let mut attempt = 1;
    loop {
        renaming("before", &to);
        let renamed = rename::rename(&from, &to);
        if renamed.is_ok() {
            renaming("after", &to);
        }
        let Err(error) = ready(renamed).await else {
            return Ok(());
        };
        if attempt >= RENAME_ATTEMPTS || !is_transient(&error) {
            return Err(error);
        }
        sleep(retry_delay_ms(attempt)).await;
        attempt += 1;
    }
}

fn rename_with_retry_sync(from: &str, to: &str) -> Result<(), FsError> {
    let mut attempt = 1;
    loop {
        renaming("before", to);
        let Err(error) = rename::rename(from, to) else {
            renaming("after", to);
            return Ok(());
        };
        if attempt >= RENAME_ATTEMPTS || !is_transient(&error) {
            return Err(error);
        }
        rename::pause(retry_delay_ms(attempt));
        attempt += 1;
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AtomicWriteOptions {
    /// File mode for a newly created target (default 0o666, minus the umask).
    pub mode: Option<u32>,
}

/// `open(path, "wx", mode)`.
fn open_exclusive(path: &str, mode: u32) -> Result<File, FsError> {
    if path.contains('\0') {
        return Err(FsError {
            code: "ERR_INVALID_ARG_VALUE".to_owned(),
            message: node_fs::null_byte_path("path", path),
        });
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    node_fs::create_mode(&mut options, mode);
    options
        .open(node_fs::named(path))
        .map_err(|error| FsError::new(&error, &format!("open '{path}'")))
}

fn called(result: io::Result<()>, call: &str) -> Result<(), FsError> {
    result.map_err(|error| FsError::new(&error, call))
}

/// `rm(path, { force: true })`, whose failure nobody hears of.
fn remove_quietly(path: &str) {
    let _ = node_fs::remove_file(path);
}

/// Replace `target` with `data` atomically (temp sibling + fsync + rename).
pub async fn write_file_atomic(
    target: &str,
    data: &[u8],
    options: AtomicWriteOptions,
) -> Result<(), AtomicFileError> {
    let tmp = temp_path_for(target)?;
    let written = async {
        let mut handle = ready(open_exclusive(&tmp, options.mode.unwrap_or(0o666))).await?;
        let mut stored = ready(called(handle.write_all(data), "write")).await;
        if stored.is_ok() {
            stored = ready(called(handle.sync_all(), "fsync")).await;
        }
        drop(handle);
        ready(()).await; // close
        stored?;
        start(rename_with_retry(tmp.clone(), target.to_owned())).await
    }
    .await;
    if let Err(error) = written {
        remove_quietly(&tmp);
        ready(()).await;
        return Err(error.into());
    }
    Ok(())
}

/// Synchronous [`write_file_atomic`], for stores whose flush is synchronous.
pub fn write_file_atomic_sync(
    target: &str,
    data: &[u8],
    options: AtomicWriteOptions,
) -> Result<(), AtomicFileError> {
    let tmp = temp_path_for(target)?;
    let written = (|| {
        let mut handle = open_exclusive(&tmp, options.mode.unwrap_or(0o666))?;
        called(handle.write_all(data), "write")?;
        called(handle.sync_all(), "fsync")?;
        drop(handle);
        rename_with_retry_sync(&tmp, target)
    })();
    if let Err(error) = written {
        remove_quietly(&tmp);
        return Err(error.into());
    }
    Ok(())
}

/// `<path>.corrupt-<timestamp>`; the timestamp avoids ':' so the name is valid on Windows.
/// Nothing when `now` is no time a `Date` holds, where the original throws.
pub fn corrupt_file_path(path: &str, now: f64) -> Result<String, InvalidTime> {
    let stamp = date::to_iso_string(date::time_clip(now)).ok_or(InvalidTime)?;
    Ok(format!("{path}.corrupt-{}", stamp.replace([':', '.'], "-")))
}

/// `RangeError` of `toISOString`.
#[derive(Debug, thiserror::Error)]
#[error("Invalid time value")]
pub struct InvalidTime;

/// Move a file that could not be loaded out of the way, so the store's next save cannot
/// overwrite the only copy of the data. Returns where it went, or nothing when the move failed.
pub async fn move_aside_corrupt_file(path: &str) -> Result<Option<String>, InvalidTime> {
    let aside = corrupt_file_path(path, crate::date_now())?;
    let moved = start(rename_with_retry(path.to_owned(), aside.clone())).await;
    Ok(moved.ok().map(|()| aside))
}

/// Synchronous [`move_aside_corrupt_file`].
pub fn move_aside_corrupt_file_sync(path: &str) -> Result<Option<String>, InvalidTime> {
    let aside = corrupt_file_path(path, crate::date_now())?;
    Ok(rename_with_retry_sync(path, &aside).ok().map(|()| aside))
}
