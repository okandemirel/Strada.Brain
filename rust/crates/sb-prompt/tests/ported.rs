//! The original's test cases, by name. `rust/fixtures/sb-prompt/W6-PRM/ported-tests.txt` pairs
//! them.

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::disallowed_methods,
    clippy::panic,
    clippy::unimplemented,
    clippy::string_slice
)]

#[path = "replay_support/mod.rs"]
mod support;

#[path = "ported/knowledge.rs"]
mod knowledge;
#[path = "ported/paor.rs"]
mod paor;
#[path = "ported/small.rs"]
mod small;
#[path = "ported/soul.rs"]
mod soul;
#[path = "ported/text_utils.rs"]
mod text_utils;
