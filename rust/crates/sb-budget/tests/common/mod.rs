//! What the test binaries share. Each uses a part of it.
#![allow(dead_code, clippy::unwrap_used)]

pub mod daemon_storage;
pub mod ledger;
pub mod logs;
pub mod mock_storage;

use std::cell::RefCell;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use sb_budget::budget::budget_config_store::EnvLookup;
use sb_budget::budget::unified_budget_manager::{BudgetEvent, BudgetEventBus};
use sb_contracts::AppError;

/// A directory of one test, removed with it.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "sb-budget-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `env = {}`.
pub fn no_env() -> EnvLookup {
    Rc::new(|_| None)
}

pub fn env_of(pairs: &[(&str, &str)]) -> EnvLookup {
    let pairs: Vec<(String, String)> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    Rc::new(move |name| {
        pairs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    })
}

/// The mock event bus: what was emitted, in order.
#[derive(Default)]
pub struct Bus {
    pub events: RefCell<Vec<BudgetEvent>>,
}

impl BudgetEventBus for Bus {
    fn emit(&self, event: BudgetEvent) -> Result<(), AppError> {
        self.events.borrow_mut().push(event);
        Ok(())
    }
}

impl Bus {
    pub fn warnings(&self) -> usize {
        let events = self.events.borrow();
        events
            .iter()
            .filter(|e| matches!(e, BudgetEvent::Warning(_)))
            .count()
    }

    pub fn exceeded(&self) -> usize {
        let events = self.events.borrow();
        events
            .iter()
            .filter(|e| matches!(e, BudgetEvent::Exceeded(_)))
            .count()
    }
}

/// Runs a test on the kernel with its clock under the test's hand (`vi.useFakeTimers()`).
pub fn on_virtual_time(test: impl Future<Output = ()> + 'static) {
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        test.await;
    })
    .unwrap();
}

/// `vi.advanceTimersByTime(ms)`, and a `setSystemTime` that moves forward. In steps, because a
/// Node timer takes at most about 24 days.
pub async fn advance(ms: f64) {
    let mut left = ms;
    while left > 0.0 {
        let step = left.min(1_000_000_000.0);
        sb_rt::sleep(step).await;
        left -= step;
    }
}

/// `toBeCloseTo(expected, digits)`; vitest's default is 2 digits.
#[track_caller]
pub fn close_to(actual: f64, expected: f64, digits: i32) {
    let tolerance = 10f64.powi(-digits) / 2.0;
    assert!(
        (actual - expected).abs() < tolerance,
        "{actual} is not close to {expected} ({digits} digits)"
    );
}
