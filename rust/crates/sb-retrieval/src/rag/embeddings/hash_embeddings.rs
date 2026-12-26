//! `rag/embeddings/hash-embeddings.ts`: the fallback embedder of the hashing trick. Each token is
//! hashed into one of `dimensions` buckets with a sign, and the vector is L2-normalised. It uses
//! no network and is not semantic: texts that share no token get unrelated vectors.

use sb_contracts::AppError;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_js::JsString;

/// The default number of buckets.
pub const DEFAULT_HASH_EMBEDDING_DIMENSIONS: f64 = 256.0;

const NAME: &str = "hash-fallback";

#[derive(Clone, Copy, Debug, Default)]
pub struct HashEmbeddingOptions {
    pub dimensions: Option<f64>,
}

pub struct HashEmbeddingProvider {
    dimensions: f64,
}

/// FNV-1a over the token's units.
fn hash(token: &str) -> u32 {
    token.encode_utf16().fold(0x811c_9dc5_u32, |h, unit| {
        (h ^ u32::from(unit)).wrapping_mul(0x0100_0193)
    })
}

impl HashEmbeddingProvider {
    pub fn new(options: HashEmbeddingOptions) -> Self {
        let dimensions = options
            .dimensions
            .unwrap_or(DEFAULT_HASH_EMBEDDING_DIMENSIONS);
        let valid = dimensions.fract() == 0.0 && dimensions > 0.0;
        Self {
            dimensions: if valid {
                dimensions
            } else {
                DEFAULT_HASH_EMBEDDING_DIMENSIONS
            },
        }
    }

    fn hash_vector(&self, tokens: &[&str]) -> Result<Vec<f64>, AppError> {
        let length = if self.dimensions <= f64::from(u32::MAX) {
            self.dimensions as usize
        } else {
            return Err(AppError {
                name: "RangeError".to_owned(),
                ..AppError::new("Invalid array length")
            });
        };
        let mut vector = vec![0.0_f64; length];
        for token in tokens {
            let h = hash(token);
            let bucket = (f64::from(h) % self.dimensions) as usize;
            // A high bit for the sign, so it does not follow the low bits of the bucket.
            let sign = if (h >> 24) & 1 == 1 { 1.0 } else { -1.0 };
            if let Some(slot) = vector.get_mut(bucket) {
                *slot += sign;
            }
        }
        let norm = vector.iter().fold(0.0, |sum, v| sum + v * v).sqrt();
        if norm != 0.0 {
            vector.iter_mut().for_each(|v| *v /= norm);
        }
        Ok(vector)
    }

    /// `embed`, which awaits nothing.
    pub fn embed_now(&self, texts: &[JsString]) -> Result<EmbeddingBatch, AppError> {
        let mut total = 0.0;
        let mut embeddings = Vec::with_capacity(texts.len());
        for text in texts {
            let lower = sb_js::to_lower_case(&text.to_string_lossy());
            let tokens: Vec<&str> = lower
                .split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
                .filter(|t| !t.is_empty())
                .collect();
            total += tokens.len() as f64;
            embeddings.push(self.hash_vector(&tokens)?);
        }
        Ok(EmbeddingBatch {
            embeddings,
            usage: EmbeddingUsage {
                total_tokens: total,
                prompt_tokens: None,
            },
            model: Some(NAME.to_owned()),
            dimensions: Some(self.dimensions),
        })
    }
}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for HashEmbeddingProvider {
    fn name(&self) -> String {
        NAME.to_owned()
    }

    fn dimensions(&self) -> f64 {
        self.dimensions
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.embed_now(&texts)
    }
}
