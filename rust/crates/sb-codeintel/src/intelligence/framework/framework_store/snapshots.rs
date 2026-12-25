//! Storing, reading, pruning and dropping snapshots.

use sb_js::json::{Object, Value};
use sb_sqlite::{Connection, DbError, all, check, get, run};

use super::super::framework_types::{
    FRAMEWORK_SCHEMA_VERSION, FrameworkApiSnapshot, FrameworkSourceBinding,
};
use super::bindings::record_project_source;
use super::codec::{compute_snapshot_fingerprint, snapshot_from_json, snapshot_json};
use super::{FrameworkKnowledgeStore, StoreError, column, execute, text_of, transaction};

const INSERT: &str = "
      INSERT OR REPLACE INTO framework_snapshots
        (package_id, package_name, version, git_hash, snapshot_json,
         extracted_at, source_path, source_origin, source_language,
         file_count, schema_version)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
    ";

const UPSERT_METADATA: &str = "
      INSERT INTO framework_metadata (package_id, last_sync_at, last_version, last_git_hash, last_content_hash, sync_count)
      VALUES (?, ?, ?, ?, ?, 1)
      ON CONFLICT(package_id) DO UPDATE SET
        last_sync_at = excluded.last_sync_at,
        last_version = excluded.last_version,
        last_git_hash = excluded.last_git_hash,
        last_content_hash = excluded.last_content_hash,
        sync_count = sync_count + 1
    ";

const UPSERT_SOURCE_METADATA: &str = "
      INSERT INTO framework_source_metadata
        (package_id, source_path, source_origin, last_sync_at, last_version, last_git_hash, last_content_hash, sync_count)
      VALUES (?, ?, ?, ?, ?, ?, ?, 1)
      ON CONFLICT(package_id, source_path) DO UPDATE SET
        source_origin = excluded.source_origin,
        last_sync_at = excluded.last_sync_at,
        last_version = excluded.last_version,
        last_git_hash = excluded.last_git_hash,
        last_content_hash = excluded.last_content_hash,
        sync_count = sync_count + 1
    ";

pub(super) const SET_LIVE: &str = "
      INSERT INTO framework_live_source (package_id, source_path, updated_at)
      VALUES (?, ?, ?)
      ON CONFLICT(package_id) DO UPDATE SET
        source_path = excluded.source_path,
        updated_at = excluded.updated_at
    ";

/// `getSnapshotByOffset`.
fn snapshot_row(
    c: &Connection,
    package_id: &str,
    offset: f64,
    source_path: Option<&Value>,
) -> Result<Option<Object>, DbError> {
    match source_path {
        None => get(
            c,
            "SELECT * FROM framework_snapshots WHERE package_id = ? ORDER BY extracted_at DESC LIMIT 1 OFFSET ?",
            &[Value::from(package_id), Value::from(offset)],
        ),
        Some(path) => get(
            c,
            "SELECT * FROM framework_snapshots WHERE package_id = ? AND source_path = ? ORDER BY extracted_at DESC LIMIT 1 OFFSET ?",
            &[Value::from(package_id), path.clone(), Value::from(offset)],
        ),
    }
}

impl FrameworkKnowledgeStore {
    /// Stores a snapshot. `project_id` is the project that observed its source.
    ///
    /// # Errors
    ///
    /// What SQLite or its binding refuses.
    pub fn store_snapshot(
        &self,
        snapshot: &FrameworkApiSnapshot,
        project_id: Option<&str>,
    ) -> Result<(), StoreError> {
        let now = Value::from(snapshot.extracted_at);
        let text = |s: &str| Value::from(s);
        let package = text(&snapshot.package_id);
        let path = text(&snapshot.source_path);
        let origin = text(&snapshot.source_origin);
        let insert = vec![
            package.clone(),
            Value::from(snapshot.package_name.clone()),
            snapshot.version.clone(),
            snapshot.git_hash.clone(),
            Value::from(snapshot_json(snapshot)?.as_str()),
            now.clone(),
            path.clone(),
            origin.clone(),
            text(&snapshot.source_language),
            Value::from(snapshot.file_count),
            Value::from(FRAMEWORK_SCHEMA_VERSION),
        ];
        let fingerprint = text(&compute_snapshot_fingerprint(snapshot)?);
        let metadata = vec![
            package.clone(),
            now.clone(),
            snapshot.version.clone(),
            snapshot.git_hash.clone(),
            fingerprint.clone(),
        ];
        let source_metadata = vec![
            package.clone(),
            path.clone(),
            origin.clone(),
            now.clone(),
            snapshot.version.clone(),
            snapshot.git_hash.clone(),
            fingerprint,
        ];
        let live = (snapshot.source_origin == "local").then(|| vec![package, path, now.clone()]);
        let project = project_id.map(|project| {
            (
                project.to_owned(),
                snapshot.package_id.clone(),
                snapshot.source_path.clone(),
                snapshot.source_origin.clone(),
            )
        });
        self.with(move |c| {
            for sql in [INSERT, UPSERT_METADATA, UPSERT_SOURCE_METADATA, SET_LIVE] {
                check(c, sql)?;
            }
            transaction(c, || {
                execute(c, INSERT, &insert)?;
                execute(c, UPSERT_METADATA, &metadata)?;
                execute(c, UPSERT_SOURCE_METADATA, &source_metadata)?;
                // Live means local.
                if let Some(live) = &live {
                    execute(c, SET_LIVE, live)?;
                }
                if let Some((project, package, path, origin)) = &project {
                    record_project_source(c, project, package, path, origin, &now)?;
                }
                Ok(())
            })
        })
    }

