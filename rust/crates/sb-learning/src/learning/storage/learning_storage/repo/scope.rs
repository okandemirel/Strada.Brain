//! The `instinct_scopes` table.

use sb_js::json::Value;
use sb_rt::date_now;

use super::super::{LearningStorage, Result, rows};

/// A row of `instinct_scopes`.
#[derive(Clone, Debug, PartialEq)]
pub struct InstinctScope {
    pub instinct_id: String,
    pub project_path: String,
    pub scope_type: Option<String>,
    pub user_id: Option<String>,
    pub created_at: f64,
}

/// A scope row with its time as the row holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredScope {
    pub record: InstinctScope,
    pub created_at: Value,
}

impl std::ops::Deref for StoredScope {
    type Target = InstinctScope;

    fn deref(&self) -> &InstinctScope {
        &self.record
    }
}

impl LearningStorage {
    pub fn add_instinct_scope(&self, instinct_id: &str, project_path: &str) -> Result<()> {
        self.ensure_connection()?;
        self.run(
            "INSERT OR IGNORE INTO instinct_scopes (instinct_id, project_path, created_at) VALUES (?, ?, ?)",
            vec![instinct_id.into(), project_path.into(), Value::Number(date_now())],
        )?;
        Ok(())
    }

    /// The distinct projects of an instinct, the universal one aside.
    pub fn get_instinct_scope_count(&self, instinct_id: &str) -> Result<f64> {
        self.ensure_connection()?;
        let row = self.get(
            "SELECT COUNT(DISTINCT project_path) as cnt FROM instinct_scopes WHERE instinct_id = ? AND project_path != '*' AND scope_type != 'session_hit'",
            vec![instinct_id.into()],
        )?;
        Ok(row.map_or(0.0, |r| rows::number(&r, "cnt")))
    }

    /// Counts a session once for an instinct, across restarts too.
    pub fn increment_cross_session_hit_count(
        &self,
        instinct_id: &str,
        session_id: &str,
    ) -> Result<()> {
        self.ensure_connection()?;
        let counted = |this: &Self| {
            this.inner
                .last_counted_session
                .borrow_mut()
                .insert(instinct_id.to_owned(), session_id.to_owned());
        };
        if self
            .inner
            .last_counted_session
            .borrow()
            .get(instinct_id)
            .is_some_and(|last| last == session_id)
        {
            return Ok(());
        }
        let existing = self.get(
            "SELECT 1 FROM instinct_scopes WHERE instinct_id = ? AND project_path = ? AND scope_type = 'session_hit'",
            vec![instinct_id.into(), session_id.into()],
        )?;
        if existing.is_some() {
            counted(self);
            return Ok(());
        }
        self.run(
            "UPDATE instincts SET cross_session_hit_count = COALESCE(cross_session_hit_count, 0) + 1 WHERE id = ?",
            vec![instinct_id.into()],
        )?;
        self.run(
            "INSERT OR IGNORE INTO instinct_scopes (instinct_id, project_path, created_at, scope_type) VALUES (?, ?, ?, 'session_hit')",
            vec![instinct_id.into(), session_id.into(), Value::Number(date_now())],
        )?;
        counted(self);
        Ok(())
    }

    /// A scope row with its type (`project` when `None`) and owner.
    pub fn add_instinct_scope_v2(
        &self,
        instinct_id: &str,
        project_path: &str,
        scope_type: Option<&str>,
        user_id: Option<&str>,
    ) -> Result<()> {
        self.ensure_connection()?;
        self.run(
            "INSERT OR IGNORE INTO instinct_scopes (instinct_id, project_path, created_at, scope_type, user_id) VALUES (?, ?, ?, ?, ?)",
            vec![
                instinct_id.into(),
                project_path.into(),
                Value::Number(date_now()),
                scope_type.unwrap_or("project").into(),
                rows::optional(user_id),
            ],
        )?;
        Ok(())
    }

    pub fn get_instinct_scopes(&self, instinct_id: &str) -> Result<Vec<InstinctScope>> {
        let stored = self.get_stored_instinct_scopes(instinct_id)?;
        Ok(stored.into_iter().map(|s| s.record).collect())
    }

    /// [`LearningStorage::get_instinct_scopes`] with each row's time as the row holds it.
    pub fn get_stored_instinct_scopes(&self, instinct_id: &str) -> Result<Vec<StoredScope>> {
        self.ensure_connection()?;
        Ok(self
            .all(
                "SELECT * FROM instinct_scopes WHERE instinct_id = ?",
                vec![instinct_id.into()],
            )?
            .iter()
            .map(|row| StoredScope {
                created_at: row.get("created_at").cloned().unwrap_or_default(),
                record: InstinctScope {
                    instinct_id: rows::text(row, "instinct_id"),
                    project_path: rows::text(row, "project_path"),
                    scope_type: rows::optional_text(row, "scope_type"),
                    user_id: rows::optional_text(row, "user_id"),
                    created_at: rows::number(row, "created_at"),
                },
            })
            .collect())
    }
}
