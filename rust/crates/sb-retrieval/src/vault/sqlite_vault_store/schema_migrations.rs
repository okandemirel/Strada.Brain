//! `migrate()`: the schema, the additive columns, the prepared statements and the two
//! backfills.

use std::sync::atomic::Ordering;

use sb_js::json::Value;
use sb_js::{Regex, trim};
use sb_sqlite::DbError;

use super::super::error::VaultError;
use super::{Session, SqliteVaultStore, Stmt, fts_index, symbol_graph_repo, text};

const SCHEMA: &str = include_str!("schema.sql");

/// Statement by statement: comments out, cut at a `;` that ends a line.
fn apply_ddl(session: &Session<'_>, ddl: &str) -> Result<(), DbError> {
    let pattern = |e: sb_js::JsError| DbError::Error(e.to_string());
    let cleaned = Regex::new(r"--[^\n]*", "g")
        .and_then(|mut r| r.replace(ddl, ""))
        .map_err(pattern)?;
    let statements = Regex::new(r";\s*(?=\n|$)", "")
        .and_then(|r| r.split(&cleaned))
        .map_err(pattern)?;
    for statement in statements.iter().flatten() {
        let statement = trim(statement);
        if !statement.is_empty() {
            sb_sqlite::run(session.connection, statement, &[])?;
        }
    }
    Ok(())
}

fn has_column(session: &Session<'_>, table_info: &str, name: &str) -> Result<bool, DbError> {
    let columns = sb_sqlite::all(session.connection, table_info, &[])?;
    Ok(columns.iter().any(|c| text(c, "name") == name))
}

fn exec(session: &Session<'_>, sql: &str) -> Result<(), DbError> {
    sb_sqlite::run(session.connection, sql, &[]).map(|_| ())
}

fn migrate(session: &Session<'_>) -> Result<(), DbError> {
    apply_ddl(session, SCHEMA)?;
    // `schema.sql` adds no column to a table that is already there.
    if !has_column(
        session,
        "PRAGMA table_info(vault_wikilinks)",
        "original_target",
    )? {
        exec(
            session,
            "ALTER TABLE vault_wikilinks ADD COLUMN original_target TEXT",
        )?;
    }
    const EDGES: &str = "PRAGMA table_info(vault_edges)";
    let columns = sb_sqlite::all(session.connection, EDGES, &[])?;
    let has = |name: &str| columns.iter().any(|c| text(c, "name") == name);
    for name in ["to_name", "resolved_to", "resolution"] {
        if !has(name) {
            exec(
                session,
                &format!("ALTER TABLE vault_edges ADD COLUMN {name} TEXT"),
            )?;
        }
    }
    exec(
        session,
        "CREATE INDEX IF NOT EXISTS idx_edges_to_name ON vault_edges(to_name)",
    )?;
    exec(
        session,
        "CREATE INDEX IF NOT EXISTS idx_edges_resolved_to ON vault_edges(resolved_to)",
    )?;
    for (at, which) in ALL.iter().enumerate() {
        sb_sqlite::check(session.connection, sql(*which))?;
        // A second `migrate` replaces the statements one by one, so the count never drops.
        session.prepared.fetch_max(at + 1, Ordering::Relaxed);
    }
    fts_index::rebuild_fts_if_stale(session)?;
    symbol_graph_repo::link_legacy_edges_if_stale(session)
}

impl SqliteVaultStore {
    pub fn migrate(&self) -> Result<(), VaultError> {
        self.with(migrate)
    }

    /// `getMeta`.
    pub fn get_meta(&self, key: &str) -> Result<Option<String>, VaultError> {
        let key = key.to_owned();
        self.with(move |s| get_meta(s, &key))
    }
}

pub(super) fn get_meta(session: &Session<'_>, key: &str) -> Result<Option<String>, DbError> {
    let row = sb_sqlite::get(
        session.connection,
        "SELECT value FROM vault_meta WHERE key = ?",
        &[Value::from(key)],
    )?;
    Ok(row.and_then(|r| super::optional_text(&r, "value")))
}

pub(super) const SET_META: &str = "INSERT INTO vault_meta(key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value";

