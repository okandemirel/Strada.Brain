//! What the tests reach into, in place of the original's casts and module mocks. Only with the
//! `test-hooks` feature.

use std::cell::RefCell;

use sb_js::json::Value;
use sb_rt::Task;

use super::{AutoUpdater, UpdateError};

thread_local! {
    static REFUSED: RefCell<Option<(String, &'static str)>> = const { RefCell::new(None) };
}

/// Writes under `root` fail with `code`, as on a filesystem nobody may write to (root ignores
/// `chmod`). `None` lifts it.
pub fn refuse_writes_under(root: Option<(&str, &'static str)>) {
    REFUSED.set(root.map(|(root, code)| (root.to_owned(), code)));
}

pub(super) fn refused(syscall: &str, target: &str) -> Result<(), UpdateError> {
    REFUSED.with_borrow(|refused| match refused {
        Some((root, code))
            if target == root
                || target
                    .strip_prefix(root.as_str())
                    .is_some_and(|rest| rest.starts_with(std::path::MAIN_SEPARATOR)) =>
        {
            Err(UpdateError::Fs {
                code: (*code).to_owned(),
                message: format!("{code}: {syscall} '{target}'"),
            })
        }
        _ => Ok(()),
    })
}

impl AutoUpdater {
    pub fn pending_version(&self) -> Value {
        self.0.pending_version.borrow().clone()
    }

    pub fn set_pending_version(&self, version: &str) {
        *self.0.pending_version.borrow_mut() = Value::from(version);
    }

    pub fn is_idle_monitoring(&self) -> bool {
        self.0.idle_check.borrow().is_some()
    }

    pub fn test_run_update_check(&self) -> Task<()> {
        self.run_update_check(false)
    }

    pub fn test_start_idle_monitoring(&self) {
        self.start_idle_monitoring();
    }

    pub fn test_restart_when_idle(&self, delay_ms: f64) {
        self.restart_when_idle(delay_ms);
    }

    pub fn test_clear_pending_version(&self) {
        self.clear_pending_version();
    }

    pub fn test_perform_git_update(&self) -> Task<Result<bool, UpdateError>> {
        self.perform_git_update()
    }

    pub fn test_health_check(&self) -> Task<Result<(), UpdateError>> {
        self.run_post_update_health_check()
    }
}
