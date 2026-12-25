//! What the project's own code does at runtime.

use sb_codeintel::agents::autonomy::csharp_source::strip_cs_comments;
use sb_js::JsError;

use super::asset_graph::is_test_or_editor_path;

/// Comments stripped, so a commented-out mention is not evidence of anything.
pub(crate) fn strip_comments(source: &str) -> Result<String, JsError> {
    let units: Vec<u16> = source.encode_utf16().collect();
    Ok(strip_cs_comments(&units, false)?.to_string_lossy())
}

pub(crate) fn is_runtime_script(rel: &str) -> Result<bool, JsError> {
    let norm = rel.replace('\\', "/");
    if is_test_or_editor_path(&norm)? {
        return Ok(false);
    }
    Ok(!re!(r"(^|\/)InitTestScene", "i").test(&norm)?)
}