    fn snapshot_at(
        &self,
        package_id: &str,
        source_path: Option<Value>,
    ) -> Result<Option<FrameworkApiSnapshot>, StoreError> {
        let package_id = package_id.to_owned();
        let row = self.with(move |c| snapshot_row(c, &package_id, 0.0, source_path.as_ref()))?;
        Ok(row.map(|row| snapshot_from_json(&row)).transpose()?)
    }

    /// The latest snapshot of a source; with none named, of the package's live source, or of
    /// any when there is no live one.
    ///
    /// # Errors
    ///
    /// What SQLite refuses, or a stored JSON that does not read.
    pub fn get_latest_snapshot(
        &self,
        package_id: &str,
        source_path: Option<&str>,
    ) -> Result<Option<FrameworkApiSnapshot>, StoreError> {
        let path = match source_path {
            Some(path) => Some(Value::from(path)),
            None => self.live_source(package_id)?,
        };
        self.snapshot_at(package_id, path)
    }

    /// The snapshot a reader in one project sees, labelled with the origin that project
    /// observed.
    ///
    /// # Errors
    ///
    /// What SQLite refuses, or a stored JSON that does not read.
    pub fn get_project_snapshot(
        &self,
        package_id: &str,
        binding: &FrameworkSourceBinding,
    ) -> Result<Option<FrameworkApiSnapshot>, StoreError> {
        if let Some(source_path) = (binding.resolve)(package_id) {
            let Some(mut snapshot) =
                self.snapshot_at(package_id, Some(Value::from(source_path.as_str())))?
            else {
                return Ok(None);
            };
            // No row, no claim.
            snapshot.source_origin = self
                .get_project_source_origin(&binding.project_id, package_id, &source_path)?
                .unwrap_or_else(|| "unattributed".to_owned());
            return Ok(Some(snapshot));
        }
        let package = package_id.to_owned();
        let row = self.with(move |c| {
            get(
                c,
                "
      SELECT * FROM framework_snapshots
      WHERE package_id = ? AND source_origin != 'local'
      ORDER BY extracted_at DESC LIMIT 1
    ",
                &[Value::from(package.as_str())],
            )
        })?;
        Ok(row.map(|row| snapshot_from_json(&row)).transpose()?)
    }

    /// Keeps the newest `keep_count` snapshots of each source of each package.
    ///
    /// # Errors
    ///
    /// What SQLite refuses.
    pub fn prune_history(&self, keep_count: f64) -> Result<(), StoreError> {
        self.with(move |c| {
            let sources = all(
                c,
                "SELECT DISTINCT package_id, source_path FROM framework_snapshots",
                &[],
            )?;
            let delete = "
      DELETE FROM framework_snapshots
      WHERE package_id = ? AND source_path = ? AND extracted_at NOT IN (
        SELECT extracted_at FROM framework_snapshots
        WHERE package_id = ? AND source_path = ?
        ORDER BY extracted_at DESC
        LIMIT ?
      )
    ";
            check(c, delete)?;
            transaction(c, || {
                for row in &sources {
                    let (package, path) = (column(row, "package_id"), column(row, "source_path"));
                    execute(
                        c,
                        delete,
                        &[
                            package.clone(),
                            path.clone(),
                            package,
                            path,
                            Value::from(keep_count),
                        ],
                    )?;
                }
                Ok(())
            })
        })
    }

