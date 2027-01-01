//! `readFile` and `writeFile` inside the vault's root.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::JsString;
use sb_rt::start;

use crate::vault::discovery::answered;

use super::super::node;
use super::super::path_policy::{prepare_safe_vault_write_path, resolve_safe_vault_read_path};
use super::super::vault_core::VaultCore;

pub(crate) async fn read_file(core: Rc<VaultCore>, rel_path: String) -> Result<String, AppError> {
    let root = core.root_path.clone();
    let abs = start(async move { resolve_safe_vault_read_path(&root, &rel_path).await }).await?;
    Ok(answered(node::read_utf8(&abs)).await?)
}

pub(crate) async fn write_file(
    core: Rc<VaultCore>,
    rel_path: String,
    content: JsString,
) -> Result<(), AppError> {
    let data = content.to_string_lossy().into_bytes();
    let root = core.root_path.clone();
    let bytes = data.len() as f64;
    let abs =
        start(async move { prepare_safe_vault_write_path(&root, &rel_path, bytes).await }).await?;
    Ok(answered(node::write_file(&abs, &data)).await?)
}
