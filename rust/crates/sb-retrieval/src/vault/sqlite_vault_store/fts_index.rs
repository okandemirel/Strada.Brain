//! The text written into the FTS5 index, its search and its rebuild.

use sb_js::JsString;
use sb_js::json::Value;
use sb_sqlite::DbError;

use super::super::error::VaultError;
use super::{Session, SqliteVaultStore, Stmt, number, text};

fn lower(unit: u16) -> bool {
    u8::try_from(unit).is_ok_and(|b| b.is_ascii_lowercase())
}

fn upper(unit: u16) -> bool {
    u8::try_from(unit).is_ok_and(|b| b.is_ascii_uppercase())
}

fn digit(unit: u16) -> bool {
    u8::try_from(unit).is_ok_and(|b| b.is_ascii_digit())
}

/// The content, followed by a copy with its camelCase and PascalCase identifiers split into
/// words: the tokenizer cuts only at characters that are no letter or digit. Content with no
/// compound identifier stays as it is.
pub fn fts_text(content: &JsString) -> JsString {
    let units = content.units();
    let space = u16::from(b' ');
    // `HTTPServer` -> `HTTP Server`: before the last capital of a run that a word follows.
    let mut acronyms = Vec::with_capacity(units.len());
    for (at, &unit) in units.iter().enumerate() {
        let after_capital = at > 0 && units.get(at - 1).is_some_and(|u| upper(*u));
        if after_capital && upper(unit) && units.get(at + 1).is_some_and(|u| lower(*u)) {
            acronyms.push(space);
        }
        acronyms.push(unit);
    }
    let mut split = Vec::with_capacity(acronyms.len());
    let mut previous = None;
    for &unit in &acronyms {
        if upper(unit) && previous.is_some_and(|p| lower(p) || digit(p)) {
            split.push(space);
        }
        split.push(unit);
        previous = Some(unit);
    }
    if split == units {
        return content.clone();
    }
    let mut out = units.to_vec();
    out.push(u16::from(b'\n'));
    out.extend(split);
    JsString::from_units(out)
}

/// One hit of [`SqliteVaultStore::search_fts`]; a higher score is more relevant.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchHit {
    pub chunk_id: String,
    pub score: f64,
}

/// Rebuilds the index from the stored chunks when the text written into it has changed shape.
pub(super) fn rebuild_fts_if_stale(session: &Session<'_>) -> Result<(), DbError> {
    const FTS_TEXT_VERSION: f64 = 1.0;
    let connection = session.connection;
    let current = sb_sqlite::get(connection, "PRAGMA user_version", &[])?
        .map_or(f64::NAN, |row| number(&row, "user_version"));
    if current >= FTS_TEXT_VERSION {
        return Ok(());
    }
    let count = sb_sqlite::get(connection, "SELECT COUNT(*) AS n FROM vault_chunks", &[])?
        .map_or(0.0, |row| number(&row, "n"));
    if count > 0.0 {
        session.transaction(|| {
            sb_sqlite::run(connection, "DELETE FROM vault_chunks_fts", &[])?;
            let rows = sb_sqlite::all(
                connection,
                "SELECT chunk_id, path, content FROM vault_chunks",
                &[],
            )?;
            for row in &rows {
                let content = match row.get("content") {
                    Some(Value::String(s)) => s.clone(),
                    _ => JsString::from(text(row, "content").as_str()),
                };
                session.run(
                    Stmt::InsertFts,
                    &[
                        Value::String(fts_text(&content)),
                        row.get("chunk_id").cloned().unwrap_or_default(),
                        row.get("path").cloned().unwrap_or_default(),
                    ],
                )?;
            }
            Ok(())
        })?;
    }
    sb_sqlite::run(connection, "PRAGMA user_version = 1", &[])?;
    Ok(())
}

impl SqliteVaultStore {
    /// `searchFts`: BM25, negated so that callers sort descending. A query FTS5 refuses, and any
    /// other failure, gives no hits.
    pub fn search_fts(&self, query: &JsString, top_k: f64) -> Vec<SearchHit> {
        let query = Value::String(query.clone());
        self.with(move |s| s.all(Stmt::SearchFts, &[query, Value::Number(top_k)]))
            .map_or_else(
                |_: VaultError| Vec::new(),
                |rows| {
                    rows.iter()
                        .map(|row| SearchHit {
                            chunk_id: text(row, "chunk_id"),
                            score: -number(row, "raw"),
                        })
                        .collect()
                },
            )
    }
}
