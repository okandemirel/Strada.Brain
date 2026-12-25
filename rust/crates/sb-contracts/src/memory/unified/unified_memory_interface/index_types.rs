//! The HNSW index, quantization and migration.

use sb_js::JsString;

use crate::str_union::str_union;

#[derive(Clone, Debug, PartialEq)]
pub struct HnswStats {
    pub indexed_vectors: f64,
    pub dimensions: f64,
    pub ef_construction: f64,
    /// `M`.
    pub m: f64,
    pub ef_search: f64,
    pub max_elements: f64,
    pub current_count: f64,
    pub memory_used_bytes: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HnswHealth {
    pub is_healthy: bool,
    pub issues: Vec<JsString>,
    pub fill_ratio: f64,
    pub average_connections: f64,
    pub fragmentation_ratio: f64,
}

str_union!(QuantizationType {
    None = "none",
    Binary = "binary",
    Scalar = "scalar",
    Product = "product",
});

#[derive(Clone, Debug, PartialEq)]
pub struct QuantizationStats {
    pub r#type: QuantizationType,
    pub original_size_bytes: f64,
    pub compressed_size_bytes: f64,
    pub compression_ratio: f64,
    pub bits_per_dimension: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MigrationStatus {
    pub version: f64,
    pub is_complete: bool,
    pub source_system: String,
    pub entries_migrated: f64,
    pub entries_failed: f64,
    pub started_at: f64,
    pub completed_at: Option<f64>,
    pub errors: Vec<JsString>,
}
