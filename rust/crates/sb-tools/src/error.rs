//! What this crate's own parts throw.

use sb_js::number::number_to_string;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A match that did not finish within its budget; its thread was told to stop.
    #[error("regex matching did not finish within {}ms", number_to_string(*.0))]
    RegexTimeout(f64),
    /// What the matching thread failed with.
    #[error("{0}")]
    RegexWorker(String),
    /// What reading a document threw, as `String(error)` shows it.
    #[error("{0}")]
    Document(String),
}