const ALL: [Stmt; 39] = [
    Stmt::UpsertFile,
    Stmt::GetFile,
    Stmt::ListFilesAll,
    Stmt::DeleteFts,
    Stmt::DeleteChunksByPath,
    Stmt::DeleteFile,
    Stmt::UpsertChunk,
    Stmt::DeleteFtsById,
    Stmt::InsertFts,
    Stmt::GetChunk,
    Stmt::ChunkCount,
    Stmt::SearchFts,
    Stmt::UpsertSymbol,
    Stmt::ListSymbolsByPath,
    Stmt::FindSymbolsByName,
    Stmt::DeleteSymbolsByPath,
    Stmt::UpsertEdge,
    Stmt::FindCallers,
    Stmt::ListEdgesAll,
    Stmt::DeleteEdgesByPath,
    Stmt::SymbolNamesByPath,
    Stmt::SymbolIdsNamed,
    Stmt::LinkEdgesByName,
    Stmt::UnlinkEdgesByName,
    Stmt::UpsertWikilink,
    Stmt::UpsertWikilinkResolved,
    Stmt::ListWikilinksAll,
    Stmt::ListWikilinksTo,
    Stmt::DeleteWikilink,
    Stmt::DeleteWikilinksFromNote,
    Stmt::UpsertEmbedding,
    Stmt::ListHnswIdsForPath,
    Stmt::UpsertFrontmatter,
    Stmt::DeleteFrontmatterByPath,
    Stmt::ListFrontmatterByPath,
    Stmt::UpsertTag,
    Stmt::DeleteTagsByPath,
    Stmt::ListTagsByPath,
    Stmt::FindPathsByTag,
];

