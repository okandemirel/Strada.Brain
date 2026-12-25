//! `common/project-write-lock.ts`: a cross-process advisory write lock for a project tree, a
//! directory made with `mkdir`. A lock whose holder is gone is broken at once; a lock whose
//! holder is alive is left alone however long it is held, because the holder touches the owner
//! file. On timeout the caller proceeds without the lock, with a warning. The directory and the
//! owner file are shared with the Node original.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::io;
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};
#[cfg(not(unix))]
use std::time::UNIX_EPOCH;

use sb_js::json::{self, Object, Value};
use sb_js::{date, path};
use sb_log::node_process::{host_name, process_is_alive};
use sb_log::runtime_paths::safe_current_working_directory;
use sb_log::{Meta, MetaValue, get_logger_safe, node_fs};

use super::rename::{self, FsError};
use crate::core::process_start_time::start_mark;
use crate::{TimerHandle, date_now, set_interval, set_timeout, sleep};

const LOCK_DIR_NAME: &str = "project-write.lock";
const DEFAULT_TIMEOUT_MS: f64 = 60_000.0;
/// A lock older than this is presumed abandoned by a dead process.
const DEFAULT_STALE_MS: f64 = 10.0 * 60_000.0;
const POLL_MS: f64 = 250.0;
/// How often the holder proves it is still alive by touching the owner file.
const HEARTBEAT_MS: f64 = 30_000.0;
/// How long a reclaim decision may take before another reclaimer overrides it.
const RECLAIM_MARKER_STALE_MS: f64 = 30_000.0;
/// How a contended release waits out the reclaimer that holds the decision.
const RELEASE_RETRY_MS: f64 = 500.0;
/// Twice the marker's stale window.
const RELEASE_RETRIES: u32 = 120;

/// Who this process is and which locks it holds.
struct ProcessLockState {
    incarnation: String,
    held: HashSet<String>,
    started: Option<String>,
}

fn process_state<R>(run: impl FnOnce(&mut ProcessLockState) -> R) -> R {
    static STATE: Mutex<Option<ProcessLockState>> = Mutex::new(None);
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    run(state.get_or_insert_with(|| ProcessLockState {
        incarnation: random_uuid(),
        held: HashSet::new(),
        started: start_mark(own_pid()),
    }))
}

fn own_pid() -> f64 {
    f64::from(std::process::id())
}

/// `randomUUID()`.
fn random_uuid() -> String {
    let mut bytes = [0_u8; 16];
    // Without a random source Node does not start.
    #[allow(clippy::expect_used)]
    getrandom::fill(&mut bytes).expect("the system gives no random bytes");
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let part = |from, to| hex.get(from..to).unwrap_or_default();
    format!(
        "{}-{}-{}-{}-{}",
        part(0, 8),
        part(8, 12),
        part(12, 16),
        part(16, 20),
        part(20, 32)
    )
}

/// The owner file, when it is an object with a text `token`.
fn read_owner(lock: &str) -> Option<Value> {
    let bytes = std::fs::read(path::join(&[lock, "owner"])).ok()?;
    let parsed = json::parse(&String::from_utf8_lossy(&bytes)).ok()?;
    parsed.get("token").and_then(Value::as_str)?;
    Some(parsed)
}

fn text<'a>(owner: &'a Value, key: &str) -> Option<&'a sb_js::JsString> {
    owner.get(key).and_then(Value::as_str)
}

/// Is the process that took this lock still running on this machine? Nothing when that cannot
/// be told from here.
pub fn holder_is_alive(owner: Option<&Value>) -> Option<bool> {
    let owner = owner?;
    if text(owner, "host").is_none_or(|host| *host != *host_name()) {
        return None;
    }
    let pid = owner
        .get("pid")
        .and_then(Value::as_number)
        .filter(|pid| pid.is_finite() && pid.fract() == 0.0)?;
    if pid == own_pid()
        && let Some(incarnation) = text(owner, "incarnation")
    {
        // Ours: alive exactly while we still hold it. Otherwise an earlier process with this
        // pid wrote it, and that process is gone.
        return Some(process_state(|own| {
            *incarnation == *own.incarnation
                && text(owner, "token")
                    .is_some_and(|token| own.held.iter().any(|held| *token == **held))
        }));
    }
    if !process_is_alive(pid) {
        return Some(false);
    }
    // The pid is running; is it still the process that took the lock?
    if pid != own_pid()
        && let Some(started) = text(owner, "started")
        && start_mark(pid).is_some_and(|now| *started != *now)
    {
        return Some(false);
    }
    Some(true)
}

fn lock_path(project_root: &str) -> (String, String) {
    let root = path::resolve(&[project_root], || safe_current_working_directory("/"));
    let locks = path::join(&[&root, ".strada", "locks"]);
    let lock = path::join(&[&locks, LOCK_DIR_NAME]);
    (locks, lock)
}

fn try_take_lock(lock: &str, token: &str) -> bool {
    if std::fs::create_dir(lock).is_err() {
        return false;
    }
    // Metadata is best-effort; the directory is the lock. Without it the holder cannot be
    // identified, so age decides staleness.
    write_owner(lock, token);
    true
}

