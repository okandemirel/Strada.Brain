//! For the tests and the replays only: the clock and the two intervals in the script's hands.

use std::cell::Cell;

use super::WebSocketDashboardServer;

thread_local! {
    static CLOCK_OFFSET: Cell<f64> = const { Cell::new(0.0) };
    static MANUAL: Cell<bool> = const { Cell::new(false) };
}

/// What the server's `Date.now()` is ahead of the runtime's.
pub(super) fn clock_offset() -> f64 {
    CLOCK_OFFSET.get()
}

/// Whether the intervals wait for the script.
pub(super) fn manual() -> bool {
    MANUAL.get()
}

impl WebSocketDashboardServer {
    pub fn test_advance_clock(ms: f64) {
        CLOCK_OFFSET.set(CLOCK_OFFSET.get() + ms);
    }

    /// Servers started from here on tick only when told to.
    pub fn test_manual_intervals() {
        MANUAL.set(true);
    }

    /// One run of the metrics interval.
    pub fn test_push_metrics(&self) {
        self.push_metrics();
    }

    /// One run of the heartbeat interval.
    pub fn test_heartbeat(&self) {
        self.heartbeat();
    }

    pub fn test_address(&self) -> Option<std::net::IpAddr> {
        match &*self.0.listener.borrow() {
            super::Listener::Up(server) => Some(server.address()),
            _ => None,
        }
    }

    pub fn test_port(&self) -> u16 {
        self.bound_port() as u16
    }
}
