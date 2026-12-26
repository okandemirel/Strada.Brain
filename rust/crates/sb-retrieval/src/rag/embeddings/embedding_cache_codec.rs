//! `rag/embeddings/embedding-cache-codec.ts`: the binary form of the persisted embedding cache.
//!
//! Little-endian: magic `ECB1`, version, dimensions, count, provider name length (u32 each), the
//! provider name, then for each entry the key length, the key and the vector. The values are
//! float64: the vectors feed cosine similarity directly, so narrowing them on write would change
//! the ranking after a restart.

use sb_js::number::number_to_string;

const MAGIC: u32 = 0x4543_4231;
const VERSION: u32 = 1;
const HEADER_BYTES: usize = 20;

#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddingCacheEntry {
    pub key: String,
    pub embedding: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddingCachePayload {
    pub provider_name: String,
    pub dimensions: f64,
    pub entries: Vec<EmbeddingCacheEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CodecError {
    #[error("Embedding for key {key} has {actual} dimensions, expected {expected}")]
    Dimensions {
        key: String,
        actual: usize,
        expected: String,
    },
    /// What `writeUInt32LE` throws.
    #[error(
        "The value of \"value\" is out of range. It must be >= 0 and <= 4294967295. Received {0}"
    )]
    OutOfRange(String),
    /// What `Buffer.allocUnsafe` throws for a size that is none.
    #[error(
        "The value of \"size\" is out of range. It must be >= 0 && <= 9007199254740991. Received {0}"
    )]
    Size(String),
}

/// `buffer.writeUInt32LE(value, …)`: NaN is written as zero and a fraction is cut.
fn u32_of(value: f64) -> Result<u32, CodecError> {
    if value < 0.0 || value > f64::from(u32::MAX) {
        return Err(CodecError::OutOfRange(number_to_string(value)));
    }
    Ok(value as u32)
}

fn push_u32(out: &mut Vec<u8>, value: usize) -> Result<(), CodecError> {
    out.extend(u32_of(value as f64)?.to_le_bytes());
    Ok(())
}

/// The length in bytes, then the bytes.
fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), CodecError> {
    push_u32(out, bytes.len())?;
    out.extend(bytes);
    Ok(())
}

pub fn encode_embedding_cache(payload: &EmbeddingCachePayload) -> Result<Vec<u8>, CodecError> {
    let EmbeddingCachePayload {
        provider_name,
        dimensions,
        entries,
    } = payload;
    // The whole file is sized from the header before anything is written.
    let name: &[u8] = provider_name.as_bytes();
    let size = entries
        .iter()
        .fold((HEADER_BYTES + name.len()) as f64, |size, entry| {
            let key: &[u8] = entry.key.as_bytes();
            size + (4 + key.len()) as f64 + dimensions * 8.0
        });
    if !(0.0..=9_007_199_254_740_991.0).contains(&size) {
        return Err(CodecError::Size(number_to_string(size)));
    }
    let mut out = Vec::new();
    out.extend(MAGIC.to_le_bytes());
    out.extend(VERSION.to_le_bytes());
    out.extend(u32_of(*dimensions)?.to_le_bytes());
    push_u32(&mut out, entries.len())?;
    push_bytes(&mut out, provider_name.as_bytes())?;

    for EmbeddingCacheEntry { key, embedding } in entries {
        if embedding.len() as f64 != *dimensions {
            // A short row would shift every following entry, so it is refused.
            return Err(CodecError::Dimensions {
                key: key.clone(),
                actual: embedding.len(),
                expected: number_to_string(*dimensions),
            });
        }
        push_bytes(&mut out, key.as_bytes())?;
        for value in embedding {
            out.extend(value.to_le_bytes());
        }
    }
    Ok(out)
}

fn read_u32(buffer: &[u8], at: usize) -> Option<usize> {
    let bytes = buffer.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?) as usize)
}

/// Nothing for anything that is not a well-formed cache file: wrong magic, unknown version, or a
/// length that disagrees with the header.
pub fn decode_embedding_cache(buffer: &[u8]) -> Option<EmbeddingCachePayload> {
    if buffer.len() < HEADER_BYTES
        || read_u32(buffer, 0)? != MAGIC as usize
        || read_u32(buffer, 4)? != VERSION as usize
    {
        return None;
    }
    let dimensions = read_u32(buffer, 8)?;
    let count = read_u32(buffer, 12)?;
    let name_length = read_u32(buffer, 16)?;
    let mut offset = HEADER_BYTES.checked_add(name_length)?;
    let provider_name = String::from_utf8_lossy(buffer.get(HEADER_BYTES..offset)?).into_owned();

    let mut entries = Vec::new();
    let row = (dimensions as u64) * 8;
    for _ in 0..count {
        let key_length = read_u32(buffer, offset)?;
        offset += 4;
        if offset as u64 + key_length as u64 + row > buffer.len() as u64 {
            return None;
        }
        let key_end = offset + key_length;
        let key = String::from_utf8_lossy(buffer.get(offset..key_end)?).into_owned();
        offset = key_end + usize::try_from(row).ok()?;
        let embedding = buffer
            .get(key_end..offset)?
            .as_chunks::<8>()
            .0
            .iter()
            .map(|bytes| f64::from_le_bytes(*bytes))
            .collect();
        entries.push(EmbeddingCacheEntry { key, embedding });
    }
    Some(EmbeddingCachePayload {
        provider_name,
        dimensions: dimensions as f64,
        entries,
    })
}
