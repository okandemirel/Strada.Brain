//! One file brought into the store and the vector index.

use std::future::ready;

use sb_contracts::AppError;
use sb_contracts::vault::symbol_extractor::symbol_extractor_interface::{
    ExtractInput, ExtractLang, ExtractOutput,
};
use sb_contracts::vault::vault_interface::{VaultFile, VaultFileKind, VaultFileLang};
use sb_js::JsString;
use sb_js::json::Value;
use sb_rt::{date_now, set_immediate, start};

use sb_codeintel::vault::symbol_extractor::index::get_extractor_for;

use super::super::chunker::chunk_file;
use super::super::embedding_adapter::ChunkToEmbed;
use super::super::hash::xxhash64_hex;
use super::super::node;
use super::super::path_policy::{
    IndexableFileInfo, get_indexable_file_info, is_path_gone_error, normalize_vault_rel_path,
};
use super::super::sqlite_vault_store::ReindexInput;
use super::super::vault_core::{EXTRACT_MAX_UNITS, VaultCore, debug, error_meta, meta, warn};
use super::UnityProjectVault;

/// Between two warnings that embedding failed.
const EMBED_WARN_WINDOW_MS: f64 = 60_000.0;

pub(crate) fn extract_lang(lang: &VaultFileLang) -> Option<ExtractLang> {
    match lang {
        VaultFileLang::Typescript => Some(ExtractLang::Typescript),
        VaultFileLang::Csharp => Some(ExtractLang::Csharp),
        VaultFileLang::Markdown => Some(ExtractLang::Markdown),
        _ => None,
    }
}

pub(crate) fn file_kind(lang: &VaultFileLang) -> VaultFileKind {
    match lang {
        VaultFileLang::Markdown => VaultFileKind::Doc,
        VaultFileLang::Json => VaultFileKind::Config,
        _ => VaultFileKind::Source,
    }
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => Some(*n),
        _ => None,
    }
}

/// Embeds the chunks and notes which vector each got. The ids of the new vectors are in
/// `added` as soon as the store holds them.
pub(crate) async fn embed_chunks(
    core: &VaultCore,
    chunks: Vec<ChunkToEmbed>,
    added: &mut Vec<f64>,
) -> Result<(), AppError> {
    let adapter = core.adapter.clone();
    let map = start(async move { adapter.upsert_batch(&chunks).await }).await?;
    added.extend(map.iter().filter_map(|(_, id)| number(id)));
    let (dim, model) = (core.adapter.provider.dim(), core.adapter.provider.model());
    for (chunk_id, id) in map.iter() {
        if let Some(id) = number(id) {
            core.store
                .upsert_embedding(&chunk_id.to_string_lossy(), id, dim, &model)?;
        }
    }
    Ok(())
}

pub(crate) fn chunks_to_embed(
    chunks: &[sb_contracts::vault::vault_interface::VaultChunk],
) -> Vec<ChunkToEmbed> {
    chunks
        .iter()
        .map(|c| ChunkToEmbed {
            chunk_id: c.chunk_id.clone(),
            content: c.content.clone(),
        })
        .collect()
}

