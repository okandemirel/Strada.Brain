//! `core/shutdown-exit-code.ts`: the process exit code a shutdown ends with.

/// How long a graceful shutdown may run before the runtime forces its own exit.
pub const SHUTDOWN_TIMEOUT_MS: f64 = 60_000.0;

pub const FATAL_SHUTDOWN_SIGNALS: [&str; 2] = ["uncaughtException", "unhandled-rejection-storm"];

pub fn shutdown_exit_code(signal: &str, cleanup_ok: bool) -> i32 {
    if !cleanup_ok {
        return 1;
    }
    i32::from(FATAL_SHUTDOWN_SIGNALS.contains(&signal))
}
