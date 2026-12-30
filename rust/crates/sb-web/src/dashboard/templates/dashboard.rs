//! `dashboard/templates/dashboard.html` and `dashboard.js`, the status page served at `/`.
//!
//! The script is embedded from the file under `src/`, byte for byte: its hash is in the
//! page's content security policy, and the JavaScript tests run against that file.

/// The page's script. Owner list W10-02.
pub const SCRIPT: &str = include_str!("../../../../../../src/dashboard/templates/dashboard.js");

/// The page around it, a copy of `dashboard.html`. Owner list W10-02.
pub const PAGE: &str = include_str!("dashboard.html");
