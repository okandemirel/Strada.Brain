//! The cross-process save lock: an `O_EXCL` file beside the `.env`, the same one, with the
//! same body, as the Node original takes.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::time::Duration;

use sb_js::json::{self, Object, Value};
use sb_js::number::number_to_string;
use sb_js::{DepthGuard, ErrorKind, JsError, template_string};
use sb_log::node_process::{host_name, process_is_alive};

use super::{EnvFileError, disk, now_ms, random_hex, system};

/// `ENV_SAVE_LOCK`, in milliseconds.
#[derive(Clone, Copy, Debug)]
pub struct LockTimings {
    /// How long to wait for another process's save before refusing this one.
    pub timeout_ms: f64,
    pub retry_ms: u64,
    /// How old a lock with no owner to ask about may get before it is broken.
    pub stale_ms: f64,
}

impl Default for LockTimings {
    fn default() -> Self {
        Self {
            timeout_ms: 15_000.0,
            retry_ms: 25,
            stale_ms: 30_000.0,
        }
    }
}

/// What can be proven about the lock file at a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockVerdict {
    Gone,
    Live,
    /// With the bytes that were judged.
    Abandoned(String),
}

/// What a recovery attempt achieved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockRecovery {
    Acquired,
    Retry,
    Live,
}

/// Nesting at which Node gives up on an array in a template literal.
const JOIN_DEPTH: usize = 4_400;

/// Reads the lock and judges its owner. A lock whose owner is alive on this host is live
/// whatever its age; age decides only where nobody can be asked.
pub async fn judge_lock(lock_path: &str, stale_ms: f64) -> Result<LockVerdict, EnvFileError> {
    let raw = match disk::read_text(lock_path).await {
        Ok(raw) => raw,
        Err(e) if e.not_found() => return Ok(LockVerdict::Gone),
        Err(_) => return Ok(LockVerdict::Live),
    };
    let mtime = match disk::mtime_ms(lock_path).await {
        Ok(mtime) => mtime,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(LockVerdict::Gone),
        Err(_) => return Ok(LockVerdict::Live),
    };
    // Unreadable as JSON: age alone decides.
    let owner = json::parse(&raw).unwrap_or(Value::Undefined);
    if owner == Value::Null {
        return Err(EnvFileError::Js(JsError {
            kind: ErrorKind::TypeError,
            message: "Cannot read properties of null (reading 'pid')".to_owned(),
        }));
    }
    let local_pid = owner.get("pid").and_then(Value::as_number).filter(|_| {
        owner
            .get("host")
            .and_then(Value::as_str)
            .is_some_and(|host| host.to_string_lossy() == host_name())
    });
    let abandoned = match local_pid {
        Some(pid) => !process_is_alive(pid),
        None => now_ms() - mtime > stale_ms,
    };
    Ok(if abandoned {
        LockVerdict::Abandoned(raw)
    } else {
        LockVerdict::Live
    })
}

/// Creates the lock file; false when somebody else already holds the name.
async fn claim(lock_path: &str, body: &str) -> Result<bool, EnvFileError> {
    let failed = |e: io::Error| system(&e, &format!("open '{lock_path}'"));
    let mut handle = match disk::open_exclusive(lock_path).await {
        Ok(handle) => handle,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e) => return Err(failed(e)),
    };
    let written = disk::write_to(&mut handle, body).await;
    disk::close(handle).await;
    written.map_err(failed)?;
    Ok(true)
}

/// Removes a lock file only if it is still the one whose bytes were judged: a rename and a
/// byte check, with the file linked straight back when it is somebody else's.
pub async fn remove_lock_if_unchanged(
    lock_path: &str,
    expected: &str,
) -> Result<bool, EnvFileError> {
    let grave = format!(
        "{lock_path}.abandoned.{}.{}",
        std::process::id(),
        random_hex::<4>()?
    );
    if disk::rename(lock_path, &grave).await.is_err() {
        return Ok(false);
    }
    let moved = disk::read_text(&grave).await;
    if !moved.is_ok_and(|moved| moved == expected) {
        // A newer file at the path makes the link fail, which is the closed answer.
        let _ = disk::link(&grave, lock_path).await;
        let _ = disk::unlink(&grave).await;
        return Ok(false);
    }
    let _ = disk::unlink(&grave).await;
    Ok(true)
}

fn owner_body(extra: impl FnOnce(&mut Object)) -> Result<String, EnvFileError> {
    let mut body = Object::new();
    extra(&mut body);
    Ok(json::stringify(&Value::Object(body))?)
}

