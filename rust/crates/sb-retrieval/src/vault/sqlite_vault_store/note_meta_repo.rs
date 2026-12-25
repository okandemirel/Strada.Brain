//! Wikilinks, frontmatter and tags.

use sb_contracts::vault::vault_interface::VaultWikilink;
use sb_js::json::{Object, Value};
use sb_sqlite::DbError;

use super::super::error::VaultError;
use super::{Session, SqliteVaultStore, Stmt, number, object, optional_text, text};

fn map_wikilink(row: &Object) -> VaultWikilink {
    VaultWikilink {
        from_note: text(row, "from_note"),
        target: text(row, "target"),
        resolved: number(row, "resolved") == 1.0,
        original_target: Some(optional_text(row, "original_target")),
    }
}

pub(super) fn write_wikilink(session: &Session<'_>, w: &VaultWikilink) -> Result<(), DbError> {
    session.run_named(
        Stmt::UpsertWikilink,
        &object([
            ("fromNote", Value::from(w.from_note.as_str())),
            ("target", Value::from(w.target.as_str())),
            (
                "resolved",
                Value::Number(if w.resolved { 1.0 } else { 0.0 }),
            ),
        ]),
    )?;
    Ok(())
}

pub(super) fn write_frontmatter(
    session: &Session<'_>,
    path: &str,
    key: Value,
    value: Value,
) -> Result<(), DbError> {
    session.run_named(
        Stmt::UpsertFrontmatter,
        &object([("path", Value::from(path)), ("key", key), ("value", value)]),
    )?;
    Ok(())
}

pub(super) fn write_tag(session: &Session<'_>, path: &str, tag: &str) -> Result<(), DbError> {
    session.run_named(
        Stmt::UpsertTag,
        &object([("path", Value::from(path)), ("tag", Value::from(tag))]),
    )?;
    Ok(())
}

impl SqliteVaultStore {
    pub fn list_wikilinks(&self) -> Result<Vec<VaultWikilink>, VaultError> {
        let rows = self
            .require(Stmt::ListWikilinksAll, "all")?
            .with(|s| s.all(Stmt::ListWikilinksAll, &[]))?;
        Ok(rows.iter().map(map_wikilink).collect())
    }

    pub fn list_wikilinks_to(&self, target: &str) -> Result<Vec<VaultWikilink>, VaultError> {
        let target = Value::from(target);
        let rows = self
            .require(Stmt::ListWikilinksTo, "all")?
            .with(move |s| s.all(Stmt::ListWikilinksTo, &[target]))?;
        Ok(rows.iter().map(map_wikilink).collect())
    }

    /// Moves a row to the resolved path and keeps the authored token beside it.
    pub fn update_wikilink_target(
        &self,
        from_note: &str,
        old_target: &str,
        new_target: &str,
        original_token: &str,
    ) -> Result<(), VaultError> {
        let old = [Value::from(from_note), Value::from(old_target)];
        let new = object([
            ("fromNote", Value::from(from_note)),
            ("target", Value::from(new_target)),
            ("originalTarget", Value::from(original_token)),
        ]);
        self.with(move |s| {
            s.transaction(|| {
                s.run(Stmt::DeleteWikilink, &old)?;
                s.run_named(Stmt::UpsertWikilinkResolved, &new)?;
                Ok(())
            })
        })
    }

    pub fn upsert_frontmatter(&self, path: &str, key: &str, value: &str) -> Result<(), VaultError> {
        let (path, key, value) = (path.to_owned(), Value::from(key), Value::from(value));
        self.require(Stmt::UpsertFrontmatter, "run")?
            .with(move |s| write_frontmatter(s, &path, key, value))
    }

    pub fn delete_frontmatter_by_path(&self, path: &str) -> Result<(), VaultError> {
        let path = Value::from(path);
        self.require(Stmt::DeleteFrontmatterByPath, "run")?
            .with(move |s| s.run(Stmt::DeleteFrontmatterByPath, &[path]).map(|_| ()))
    }

    /// An object, with its keys in the order JavaScript gives them.
    pub fn list_frontmatter_by_path(&self, path: &str) -> Result<Object, VaultError> {
        let path = Value::from(path);
        let rows = self
            .require(Stmt::ListFrontmatterByPath, "all")?
            .with(move |s| s.all(Stmt::ListFrontmatterByPath, &[path]))?;
        let mut out = Object::new();
        for row in &rows {
            let key = text(row, "key");
            // `out['__proto__'] = value` sets the prototype, and a string sets nothing.
            if key != "__proto__" {
                out.insert(key.as_str(), row.get("value").cloned().unwrap_or_default());
            }
        }
        Ok(out)
    }

    pub fn upsert_tag(&self, path: &str, tag: &str) -> Result<(), VaultError> {
        let (path, tag) = (path.to_owned(), tag.to_owned());
        self.require(Stmt::UpsertTag, "run")?
            .with(move |s| write_tag(s, &path, &tag))
    }

    pub fn delete_tags_by_path(&self, path: &str) -> Result<(), VaultError> {
        let path = Value::from(path);
        self.require(Stmt::DeleteTagsByPath, "run")?
            .with(move |s| s.run(Stmt::DeleteTagsByPath, &[path]).map(|_| ()))
    }

    pub fn list_tags_by_path(&self, path: &str) -> Result<Vec<String>, VaultError> {
        let path = Value::from(path);
        let rows = self
            .require(Stmt::ListTagsByPath, "all")?
            .with(move |s| s.all(Stmt::ListTagsByPath, &[path]))?;
        Ok(rows.iter().map(|r| text(r, "tag")).collect())
    }

    pub fn find_paths_by_tag(&self, tag: &str) -> Result<Vec<String>, VaultError> {
        let tag = Value::from(tag);
        let rows = self
            .require(Stmt::FindPathsByTag, "all")?
            .with(move |s| s.all(Stmt::FindPathsByTag, &[tag]))?;
        Ok(rows.iter().map(|r| text(r, "path")).collect())
    }
}
