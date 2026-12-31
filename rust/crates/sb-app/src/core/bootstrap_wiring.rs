//! Message handler wiring, shutdown, session cleanup and session ids
//! (`core/bootstrap-wiring.ts`), and the one message handler `core/bootstrap.ts` writes a second
//! time for the multi-agent path.

pub mod message_handler;
pub mod shutdown;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::core::bootstrap_disposables::{BootstrapDisposables as Disposables, Disposer};
use sb_log::logger::{Meta, get_logger};
use sb_rt::{Thrown, TimerHandle, set_interval, uncaught};
use sb_values::common::constants::SESSION_CLEANUP_INTERVAL_MS;

pub use message_handler::{MessageHandlerParts, RouteRouter, Routing, wire_message_handler};
pub use shutdown::{ShutdownOptions, create_shutdown_handler};

/// What `setup_cleanup` cleans.
pub trait SessionCleaner {
    fn cleanup_sessions(&self) -> Result<(), sb_contracts::AppError>;
}

impl SessionCleaner for sb_agent::agents::orchestrator::Orchestrator {
    fn cleanup_sessions(&self) -> Result<(), sb_contracts::AppError> {
        sb_agent::agents::orchestrator::Orchestrator::cleanup_sessions(self, None)
    }
}

pub fn setup_cleanup(orchestrator: Rc<dyn SessionCleaner>) -> TimerHandle {
    set_interval(SESSION_CLEANUP_INTERVAL_MS, move || {
        if let Err(error) = orchestrator.cleanup_sessions() {
            uncaught(Thrown(error.message));
        }
    })
}

/// Resources allocated during bootstrap, so that a boot that fails half way can release them.
/// Disposers run newest first, each on its own.
#[derive(Default)]
pub struct BootstrapDisposables {
    disposers: RefCell<Vec<(&'static str, Disposer)>>,
}

impl BootstrapDisposables {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of registered disposers.
    pub fn size(&self) -> usize {
        self.disposers.borrow().len()
    }

    /// Runs all registered disposers newest first; the list is emptied first, so a second call
    /// does nothing.
    pub async fn teardown(&self) {
        let pending = std::mem::take(&mut *self.disposers.borrow_mut());
        if pending.is_empty() {
            return;
        }
        let logger = get_logger().ok();
        if let Some(logger) = logger {
            let meta: Meta = [("count", sb_js::json::Value::from(pending.len() as f64))]
                .into_iter()
                .collect();
            let _ = logger.warn(
                "Bootstrap failed mid-initialization — tearing down allocated resources",
                Some(meta),
            );
        }
        for (name, dispose) in pending.into_iter().rev() {
            if let Err(error) = dispose().await
                && let Some(logger) = logger
            {
                let meta: Meta = [("resource", name), ("error", error.as_str())]
                    .into_iter()
                    .map(|(k, v)| (k, sb_js::json::Value::from(v)))
                    .collect();
                let _ = logger.warn(
                    "Bootstrap cleanup failed for a resource (continuing)",
                    Some(meta),
                );
            }
        }
    }
}

impl Disposables for BootstrapDisposables {
    fn push(&self, name: &'static str, dispose: Disposer) {
        self.disposers.borrow_mut().push((name, dispose));
    }
}

/// `randomUUID()` as a session id.
pub fn generate_session_id() -> Result<String, getrandom::Error> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut id = String::with_capacity(36);
    for (at, byte) in bytes.iter().enumerate() {
        if matches!(at, 4 | 6 | 8 | 10) {
            id.push('-');
        }
        id.push_str(&format!("{byte:02x}"));
    }
    Ok(id)
}
