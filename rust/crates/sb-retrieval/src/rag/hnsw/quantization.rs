//! `rag/hnsw/quantization.ts`, as far as it is read: the names, and how long the copy of a
//! vector would be, which the store's statistics count. No copy is made or searched.

/// Any other text a config holds is kept as `Other`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuantizationType {
    None,
    Binary,
    Scalar,
    Product,
    Other(String),
}

impl QuantizationType {
    pub fn as_str(&self) -> &str {
        match self {
            Self::None => "none",
            Self::Binary => "binary",
            Self::Scalar => "scalar",
            Self::Product => "product",
            Self::Other(text) => text,
        }
    }
}

impl From<&str> for QuantizationType {
    fn from(text: &str) -> Self {
        match text {
            "none" => Self::None,
            "binary" => Self::Binary,
            "scalar" => Self::Scalar,
            "product" => Self::Product,
            other => Self::Other(other.to_owned()),
        }
    }
}

/// The length in bytes or floats of `data` that `quantizeBatch` gives a vector of `len` numbers:
/// one bit each for binary, one element each otherwise. Product quantization fails, as no
/// quantizer is ever passed.
pub(crate) fn copy_length(kind: &QuantizationType, len: usize) -> Result<usize, &'static str> {
    match kind {
        QuantizationType::Binary => Ok(len.div_ceil(8)),
        QuantizationType::Product => Err("Product quantizer required for product quantization"),
        _ => Ok(len),
    }
}
