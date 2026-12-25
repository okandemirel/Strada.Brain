//! `createBackup`: copies of the two legacy files, as text.

use sb_contracts::AppError;
use sb_js::date;
use sb_js::json::{self, Object, Value};
use sb_log::log;

use super::super::memory_store::js_thrown;
use crate::memory::node_files;

pub(super) fn create_backup(source_path: &str, backup_path: &str) -> Result<(), AppError> {
    let memory_path = node_files::join(source_path, "memory.json");
    let analysis_path = node_files::join(source_path, "analysis.json");

    if !node_files::exists(backup_path) {
        node_files::make_dirs(backup_path).map_err(node_files::fs_error)?;
    }

    for (from, to) in [
        (memory_path, "memory-backup.json"),
        (analysis_path, "analysis-backup.json"),
    ] {
        if node_files::exists(&from) {
            let data = node_files::read_text(&from).map_err(node_files::fs_error)?;
            node_files::write(&node_files::join(backup_path, to), &data)
                .map_err(node_files::fs_error)?;
        }
    }

    let migrated_at =
        date::to_iso_string(date::time_clip(sb_rt::date_now())).ok_or_else(|| AppError {
            name: "RangeError".to_owned(),
            ..AppError::new("Invalid time value")
        })?;
    let mut metadata = Object::new();
    metadata.insert("migratedAt", migrated_at.as_str());
    metadata.insert("sourcePath", source_path);
    metadata.insert("version", Value::Number(2.0));
    let text = json::stringify_pretty(&Value::Object(metadata), "  ").map_err(js_thrown)?;
    node_files::write(
        &node_files::join(backup_path, "migration-metadata.json"),
        &text,
    )
    .map_err(node_files::fs_error)?;

    log!(
        Info,
        "[MemoryMigrator] Created backup",
        "backupPath" => backup_path
    );
    Ok(())
}