    /// Drops one source of a package: its snapshots, its bookkeeping and its claim on the live
    /// pointer. The number of snapshots removed.
    ///
    /// # Errors
    ///
    /// What SQLite refuses.
    pub fn delete_source(&self, package_id: &str, source_path: &str) -> Result<usize, StoreError> {
        let package = package_id.to_owned();
        let path = source_path.to_owned();
        let now = sb_rt::date_now();
        self.with(move |c| {
            let snapshots =
                "DELETE FROM framework_snapshots WHERE package_id = ? AND source_path = ?";
            let source_meta =
                "DELETE FROM framework_source_metadata WHERE package_id = ? AND source_path = ?";
            let project_sources =
                "DELETE FROM framework_project_source WHERE package_id = ? AND source_path = ?";
            for sql in [snapshots, source_meta, project_sources] {
                check(c, sql)?;
            }
            let key = [Value::from(package.as_str()), Value::from(path.as_str())];
            transaction(c, || {
                let removed = run(c, snapshots, &key)?;
                execute(c, source_meta, &key)?;
                // The folder is gone: no project binds it any more.
                execute(c, project_sources, &key)?;
                rebind_live_source(c, &package, &path, now)?;
                refresh_package_metadata(c, &package)?;
                Ok(removed)
            })
        })
    }
}

/// `getLiveSourcePath`: the column, or nothing without a row.
pub(super) fn live_source_of(c: &Connection, package_id: &str) -> Result<Option<Value>, DbError> {
    Ok(get(
        c,
        "SELECT source_path FROM framework_live_source WHERE package_id = ?",
        &[Value::from(package_id)],
    )?
    .map(|row| column(&row, "source_path")))
}

/// Hands a live pointer that names `source_path` to another installed source, or clears it.
pub(super) fn rebind_live_source(
    c: &Connection,
    package_id: &str,
    source_path: &str,
    now: f64,
) -> Result<(), DbError> {
    if live_source_of(c, package_id)? != Some(Value::from(source_path)) {
        return Ok(());
    }
    let replacement = get(
        c,
        "
      SELECT source_path, MAX(extracted_at) AS extracted_at
      FROM framework_snapshots
      WHERE package_id = ? AND source_origin = 'local' AND source_path != ?
    ",
        &[Value::from(package_id), Value::from(source_path)],
    )?;
    if let Some(row) = replacement.filter(|row| !text_of(row, "source_path").is_empty()) {
        let at = match column(&row, "extracted_at") {
            Value::Null | Value::Undefined => Value::from(now),
            value => value,
        };
        return execute(
            c,
            SET_LIVE,
            &[Value::from(package_id), column(&row, "source_path"), at],
        );
    }
    execute(
        c,
        "DELETE FROM framework_live_source WHERE package_id = ?",
        &[Value::from(package_id)],
    )
}

/// Keeps the package-wide row describing a source that still exists.
fn refresh_package_metadata(c: &Connection, package_id: &str) -> Result<(), DbError> {
    let newest = get(
        c,
        "
      SELECT source_path FROM framework_snapshots
      WHERE package_id = ? ORDER BY extracted_at DESC LIMIT 1
    ",
        &[Value::from(package_id)],
    )?;
    let package = Value::from(package_id);
    let Some(newest) = newest else {
        return execute(
            c,
            "DELETE FROM framework_metadata WHERE package_id = ?",
            &[package],
        );
    };
    let path = column(&newest, "source_path");
    let mut params = Vec::new();
    for _ in 0..4 {
        params.extend([package.clone(), path.clone()]);
    }
    params.extend([package.clone(), package, path]);
    execute(
        c,
        "
      UPDATE framework_metadata SET
        last_sync_at = (SELECT last_sync_at FROM framework_source_metadata WHERE package_id = ? AND source_path = ?),
        last_version = (SELECT last_version FROM framework_source_metadata WHERE package_id = ? AND source_path = ?),
        last_git_hash = (SELECT last_git_hash FROM framework_source_metadata WHERE package_id = ? AND source_path = ?),
        last_content_hash = (SELECT last_content_hash FROM framework_source_metadata WHERE package_id = ? AND source_path = ?)
      WHERE package_id = ?
        AND EXISTS (SELECT 1 FROM framework_source_metadata WHERE package_id = ? AND source_path = ?)
    ",
        &params,
    )
}