fn write_owner(lock: &str, token: &str) {
    let (incarnation, started) =
        process_state(|own| (own.incarnation.clone(), own.started.clone()));
    let mut owner = Object::new();
    owner.insert("pid", own_pid());
    owner.insert("host", host_name());
    owner.insert("token", token);
    let at = date::to_iso_string(date_now()).unwrap_or_default();
    owner.insert("at", at);
    owner.insert("incarnation", incarnation);
    if let Some(started) = started {
        owner.insert("started", started);
    }
    if let Ok(written) = json::stringify(&Value::Object(owner)) {
        let _ = std::fs::write(path::join(&[lock, "owner"]), written);
    }
}

/// `statSync(path).mtimeMs`.
fn mtime_ms(path: &str) -> io::Result<f64> {
    let metadata = std::fs::metadata(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(metadata.mtime() as f64 * 1e3 + metadata.mtime_nsec() as f64 / 1e6)
    }
    #[cfg(not(unix))]
    {
        let since = metadata.modified()?.duration_since(UNIX_EPOCH);
        Ok(since.map_or(0.0, |d| d.as_secs_f64() * 1e3))
    }
}

/// `rmSync(path, { recursive: true, force: true })`.
fn remove_all(path: &str) -> Result<(), FsError> {
    let removed = std::fs::symlink_metadata(path).and_then(|found| {
        if found.is_dir() {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        }
    });
    match removed {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(FsError::new(&error, &format!("rm '{path}'")))
        }
        _ => Ok(()),
    }
}

/// Serialize the decision to break or release a lock, so that two reclaimers cannot act on the
/// same observation. Acquirers do not compete for this.
fn take_reclaim_marker(lock: &str) -> bool {
    let marker = format!("{lock}.reclaiming");
    if std::fs::create_dir(&marker).is_ok() {
        return true;
    }
    // Another reclaimer holds the decision, unless it died holding it.
    let Ok(at) = mtime_ms(&marker) else {
        return false;
    };
    date_now() - at > RECLAIM_MARKER_STALE_MS
        && remove_all(&marker).is_ok()
        && std::fs::create_dir(&marker).is_ok()
}

struct Marker<'a>(&'a str);

impl Drop for Marker<'_> {
    fn drop(&mut self) {
        let _ = remove_all(&format!("{}.reclaiming", self.0));
    }
}

/// Took the lock away, found it was not ours to take, or could not decide because another
/// reclaimer held the marker.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reclaim {
    Settled,
    NotOurs,
    Contended,
}

fn log_meta(lock: &str, key: Option<(&str, MetaValue)>) -> Option<Meta> {
    let mut meta = Meta::new();
    meta.insert("path", lock);
    if let Some((key, value)) = key {
        meta.insert(key, value);
    }
    Some(meta)
}

/// Take a lock away from whoever holds it. The decision comes first and is serialized: under
/// the marker the owner is read again and must still be the one the reclaim was justified
/// against, so the path is never vacated on a stale observation.
fn reclaim(lock: &str, expected: Option<&Value>, why: &str, routine: bool) -> Reclaim {
    // Contended is not done: a release that reported success here would leave the lock
    // standing with a live owner.
    if !take_reclaim_marker(lock) {
        return Reclaim::Contended;
    }
    let _marker = Marker(lock);
    let current = read_owner(lock);
    if let Some(expected) = expected {
        // If the lock has changed hands since, it belongs to its new holder.
        let token = |owner| text(owner, "token");
        if current.as_ref().is_none_or(|c| token(c) != token(expected)) {
            return Reclaim::NotOurs;
        }
    } else if current.is_some() && holder_is_alive(current.as_ref()) != Some(false) {
        // We judged an ownerless directory stale; it has an owner now.
        return Reclaim::NotOurs;
    }
    // A grave left by a reclaimer that died mid-flight would block the rename.
    let grave = format!("{lock}.reclaimed");
    let moved = remove_all(&grave).and_then(|()| rename::rename(lock, &grave));
    if let Err(error) = moved {
        // Released under us: nothing of ours to remove.
        if error.code == "ENOENT" {
            return Reclaim::Settled;
        }
        // Anything else leaves the lock standing (on Windows a scanner's handle makes this
        // fail routinely), so a release tries again.
        let _ = get_logger_safe().debug(
            "Project write lock could not be moved aside yet",
            log_meta(lock, Some(("code", error.code.as_str().into()))),
        );
        return Reclaim::Contended;
    }
    // A release is routine; only taking a lock from someone is a warning.
    let _ = if routine {
        get_logger_safe().debug(why, log_meta(lock, None))
    } else {
        let pid = current.as_ref().and_then(|c| c.get("pid")).cloned();
        let pid = MetaValue::Data(pid.unwrap_or(Value::Undefined));
        get_logger_safe().warn(why, log_meta(lock, Some(("pid", pid))))
    };
    // The lock is off the canonical path; the next reclaim clears a grave left here.
    let _ = remove_all(&grave);
    Reclaim::Settled
}

