//! What was last synced, per package and per source.

use sb_js::json::{Object, Value};
use sb_sqlite::get;

use super::super::framework_types::FrameworkPackageMetadata;
use super::super::text::truthy;
use super::{FrameworkKnowledgeStore, StoreError, column};

fn metadata_of(row: &Object) -> FrameworkPackageMetadata {
    FrameworkPackageMetadata {
        package_id: column(row, "package_id"),
        last_sync_at: column(row, "last_sync_at"),
        last_version: column(row, "last_version"),
        last_git_hash: column(row, "last_git_hash"),
        last_content_hash: match column(row, "last_content_hash") {
            Value::Undefined => Value::Null,
            value => value,
        },
        sync_count: column(row, "sync_count"),
    }
}

impl FrameworkKnowledgeStore {
    /// The bookkeeping of one source of a package.
    ///
    /// # Errors
    ///
    /// What SQLite refuses.
    pub fn get_source_metadata(
        &self,
        package_id: &str,
        source_path: &str,
    ) -> Result<Option<FrameworkPackageMetadata>, StoreError> {
        let params = [Value::from(package_id), Value::from(source_path)];
        let row = self.with(move |c| {
            get(
                c,
                "SELECT * FROM framework_source_metadata WHERE package_id = ? AND source_path = ?",
                &params,
            )
        })?;
        Ok(row.as_ref().map(metadata_of))
    }

    /// The bookkeeping of a package.
    ///
    /// # Errors
    ///
    /// What SQLite refuses.
    pub fn get_metadata(
        &self,
        package_id: &str,
    ) -> Result<Option<FrameworkPackageMetadata>, StoreError> {
        let params = [Value::from(package_id)];
        let row = self.with(move |c| {
            get(
                c,
                "SELECT * FROM framework_metadata WHERE package_id = ?",
                &params,
            )
        })?;
        Ok(row.as_ref().map(metadata_of))
    }

    /// Whether a sync is needed: a compared signal differs, or nothing could be compared.
    ///
    /// # Errors
    ///
    /// What SQLite refuses.
    pub fn needs_sync(
        &self,
        package_id: &str,
        current_version: &Value,
        current_git_hash: &Value,
        current_content_hash: Option<&str>,
        source_path: Option<&str>,
    ) -> Result<bool, StoreError> {
        let meta = match source_path {
            None => self.get_metadata(package_id)?,
            Some(path) => self.get_source_metadata(package_id, path)?,
        };
        let Some(meta) = meta.filter(|m| truthy(&m.last_sync_at)) else {
            return Ok(true);
        };

        let mut compared = 0;
        for (current, stored) in [
            (current_git_hash, &meta.last_git_hash),
            (current_version, &meta.last_version),
        ] {
            if truthy(current) && truthy(stored) {
                compared += 1;
                if current != stored {
                    return Ok(true);
                }
            }
        }
        if let Some(current) = current_content_hash.filter(|h| !h.is_empty()) {
            if !truthy(&meta.last_content_hash) {
                return Ok(true);
            }
            compared += 1;
            if Value::from(current) != meta.last_content_hash {
                return Ok(true);
            }
        }
        // Nothing compared is not "unchanged".
        Ok(compared == 0)
    }
}
