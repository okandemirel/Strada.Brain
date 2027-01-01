//! The checkout the checks read.

#![allow(dead_code)]

use std::path::PathBuf;

/// The root of the checkout this crate was built in.
pub fn repository() -> PathBuf {
    xtask::support::repository_root()
}