/// Breaks the lock when its holder is gone or it is stale; true when the path was vacated.
fn break_if_stale(lock: &str, stale_ms: f64) -> bool {
    let owner = read_owner(lock);
    let alive = holder_is_alive(owner.as_ref());
    if alive == Some(false) {
        let why = "Breaking project write lock — its holder is gone";
        return reclaim(lock, owner.as_ref(), why, false) == Reclaim::Settled;
    }
    if alive == Some(true) {
        return false;
    }
    match mtime_ms(&path::join(&[lock, "owner"])) {
        Ok(at) => {
            date_now() - at > stale_ms
                && reclaim(
                    lock,
                    owner.as_ref(),
                    "Breaking stale project write lock",
                    false,
                ) == Reclaim::Settled
        }
        // No owner file (an older holder, or a failed write): the directory's own age. A
        // directory that vanished meanwhile was released.
        Err(_) => mtime_ms(lock).is_ok_and(|at| {
            let why = "Breaking stale project write lock (no owner file)";
            date_now() - at > stale_ms && reclaim(lock, None, why, false) == Reclaim::Settled
        }),
    }
}

struct Holding {
    lock: String,
    token: String,
    released: Cell<bool>,
    beat: RefCell<Option<TimerHandle>>,
}

pub struct ProjectWriteLockHandle {
    /// True when the lock was held; false when it timed out and the caller proceeds unlocked.
    pub acquired: bool,
    holding: Option<Rc<Holding>>,
}

impl ProjectWriteLockHandle {
    /// Idempotent. Only our own lock is removed.
    pub fn release(&self) {
        if let Some(holding) = &self.holding
            && !holding.released.get()
        {
            settle(holding.clone(), 0);
        }
    }
}

fn settle(holding: Rc<Holding>, attempt: u32) {
    if holding.released.get() {
        return;
    }
    let mut mine = Object::new();
    mine.insert("token", holding.token.as_str());
    let mine = Value::Object(mine);
    let outcome = reclaim(
        &holding.lock,
        Some(&mine),
        "Project write lock released",
        true,
    );
    if outcome == Reclaim::Contended {
        if attempt < RELEASE_RETRIES {
            // Our lock is still ours and still held: keep the heartbeat and come back.
            set_timeout(RELEASE_RETRY_MS, move || settle(holding, attempt + 1)).unref();
            return;
        }
        let _ = get_logger_safe().warn(
            "Project write lock could not be released — another reclaimer holds the decision, \
             or the lock directory stayed busy",
            log_meta(&holding.lock, None),
        );
    }
    holding.released.set(true);
    let beat = holding.beat.borrow_mut().take();
    if let Some(beat) = beat {
        beat.clear();
    }
    // Whatever is left on disk is no longer held by anyone alive.
    process_state(|own| own.held.remove(&holding.token));
}

fn held(lock: String, token: String) -> ProjectWriteLockHandle {
    process_state(|own| own.held.insert(token.clone()));
    let (beat_lock, beat_token) = (lock.clone(), token.clone());
    // The holder proves it is alive while it works.
    let beat = set_interval(HEARTBEAT_MS, move || {
        let owner = read_owner(&beat_lock);
        let ours = owner
            .as_ref()
            .and_then(|owner| text(owner, "token"))
            .is_some_and(|token| *token == *beat_token);
        if ours {
            write_owner(&beat_lock, &beat_token);
        }
    });
    beat.unref();
    ProjectWriteLockHandle {
        acquired: true,
        holding: Some(Rc::new(Holding {
            lock,
            token,
            released: Cell::new(false),
            beat: RefCell::new(Some(beat)),
        })),
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LockOptions {
    pub timeout_ms: Option<f64>,
    pub stale_ms: Option<f64>,
}

/// Acquire the project write lock, waiting up to the timeout. Always returns a handle; look at
/// `acquired` when the distinction matters. `await acquireProjectWriteLock(..)` is
/// `start(acquire_project_write_lock(..)).await`.
pub async fn acquire_project_write_lock(
    project_root: &str,
    options: LockOptions,
) -> ProjectWriteLockHandle {
    let (locks, lock) = lock_path(project_root);
    let timeout_ms = options.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    let stale_ms = options.stale_ms.unwrap_or(DEFAULT_STALE_MS);
    // An unwritable project cannot be locked; the writer will surface its own error.
    let _ = node_fs::make_dirs(std::path::Path::new(&locks));

    let deadline = date_now() + timeout_ms;
    let token = random_uuid();
    let mut last_chance_taken = false;
    loop {
        if try_take_lock(&lock, &token) {
            return held(lock, token);
        }
        let vacated = break_if_stale(&lock, stale_ms);
        if date_now() >= deadline {
            // The writer that broke the lock takes it: one more take, never more.
            if vacated && !last_chance_taken {
                last_chance_taken = true;
                continue;
            }
            let _ = get_logger_safe().warn(
                "Project write lock not acquired within timeout — proceeding UNLOCKED",
                log_meta(&lock, Some(("timeoutMs", timeout_ms.into()))),
            );
            return ProjectWriteLockHandle {
                acquired: false,
                holding: None,
            };
        }
        sleep(POLL_MS).await;
    }
}
