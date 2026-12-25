//! The three files of the store and the check that they come from one save.

use sb_js::json::{Object, Value, parse, stringify};
use sb_rt::common::atomic_file::{AtomicWriteOptions, write_file_atomic_sync};
use sha2::{Digest, Sha256};

use crate::rag::error::StoreError;
use crate::rag::fsx;

pub(super) const CHUNKS_FILE: &str = "chunks.json";
pub(super) const VECTORS_FILE: &str = "vectors.bin";
/// Written after the other two with a hash of each: a crash between them used to pair every
/// chunk with another chunk's vector. A mismatch on load means two saves.
pub(super) const MANIFEST_FILE: &str = "store-manifest.json";

fn sha256(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Throws when chunks and vectors cannot belong to the same save.
pub(super) fn assert_consistent_pair(
    store_path: &str,
    chunks: &Value,
    chunks_bytes: &[u8],
    vectors_bytes: &[u8],
    dimensions: f64,
) -> Result<(), StoreError> {
    let Value::Array(items) = chunks else {
        return Err(StoreError::Failed(format!(
            "{CHUNKS_FILE} does not hold a chunk list"
        )));
    };
    let expected = items.len() as f64 * dimensions * 4.0;
    if vectors_bytes.len() as f64 != expected {
        return Err(StoreError::Failed(format!(
            "{VECTORS_FILE} holds {} bytes; {} chunks at {} dimensions need {}",
            vectors_bytes.len(),
            items.len(),
            sb_js::number::number_to_string(dimensions),
            sb_js::number::number_to_string(expected),
        )));
    }
    let manifest_path = fsx::join(&[store_path, MANIFEST_FILE]);
    // A store saved before the manifest existed only gets the size check.
    if !fsx::exists(&manifest_path) {
        return Ok(());
    }
    let manifest = parse(&fsx::read_text(&manifest_path)?)?;
    if matches!(manifest, Value::Null) {
        return Err(StoreError::Type(
            "Cannot read properties of null (reading 'chunksSha256')".to_owned(),
        ));
    }
    let holds = |key: &str, hash: String| {
        matches!(
            manifest.as_object().and_then(|m| m.get(key)),
            Some(Value::String(stored)) if stored.to_utf8().is_some_and(|s| s == hash)
        )
    };
    if !holds("chunksSha256", sha256(chunks_bytes))
        || !holds("vectorsSha256", sha256(vectors_bytes))
    {
        return Err(StoreError::Failed(format!(
            "{CHUNKS_FILE} and {VECTORS_FILE} come from different saves"
        )));
    }
    Ok(())
}

/// Replaces each file atomically, the manifest last: a crash before it is caught on load.
pub(super) fn write_store(
    store_path: &str,
    chunks: &Value,
    count: usize,
    vectors: &[f32],
    dimensions: f64,
) -> Result<(), StoreError> {
    let chunks_bytes = stringify(chunks)?.into_bytes();
    let vectors_bytes: Vec<u8> = vectors.iter().flat_map(|v| v.to_le_bytes()).collect();
    let mut manifest = Object::new();
    manifest.insert("version", Value::Number(1.0));
    manifest.insert("count", Value::Number(count as f64));
    manifest.insert("dimensions", Value::Number(dimensions));
    manifest.insert(
        "chunksSha256",
        Value::String(sha256(&chunks_bytes).as_str().into()),
    );
    manifest.insert(
        "vectorsSha256",
        Value::String(sha256(&vectors_bytes).as_str().into()),
    );
    let manifest = stringify(&Value::Object(manifest))?;

    let write = |name: &str, data: &[u8]| {
        write_file_atomic_sync(
            &fsx::join(&[store_path, name]),
            data,
            AtomicWriteOptions::default(),
        )
    };
    write(VECTORS_FILE, &vectors_bytes)?;
    write(CHUNKS_FILE, &chunks_bytes)?;
    write(MANIFEST_FILE, manifest.as_bytes())?;
    Ok(())
}
