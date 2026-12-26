//! What the original reads off a chunk object, whatever produced it: a chunk loaded from a
//! store's JSON has the members a fresh one has as fields.

use sb_contracts::rag::types::{Chunk, ChunkBody};
use sb_js::DepthGuard;
use sb_js::json::Value;

/// `${value}`.
fn text_of(value: &Value) -> String {
    sb_js::template_string(value, &mut DepthGuard::new(3000)).unwrap_or_default()
}

/// `packageName` and `docSource` of a chunk that has both members (`isFrameworkDocChunk`).
pub(crate) fn framework_members(chunk: &Chunk) -> Option<(String, String)> {
    if let ChunkBody::FrameworkDoc(framework) = &chunk.body {
        return Some((
            framework.package_name.clone(),
            framework.doc_source.as_str().to_owned(),
        ));
    }
    let read = &chunk.base.read_from;
    Some((
        text_of(read.get("packageName")?),
        text_of(read.get("docSource")?),
    ))
}

/// `${chunk.<key>}` of a member a field names: what was stored under it when the chunk was read
/// from a file, and the field otherwise.
pub(crate) fn member_text(chunk: &Chunk, key: &str, field: impl FnOnce() -> String) -> String {
    if chunk.base.read_from.is_empty() {
        return field();
    }
    text_of(chunk.base.read_from.get(key).unwrap_or(&Value::Undefined))
}
