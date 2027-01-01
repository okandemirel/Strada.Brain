//! Indexing: one note, and the passes over all of them.

use std::collections::BTreeSet;
use std::future::ready;

use sb_contracts::AppError;
use sb_contracts::vault::symbol_extractor::symbol_extractor_interface::{
    ExtractInput, ExtractOutput,
};
use sb_contracts::vault::vault_interface::{VaultFile, VaultSyncResult, VaultWikilink};
use sb_js::JsString;
use sb_rt::{date_now, start};

use sb_codeintel::vault::symbol_extractor::index::get_extractor_for;

use crate::vault::discovery::answered;

use super::super::chunker::chunk_file;
use super::super::discovery::{is_under_unreadable, scan_indexable_files};
use super::super::hash::xxhash64_hex;
use super::super::node;
use super::super::path_policy::{IndexableFileInfo, get_indexable_file_info, is_path_gone_error};
use super::super::sqlite_vault_store::ReindexInput;
use super::super::unity_project_vault::{
    chunks_to_embed, embed_chunks, extract_lang, file_kind, first_paths, indexed_paths, sync_result,
};
use super::super::vault_core::{EXTRACT_MAX_UNITS, VaultCore, error_meta, meta, reentrancy, warn};
use super::links::{canonicalize_path, resolve_wikilinks};
use super::{ObsidianVault, canvas_writer};

/// The internal delete: the path canonicalized first. Must be inside the write lock.
pub(super) fn delete_indexed(core: &VaultCore, rel_path: &str) -> Result<bool, AppError> {
    core.delete_indexed(&canonicalize_path(rel_path))
}

/// `ObsidianVault.reindexFileInternal`. Must be called inside the write lock.
///
/// The file's row gets the real hash with the chunks. If embedding then fails, the row is
/// deleted and the error thrown, so that the next sync redoes the note.
async fn reindex_internal(vault: ObsidianVault, rel_path: String) -> Result<bool, AppError> {
    let core = &vault.0.core;
    let root = core.root_path.clone();
    let info = start(async move { get_indexable_file_info(&root, &rel_path).await }).await?;
    let (abs_path, rel_path, size, mtime_ms, lang) = match info {
        IndexableFileInfo::Refused { rel_path, .. } => return delete_indexed(core, &rel_path),
        IndexableFileInfo::Ok {
            abs_path,
            rel_path,
            size,
            mtime_ms,
            lang,
        } => (abs_path, canonicalize_path(&rel_path), size, mtime_ms, lang),
    };
    let body = match answered(node::read_utf8(&abs_path)).await {
        Ok(body) => body,
        // Only a vanished note loses its rows; a failed read leaves them.
        Err(error) if is_path_gone_error(&error) => return delete_indexed(core, &rel_path),
        Err(error) => return Err(error.into()),
    };
    let hash = xxhash64_hex(body.as_bytes());
    if core
        .store
        .get_file(&rel_path)?
        .is_some_and(|f| f.blob_hash == hash)
    {
        return Ok(false);
    }
    // The old vectors stay until the new ones are in.
    let old_ids = core.store.list_hnsw_ids_for_path(&rel_path)?;

    // Extraction comes before any write, so that its failure changes nothing.
    let content = JsString::from(body.as_str());
    let chunks = chunk_file(&rel_path, &content, lang.as_str());
    let mut extracted = ExtractOutput::default();
    if let (Some(extractor), Some(extract_lang)) = (get_extractor_for(&lang), extract_lang(&lang))
        && content.len() <= EXTRACT_MAX_UNITS
    {
        let input = ExtractInput {
            path: rel_path.clone(),
            content: content.clone(),
            lang: extract_lang,
        };
        extracted = match start(async move { extractor.extract(input).await }).await {
            Ok(out) => out,
            Err(error) => {
                warn(
                    "[obsidian-vault] symbol extraction failed; rolling back reindex",
                    Some(meta([
                        ("vaultId", core.id.as_str().into()),
                        ("path", rel_path.as_str().into()),
                        ("op", "reindexFile".into()),
                        ("err", error_meta(&error)),
                    ])),
                );
                return Err(error);
            }
        };
    }

    let written = core.store.run_reindex_txn(ReindexInput {
        path: rel_path.clone(),
        file: VaultFile {
            path: rel_path.clone(),
            blob_hash: hash,
            mtime_ms,
            size,
            kind: file_kind(&lang),
            lang,
            indexed_at: date_now(),
        },
        chunks: chunks.clone(),
        symbols: extracted.symbols,
        edges: extracted.edges,
        // The target is the authored token; `resolve_wikilinks` makes it a stored path.
        wikilinks: extracted
            .wikilinks
            .into_iter()
            .map(|w| VaultWikilink {
                from_note: canonicalize_path(&w.from_note),
                ..w
            })
            .collect(),
        frontmatter: extracted.frontmatter,
        tags: extracted.tags,
    });
    if let Err(error) = written {
        core.invalidate_edges_cache();
        return Err(AppError::new(format!(
            "reindex SQL txn failed for {rel_path}: {error}"
        )));
    }

    let mut new_ids = Vec::new();
    if core.adapter.is_semantic()
        && let Err(error) = embed_chunks(core, chunks_to_embed(&chunks), &mut new_ids).await
    {
        warn(
            "[obsidian-vault] HNSW upsert failed; rolling back new vectors",
            Some(meta([
                ("vaultId", core.id.as_str().into()),
                ("path", rel_path.as_str().into()),
                ("op", "reindexFile".into()),
                ("newVectorCount", (new_ids.len() as f64).into()),
                ("err", error_meta(&error)),
            ])),
        );
        core.remove_vectors(&new_ids);
        // No row names the old vectors any more.
        core.remove_vectors(&old_ids);
        core.store.delete_file(&rel_path)?;
        core.invalidate_edges_cache();
        return Err(error);
    }

    core.remove_vectors(&old_ids);
    core.invalidate_edges_cache();
    Ok(true)
}

