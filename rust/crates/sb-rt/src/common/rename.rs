//! The system calls of the stores and locks here that a test can stand in front of, as the
//! original's tests wrap `node:fs`: another process holding a file makes `rename` fail.

use std::cell::RefCell;
use std::io;
use std::time::Duration;

use sb_log::node_fs;

/// What a Node system error carries: its `code` and its message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FsError {
    pub code: String,
    pub message: String,
}

impl FsError {
    /// The error of the call Node names `at`, such as `open '<path>'`.
    pub fn new(error: &io::Error, at: &str) -> FsError {
        let reason = node_fs::reason(error);
        let code = reason.split(':').next().unwrap_or_default().to_owned();
        FsError {
            code,
            message: format!("{reason}, {}", node_fs::call(at)),
        }
    }
}

impl std::fmt::Display for FsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for FsError {}

type Rename = Box<dyn FnMut(&str, &str) -> Result<(), FsError>>;
type Pause = Box<dyn FnMut(f64)>;

thread_local! {
    static RENAME: RefCell<Option<Rename>> = const { RefCell::new(None) };
    static PAUSE: RefCell<Option<Pause>> = const { RefCell::new(None) };
}

/// For tests: `stand_in` is called instead of the system's `rename` on this thread.
#[doc(hidden)]
pub fn set_stand_in(stand_in: Option<Rename>) {
    RENAME.set(stand_in);
}

/// For tests: `stand_in` is called instead of the thread's sleep on this thread.
#[doc(hidden)]
pub fn set_pause_stand_in(stand_in: Option<Pause>) {
    PAUSE.set(stand_in);
}

/// `renameSync(from, to)`.
pub fn system_rename(from: &str, to: &str) -> Result<(), FsError> {
    sb_log::node_fs::rename(from, to)
        .map_err(|error| FsError::new(&error, &format!("rename '{from}' -> '{to}'")))
}

pub(crate) fn rename(from: &str, to: &str) -> Result<(), FsError> {
    let Some(mut stand_in) = RENAME.take() else {
        return system_rename(from, to);
    };
    // Taken out while it runs: what it calls may rename.
    let out = stand_in(from, to);
    RENAME.with_borrow_mut(|slot| {
        if slot.is_none() {
            *slot = Some(stand_in);
        }
    });
    out
}

/// `Atomics.wait` on nothing: the thread stands still.
pub(crate) fn pause(ms: f64) {
    let stand_in = PAUSE.take();
    let Some(mut stand_in) = stand_in else {
        std::thread::sleep(Duration::from_secs_f64(ms / 1000.0));
        return;
    };
    stand_in(ms);
    PAUSE.set(Some(stand_in));
}
