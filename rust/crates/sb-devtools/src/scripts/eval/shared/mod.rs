//! What both tools of the owner list read with: the JavaScript value helpers, the daemon log, the
//! read-only file access and the default paths. It belongs to neither, so that either tool can be
//! removed and this left as it is.

pub mod daemon_log;
pub mod js;
pub mod paths;
pub mod sqlite_ro;
