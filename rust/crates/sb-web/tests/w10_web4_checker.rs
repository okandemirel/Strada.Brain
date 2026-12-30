//! Replays `fixtures/sb-web/W10-WEB4/held-out.json`: inputs that were not in the port's hands,
//! recorded from the original the way `record.ts` records.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
#[path = "w10_web4_support/mod.rs"]
mod support;

#[test]
fn the_held_out_runs_of_the_original_are_the_same_on_the_port() {
    support::replay("held-out.json");
}
