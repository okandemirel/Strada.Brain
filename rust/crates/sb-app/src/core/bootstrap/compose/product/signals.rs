//! `process` as the CLI channel's Ctrl+C takes it: the SIGINT listeners the shutdown handlers
//! register.

use std::rc::Rc;

use sb_channels::channels::cli::repl::ProcessSignals;

use crate::core::shutdown_handlers::system::SystemProcess;

pub struct ProductSignals(pub Rc<SystemProcess>);

impl ProcessSignals for ProductSignals {
    fn sigint_listener_count(&self) -> usize {
        self.0.listener_count("SIGINT")
    }

    fn emit_sigint(&self) {
        self.0.emit("SIGINT");
    }

    fn kill_self_with_sigint(&self) {
        kill_self("SIGINT");
    }
}

/// `process.kill(process.pid, signal)`.
pub fn kill_self(signal: &str) {
    use sb_proc::host::Host as _;
    sb_proc::host::SystemHost::default().kill(f64::from(std::process::id()), signal);
}
