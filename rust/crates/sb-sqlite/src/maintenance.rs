//! The installation-wide maintenance lock of `core/database-backup.ts`: a restore claims
//! `maintenance.lock` in the Strada home, and every opener asks it first. The file and the
//! words are shared with the Node original, which may hold or read it at the same time.

use std::collections::BTreeSet;
use std::collections::hash_map::RandomState;
use std::fs::{self, OpenOptions};
use std::hash::BuildHasher;
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use sb_js::json::{self, Object, Value};
use sb_js::{number, path};
use sb_log::runtime_paths::{self, Platform};

use crate::DbError;

pub const MAINTENANCE_LOCK_FILE: &str = "maintenance.lock";

/// Exclusions this process holds: a second restore here is still a second restore.
static HELD: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// `resolveStradaHome()` with the process's own environment.
pub fn current_strada_home() -> String {
    let env = runtime_paths::process_env();
    let home = runtime_paths::home_dir();
    let cwd = runtime_paths::resolve_launch_cwd(&env, &home);
    runtime_paths::resolve_strada_home(&env, &home, &cwd, Platform::current())
}

/// `process.kill(pid, 0)` does not say the process is gone.
#[cfg(unix)]
fn process_is_alive(pid: f64) -> bool {
    // Node refuses a pid that is not a 32-bit integer before it asks anybody.
    if pid != f64::from(pid as i32) {
        return false;
    }
    // SAFETY: signal 0 delivers nothing; the call only reports whether it could.
    #[allow(unsafe_code)]
    let sent = unsafe { libc::kill(pid as i32, 0) };
    sent == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// No way to ask without a new dependency: a named holder is taken to be running, so a restore
/// is never raced. To solve before a Windows build.
#[cfg(not(unix))]
fn process_is_alive(_pid: f64) -> bool {
    true
}

/// A value in a template literal.
fn text(value: &Value) -> String {
    match value {
        Value::Undefined => "undefined".to_owned(),
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => number::number_to_string(*n),
        Value::String(s) => s.to_string_lossy(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Undefined | Value::Null => String::new(),
                other => text(other),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

/// `value || fallback`, in a template literal.
fn text_or(value: Option<&Value>, fallback: &str) -> String {
    match value {
        None | Some(Value::Undefined | Value::Null | Value::Bool(false)) => fallback.to_owned(),
        Some(Value::Number(n)) if *n == 0.0 || n.is_nan() => fallback.to_owned(),
        Some(Value::String(s)) if s.is_empty() => fallback.to_owned(),
        Some(other) => text(other),
    }
}

struct Holder {
    pid: f64,
    payload: Object,
}

impl Holder {
    fn purpose(&self) -> String {
        text_or(self.payload.get("purpose"), "unknown")
    }

    fn since(&self) -> String {
        text_or(self.payload.get("startedAtIso"), "an unknown time")
    }

    fn pid_text(&self) -> String {
        number::number_to_string(self.pid)
    }
}

fn read_json(file: &str) -> Option<Value> {
    let bytes = fs::read(file).ok()?;
    json::parse(&String::from_utf8_lossy(&bytes)).ok()
}

/// The holder a lock file names; `None` when it names nobody readable.
fn lock_holder(file: &str) -> Option<Holder> {
    let Value::Object(payload) = read_json(file)? else {
        return None;
    };
    let pid = payload.get("pid")?.as_number()?;
    Some(Holder { pid, payload })
}

/// Why an existing lock file blocks a claim. There is no automatic recovery of a stale one.
fn lock_refusal(file: &str) -> String {
    let holder = lock_holder(file);
    if let Some(holder) = holder.as_ref().filter(|h| process_is_alive(h.pid)) {
        return format!(
            "the maintenance exclusion {file} is held by pid {} ({}, since {}) — nothing was replaced",
            holder.pid_text(),
            holder.purpose(),
            holder.since()
        );
    }
    let whose = holder.map_or_else(
        || {
            "and it does not name a holder (it may be a claim another process is writing right now)"
                .to_owned()
        },
        |h| {
            format!(
                "whose holder (pid {}, {}, since {}) is not running",
                h.pid_text(),
                h.purpose(),
                h.since()
            )
        },
    );
    format!(
        "the maintenance exclusion {file} already exists {whose}. It is NOT reclaimed \
         automatically — two processes reclaiming one stale lock both end up holding it — so \
         confirm no restore is in progress (\"strada kill\") and then remove {file} by hand"
    )
}

/// `assertNoMaintenanceExclusion(dir, what)`: only a live holder blocks.
pub fn assert_no_maintenance_exclusion(dir: &str, what: &str) -> Result<(), DbError> {
    let file = path::join(&[dir, MAINTENANCE_LOCK_FILE]);
    if !Path::new(&file).exists() {
        return Ok(());
    }
    let Some(holder) = lock_holder(&file).filter(|h| process_is_alive(h.pid)) else {
        return Ok(());
    };
    Err(DbError::Error(format!(
        "refusing to {what}: a maintenance operation ({}) holds {file} as pid {} since {}. \
         Opening a database it is replacing would write to a file that is about to be deleted; \
         retry once the operation finishes.",
        holder.purpose(),
        holder.pid_text(),
        holder.since()
    )))
}

/// An acquired exclusion. It stays until [`MaintenanceExclusion::release`], also when this
/// value is dropped, as the original's does.
#[derive(Debug)]
#[must_use = "the lock stays until release is called"]
pub struct MaintenanceExclusion {
    path: String,
    key: String,
    released: bool,
}

fn absolute(file: &str) -> String {
    path::resolve(&[file], || {
        runtime_paths::safe_current_working_directory("/")
    })
}

fn held() -> std::sync::MutexGuard<'static, BTreeSet<String>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A Node system error on one path.
fn fs_error(error: &io::Error, syscall: &str, file: &str) -> DbError {
    DbError::system(error, &format!("{syscall} '{file}'"))
}

fn write_new(file: &str, content: &str) -> Result<(), DbError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut opened = options.open(file).map_err(|e| fs_error(&e, "open", file))?;
    opened
        .write_all(content.as_bytes())
        .map_err(|e| DbError::system(&e, "write"))
}

/// `rmSync(file, { force: true })`.
fn remove(file: &str) -> Result<(), DbError> {
    match fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(fs_error(&e, "unlink", file)),
        _ => Ok(()),
    }
}

/// `acquireMaintenanceExclusion(dir, purpose)`. The claim is written in full and then linked
/// into place, so the lock never exists half written.
pub fn acquire_maintenance_exclusion(
    dir: &str,
    purpose: &str,
) -> Result<MaintenanceExclusion, DbError> {
    sb_log::node_fs::make_dirs(Path::new(dir)).map_err(|e| fs_error(&e, "mkdir", dir))?;
    let file = path::join(&[dir, MAINTENANCE_LOCK_FILE]);
    let key = absolute(&file);
    if held().contains(&key) {
        return Err(DbError::Error(format!(
            "another restore in this process already holds the maintenance exclusion {file}"
        )));
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64);
    let started = sb_js::date::to_iso_string(now)
        .ok_or_else(|| DbError::Range("Invalid time value".to_owned()))?;
    let pid = std::process::id();
    let mut payload = Object::new();
    payload.insert("pid", f64::from(pid));
    payload.insert("startedAtIso", started);
    payload.insert("purpose", purpose);
    let payload =
        json::stringify(&Value::Object(payload)).map_err(|e| DbError::Range(e.message))?;

    let nonce = RandomState::new().hash_one(now.to_bits()) as u32;
    let claim = format!("{file}.claim-{pid}-{nonce:08x}");
    write_new(&claim, &format!("{payload}\n"))?;
    let linked = fs::hard_link(&claim, &file).map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            DbError::Error(lock_refusal(&file))
        } else {
            DbError::system(&e, &format!("link '{claim}' -> '{file}'"))
        }
    });
    remove(&claim)?;
    linked?;
    held().insert(key.clone());
    Ok(MaintenanceExclusion {
        path: file,
        key,
        released: false,
    })
}

impl MaintenanceExclusion {
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Removes the lock if it is still ours. A second call does nothing.
    pub fn release(&mut self) -> Result<(), DbError> {
        if self.released {
            return Ok(());
        }
        self.released = true;
        held().remove(&self.key);
        match read_json(&self.path) {
            // Unreadable, gone or `null`: removing it is still the right end state.
            None | Some(Value::Null) => {}
            Some(holder) => {
                let ours = holder.get("pid").and_then(Value::as_number);
                if ours != Some(f64::from(std::process::id())) {
                    return Ok(());
                }
            }
        }
        remove(&self.path)
    }
}
