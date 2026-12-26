//! `campaign/file-freshness.ts`: "was this file written during the attempt?".

/// A file's mtime comes from the kernel's coarse clock, which may trail the precise one.
pub const FILE_MTIME_TOLERANCE_MS: f64 = 50.0;

/// True when a file's mtime says it was written before the attempt began.
pub fn written_before(mtime_ms: f64, since_ms: f64) -> bool {
    mtime_ms + FILE_MTIME_TOLERANCE_MS < since_ms
}

/// `stat.mtimeMs`.
#[cfg(unix)]
pub(crate) fn mtime_ms(meta: &std::fs::Metadata) -> Option<f64> {
    use std::os::unix::fs::MetadataExt;
    Some(meta.mtime() as f64 * 1000.0 + meta.mtime_nsec() as f64 / 1e6)
}

#[cfg(not(unix))]
pub(crate) fn mtime_ms(meta: &std::fs::Metadata) -> Option<f64> {
    let since = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH);
    Some(since.ok()?.as_secs_f64() * 1000.0)
}
