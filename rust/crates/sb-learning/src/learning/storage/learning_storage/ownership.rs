//! Who an instinct and a runtime artifact belong to.

use std::collections::HashSet;

use sb_contracts::learning::types::RuntimeArtifactOwnerScope;
use sb_js::json::{self, Value};
use sb_js::number::number_to_string;
use sb_js::{DepthGuard, JsString};
use sb_rt::date_now;

use super::{LearningStorage, Result, rows};

/// `session_hit` rows of `instinct_scopes` are dedup markers and no scopes.
pub(super) const NOT_BOOKKEEPING_S: &str =
    "COALESCE(s.scope_type, 'project') NOT IN ('session_hit')";

/// The instinct's own scope type: its narrowest real scope row.
pub(super) const EFFECTIVE_SCOPE_TYPE_SQL: &str =
    "(SELECT COALESCE(s2.scope_type, 'project') FROM instinct_scopes s2
      WHERE s2.instinct_id = i.id AND COALESCE(s2.scope_type, 'project') NOT IN ('session_hit')
      ORDER BY CASE COALESCE(s2.scope_type, 'project')
      WHEN 'user' THEN 0 WHEN 'project' THEN 1 ELSE 2 END, s2.project_path LIMIT 1)";

/// The single owner the private rows name, or NULL.
pub(super) const EFFECTIVE_OWNER_SQL: &str =
    "(SELECT CASE WHEN COUNT(DISTINCT s2.user_id) = 1 THEN MIN(s2.user_id) END
      FROM instinct_scopes s2
      WHERE s2.instinct_id = i.id AND COALESCE(s2.scope_type, 'project') = 'user'
        AND s2.user_id IS NOT NULL)";

/// The two columns every read that returns an instinct with its scope selects.
pub(super) fn narrowest_scope_subqueries() -> String {
    format!(
        "
    {EFFECTIVE_SCOPE_TYPE_SQL} AS scope_type,
    {EFFECTIVE_OWNER_SQL} AS user_id"
    )
}

/// A private instinct is a candidate only for the identity that owns it.
pub(super) fn ownership_clause(user_id: Option<&str>) -> (String, Vec<Value>) {
    match user_id {
        None => (
            format!(" AND COALESCE({EFFECTIVE_SCOPE_TYPE_SQL}, 'project') != 'user'"),
            Vec::new(),
        ),
        Some(user_id) => (
            format!(
                " AND (COALESCE({EFFECTIVE_SCOPE_TYPE_SQL}, 'project') != 'user' OR {EFFECTIVE_OWNER_SQL} = ?)"
            ),
            vec![user_id.into()],
        ),
    }
}

/// How deep `String(array)` recurses before the stack of the original would be gone.
const MAX_STRING_DEPTH: usize = 3000;

/// `String(value)` of a parsed value; `None` where it throws.
fn js_string_of(value: &Value, depth: &mut DepthGuard) -> Option<JsString> {
    Some(match value {
        Value::Undefined => "undefined".into(),
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string().into(),
        Value::Number(n) => number_to_string(*n).into(),
        Value::String(s) => s.clone(),
        Value::Array(items) => depth
            .enter(|depth| {
                let mut out = JsString::new();
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(",");
                    }
                    if !matches!(item, Value::Null | Value::Undefined) {
                        out.push(&js_string_of(item, depth)?);
                    }
                }
                Some(out)
            })
            .ok()??,
        // An own `toString` that is no function leaves no way to a primitive.
        Value::Object(o) if o.contains_key("toString") => return None,
        Value::Object(_) => "[object Object]".into(),
    })
}

/// A stored JSON id list; `[]` for anything that is not one.
pub(super) fn parse_id_list_or_empty(raw: Option<&Value>) -> Vec<String> {
    let Some(raw) = raw.and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    let Ok(parsed) = json::parse_js(raw) else {
        return Vec::new();
    };
    let Value::Array(items) = &parsed else {
        return Vec::new();
    };
    let mut depth = DepthGuard::new(MAX_STRING_DEPTH);
    items
        .iter()
        .map(|item| js_string_of(item, &mut depth).map(|s| s.to_string_lossy()))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

/// What a sweep of the instincts did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InstinctSweep {
    pub owner_recovered: f64,
    pub quarantined: f64,
}

/// What a sweep of the runtime artifacts did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ArtifactSweep {
    pub owner_recovered: f64,
    pub made_public: f64,
    pub quarantined: f64,
}

pub(super) struct Ownership {
    pub scope: RuntimeArtifactOwnerScope,
    pub owner_user_id: Option<String>,
}

impl From<RuntimeArtifactOwnerScope> for Ownership {
    fn from(scope: RuntimeArtifactOwnerScope) -> Self {
        Ownership {
            scope,
            owner_user_id: None,
        }
    }
}

