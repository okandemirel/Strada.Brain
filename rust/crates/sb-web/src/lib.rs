//! The web channel: `channels/web/`. See `RECORD-W10-WEB1.md`.
//!
//! POSIX only, as `sb_js::path` is.
#![cfg(unix)]

pub mod channels;
pub mod daemon;
pub mod dashboard;