/// `UnityProjectVault.reindexFileInternal`. Must be called inside the write lock.
///
/// The vectors there were are kept until the new ones are in. The file's row gets an empty hash
/// with the chunks, and the real one only once the vectors are durable, so that a file left
/// half done is redone by the next pass.
pub(super) async fn reindex_file_internal(
    vault: UnityProjectVault,
    rel_path: String,
) -> Result<bool, AppError> {
    let inner = &vault.0;
    let core = &inner.core;
    // The watcher, the write hook and file reads come here too: a path outside the scope is
    // never indexed by any of them.
    if let Some(include) = &inner.include_path {
        let normalized = normalize_vault_rel_path(&rel_path);
        if !include(&normalized) {
            return core.delete_indexed(&normalized);
        }
    }
    let root = core.root_path.clone();
    let info = start(async move { get_indexable_file_info(&root, &rel_path).await }).await;
    // The original's `lstat` and `readFile` are answered by a later turn of the event loop, so
    // that timers and sockets are served while an index is built.
    set_immediate().await;
    let info = info?;
    let (abs_path, rel_path, size, mtime_ms, lang) = match info {
        IndexableFileInfo::Refused { rel_path, .. } => return core.delete_indexed(&rel_path),
        IndexableFileInfo::Ok {
            abs_path,
            rel_path,
            size,
            mtime_ms,
            lang,
        } => (abs_path, rel_path, size, mtime_ms, lang),
    };
    let read = ready(node::read_utf8(&abs_path)).await;
    set_immediate().await;
    let body = match read {
        Ok(body) => body,
        // Only a vanished file loses its rows; a failed read leaves them.
        Err(error) if is_path_gone_error(&error) => return core.delete_indexed(&rel_path),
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
    let old_ids = core.store.list_hnsw_ids_for_path(&rel_path)?;

    // Extraction comes before the SQL transaction, and its failure does not stop indexing.
    let content = JsString::from(body.as_str());
    let extractor = get_extractor_for(&lang);
    let mut extracted = ExtractOutput::default();
    match (extractor, extract_lang(&lang)) {
        (Some(extractor), Some(extract_lang)) if content.len() <= EXTRACT_MAX_UNITS => {
            let input = ExtractInput {
                path: rel_path.clone(),
                content: content.clone(),
                lang: extract_lang,
            };
            match start(async move { extractor.extract(input).await }).await {
                Ok(out) => extracted = out,
                Err(error) => warn(
                    &format!(
                        "[vault {}] symbol extraction failed for {rel_path}",
                        core.id
                    ),
                    Some(meta([("err", error_meta(&error))])),
                ),
            }
        }
        (Some(_), _) => debug(
            &format!(
                "[vault {}] skipping symbol extraction for {rel_path} ({} bytes > cap)",
                core.id,
                content.len()
            ),
            None,
        ),
        (None, _) => {}
    }

    let fields = VaultFile {
        path: rel_path.clone(),
        blob_hash: String::new(),
        mtime_ms,
        size,
        kind: file_kind(&lang),
        lang: lang.clone(),
        indexed_at: date_now(),
    };
    let chunks = chunk_file(&rel_path, &content, lang.as_str());
    let written = core.store.run_reindex_txn(ReindexInput {
        path: rel_path.clone(),
        file: fields.clone(),
        chunks: chunks.clone(),
        symbols: extracted.symbols,
        edges: extracted.edges,
        wikilinks: extracted.wikilinks,
        frontmatter: extracted.frontmatter,
        tags: extracted.tags,
    });
    if let Err(error) = written {
        core.invalidate_edges_cache();
        // Thrown, not `false`: `false` is "content unchanged".
        return Err(AppError::new(format!(
            "reindex SQL txn failed for {rel_path}: {error}"
        )));
    }

    let mut new_ids = Vec::new();
    let mut embedded = true;
    // A non-semantic store can never surface a vector, so nothing is embedded into it.
    if core.adapter.is_semantic()
        && let Err(error) = embed_chunks(core, chunks_to_embed(&chunks), &mut new_ids).await
    {
        embedded = false;
        let now = date_now();
        let detail = Some(meta([(
            "error",
            Value::from(error.message.as_str()).into(),
        )]));
        if now - inner.last_embed_warn_at_ms.get() > EMBED_WARN_WINDOW_MS {
            inner.last_embed_warn_at_ms.set(now);
            warn(
                &format!(
                    "[vault {}] embedding failed for {rel_path} (and possibly other files): the file is indexed lexically and has no vectors until the next sync re-embeds it \u{2014} fix the embedding backend to restore semantic search",
                    core.id
                ),
                detail,
            );
        } else {
            debug(
                &format!(
                    "[vault {}] embedding failed for {rel_path}; lexical index kept, vectors rebuilt on next sync",
                    core.id
                ),
                detail,
            );
        }
        // The transaction took the rows that named the old vectors: those go too.
        core.remove_vectors(&new_ids);
        core.remove_vectors(&old_ids);
    }
    if embedded {
        core.remove_vectors(&old_ids);
        // The real hash only now: rows and vectors are both durable.
        core.store.upsert_file(&VaultFile {
            blob_hash: hash,
            indexed_at: date_now(),
            ..fields
        })?;
    }
    core.invalidate_edges_cache();
    Ok(true)
}
