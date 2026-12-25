//! The writes of one file's reindex, and of its removal, each in one transaction.

use hashlink::LinkedHashSet;
use sb_contracts::vault::vault_interface::{
    VaultChunk, VaultEdge, VaultFile, VaultSymbol, VaultWikilink,
};
use sb_js::json::{Object, Value};
use sb_sqlite::DbError;

use super::super::error::VaultError;
use super::symbol_graph_repo::{relink_name, symbol_names_for_path, write_edge, write_symbol};
use super::{Session, SqliteVaultStore, Stmt, file_chunk_repo, note_meta_repo, text};

/// The input of [`SqliteVaultStore::run_reindex_txn`].
#[derive(Clone, Debug)]
pub struct ReindexInput {
    pub path: String,
    pub file: VaultFile,
    pub chunks: Vec<VaultChunk>,
    pub symbols: Vec<VaultSymbol>,
    pub edges: Vec<VaultEdge>,
    pub wikilinks: Vec<VaultWikilink>,
    /// `null` leaves it unwritten.
    pub frontmatter: Option<Object>,
    pub tags: Option<Vec<String>>,
}

/// The file's edges, symbols, links, chunks and row. Edges have no foreign key on their target,
/// so those that leave or reach the file's symbols go before the symbols do.
fn drop_file(session: &Session<'_>, path: &str) -> Result<(), DbError> {
    let path = Value::from(path);
    session.run(Stmt::DeleteEdgesByPath, &[path.clone(), path.clone()])?;
    session.run(Stmt::DeleteSymbolsByPath, std::slice::from_ref(&path))?;
    session.run(Stmt::DeleteWikilinksFromNote, std::slice::from_ref(&path))?;
    let chunks = session.all(Stmt::DeleteChunksByPath, std::slice::from_ref(&path))?;
    for chunk in &chunks {
        let id = Value::from(text(chunk, "chunk_id").as_str());
        session.run(Stmt::DeleteFts, &[id])?;
    }
    session.run(Stmt::DeleteFile, &[path])?;
    Ok(())
}

fn reindex(session: &Session<'_>, input: &ReindexInput) -> Result<(), DbError> {
    // Names to link again once this lands: those the file defined, those it defines now and
    // those its new edges name, so that the order files are indexed in does not matter.
    let mut relink: LinkedHashSet<String> = LinkedHashSet::new();
    let add = |set: &mut LinkedHashSet<String>, name: String| {
        if !set.contains(&name) {
            set.insert(name);
        }
    };
    for name in symbol_names_for_path(session, &input.path)? {
        add(&mut relink, name);
    }
    for symbol in &input.symbols {
        add(&mut relink, symbol.name.clone());
    }
    drop_file(session, &input.path)?;
    file_chunk_repo::upsert_file(session, &input.file)?;
    for chunk in &input.chunks {
        file_chunk_repo::write_chunk(session, chunk)?;
    }
    for symbol in &input.symbols {
        write_symbol(session, symbol)?;
    }
    for edge in &input.edges {
        if let Some(name) = write_edge(session, edge)? {
            add(&mut relink, name);
        }
    }
    for wikilink in &input.wikilinks {
        note_meta_repo::write_wikilink(session, wikilink)?;
    }
    for name in &relink {
        relink_name(session, name)?;
    }
    if let Some(frontmatter) = &input.frontmatter {
        session.run(
            Stmt::DeleteFrontmatterByPath,
            &[Value::from(input.path.as_str())],
        )?;
        for (key, value) in frontmatter.iter() {
            note_meta_repo::write_frontmatter(
                session,
                &input.path,
                Value::String(key.clone()),
                value.clone(),
            )?;
        }
    }
    if let Some(tags) = &input.tags {
        session.run(Stmt::DeleteTagsByPath, &[Value::from(input.path.as_str())])?;
        for tag in tags {
            note_meta_repo::write_tag(session, &input.path, tag)?;
        }
    }
    Ok(())
}

impl SqliteVaultStore {
    pub fn delete_file(&self, path: &str) -> Result<(), VaultError> {
        let path = path.to_owned();
        self.with(move |s| {
            s.transaction(|| {
                // Edges of other files that were linked to these names fall back.
                let gone = symbol_names_for_path(s, &path)?;
                drop_file(s, &path)?;
                for name in &gone {
                    relink_name(s, name)?;
                }
                Ok(())
            })
        })
    }

    /// Everything a reindex writes, so that a failure in the middle leaves the old rows. The
    /// vectors are not in it. The error is the message the original answers with.
    pub fn run_reindex_txn(&self, input: ReindexInput) -> Result<(), String> {
        self.with(move |s| s.transaction(|| reindex(s, &input)))
            .map_err(|error| error.to_string())
    }
}
