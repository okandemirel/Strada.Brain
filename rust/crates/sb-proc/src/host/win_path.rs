//! `path.win32.join` and `path.win32.dirname`, which the npm shim of `spawn` stands on.

pub use sb_js::path::win32::{dirname as win32_dirname, join as win32_join};
