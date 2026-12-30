//! Replays `fixtures/sb-web/W10-WEB4/cases.json`: what a raw client got from the original's
//! WebSocket dashboard and Prometheus exporter for scripted steps, what they logged, and their
//! metrics text. Times and client ids are masked; the process series have a test of their own.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
#[path = "w10_web4_support/mod.rs"]
mod support;

#[test]
fn the_runs_of_the_original_are_the_same_on_the_port() {
    support::replay("cases.json");
}
