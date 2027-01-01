//! W10-BACK1: one home handed from the Node daemon to the Rust daemon and back.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, dead_code)]

#[cfg(unix)]
#[path = "w10_cmp1/expected.rs"]
mod expected;
#[cfg(unix)]
#[path = "w10_cmp1/normal.rs"]
mod normal;
#[cfg(unix)]
#[path = "w10_cmp1/script.rs"]
mod script;
#[cfg(unix)]
#[path = "w10_cmp1/world.rs"]
mod world;

#[cfg(unix)]
#[path = "w10_back1/chain.rs"]
mod chain;
#[cfg(unix)]
#[path = "w10_back1/common.rs"]
mod common;
#[cfg(unix)]
#[path = "w10_back1/compare.rs"]
mod compare;
#[cfg(unix)]
#[path = "w10_back1/daemons.rs"]
mod daemons;
#[cfg(unix)]
#[path = "w10_back1/kill.rs"]
mod kill;
#[cfg(unix)]
#[path = "w10_back1/lifecycle.rs"]
mod lifecycle;
#[cfg(unix)]
#[path = "w10_back1/lock.rs"]
mod lock;
#[cfg(unix)]
#[path = "w10_back1/pending.rs"]
mod pending;
#[cfg(unix)]
#[path = "w10_back1/rows.rs"]
mod rows;
#[cfg(unix)]
#[path = "w10_back1/scripts.rs"]
mod scripts;
#[cfg(unix)]
#[path = "w10_back1/soak.rs"]
mod soak;

#[cfg(unix)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if std::env::var_os(world::DAEMON).is_some() {
        common::daemon(&args);
    }
    match std::env::var("SB_BACK1").as_deref() {
        Ok("chain") => chain::all(),
        Ok("lock") => lock::all(),
        Ok("pending") => pending::all(),
        Ok("rows") => rows::all(),
        Ok("soak") => soak::run(),
        Ok("lifecycle") => lifecycle::all(),
        Ok("kill") => kill::run(&kill::asked_kinds(), kill::Reach::All),
        Ok("kill-last") => kill::run(&kill::asked_kinds(), kill::Reach::Last),
        Ok("kill-sample") => kill::run(&[scripts::Kind::Chat], kill::Reach::Sample),
        _ => chain::all(),
    }
}

#[cfg(not(unix))]
fn main() {}
