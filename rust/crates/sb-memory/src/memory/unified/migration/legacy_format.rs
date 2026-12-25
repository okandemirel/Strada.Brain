//! The legacy files, and what JavaScript does with the values in them.

use sb_contracts::AppError;
use sb_js::json::{self, Value};

use super::super::memory_store::js_thrown;
use crate::memory::node_files;

/// Written to the source directory after a clean run, to prevent duplicate runs.
pub const MIGRATION_MARKER: &str = "migration-complete.json";

/// The ids already stored by a run that had failures: the retry does not import them twice.
pub const MIGRATION_PROGRESS: &str = "migration-progress.json";

/// `JSON.parse(readFileSync(path, "utf-8"))`.
pub(super) fn read_json(path: &str) -> Result<Value, AppError> {
    let text = node_files::read_text(path).map_err(node_files::fs_error)?;
    json::parse(&text).map_err(js_thrown)
}
