//! Part 4 of the class: coverage gaps and remediation sprints, the delivery gates, the
//! independent review, the delivery report and package, how-to-run, finding the design.

pub(crate) mod cam4;
pub(crate) use coverage::TreeForClosure;
mod claims;
mod coverage;
mod gates;
mod gdd;
mod history;
mod package;
mod package_read;
mod report;
mod review;
pub(crate) mod ticket;
pub(crate) use claims::Claims;
#[cfg(test)]
pub(crate) use gates::{MEASURED_STRUCTURE, Structure};

#[cfg(any(test, feature = "test-hooks"))]
pub use cam4::{Cam4Parts, LedgerRead, RepoState, set_cam4_parts};
#[cfg(any(test, feature = "test-hooks"))]
pub use ticket::set_run_ids;

use sb_js::JsString;

/// `parts.join(separator)`.
pub(crate) fn join_with(parts: &[JsString], separator: &str) -> JsString {
    let separator: Vec<u16> = separator.encode_utf16().collect();
    let parts: Vec<&[u16]> = parts.iter().map(JsString::units).collect();
    JsString::from_units(parts.join(separator.as_slice()))
}

/// The parts, one after the other: a template literal.
pub(crate) fn cat(parts: &[&[u16]]) -> JsString {
    JsString::from_units(parts.concat())
}

/// `statSync(path).mtimeMs`.
#[cfg(unix)]
pub(crate) fn mtime_ms(meta: &std::fs::Metadata) -> f64 {
    use std::os::unix::fs::MetadataExt;
    meta.mtime() as f64 * 1000.0 + meta.mtime_nsec() as f64 / 1e6
}

#[cfg(not(unix))]
pub(crate) fn mtime_ms(meta: &std::fs::Metadata) -> f64 {
    meta.modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_ported;
