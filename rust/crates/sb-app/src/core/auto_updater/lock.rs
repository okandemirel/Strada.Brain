//! The update lock, under the writable config root, mirrored where older updaters look.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use sb_instance::core::runtime_lock::install_lock_path;
use sb_js::json::{self, Object, Value};
use sb_js::path;
use sb_log::node_process::process_is_alive;
use sb_rt::core::process_start_time::{
    START_TIME_MARGIN_MS, get_process_boot_start, get_process_start_time, read_process_boot_start,
    read_process_start_time,
};
use sb_rt::date_now;

use super::js;
use super::{AutoUpdater, UpdateError};

/// The least a holder that cannot be identified keeps the lock.
const STALE_LOCK_MAX_AGE: f64 = 30.0 * 60.0 * 1000.0;

/// An install root nobody may write to: the legacy lock mirror is skipped there.
const UNWRITABLE_CODES: [&str; 5] = ["EACCES", "EPERM", "EROFS", "ENOTDIR", "ENOENT"];

/// `process.kill(pid, 0)` of whatever the lock holds as `pid`, where it does not throw
/// anything but `EPERM`.
fn pid_alive(pid: Option<&Value>) -> bool {
    // Node refuses a pid that is not loosely a 32-bit integer.
    match pid {
        None | Some(Value::Undefined | Value::Null | Value::Object(_)) => false,
        Some(value) => process_is_alive(js::to_number(Some(value))),
    }
}

/// `writeFileSync(path, body, { encoding: "utf-8", flag: "wx" })`.
fn create_exclusive(lock_path: &str, body: &str) -> Result<(), UpdateError> {
    #[cfg(feature = "test-hooks")]
    super::hooks::refused("open", lock_path)?;
    let open_error = |e| UpdateError::fs(&e, "open", lock_path);
    crate::core::crash::point("create", lock_path);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(lock_path)
        .map_err(open_error)?;
    crate::core::crash::point("write", lock_path);
    file.write_all(body.as_bytes())
        .map_err(|e| UpdateError::fs_write(&e))
}

/// What [`AutoUpdater::claim_lock_at`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Claim {
    Claimed,
    Held,
}

impl AutoUpdater {
    fn is_lock_stale(&self, content: &Value) -> bool {
        let pid = content.get("pid");
        if !pid_alive(pid) {
            return true;
        }
        // The process is there: compare its start with the one the holder recorded, to tell a
        // reused pid apart. A match is a live update however long it has run. On Linux the
        // start counted from boot decides, which no wall-clock step moves.
        let pid = js::to_number(pid);
        if let Some(recorded) = content.get("bootStart").and_then(Value::as_str)
            && let Some(holder) = read_process_boot_start(pid)
        {
            return *recorded != holder.as_str();
        }
        if let Some(recorded) = content.get("startTime").and_then(Value::as_number)
            && let Some(holder) = read_process_start_time(pid)
        {
            return (holder - recorded).abs() > START_TIME_MARGIN_MS;
        }
        // The holder cannot be identified: it keeps the lock until it is old enough that no
        // update can still run under it.
        date_now() - js::to_number(content.get("timestamp"))
            > f64::max(STALE_LOCK_MAX_AGE, self.max_update_duration_ms())
    }

    /// The longest a failing git update can hold the lock.
    fn max_update_duration_ms(&self) -> f64 {
        6.0 * self.step_timeout_ms()
            + 2.0 * super::UPDATE_TIMEOUT
            + super::BOOT_SMOKE_TIMEOUT
            + 10.0 * super::source::npm_global::VERSION_CHECK_TIMEOUT
    }

    fn get_lock_path(&self) -> String {
        install_lock_path(
            &self.resolve_state_root(),
            self.get_install_root(),
            "update",
        )
    }

    /// Where updaters before the config-root lock keep it; they look nowhere else.
    fn get_legacy_lock_path(&self) -> String {
        path::join(&[self.get_install_root(), ".strada-update.lock"])
    }

    /// Whether the last update attempt stopped because another live update holds the lock.
    pub fn was_locked_out(&self) -> bool {
        self.0.locked_out.get()
    }

    fn lock_out(&self) -> bool {
        self.0.locked_out.set(true);
        false
    }

    /// A lock file a live updater still holds. Read-only.
    fn is_live_lock(&self, lock_path: &str) -> bool {
        match js::read_json(lock_path) {
            // `null.pid` throws.
            Some(Value::Null) | None => false,
            Some(content) => !self.is_lock_stale(&content),
        }
    }

