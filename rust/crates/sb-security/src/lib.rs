//! Paths, shell commands, approval policy and limits: `src/security/`, with the few
//! declarations of later files that belong with them.
//!
//! POSIX only, as `sb_js::path` is.
#![cfg(unix)]

pub mod agents;
pub mod channels;
mod error;
mod re;
pub mod security;
pub mod vault;

pub use error::Error;
