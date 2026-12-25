//! Which embedder made a vector.

/// The character-histogram fallback vector.
pub const HISTOGRAM_PROVENANCE: &str = "histogram";
/// The TF-IDF text path, never a stored vector.
pub const TFIDF_PROVENANCE: &str = "tfidf";
/// A configured provider without an id.
pub const DEFAULT_PROVIDER_PROVENANCE: &str = "provider";
/// A legacy vector of no known embedder.
pub const UNKNOWN_PROVENANCE: &str = "unknown";

/// Provider model id, "histogram", or "tfidf".
pub type EmbeddingProvenance = String;
