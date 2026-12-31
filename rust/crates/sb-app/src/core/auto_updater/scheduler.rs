//! When an update runs, and when the daemon restarts onto it.

use std::cell::Cell;

use sb_js::json::Value;
use sb_js::{JsString, number};
use sb_log::logger::{Meta, get_logger_safe};
use sb_rt::{Task, TimerHandle, date_now, detach, set_interval, set_timeout, start};

use super::process::describe_failure;
use super::{AutoUpdater, Check, NotifyFn, UpdateError, js};
use crate::core::update_history::{
    describe_rollback, describe_span, describe_update_hold, describe_when, read_update_hold,
};
use sb_contracts::core::auto_updater::UpdateCheckResult;

/// How often a pending update, or a restart after one, looks again for idleness.
const IDLE_POLL_MS: f64 = 30_000.0;
/// How often a restart that waits for idleness says so in the log.
const RESTART_WAIT_LOG_EVERY_MS: f64 = 30.0 * 60_000.0;
/// After this long a waiting restart asks the operator to restart by hand. It never forces one.
const RESTART_WAIT_WARN_AFTER_MS: f64 = 2.0 * 60.0 * 60_000.0;

/// Once a restart is armed it stays pending through its `SIGTERM` and past `shutdown()`: no
/// update starts after it.
#[derive(Default)]
pub(crate) enum Restart {
    #[default]
    NotArmed,
    Pending(Option<TimerHandle>),
}

impl Restart {
    fn pending(&self) -> bool {
        matches!(self, Self::Pending(_))
    }

    fn take(&mut self) -> Option<TimerHandle> {
        match self {
            Self::Pending(handle) => handle.take(),
            Self::NotArmed => None,
        }
    }
}

struct Waiting {
    installed: Value,
    armed_at: f64,
    logged_at: Cell<Option<f64>>,
    warned: Cell<bool>,
}

fn is_truthy(value: &Value) -> bool {
    js::truthy(Some(value))
}

impl AutoUpdater {
    pub fn set_notify_fn(&self, notify: impl Fn(&JsString) + 'static) {
        let notify: NotifyFn = std::rc::Rc::new(notify);
        *self.0.notify_fn.borrow_mut() = Some(notify);
    }

    /// `async init()`, which awaits nothing.
    pub fn init(&self) -> Task<Result<(), UpdateError>> {
        if self.0.config.enabled {
            self.detect_install_method();
            self.load_pending_version();
            // A version saved before the restart may have been applied by hand since: the check
            // decides, and only when it cannot is the saved update resumed unjudged.
            drop(self.run_update_check(true));
        }
        let done = Task::pending();
        done.settle(Ok(()));
        done
    }

    pub fn schedule_checks(&self) {
        if !self.0.config.enabled {
            return;
        }
        let interval = self.0.config.interval_hours * 60.0 * 60.0 * 1000.0;
        let me = self.clone();
        let handle = set_interval(interval, move || drop(me.run_update_check(false)));
        handle.unref();
        *self.0.interval.borrow_mut() = Some(handle);
    }