    /// Claims `lock_path` for `body`, taking over a stale or corrupt lock once.
    fn claim_lock_at(&self, lock_path: &str, body: &str) -> Result<Claim, UpdateError> {
        let create = || match create_exclusive(lock_path, body) {
            Ok(()) => Ok(true),
            Err(error) if error.code() == Some("EEXIST") => Ok(false),
            Err(error) => Err(error),
        };
        if create()? {
            return Ok(Claim::Claimed);
        }
        if self.is_live_lock(lock_path) {
            return Ok(Claim::Held);
        }
        crate::core::crash::point("unlink", lock_path);
        if let Err(error) = fs::remove_file(lock_path) {
            let error = UpdateError::fs(&error, "unlink", lock_path);
            if error.code() != Some("ENOENT") {
                return Err(error);
            }
        }
        Ok(if create()? {
            Claim::Claimed
        } else {
            Claim::Held
        })
    }

    pub fn acquire_lock(&self) -> Result<bool, UpdateError> {
        self.0.locked_out.set(false);
        let boot_start = get_process_boot_start();
        let mut body = Object::new();
        body.insert("pid", Value::Number(self.0.machine.pid));
        body.insert("timestamp", Value::Number(date_now()));
        body.insert("startTime", Value::Number(get_process_start_time()));
        if let Some(boot_start) = boot_start {
            body.insert("bootStart", Value::from(boot_start.as_str()));
        }
        let mut token = [0_u8; 8];
        getrandom::fill(&mut token).map_err(|e| UpdateError::new(e.to_string().as_str()))?;
        let token: String = token.iter().map(|b| format!("{b:02x}")).collect();
        body.insert("token", Value::from(token.as_str()));
        let body = json::stringify(&Value::Object(body))
            .map_err(|e| UpdateError::new(e.to_string().as_str()))?;

        // An updater from before the config-root lock holds only the legacy one.
        let legacy_path = self.get_legacy_lock_path();
        if self.is_live_lock(&legacy_path) {
            return Ok(self.lock_out());
        }

        let lock_path = self.get_lock_path();
        let made = sb_log::node_fs::make_dirs(Path::new(&path::dirname(&lock_path)))
            .map_err(|e| UpdateError::fs(&e, "mkdir", &path::dirname(&lock_path)));
        #[cfg(feature = "test-hooks")]
        let made = super::hooks::refused("mkdir", &path::dirname(&lock_path)).and(made);
        let claimed = made
            .and_then(|()| self.claim_lock_at(&lock_path, &body));
        match claimed {
            Ok(Claim::Held) => return Ok(self.lock_out()),
            Ok(Claim::Claimed) => {}
            Err(error) => return Err(cannot_take(&lock_path, &error)),
        }
        *self.0.held_lock_body.borrow_mut() = Some(body.clone());

        // Mirror the claim where older updaters look; an install root nobody may write to
        // skips the mirror and never blocks the update.
        match self.claim_lock_at(&legacy_path, &body) {
            Ok(Claim::Held) => {
                self.release_lock();
                return Ok(self.lock_out());
            }
            Ok(Claim::Claimed) => *self.0.held_legacy_lock_body.borrow_mut() = Some(body),
            Err(error) if error.code().is_some_and(|c| UNWRITABLE_CODES.contains(&c)) => {}
            Err(error) => {
                self.release_lock();
                return Err(cannot_take(&legacy_path, &error));
            }
        }
        Ok(true)
    }

    pub fn release_lock(&self) {
        let held = [
            (self.get_lock_path(), self.0.held_lock_body.take()),
            (
                self.get_legacy_lock_path(),
                self.0.held_legacy_lock_body.take(),
            ),
        ];
        for (lock_path, body) in held {
            let Some(body) = body else { continue };
            // A lock that is no longer ours is its new holder's to release.
            if js::read_text(&lock_path).is_ok_and(|found| found == body) {
                crate::core::crash::point("release", &lock_path);
                let _ = fs::remove_file(&lock_path);
            }
        }
    }
}

fn cannot_take(lock_path: &str, error: &UpdateError) -> UpdateError {
    let mut message =
        sb_js::JsString::from(format!("Cannot take the update lock at {lock_path}: ").as_str());
    message.push(&error.message());
    UpdateError::Failed(message)
}
