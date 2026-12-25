//! `campaign/file-freshness.ts`: "was this file written during the attempt?".

/// A file's mtime comes from the kernel's coarse clock, which may trail the precise one.
pub const FILE_MTIME_TOLERANCE_MS: f64 = 50.0;

/// True when a file's mtime says it was written before the attempt began.
pub fn written_before(mtime_ms: f64, since_ms: f64) -> bool {
    mtime_ms + FILE_MTIME_TOLERANCE_MS < since_ms
}
