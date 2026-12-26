//! What outlives a run: the pending update, the hold a failed one leaves, the records' root.

use std::fs;
use std::path::Path;

use sb_instance::core::runtime_lock::{install_root_key, install_state_dir};
use sb_js::json::{Object, Value};
use sb_js::{JsString, date, path};
use sb_log::logger::{Meta, get_logger_safe};
use sb_log::runtime_paths::{self, RuntimePathOptions};
use sb_rt::date_now;

use super::process::describe_failure;
use super::{AutoUpdater, Check, InstallMethod, UpdateError, js};
use crate::core::update_history::{
    RollbackOutcome, clear_update_hold, describe_update_hold, read_update_hold, write_update_hold,
};

/// After N consecutive failed updates the next one waits `2^(N-1)` check intervals, at most
/// `2^` this.
const MAX_BACKOFF_DOUBLINGS: f64 = 3.0;

/// `new Date(t).toISOString()`.
fn iso(t: f64) -> Result<String, UpdateError> {
    date::to_iso_string(t).ok_or_else(|| UpdateError::range_error("Invalid time value"))
}

/// `value + 1`, which appends to anything that is not a number.
fn plus_one(value: &Value) -> Value {
    match value {
        Value::Number(n) => Value::Number(n + 1.0),
        Value::Bool(b) => Value::Number(f64::from(u8::from(*b)) + 1.0),
        other => {
            let mut text = js::text(other);
            text.push_str("1");
            Value::String(text)
        }
    }
}

impl AutoUpdater {
    fn get_pending_update_path(&self) -> String {
        path::join(&[self.get_install_root(), ".strada", "pending-update"])
    }

    pub(crate) fn save_pending_version(&self) {
        // Best-effort persistence.
        let pending_path = self.get_pending_update_path();
        if fs::create_dir_all(path::dirname(&pending_path)).is_err() {
            return;
        }
        let pending = self.0.pending_version.borrow().clone();
        if js::truthy(Some(&pending)) {
            // `writeFileSync` takes text only.
            if let Value::String(version) = &pending {
                crate::core::crash::point("write", &pending_path);
                let _ = fs::write(&pending_path, version.to_string_lossy());
            }
        } else if Path::new(&pending_path).exists() {
            crate::core::crash::point("unlink", &pending_path);
            let _ = fs::remove_file(&pending_path);
        }
    }

    pub(crate) fn load_pending_version(&self) {
        let pending_path = self.get_pending_update_path();
        if !Path::new(&pending_path).exists() {
            return;
        }
        let version = js::read_text(&pending_path).map_or(Value::Null, |text| {
            let text = sb_js::trim(&text);
            if text.is_empty() {
                Value::Null
            } else {
                Value::from(text)
            }
        });
        *self.0.pending_version.borrow_mut() = version;
    }

    pub(crate) fn clear_pending_version(&self) {
        *self.0.pending_version.borrow_mut() = Value::Null;
        *self.0.pending_target.borrow_mut() = Value::Null;
        self.save_pending_version();
    }

    pub(crate) fn resolve_state_root(&self) -> String {
        if let Some(root) = self.0.state_root.borrow().as_ref() {
            return root.clone();
        }
        let paths = runtime_paths::resolve_runtime_paths(&RuntimePathOptions {
            env: Some(self.0.machine.env.clone()),
            install_root: Some(self.get_install_root().to_owned()),
            module_dir: Some(self.0.machine.module_dir.clone()),
            ..RuntimePathOptions::default()
        });
        self.0
            .state_root
            .borrow_mut()
            .insert(paths.config_root)
            .clone()
    }

    /// Where the history and hold live: a checkout's own `.strada`, and for a package install
    /// a directory of its own under the config root.
    pub fn get_update_records_root(&self) -> String {
        if self.detect_install_method() == InstallMethod::Git {
            return self.get_install_root().to_owned();
        }
        path::join(&[
            &install_state_dir(&self.resolve_state_root()),
            &install_root_key(self.get_install_root()),
        ])
    }

