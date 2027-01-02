//! Writes go through the Obsidian API, so that Obsidian handles the files and its plugins.

use sb_contracts::AppError;
use sb_contracts::vault::vault_interface::VaultNoteWriteResult;
use sb_js::JsString;
use sb_rt::start;

use crate::vault::discovery::answered;

use super::super::node;
use super::super::obsidian_client::thrown_meta;
use super::super::path_policy::{
    prepare_safe_vault_write_path, validate_safe_vault_write_rel_path,
};
use super::super::vault_core::{meta, warn};
use super::{ObsidianVault, index_engine};

/// `Buffer.byteLength(content, 'utf8')`.
fn bytes_of(content: &JsString) -> f64 {
    content.to_string_lossy().into_bytes().len() as f64
}

/// `writeFile`: the API, else the file system.
pub(super) async fn write_file(
    vault: ObsidianVault,
    rel_path: String,
    content: JsString,
) -> Result<(), AppError> {
    let bytes = bytes_of(&content);
    let safe = validate_safe_vault_write_rel_path(&rel_path, bytes)?;
    let client = vault.0.client.clone();
    match start(client.put_note_thrown(safe.clone(), content.clone())).await {
        Ok(()) => return Ok(()),
        Err(error) => warn(
            &format!(
                "[obsidian-vault {}] Obsidian API write failed, falling back to FS",
                vault.0.core.id
            ),
            Some(meta([("err", thrown_meta(&error))])),
        ),
    }
    let root = vault.0.core.root_path.clone();
    let abs =
        start(async move { prepare_safe_vault_write_path(&root, &safe, bytes).await }).await?;
    answered(node::write_file(&abs, content.to_string_lossy().as_bytes()))
        .await
        .map_err(|error| vault.redact_error(&error.into()))
}

/// Brings the index up to a write the API took. Its failure is returned, not thrown: a caller
/// that saw a throw would write the entry a second time.
async fn reindex_after_write(vault: ObsidianVault, rel_path: String) -> VaultNoteWriteResult {
    match start(index_engine::reindex_file(vault.clone(), rel_path.clone())).await {
        Ok(_) => VaultNoteWriteResult {
            reindexed: true,
            reindex_error: None,
        },
        Err(error) => {
            let reindex_error = vault.redact(&error.message);
            warn(
                &format!(
                    "[obsidian-vault {}] note written but not reindexed",
                    vault.0.core.id
                ),
                Some(meta([
                    ("path", rel_path.as_str().into()),
                    ("error", reindex_error.as_str().into()),
                ])),
            );
            VaultNoteWriteResult {
                reindexed: false,
                reindex_error: Some(reindex_error),
            }
        }
    }
}

/// `appendNote` without a heading, `appendToHeading` with one.
pub(super) async fn append(
    vault: ObsidianVault,
    rel_path: String,
    heading: Option<JsString>,
    content: JsString,
) -> Result<VaultNoteWriteResult, AppError> {
    let safe = validate_safe_vault_write_rel_path(&rel_path, bytes_of(&content))?;
    let client = vault.0.client.clone();
    let path = safe.clone();
    let sent = match heading {
        Some(heading) => start(client.append_to_heading(path, heading, content)).await,
        None => start(client.append_note(path, content)).await,
    };
    sent.map_err(|error| vault.redact_error(&error))?;
    Ok(start(reindex_after_write(vault, safe)).await)
}