/// Takes over a lock whose owner is gone without ever leaving the path unlocked: a
/// `.recovery` file serialises recoverers, the lock is judged again inside it, and the
/// recoverer claims the name itself. A recovery file is never removed by anybody else.
///
/// `after_judging_breaker` is for tests: it runs where another recoverer holds the file.
pub async fn recover_abandoned_lock(
    lock_path: &str,
    body: &str,
    judged: &LockVerdict,
    stale_ms: f64,
    after_judging_breaker: Option<Pin<&mut dyn Future<Output = ()>>>,
) -> Result<LockRecovery, EnvFileError> {
    let judged_raw = match judged {
        LockVerdict::Gone => return Ok(LockRecovery::Retry),
        LockVerdict::Live => return Ok(LockRecovery::Live),
        LockVerdict::Abandoned(raw) => raw,
    };
    let breaker = format!("{lock_path}.recovery");
    let breaker_body = owner_body(|o| {
        o.insert("pid", f64::from(std::process::id()));
        o.insert("host", host_name());
        o.insert("startedAt", now_ms());
    })?;
    if !claim(&breaker, &breaker_body).await? {
        if let Some(pause) = after_judging_breaker {
            pause.await;
        }
        return Ok(LockRecovery::Live);
    }
    let taken = async {
        let now = match judge_lock(lock_path, stale_ms).await? {
            LockVerdict::Live => return Ok(LockRecovery::Live),
            LockVerdict::Gone => return Ok(LockRecovery::Retry),
            LockVerdict::Abandoned(raw) => raw,
        };
        if now != *judged_raw || !remove_lock_if_unchanged(lock_path, &now).await? {
            return Ok(LockRecovery::Retry);
        }
        Ok(if claim(lock_path, body).await? {
            LockRecovery::Acquired
        } else {
            LockRecovery::Retry
        })
    }
    .await;
    let _ = disk::unlink(&breaker).await;
    taken
}

/// Who the lock file says holds it, for a refusal a person can act on.
async fn holder(lock_path: &str) -> String {
    let raw = disk::read_text(lock_path).await;
    let named = || {
        let owner = json::parse(&raw.ok()?).ok()?;
        let pid = owner.get("pid")?.as_number()?;
        let host = match owner.get("host") {
            None | Some(Value::Null | Value::Undefined) => "an unknown host".to_owned(),
            Some(host) => template_string(host, &mut DepthGuard::new(JOIN_DEPTH)).ok()?,
        };
        Some(format!("pid {} on {host}", number_to_string(pid)))
    };
    named().unwrap_or_else(|| "a process that left no readable owner".to_owned())
}

/// A held lock. It is released by [`EnvSaveLock::release`] only, which removes our own file.
#[must_use = "the lock stays until release is called"]
pub(super) struct EnvSaveLock {
    path: String,
    body: String,
}

impl EnvSaveLock {
    pub(super) async fn release(self) {
        // Already gone (broken as stale, or removed by hand): nothing to release.
        let found = disk::read_text(&self.path).await;
        if found.is_ok_and(|raw| raw == self.body) {
            let _ = disk::unlink(&self.path).await;
        }
    }
}

pub(super) async fn acquire(
    env_path: &str,
    timings: &LockTimings,
) -> Result<EnvSaveLock, EnvFileError> {
    let path = format!("{env_path}.lock");
    let token = random_hex::<8>()?;
    let body = owner_body(|o| {
        o.insert("token", token);
        o.insert("pid", f64::from(std::process::id()));
        o.insert("host", host_name());
        o.insert("envPath", env_path);
        o.insert("startedAt", now_ms());
    })?;
    let deadline = now_ms() + timings.timeout_ms;
    loop {
        if claim(&path, &body).await? {
            break;
        }
        let judged = judge_lock(&path, timings.stale_ms).await?;
        let recovery =
            recover_abandoned_lock(&path, &body, &judged, timings.stale_ms, None).await?;
        if recovery == LockRecovery::Acquired {
            break;
        }
        // The deadline is checked on every path, so a lock that keeps changing hands cannot
        // spin here for ever.
        if now_ms() >= deadline {
            let held = holder(&path).await;
            let breaker = format!("{path}.recovery");
            return Err(EnvFileError::Locked(
                if disk::read_text(&breaker).await.is_ok() {
                    format!(
                        "A recovery of {env_path} is still in progress and did not finish ({breaker} held by {}). \
                     Nothing was written. If that process is gone, delete {breaker} and run this again.",
                        holder(&breaker).await
                    )
                } else {
                    format!(
                        "Another process is still saving {env_path} ({path} held by {held} for over {} ms). Nothing was written.",
                        number_to_string(timings.timeout_ms)
                    )
                },
            ));
        }
        if recovery == LockRecovery::Live {
            tokio::time::sleep(Duration::from_millis(timings.retry_ms)).await;
        }
    }
    Ok(EnvSaveLock { path, body })
}