    /// Remembers a failed update: `target` is not tried again by itself, and anything newer
    /// waits out a backoff.
    pub(crate) fn hold_back(
        &self,
        target: &Value,
        step: &str,
        error: &UpdateError,
        rollback: RollbackOutcome,
    ) -> Result<(), UpdateError> {
        let now = date_now();
        let root = self.get_update_records_root();
        let previous = read_update_hold(&root);
        let failures = plus_one(
            js::present(previous.as_ref().and_then(|h| h.get("failures")))
                .unwrap_or(&Value::Number(0.0)),
        );
        let hours = self.0.config.interval_hours;
        let hours = if hours == 0.0 || hours.is_nan() {
            6.0
        } else {
            hours
        };
        let exponent = js::to_number(Some(&failures)) - 1.0;
        let exponent = if exponent.is_nan() {
            exponent
        } else {
            exponent.min(MAX_BACKOFF_DOUBLINGS)
        };
        let retry_after = now + hours * 60.0 * 60.0 * 1000.0 * 2.0_f64.powf(exponent);
        let mut hold = Object::new();
        hold.insert("target", target.clone());
        hold.insert("step", Value::from(step));
        hold.insert(
            "cause",
            Value::String(describe_failure(&error.message(), 600)),
        );
        hold.insert("at", Value::Number(now));
        hold.insert("failures", failures.clone());
        hold.insert("retryAfter", Value::Number(retry_after));
        hold.insert("rollback", Value::from(rollback.as_str()));
        let mut meta = Meta::new();
        meta.insert("target", target.clone());
        meta.insert("step", step);
        if !write_update_hold(&root, hold) {
            meta.insert("path", path::join(&[&root, ".strada"]).as_str());
            let _ = get_logger_safe().error(
                "Auto-update hold could not be written — the next check will try this update again",
                Some(meta),
            );
            return Ok(());
        }
        meta.insert("failures", failures);
        meta.insert("rollback", rollback.as_str());
        meta.insert("retryAfter", iso(retry_after)?.as_str());
        let _ = get_logger_safe().warn("Auto-update held back", Some(meta));
        Ok(())
    }

    /// The hold that keeps the scheduled updater away from `target` now, if any.
    pub(crate) fn active_hold(&self, target: &Value) -> Option<Value> {
        let hold = read_update_hold(&self.get_update_records_root())?;
        let same =
            !matches!(target, Value::Null) && js::strict_equals(Some(target), hold.get("target"));
        (same || date_now() < js::to_number(hold.get("retryAfter"))).then_some(hold)
    }

    /// Drops the pending update a hold forbids, and says so once per hold.
    pub(crate) fn stand_down(&self, hold: &Value) -> Result<(), UpdateError> {
        self.stop_idle_monitoring();
        self.clear_pending_version();
        let at = hold.get("at").cloned().unwrap_or(Value::Undefined);
        if js::strict_equals(Some(&self.0.announced_hold_at.borrow()), Some(&at)) {
            return Ok(());
        }
        *self.0.announced_hold_at.borrow_mut() = at;
        let mut meta = Meta::new();
        for key in ["target", "step", "failures"] {
            meta.insert(key, hold.get(key).cloned().unwrap_or(Value::Undefined));
        }
        meta.insert(
            "retryAfter",
            iso(js::to_number(hold.get("retryAfter")))?.as_str(),
        );
        let _ = get_logger_safe().warn(
            "Auto-update skipped — the last update failed and is held back",
            Some(meta),
        );
        if self.0.config.notify && self.has_notify() {
            self.notify(&describe_update_hold(hold, date_now())?);
        }
        Ok(())
    }

    /// A check found nothing to update: forgets a pending update, and a hold the install has
    /// caught up with some other way.
    pub(crate) fn settle_up_to_date(&self, check: &Check) {
        self.stop_idle_monitoring();
        let pending = self.0.pending_version.borrow().clone();
        if js::truthy(Some(&pending)) {
            let mut meta = Meta::new();
            meta.insert("pending", pending);
            meta.insert("current", self.current_version_value());
            let _ = get_logger_safe().info(
                "Auto-update dropped a pending update — this install is already up to date",
                Some(meta),
            );
            self.clear_pending_version();
        }
        let root = self.get_update_records_root();
        let Some(hold) = read_update_hold(&root) else {
            return;
        };
        // A rollback that was refused, broke off or had nothing to go back to left the failed
        // target installed, so finding nothing newer than it is the failure itself.
        let found = check.target();
        let failed_target_in_place = hold
            .get("rollback")
            .is_some_and(|r| !r.as_str().is_some_and(|r| *r == "rolled-back"))
            && js::strict_equals(Some(&found), hold.get("target"));
        if !failed_target_in_place {
            clear_update_hold(&root);
            *self.0.announced_hold_at.borrow_mut() = Value::Null;
            let mut meta = Meta::new();
            for key in ["target", "failures"] {
                meta.insert(key, hold.get(key).cloned().unwrap_or(Value::Undefined));
            }
            let _ = get_logger_safe().info(
                "Auto-update hold cleared — this install already has what it held back",
                Some(meta),
            );
        }
    }

    pub(crate) fn notify(&self, message: &JsString) {
        let notify = self.0.notify_fn.borrow().clone();
        if let Some(notify) = notify {
            notify(message);
        }
    }

    pub(crate) fn has_notify(&self) -> bool {
        self.0.notify_fn.borrow().is_some()
    }
}
