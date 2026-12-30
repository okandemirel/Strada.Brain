//! `HeartbeatLoopRef` of `tasks/command-handler.ts`, declared here because `/autonomous` needs it
//! before the command handler is ported.

use std::rc::Rc;

use sb_contracts::AppError;

/// What `getSecurityPolicy` of the daemon's loop gives back.
pub trait AutonomousOverride {
    fn set_autonomous_override(&self, enabled: bool, expires_at: Option<f64>);
}

/// `getDaemonStatus()`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DaemonStatus {
    pub running: bool,
    pub interval_ms: f64,
    pub trigger_count: f64,
    /// Epoch milliseconds of the `Date`.
    pub last_tick: Option<f64>,
}

/// The daemon's heartbeat loop as the command handler sees it.
pub trait HeartbeatLoopRef {
    fn start(&self) -> Result<(), AppError>;
    fn stop(&self) -> Result<(), AppError>;
    fn is_running(&self) -> bool;
    fn get_daemon_status(&self) -> Result<DaemonStatus, AppError>;
    fn get_security_policy(&self) -> Option<Rc<dyn AutonomousOverride>> {
        None
    }
}
