//! Where each project gets each package from, and the package-wide live pointer.

use sb_js::json::Value;
use sb_rt::date_now;
use sb_sqlite::{Connection, DbError, get};

use super::super::framework_types::UNATTRIBUTED_PROJECT_ID;
use super::snapshots::{SET_LIVE, live_source_of, rebind_live_source};
use super::{FrameworkKnowledgeStore, StoreError, column, execute, text_of, transaction};

/// One project resolves one source per package: its other rows for the package go.
pub(super) fn record_project_source(
    c: &Connection,
    project_id: &str,
    package_id: &str,
    source_path: &str,
    origin: &str,
    now: &Value,
) -> Result<(), DbError> {
    let text = |s: &str| Value::from(s);
    execute(
        c,
        "
      INSERT INTO framework_project_source (project_id, package_id, source_path, source_origin, updated_at)
      VALUES (?, ?, ?, ?, ?)
      ON CONFLICT(project_id, package_id, source_path) DO UPDATE SET
        source_origin = excluded.source_origin,
        updated_at = excluded.updated_at
    ",
        &[
            text(project_id),
            text(package_id),
            text(source_path),
            text(origin),
            now.clone(),
        ],
    )?;
    execute(
        c,
        "DELETE FROM framework_project_source WHERE project_id = ? AND package_id = ? AND source_path != ?",
        &[text(project_id), text(package_id), text(source_path)],
    )?;
    // The row of an older database for this source is now attributed.
    if project_id != UNATTRIBUTED_PROJECT_ID {
        execute(
            c,
            "DELETE FROM framework_project_source WHERE project_id = ? AND package_id = ? AND source_path = ?",
            &[
                text(UNATTRIBUTED_PROJECT_ID),
                text(package_id),
                text(source_path),
            ],
        )?;
    }
    Ok(())
}

fn project_source_origin(
    c: &Connection,
    project_id: &str,
    package_id: &str,
    source_path: &str,
) -> Result<Option<String>, DbError> {
    let sql = "SELECT source_origin FROM framework_project_source WHERE project_id = ? AND package_id = ? AND source_path = ?";
    let of = |project: &str| {
        get(
            c,
            sql,
            &[
                Value::from(project),
                Value::from(package_id),
                Value::from(source_path),
            ],
        )
    };
    let mut row = of(project_id)?;
    if row.is_none() && project_id != UNATTRIBUTED_PROJECT_ID {
        row = of(UNATTRIBUTED_PROJECT_ID)?;
    }
    Ok(row.map(|row| text_of(&row, "source_origin")))
}

/// The one source path a project binds for a package.
fn project_source_path(
    c: &Connection,
    project_id: &str,
    package_id: &str,
) -> Result<Option<Value>, DbError> {
    Ok(get(
        c,
        "SELECT source_path FROM framework_project_source WHERE project_id = ? AND package_id = ? ORDER BY updated_at DESC LIMIT 1",
        &[Value::from(project_id), Value::from(package_id)],
    )?
    .map(|row| column(&row, "source_path")))
}

fn any_project_installs(
    c: &Connection,
    package_id: &str,
    source_path: &str,
) -> Result<bool, DbError> {
    Ok(get(
        c,
        "
      SELECT 1 AS present FROM framework_project_source
      WHERE package_id = ? AND source_path = ? AND source_origin = 'local' LIMIT 1
    ",
        &[Value::from(package_id), Value::from(source_path)],
    )?
    .is_some())
}

fn has_snapshots(c: &Connection, package_id: &str, source_path: &str) -> Result<bool, DbError> {
    Ok(get(
        c,
        "SELECT 1 AS present FROM framework_snapshots WHERE package_id = ? AND source_path = ? LIMIT 1",
        &[Value::from(package_id), Value::from(source_path)],
    )?
    .is_some())
}

impl FrameworkKnowledgeStore {
    /// The origin a project observed for a source, or the one an older database left for any
    /// project to claim.
    ///
    /// # Errors
    ///
    /// What SQLite refuses.
    pub fn get_project_source_origin(
        &self,
        project_id: &str,
        package_id: &str,
        source_path: &str,
    ) -> Result<Option<String>, StoreError> {
        let (project, package, path) = (
            project_id.to_owned(),
            package_id.to_owned(),
            source_path.to_owned(),
        );
        self.with(move |c| project_source_origin(c, &project, &package, &path))
    }

    /// The source a local sync last claimed for a package.
    ///
    /// # Errors
    ///
    /// What SQLite refuses.
    pub fn get_live_source_path(&self, package_id: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .live_source(package_id)?
            .and_then(|v| v.as_str().map(|s| s.to_string_lossy())))
    }

    pub(super) fn live_source(&self, package_id: &str) -> Result<Option<Value>, StoreError> {
        let package = package_id.to_owned();
        self.with(move |c| live_source_of(c, &package))
    }

    /// Records what a project now observes of a source, without any API fingerprint. True when
    /// an existing claim was corrected.
    ///
    /// # Errors
    ///
    /// What SQLite refuses.
    pub fn reconcile_source_origin(
        &self,
        project_id: &str,
        package_id: &str,
        source_path: &str,
        origin: &str,
    ) -> Result<bool, StoreError> {
        let project = project_id.to_owned();
        let package = package_id.to_owned();
        let path = source_path.to_owned();
        let origin = origin.to_owned();
        let recorded_at = date_now();
        let now = date_now();
        self.with(move |c| {
            sb_sqlite::check(c, SET_LIVE)?;
            transaction(c, || {
                let previous_origin = project_source_origin(c, &project, &package, &path)?;
                let previous_path = project_source_path(c, &project, &package)?;
                let path_value = Value::from(path.as_str());
                let changed = previous_origin.is_some_and(|o| o != origin)
                    || previous_path.is_some_and(|p| p != path_value);
                record_project_source(
                    c,
                    &project,
                    &package,
                    &path,
                    &origin,
                    &Value::from(recorded_at),
                )?;

                let is_live = live_source_of(c, &package)? == Some(path_value.clone());
                if origin == "local" {
                    // Claim the pointer only once something of this source is stored.
                    if !is_live && has_snapshots(c, &package, &path)? {
                        execute(
                            c,
                            SET_LIVE,
                            &[Value::from(package.as_str()), path_value, Value::from(now)],
                        )?;
                    }
                } else if is_live && !any_project_installs(c, &package, &path)? {
                    // Another project may install this folder: its claim stays.
                    rebind_live_source(c, &package, &path, now)?;
                }
                Ok(changed)
            })
        })
    }
}
