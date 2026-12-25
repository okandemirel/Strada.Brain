//! Which vector a chunk has, and whether the index is built with vectors at all.

use sb_js::json::Value;

use super::super::error::VaultError;
use super::schema_migrations::{SET_META, get_meta};
use super::{SqliteVaultStore, Stmt, number, object};

/// What [`SqliteVaultStore::reconcile_embedding_mode`] found and did.
#[derive(Clone, Debug, PartialEq)]
pub struct Reconciled {
    pub previous: Option<String>,
    pub reset_files: f64,
}

impl SqliteVaultStore {
    /// Records `semantic` or `lexical`. Going from lexical to semantic clears every file's hash,
    /// so that the next pass embeds them.
    pub fn reconcile_embedding_mode(&self, semantic: bool) -> Result<Reconciled, VaultError> {
        self.with(move |s| {
            let mode = if semantic { "semantic" } else { "lexical" };
            let previous = get_meta(s, "embedding_mode")?;
            let mut reset_files = 0.0;
            s.transaction(|| {
                if previous.as_deref() == Some("lexical") && semantic {
                    reset_files =
                        sb_sqlite::run(s.connection, "UPDATE vault_files SET blob_hash = ''", &[])?
                            as f64;
                }
                sb_sqlite::run(
                    s.connection,
                    SET_META,
                    &[Value::from("embedding_mode"), Value::from(mode)],
                )?;
                Ok(())
            })?;
            Ok(Reconciled {
                previous,
                reset_files,
            })
        })
    }

    pub fn upsert_embedding(
        &self,
        chunk_id: &str,
        hnsw_id: f64,
        dim: f64,
        model: &str,
    ) -> Result<(), VaultError> {
        let params = object([
            ("chunkId", Value::from(chunk_id)),
            ("hnswId", Value::Number(hnsw_id)),
            ("dim", Value::Number(dim)),
            ("model", Value::from(model)),
        ]);
        self.require(Stmt::UpsertEmbedding, "run")?
            .with(move |s| s.run_named(Stmt::UpsertEmbedding, &params).map(|_| ()))
    }

    pub fn list_hnsw_ids_for_path(&self, path: &str) -> Result<Vec<f64>, VaultError> {
        let path = Value::from(path);
        let rows = self
            .require(Stmt::ListHnswIdsForPath, "all")?
            .with(move |s| s.all(Stmt::ListHnswIdsForPath, &[path]))?;
        Ok(rows.iter().map(|r| number(r, "hnsw_id")).collect())
    }
}