/// `reindexFile`: through the write lock.
pub(super) async fn reindex_file(vault: ObsidianVault, rel_path: String) -> Result<bool, AppError> {
    let held = vault.clone();
    let run = vault
        .0
        .core
        .write_lock
        .run(move || reindex_internal(held, rel_path));
    run.await.map_err(reentrancy)?
}

#[derive(Clone)]
struct IndexPass {
    paths: Vec<String>,
    failed: usize,
}

/// Reindexes what changed and drops what is gone. Must be called inside the write lock.
/// `op` only tags the log.
async fn index_pass(vault: ObsidianVault, op: &'static str) -> Result<IndexPass, AppError> {
    let core = &vault.0.core;
    let before = indexed_paths(core)?;
    let root = core.root_path.clone();
    let scan = start(async move { scan_indexable_files(&root).await }).await;
    if !scan.unreadable.is_empty() {
        warn(
            &format!(
                "[obsidian-vault] {op} walk could not read {} path(s); their indexed notes are kept, not pruned",
                scan.unreadable.len()
            ),
            Some(meta([
                ("vaultId", core.id.as_str().into()),
                ("op", op.into()),
                ("unreadable", first_paths(&scan.unreadable)),
            ])),
        );
    }
    let mut pass = IndexPass {
        paths: Vec::new(),
        failed: scan.unreadable.len(),
    };
    for file in &scan.files {
        // `dispose()` waits for the first pass: stop at the next note.
        if core.disposed.get() {
            return Ok(pass);
        }
        match start(reindex_internal(vault.clone(), file.path.clone())).await {
            Ok(true) => pass.paths.push(file.path.clone()),
            Ok(false) => {}
            // One file's failure does not poison the pass.
            Err(error) => {
                pass.failed += 1;
                warn(
                    &format!("[obsidian-vault] reindex failed during {op}"),
                    Some(meta([
                        ("vaultId", core.id.as_str().into()),
                        ("path", file.path.as_str().into()),
                        ("op", op.into()),
                        ("err", error_meta(&error)),
                    ])),
                );
            }
        }
    }
    if core.disposed.get() {
        return Ok(pass);
    }
    let present: BTreeSet<&str> = scan.files.iter().map(|f| f.path.as_str()).collect();
    for path in &before {
        if present.contains(path.as_str()) || is_under_unreadable(path, &scan.unreadable) {
            continue;
        }
        if delete_indexed(core, path)? {
            pass.paths.push(path.clone());
        }
    }
    Ok(pass)
}

async fn full_index_locked(vault: ObsidianVault) -> Result<(), AppError> {
    let core = &vault.0.core;
    let pass = start(index_pass(vault.clone(), "fullIndex")).await?;
    if core.disposed.get() {
        return Ok(());
    }
    start(ready(resolve_wikilinks(core))).await?;
    let canvas = start(canvas_writer::regenerate(vault.clone())).await?;
    vault.0.canvas_dirty.set(!canvas.ok);
    if !pass.paths.is_empty() {
        core.updates.emit(&core.id, pass.paths);
    }
    Ok(())
}

pub(super) async fn full_index(vault: ObsidianVault) -> Result<(), AppError> {
    let held = vault.clone();
    let run = vault.0.core.write_lock.run(move || full_index_locked(held));
    run.await.map_err(reentrancy)?
}

/// `reindexChangedInternal`.
async fn reindex_changed(vault: ObsidianVault) -> Result<IndexPass, AppError> {
    start(index_pass(vault, "sync")).await
}

async fn sync_locked(vault: ObsidianVault) -> Result<VaultSyncResult, AppError> {
    let core = &vault.0.core;
    let started = date_now();
    let pass = start(reindex_changed(vault.clone())).await?;
    let count = pass.paths.len();
    let mut canvas = None;
    // Also when a canvas write failed before, so that it heals without an edit.
    if count > 0 || vault.0.canvas_dirty.get() {
        start(ready(resolve_wikilinks(core))).await?;
        let status = start(canvas_writer::regenerate(vault.clone())).await?;
        if status.ok {
            vault.0.canvas_dirty.set(false);
        } else {
            vault.0.canvas_dirty.set(true);
            let mut entries = sb_log::Meta::new();
            entries.insert("vaultId", core.id.as_str());
            entries.insert("op", "sync");
            if let Some(error) = &status.error {
                entries.insert("error", error.as_str());
            }
            warn("[obsidian-vault] sync: canvas regen failed", Some(entries));
        }
        canvas = Some(status);
        if count > 0 {
            core.updates.emit(&core.id, pass.paths);
        }
    }
    Ok(VaultSyncResult {
        canvas,
        ..sync_result(count, pass.failed, started)
    })
}

pub(super) async fn sync(vault: ObsidianVault) -> Result<VaultSyncResult, AppError> {
    let held = vault.clone();
    let run = vault.0.core.write_lock.run(move || sync_locked(held));
    run.await.map_err(reentrancy)?
}
