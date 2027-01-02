//! W10-CMP2: both daemons on everything that waits for a clock. Each runs the same script on a
//! clock that the script moves; the original runs `src/index.ts`, the port this test binary,
//! which then is the daemon. Needs `node` and the repository's `node_modules`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

#[cfg(unix)]
#[path = "w10_cmp2/daemon.rs"]
mod daemon;
// The first comparison uses the rest.
#[allow(dead_code)]
#[cfg(unix)]
#[path = "w10_cmp1/expected.rs"]
mod expected;
#[cfg(unix)]
#[path = "w10_cmp2/home.rs"]
mod home;
#[cfg(unix)]
#[path = "w10_cmp1/normal.rs"]
mod normal;
#[cfg(unix)]
#[path = "w10_cmp2/orders.rs"]
mod orders;
#[cfg(unix)]
#[path = "w10_cmp2/recorded.rs"]
mod recorded;
#[cfg(unix)]
#[path = "w10_cmp2/scenarios.rs"]
mod scenarios;
#[cfg(unix)]
#[path = "w10_cmp1/script.rs"]
mod script;
#[cfg(unix)]
#[path = "w10_cmp2/sink.rs"]
mod sink;
#[cfg(unix)]
#[path = "w10_cmp2/stage.rs"]
mod stage;
#[cfg(unix)]
#[path = "w10_cmp2/times.rs"]
mod times;
// The first comparison uses the rest.
#[allow(dead_code)]
#[cfg(unix)]
#[path = "w10_cmp1/world.rs"]
mod world;

#[cfg(unix)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if std::env::var_os(world::DAEMON).is_some() {
        daemon::follow_the_clock();
        // The install the original is told of by `STRADA_INSTALL_ROOT`.
        let install = std::env::var("STRADA_INSTALL_ROOT").expect("an install root");
        let code = sb_app::index::run(&install, &args, Default::default());
        std::process::exit(i32::from(code));
    }
    if args.is_empty() || args.iter().any(|a| a == "orders") {
        orders::run();
    }
    scenarios::run(&args);
}

#[cfg(not(unix))]
fn main() {}