impl LearningStorage {
    /// Gives an ownerless private instinct the one owner its private rows name, and
    /// quarantines it when they name none or several.
    pub fn quarantine_ownerless_private_instincts(&self) -> Result<InstinctSweep> {
        self.ensure_connection()?;
        let ownerless = self.all(
            "
      SELECT DISTINCT i.id AS id FROM instincts i
      INNER JOIN instinct_scopes s ON i.id = s.instinct_id
      WHERE COALESCE(s.scope_type, 'project') = 'user' AND s.user_id IS NULL
        AND i.status NOT IN ('quarantined', 'deprecated', 'evolved')
    ",
            Vec::new(),
        )?;
        let mut sweep = InstinctSweep::default();
        for row in &ownerless {
            let id = row.get("id").cloned().unwrap_or_default();
            let recovered = self.get(
                "
      SELECT COUNT(DISTINCT s2.user_id) AS owner_count, MIN(s2.user_id) AS user_id
      FROM instinct_scopes s2
      WHERE s2.instinct_id = ? AND COALESCE(s2.scope_type, 'project') = 'user'
        AND s2.user_id IS NOT NULL
    ",
                vec![id.clone()],
            )?;
            let owner = recovered
                .filter(|r| rows::number(r, "owner_count") == 1.0)
                .and_then(|r| rows::filled_text(&r, "user_id"));
            if let Some(owner) = owner {
                self.run(
                    "UPDATE instinct_scopes SET user_id = ? WHERE instinct_id = ? AND COALESCE(scope_type, 'project') = 'user' AND user_id IS NULL",
                    vec![owner.into(), id],
                )?;
                sweep.owner_recovered += 1.0;
            } else {
                self.run(
                    "UPDATE instincts SET status = 'quarantined', updated_at = ? WHERE id = ?",
                    vec![Value::Number(date_now()), id],
                )?;
                sweep.quarantined += 1.0;
            }
        }
        Ok(sweep)
    }

    /// Whose guidance an artifact with these sources carries.
    pub(super) fn derive_runtime_artifact_ownership(
        &self,
        source_instinct_ids: &[String],
        missing_source_is_unknown: bool,
    ) -> Result<Ownership> {
        const LOOKUP: &str = "
      SELECT
        (SELECT COUNT(*) FROM instincts WHERE id = ?) AS present,
        (SELECT COUNT(*) FROM instinct_scopes s
          WHERE s.instinct_id = ? AND COALESCE(s.scope_type, 'project') = 'user') AS private_rows,
        (SELECT COUNT(DISTINCT s.user_id) FROM instinct_scopes s
          WHERE s.instinct_id = ? AND COALESCE(s.scope_type, 'project') = 'user'
            AND s.user_id IS NOT NULL) AS owner_count,
        (SELECT MIN(s.user_id) FROM instinct_scopes s
          WHERE s.instinct_id = ? AND COALESCE(s.scope_type, 'project') = 'user'
            AND s.user_id IS NOT NULL) AS owner
    ";
        let mut owners: HashSet<String> = HashSet::new();
        let (mut unowned_private, mut missing, mut any) = (false, false, false);
        for raw in source_instinct_ids {
            let id = sb_js::trim(raw);
            if id.is_empty() {
                continue;
            }
            any = true;
            let row = self.get(LOOKUP, vec![id.into(); 4])?.unwrap_or_default();
            if rows::number(&row, "present") == 0.0 {
                missing = true;
                continue;
            }
            if rows::number(&row, "private_rows") == 0.0 {
                continue;
            }
            match rows::filled_text(&row, "owner")
                .filter(|_| rows::number(&row, "owner_count") == 1.0)
            {
                Some(owner) => {
                    owners.insert(owner);
                }
                None => unowned_private = true,
            }
        }
        if unowned_private || owners.len() > 1 {
            return Ok(RuntimeArtifactOwnerScope::Unknown.into());
        }
        if let Some(owner) = owners.into_iter().next() {
            return Ok(Ownership {
                scope: RuntimeArtifactOwnerScope::User,
                owner_user_id: Some(owner),
            });
        }
        if !any || (missing_source_is_unknown && missing) {
            return Ok(RuntimeArtifactOwnerScope::Unknown.into());
        }
        Ok(RuntimeArtifactOwnerScope::Public.into())
    }

    /// Re-derives the ownership of every artifact that has none recorded.
    pub fn quarantine_unowned_runtime_artifacts(&self) -> Result<ArtifactSweep> {
        const UPDATE: &str =
            "UPDATE runtime_artifacts SET owner_scope = ?, owner_user_id = ? WHERE id = ?";
        self.ensure_connection()?;
        let found = self.all(
            "SELECT id, source_instinct_ids FROM runtime_artifacts WHERE COALESCE(owner_scope, 'unknown') = 'unknown'",
            Vec::new(),
        )?;
        let mut sweep = ArtifactSweep::default();
        for row in &found {
            let id = row.get("id").cloned().unwrap_or_default();
            let ownership = self.derive_runtime_artifact_ownership(
                &parse_id_list_or_empty(row.get("source_instinct_ids")),
                true,
            )?;
            match (&ownership.scope, ownership.owner_user_id) {
                (RuntimeArtifactOwnerScope::User, Some(owner)) => {
                    self.run(UPDATE, vec!["user".into(), owner.into(), id])?;
                    sweep.owner_recovered += 1.0;
                }
                (RuntimeArtifactOwnerScope::Public, _) => {
                    self.run(UPDATE, vec!["public".into(), Value::Null, id])?;
                    sweep.made_public += 1.0;
                }
                _ => sweep.quarantined += 1.0,
            }
        }
        Ok(sweep)
    }
}
