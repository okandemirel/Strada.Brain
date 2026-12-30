//! The page served at `/` and the hash that lets its script run. Owner list W10-02.

use std::sync::LazyLock;

use base64::Engine;
use sha2::{Digest, Sha256};

use super::super::templates::dashboard::{PAGE, SCRIPT};

/// `DASHBOARD_SCRIPT`.
pub const DASHBOARD_SCRIPT: &str = SCRIPT;

/// The CSP hash: of exactly the served script bytes.
pub static SCRIPT_HASH: LazyLock<String> = LazyLock::new(|| {
    base64::engine::general_purpose::STANDARD.encode(Sha256::digest(DASHBOARD_SCRIPT.as_bytes()))
});

/// The page, with the script in its place.
pub static DASHBOARD_HTML: LazyLock<String> =
    LazyLock::new(|| PAGE.replacen("__DASHBOARD_SCRIPT__", DASHBOARD_SCRIPT, 1));