pub(super) const fn sql(which: Stmt) -> &'static str {
    match which {
        Stmt::UpsertFile => {
            "
      INSERT INTO vault_files (path, blob_hash, mtime_ms, size, lang, kind, indexed_at)
      VALUES (@path, @blobHash, @mtimeMs, @size, @lang, @kind, @indexedAt)
      ON CONFLICT(path) DO UPDATE SET
        blob_hash=excluded.blob_hash,
        mtime_ms=excluded.mtime_ms,
        size=excluded.size,
        lang=excluded.lang,
        kind=excluded.kind,
        indexed_at=excluded.indexed_at
    "
        }
        Stmt::GetFile => "SELECT * FROM vault_files WHERE path = ?",
        Stmt::ListFilesAll => "SELECT * FROM vault_files ORDER BY path",
        Stmt::DeleteFts | Stmt::DeleteFtsById => "DELETE FROM vault_chunks_fts WHERE chunk_id = ?",
        Stmt::DeleteChunksByPath => "SELECT chunk_id FROM vault_chunks WHERE path = ?",
        Stmt::DeleteFile => "DELETE FROM vault_files WHERE path = ?",
        Stmt::UpsertChunk => {
            "
      INSERT INTO vault_chunks (chunk_id, path, start_line, end_line, content, token_count)
      VALUES (@chunkId, @path, @startLine, @endLine, @content, @tokenCount)
      ON CONFLICT(chunk_id) DO UPDATE SET
        start_line=excluded.start_line,
        end_line=excluded.end_line,
        content=excluded.content,
        token_count=excluded.token_count
    "
        }
        Stmt::InsertFts => {
            "INSERT INTO vault_chunks_fts (content, chunk_id, path) VALUES (?, ?, ?)"
        }
        Stmt::GetChunk => "SELECT * FROM vault_chunks WHERE chunk_id = ?",
        Stmt::ChunkCount => "SELECT COUNT(*) AS n FROM vault_chunks",
        Stmt::SearchFts => {
            "
      SELECT chunk_id, bm25(vault_chunks_fts) AS raw
      FROM vault_chunks_fts
      WHERE vault_chunks_fts MATCH ?
      ORDER BY raw
      LIMIT ?
    "
        }
        Stmt::UpsertSymbol => {
            "
      INSERT INTO vault_symbols (symbol_id, path, kind, name, display, start_line, end_line, doc)
      VALUES (@symbolId, @path, @kind, @name, @display, @startLine, @endLine, @doc)
      ON CONFLICT(symbol_id) DO UPDATE SET
        path=excluded.path, kind=excluded.kind, name=excluded.name, display=excluded.display,
        start_line=excluded.start_line, end_line=excluded.end_line, doc=excluded.doc
    "
        }
        Stmt::ListSymbolsByPath => "SELECT * FROM vault_symbols WHERE path = ? ORDER BY start_line",
        Stmt::FindSymbolsByName => {
            "SELECT * FROM vault_symbols WHERE name = ? ORDER BY path LIMIT ?"
        }
        Stmt::DeleteSymbolsByPath => "DELETE FROM vault_symbols WHERE path = ?",
        Stmt::UpsertEdge => {
            "
      INSERT INTO vault_edges (from_symbol, to_symbol, kind, at_line, to_name, resolution)
      VALUES (@fromSymbol, @toSymbol, @kind, @atLine, @toName, @resolution)
      ON CONFLICT(from_symbol, to_symbol, kind, at_line) DO NOTHING
    "
        }
        Stmt::FindCallers => "SELECT * FROM vault_edges WHERE resolved_to = ? OR to_symbol = ?",
        Stmt::ListEdgesAll => "SELECT * FROM vault_edges",
        Stmt::DeleteEdgesByPath => {
            "
      DELETE FROM vault_edges
      WHERE from_symbol IN (SELECT symbol_id FROM vault_symbols WHERE path = ?)
         OR to_symbol   IN (SELECT symbol_id FROM vault_symbols WHERE path = ?)
    "
        }
        Stmt::SymbolNamesByPath => "SELECT DISTINCT name FROM vault_symbols WHERE path = ?",
        Stmt::SymbolIdsNamed => "SELECT symbol_id FROM vault_symbols WHERE name = ? LIMIT 2",
        Stmt::LinkEdgesByName => {
            "UPDATE vault_edges SET resolved_to = ?, resolution = 'heuristic' WHERE to_name = ?"
        }
        Stmt::UnlinkEdgesByName => {
            "UPDATE vault_edges SET resolved_to = NULL, resolution = NULL WHERE to_name = ? AND resolved_to IS NOT NULL"
        }
        Stmt::UpsertWikilink => {
            "
      INSERT INTO vault_wikilinks (from_note, target, resolved)
      VALUES (@fromNote, @target, @resolved)
      ON CONFLICT(from_note, target) DO UPDATE SET resolved = excluded.resolved
    "
        }
        // A row under the resolved path keeps the token the author wrote.
        Stmt::UpsertWikilinkResolved => {
            "
      INSERT INTO vault_wikilinks (from_note, target, original_target, resolved)
      VALUES (@fromNote, @target, @originalTarget, 1)
      ON CONFLICT(from_note, target) DO UPDATE SET
        original_target = COALESCE(vault_wikilinks.original_target, excluded.original_target),
        resolved = 1
    "
        }
        Stmt::ListWikilinksAll => "SELECT * FROM vault_wikilinks",
        Stmt::ListWikilinksTo => "SELECT * FROM vault_wikilinks WHERE target = ?",
        Stmt::DeleteWikilink => "DELETE FROM vault_wikilinks WHERE from_note = ? AND target = ?",
        Stmt::DeleteWikilinksFromNote => "DELETE FROM vault_wikilinks WHERE from_note = ?",
        Stmt::UpsertEmbedding => {
            "
      INSERT INTO vault_embeddings (chunk_id, hnsw_id, dim, model)
      VALUES (@chunkId, @hnswId, @dim, @model)
      ON CONFLICT(chunk_id) DO UPDATE SET
        hnsw_id=excluded.hnsw_id,
        dim=excluded.dim,
        model=excluded.model
    "
        }
        Stmt::ListHnswIdsForPath => {
            "
      SELECT hnsw_id FROM vault_embeddings
      WHERE chunk_id IN (SELECT chunk_id FROM vault_chunks WHERE path = ?)
    "
        }
        Stmt::UpsertFrontmatter => {
            "
      INSERT INTO vault_frontmatter (path, key, value)
      VALUES (@path, @key, @value)
      ON CONFLICT(path, key) DO UPDATE SET value = excluded.value
    "
        }
        Stmt::DeleteFrontmatterByPath => "DELETE FROM vault_frontmatter WHERE path = ?",
        Stmt::ListFrontmatterByPath => "SELECT key, value FROM vault_frontmatter WHERE path = ?",
        Stmt::UpsertTag => {
            "
      INSERT INTO vault_tags (path, tag)
      VALUES (@path, @tag)
      ON CONFLICT(path, tag) DO NOTHING
    "
        }
        Stmt::DeleteTagsByPath => "DELETE FROM vault_tags WHERE path = ?",
        Stmt::ListTagsByPath => "SELECT tag FROM vault_tags WHERE path = ?",
        Stmt::FindPathsByTag => "SELECT path FROM vault_tags WHERE tag = ?",
    }
}
