//! Files and chunks.

use sb_contracts::vault::vault_interface::{VaultChunk, VaultFile, VaultFileKind, VaultFileLang};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_sqlite::DbError;

use super::super::error::VaultError;
use super::{Session, SqliteVaultStore, Stmt, fts_index, number, object, text};

fn map_file(row: &Object) -> VaultFile {
    VaultFile {
        path: text(row, "path"),
        blob_hash: text(row, "blob_hash"),
        mtime_ms: number(row, "mtime_ms"),
        size: number(row, "size"),
        lang: VaultFileLang::from(text(row, "lang").as_str()),
        kind: VaultFileKind::from(text(row, "kind").as_str()),
        indexed_at: number(row, "indexed_at"),
    }
}

pub(super) fn upsert_file(session: &Session<'_>, f: &VaultFile) -> Result<(), DbError> {
    session.run_named(
        Stmt::UpsertFile,
        &object([
            ("path", Value::from(f.path.as_str())),
            ("blobHash", Value::from(f.blob_hash.as_str())),
            ("mtimeMs", Value::Number(f.mtime_ms)),
            ("size", Value::Number(f.size)),
            ("lang", Value::from(f.lang.as_str())),
            ("kind", Value::from(f.kind.as_str())),
            ("indexedAt", Value::Number(f.indexed_at)),
        ]),
    )?;
    Ok(())
}

/// The chunk and its place in the index.
pub(super) fn write_chunk(session: &Session<'_>, c: &VaultChunk) -> Result<(), DbError> {
    session.run_named(
        Stmt::UpsertChunk,
        &object([
            ("chunkId", Value::from(c.chunk_id.as_str())),
            ("path", Value::from(c.path.as_str())),
            ("startLine", Value::Number(c.start_line)),
            ("endLine", Value::Number(c.end_line)),
            ("content", Value::String(c.content.clone())),
            ("tokenCount", Value::Number(c.token_count)),
        ]),
    )?;
    let id = Value::from(c.chunk_id.as_str());
    session.run(Stmt::DeleteFtsById, std::slice::from_ref(&id))?;
    session.run(
        Stmt::InsertFts,
        &[
            Value::String(fts_index::fts_text(&c.content)),
            id,
            Value::from(c.path.as_str()),
        ],
    )?;
    Ok(())
}

impl SqliteVaultStore {
    pub fn upsert_file(&self, f: &VaultFile) -> Result<(), VaultError> {
        let f = f.clone();
        self.require(Stmt::UpsertFile, "run")?
            .with(move |s| upsert_file(s, &f))
    }

    pub fn get_file(&self, path: &str) -> Result<Option<VaultFile>, VaultError> {
        let path = Value::from(path);
        let row = self
            .require(Stmt::GetFile, "get")?
            .with(move |s| s.get(Stmt::GetFile, &[path]))?;
        Ok(row.map(|r| map_file(&r)))
    }

    /// `listFiles(filter)`: by path; an empty list of languages filters nothing.
    pub fn list_files(
        &self,
        langs: Option<&[VaultFileLang]>,
    ) -> Result<Vec<VaultFile>, VaultError> {
        let langs: Vec<Value> = langs
            .unwrap_or_default()
            .iter()
            .map(|l| Value::from(l.as_str()))
            .collect();
        if langs.is_empty() {
            self.require(Stmt::ListFilesAll, "all")?;
        }
        let rows = self.with(move |s| {
            if langs.is_empty() {
                return s.all(Stmt::ListFilesAll, &[]);
            }
            let places = vec!["?"; langs.len()].join(",");
            let sql = format!("SELECT * FROM vault_files WHERE lang IN ({places}) ORDER BY path");
            sb_sqlite::all(s.connection, &sql, &langs)
        })?;
        Ok(rows.iter().map(map_file).collect())
    }

    pub fn upsert_chunk(&self, c: &VaultChunk) -> Result<(), VaultError> {
        let c = c.clone();
        self.with(move |s| s.transaction(|| write_chunk(s, &c)))
    }

    pub fn get_chunk(&self, chunk_id: &str) -> Result<Option<VaultChunk>, VaultError> {
        let id = Value::from(chunk_id);
        let row = self
            .require(Stmt::GetChunk, "get")?
            .with(move |s| s.get(Stmt::GetChunk, &[id]))?;
        Ok(row.map(|row| VaultChunk {
            chunk_id: text(&row, "chunk_id"),
            path: text(&row, "path"),
            start_line: number(&row, "start_line"),
            end_line: number(&row, "end_line"),
            content: match row.get("content") {
                Some(Value::String(s)) => s.clone(),
                _ => JsString::from(text(&row, "content").as_str()),
            },
            token_count: number(&row, "token_count"),
        }))
    }

    pub fn chunk_count(&self) -> Result<f64, VaultError> {
        let row = self
            .require(Stmt::ChunkCount, "get")?
            .with(|s| s.get(Stmt::ChunkCount, &[]))?;
        Ok(row.map_or(0.0, |r| number(&r, "n")))
    }

    pub fn symbol_count(&self) -> Result<f64, VaultError> {
        let row = self.with(|s| {
            sb_sqlite::get(s.connection, "SELECT COUNT(*) AS n FROM vault_symbols", &[])
        })?;
        Ok(row.map_or(0.0, |r| number(&r, "n")))
    }
}