    /// Says `message` through the notify function, as a check that found something does.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn notify_for_tests(&self, message: &JsString) {
        self.notify(message);
    }

    /// Whether `init` looked for the install method, and `schedule_checks` set its timer.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn started_for_tests(&self) -> (bool, bool) {
        (
            self.0.install_method.get().is_some(),
            self.0.interval.borrow().is_some(),
        )
    }

    fn when_it_updates(&self) -> &'static str {
        if self.0.restart.borrow().pending() {
            "Will update after the pending restart onto the last update."
        } else {
            "Will update when idle."
        }
    }

    /// Takes on the update a check found, unless a hold forbids it.
    fn queue(&self, check: &Check) -> Result<Result<Value, Value>, UpdateError> {
        // A push is no reason to skip the hold.
        let target = check.target();
        if let Some(hold) = self.active_hold(&target) {
            self.stand_down(&hold)?;
            return Ok(Err(hold));
        }
        *self.0.pending_target.borrow_mut() = target.clone();
        *self.0.pending_version.borrow_mut() = check.latest_version.clone();
        self.save_pending_version();
        Ok(Ok(target))
    }

    pub fn request_immediate_check(&self) -> Task<Result<UpdateCheckResult, UpdateError>> {
        let me = self.clone();
        start(async move {
            let found = me.check().await;
            if found.error().is_none() && !found.available {
                me.settle_up_to_date(&found);
            }
            let mut held_back = None;
            if found.error().is_none() && found.available && is_truthy(&found.latest_version) {
                match me.queue(&found)? {
                    Err(hold) => held_back = Some(describe_update_hold(&hold, date_now())?),
                    Ok(_) => {
                        if me.0.config.notify && me.has_notify() {
                            let mut notice = JsString::from("Update available: Strada Brain ");
                            notice.push(&js::text(&found.latest_version));
                            notice.push_str(&format!(
                                " (triggered by webhook). {}",
                                me.when_it_updates()
                            ));
                            me.notify(&notice);
                        }
                        me.start_idle_monitoring();
                    }
                }
            }
            Ok(found.public(held_back))
        })
    }

    pub(super) fn run_update_check(&self, resuming: bool) -> Task<()> {
        let me = self.clone();
        start(async move {
            let found = me.check().await;
            // The original's `.catch(() => {})` swallows what follows.
            let _ = me.on_scheduled_check(&found, resuming);
        })
    }

    fn on_scheduled_check(&self, found: &Check, resuming: bool) -> Result<(), UpdateError> {
        if let Some(error) = found.error() {
            if self.0.config.notify && self.has_notify() {
                let mut notice = JsString::from("Auto-update check failed: ");
                notice.push(error);
                self.notify(&notice);
            }
            let pending = self.0.pending_version.borrow().clone();
            if resuming && is_truthy(&pending) {
                if self.0.config.notify && self.has_notify() {
                    let mut notice = JsString::from("Resuming pending update to Strada Brain ");
                    notice.push(&js::text(&pending));
                    notice.push_str(". Will update when idle.");
                    self.notify(&notice);
                }
                self.start_idle_monitoring();
            }
            return Ok(());
        }
        if !found.available || !is_truthy(&found.latest_version) {
            self.settle_up_to_date(found);
            return Ok(());
        }
        if self.queue(found)?.is_err() {
            return Ok(());
        }
        if self.0.config.notify && self.has_notify() {
            let mut notice = JsString::from("Update available: Strada Brain ");
            notice.push(&js::text(&found.latest_version));
            notice.push_str(&format!(". {}", self.when_it_updates()));
            self.notify(&notice);
        }
        self.start_idle_monitoring();
        Ok(())
    }

    /// Whether this process must not start an update now: it is going down, or a restart onto
    /// the last update is pending.
    fn must_not_start_update(&self) -> bool {
        if self.0.stopped.get() {
            return true;
        }
        if !self.0.restart.borrow().pending() {
            return false;
        }
        self.save_pending_version();
        let mut meta = Meta::new();
        meta.insert("pending", self.0.pending_version.borrow().clone());
        let _ = get_logger_safe().info(
            "Auto-update waits for the pending restart — the restarted process checks again",
            Some(meta),
        );
        true
    }

    pub(crate) fn stop_idle_monitoring(&self) {
        if let Some(handle) = self.0.idle_check.take() {
            handle.clear();
        }
    }

    pub(super) fn start_idle_monitoring(&self) {
        if self.0.idle_check.borrow().is_some() || self.must_not_start_update() {
            return;
        }
        let me = self.clone();
        let handle = set_interval(IDLE_POLL_MS, move || {
            if !me.is_idle_now() {
                return;
            }
            me.stop_idle_monitoring();
            let me = me.clone();
            detach("auto-update", async move {
                me.update_when_idle()
                    .await
                    .map_err(|e| sb_rt::Thrown(e.to_string()))
            });
        });
        handle.unref();
        *self.0.idle_check.borrow_mut() = Some(handle);
    }

    /// The body of the idle poll, past its first look.
    fn update_when_idle(&self) -> impl Future<Output = Result<(), UpdateError>> + use<> {
        let me = self.clone();
        async move {
            // The check that queued this update can be hours old, and a pending update resumed
            // after a restart had none. A check that cannot tell changes nothing.
            let recheck = me.check().await;
            if recheck.error().is_none() {
                if !recheck.available || !is_truthy(&recheck.latest_version) {
                    me.settle_up_to_date(&recheck);
                    return Ok(());
                }
                *me.0.pending_target.borrow_mut() = recheck.target();
                *me.0.pending_version.borrow_mut() = recheck.latest_version.clone();
            }

            let pending = me.0.pending_target.borrow().clone();
            if let Some(hold) = me.active_hold(&pending) {
                return me.stand_down(&hold);
            }
            // Asked again after the check: a restart may have been armed, or the updater shut
            // down, while it ran.
            if me.must_not_start_update() {
                return Ok(());
            }

            let attempted_at = date_now();
            let attempting = me.0.pending_target.borrow().clone();
            match me.perform_update().await {
                Ok(false) => me.start_idle_monitoring(),
                Ok(true) => me.after_update(&attempting),
                Err(error) => me.after_failure(&error, attempted_at)?,
            }
            Ok(())
        }
    }

    fn is_daemon_process(&self) -> bool {
        match &self.0.options.is_daemon_process {
            Some(is_daemon) => is_daemon(),
            None => self
                .0
                .machine
                .env
                .get("STRADA_DAEMON")
                .is_some_and(|v| v == "1"),
        }
    }

    fn after_update(&self, attempting: &Value) {
        // The restart does not depend on notices being on.
        let restart = self.0.config.auto_restart && self.is_daemon_process();
        // What is on disk now, not what a check said hours ago.
        let installed = self.current_version_value();
        if self.0.config.notify && self.has_notify() {
            let mut notice = JsString::from("Updated to ");
            notice.push(&js::text(&installed));
            if restart {
                notice.push_str(". Restarting once nothing is running...");
            } else {
                notice.push_str(". Please restart with `strada start`");
                if !self.is_daemon_process() {
                    notice.push_str(" (auto-restart requires `strada daemon`)");
                }
                notice.push_str(".");
            }
            self.notify(&notice);
        }
        if restart {
            self.restart_when_idle(self.0.config.auto_restart_delay_ms.unwrap_or(2000.0));
        }
        // A check during the update may have queued a newer one.
        if js::strict_equals(Some(&self.0.pending_target.borrow()), Some(attempting)) {
            self.clear_pending_version();
        } else {
            self.save_pending_version();
        }
    }

    fn after_failure(&self, error: &UpdateError, attempted_at: f64) -> Result<(), UpdateError> {
        let held = read_update_hold(&self.get_update_records_root());
        if let Some(held) = held
            && js::to_number(held.get("at")) >= attempted_at
        {
            // The hold decides when to try again, not the pending version.
            *self.0.announced_hold_at.borrow_mut() =
                held.get("at").cloned().unwrap_or(Value::Undefined);
            self.clear_pending_version();
            if self.has_notify() {
                let target = held
                    .get("target")
                    .and_then(Value::as_str)
                    .map(|t| t.slice(0, Some(8)))
                    .unwrap_or_default();
                let now = date_now();
                let failures = held.get("failures");
                let mut notice = JsString::from("Update to ");
                notice.push(&target);
                notice.push_str(" failed at ");
                notice.push(&js::optional(held.get("step")));
                notice.push_str(&describe_rollback(held.get("rollback")));
                notice.push_str(": ");
                notice.push(&js::optional(held.get("cause")));
                notice.push_str("\n");
                notice.push(&target);
                notice.push_str(&format!(
                    " will not be retried automatically; the next automatic attempt at anything newer is {} (",
                    describe_when(js::to_number(held.get("retryAfter")), now)
                ));
                notice.push(&js::optional(failures));
                let plural = if failures.and_then(Value::as_number) == Some(1.0) {
                    ""
                } else {
                    "s"
                };
                notice.push_str(&format!(
                    " failed update{plural} in a row). Run `strada update` to retry now."
                ));
                self.notify(&notice);
            }
            return Ok(());
        }
        // Nothing landed (the pull itself failed): the next check tries again.
        let mut notice = JsString::from("Update failed: ");
        notice.push(&describe_failure(&error.message(), 600));
        notice.push_str(". Will retry next check.");
        self.notify(&notice);
        Ok(())
    }

    fn is_idle_now(&self) -> bool {
        self.0.registry.is_idle(self.0.config.idle_timeout_min)
            && !self.0.executor.has_running_tasks()
    }

    /// `SIGTERM`s this process once nothing is running, so that it shuts down gracefully and
    /// the daemon starts it again on the new code.
    pub(super) fn restart_when_idle(&self, delay_ms: f64) {
        // One restart.
        if let Some(handle) = self.0.restart.borrow_mut().take() {
            handle.clear();
        }
        *self.0.restart.borrow_mut() = Restart::Pending(None);
        let waiting = Waiting {
            installed: self.current_version_value(),
            armed_at: date_now(),
            logged_at: Cell::new(None),
            warned: Cell::new(false),
        };
        self.arm_restart(delay_ms, std::rc::Rc::new(waiting));
    }

    fn arm_restart(&self, delay_ms: f64, waiting: std::rc::Rc<Waiting>) {
        let me = self.clone();
        let handle = set_timeout(delay_ms, move || me.attempt_restart(waiting));
        *self.0.restart.borrow_mut() = Restart::Pending(Some(handle));
    }

    fn attempt_restart(&self, waiting: std::rc::Rc<Waiting>) {
        drop(self.0.restart.borrow_mut().take());
        if self.is_idle_now() && !self.0.update_in_flight.get() {
            (self.0.machine.terminate_self)();
            return;
        }
        // Until the restart the old code in memory runs beside the new on disk, so the wait
        // keeps saying so.
        let now = date_now();
        let waited = || describe_span(now - waiting.armed_at);
        if waiting
            .logged_at
            .get()
            .is_none_or(|at| now - at >= RESTART_WAIT_LOG_EVERY_MS)
        {
            waiting.logged_at.set(Some(now));
            let mut meta = Meta::new();
            meta.insert("installed", waiting.installed.clone());
            meta.insert("waited", waited().as_str());
            meta.insert(
                "runningTasks",
                Value::Bool(self.0.executor.has_running_tasks()),
            );
            meta.insert("updateRunning", Value::Bool(self.0.update_in_flight.get()));
            let _ = get_logger_safe().info(
                "Auto-update restart waits until nothing is running",
                Some(meta),
            );
        }
        if !waiting.warned.get() && now - waiting.armed_at >= RESTART_WAIT_WARN_AFTER_MS {
            waiting.warned.set(true);
            let mut message = JsString::from("Strada updated to ");
            message.push(&js::text(&waiting.installed));
            message.push_str(&format!(
                " {} ago and has not been idle since, so it has not restarted onto it; until it does, it runs the old code beside the new. Restart it when the work allows: stopping PID {} is enough, the daemon starts it again.",
                waited(),
                number::number_to_string(self.0.machine.pid)
            ));
            let mut meta = Meta::new();
            meta.insert("installed", waiting.installed.clone());
            meta.insert("waited", waited().as_str());
            let _ = get_logger_safe().warn(
                "Auto-update restart still waits — restart by hand when the work allows",
                Some(meta),
            );
            if self.0.config.notify && self.has_notify() {
                self.notify(&message);
            }
        }
        self.arm_restart(IDLE_POLL_MS, waiting);
    }

    pub fn shutdown(&self) {
        self.0.stopped.set(true);
        if let Some(handle) = self.0.interval.take() {
            handle.clear();
        }
        self.stop_idle_monitoring();
        if let Some(handle) = self.0.restart.borrow_mut().take() {
            handle.clear();
        }
        self.save_pending_version();
    }
}
