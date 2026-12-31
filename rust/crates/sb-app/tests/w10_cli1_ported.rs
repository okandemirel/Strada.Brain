//! The original's own cases for the `daemon`, `metrics` and `skill` commands:
//! `daemon/daemon-cli.test.ts`, `daemon-cli.delivery.test.ts`, `daemon-cli.manual-fire.test.ts`,
//! `metrics/metrics-cli.test.ts`, `skills/skill-cli.test.ts` and the one case of
//! `daemon/reporting/notification-router.test.ts` that walks the command tree.
//! `rust/fixtures/sb-app/W10-CLI1/ported-tests.txt` says which case is which test.
//!
//! The commands reach the runtime over the dashboard only, so a case the original ran inside the
//! runtime process is run here against a dashboard giving the route's answer.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod w10_cli1_cases;
mod w10_cli1_world;

#[path = "w10_cli1_cases/daemon.rs"]
mod daemon;
#[path = "w10_cli1_cases/daemon_post.rs"]
mod daemon_post;
#[path = "w10_cli1_cases/others.rs"]
mod others;
#[path = "w10_cli1_cases/runtime.rs"]
mod runtime;
