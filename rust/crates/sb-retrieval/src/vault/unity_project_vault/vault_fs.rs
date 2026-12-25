//! `readFile` and `writeFile` inside the vault's root.

use std::future::ready;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::JsString;
use sb_rt::start;

use super::super::node;
use super::super::path_policy::{prepare_safe_vault_write_path, resolve_safe_vault_read_path};
use super::super::vault_core::VaultCore;

pub(crate) async fn read_file(core: Rc<VaultCore>, rel_path: String) -> Result<String, AppError> {
    let root = core.root_path.clone();
    let abs = start(async move { resolve_safe_vault_read_path(&root, &rel_path).await }).await?;
    Ok(ready(node::read_utf8(&abs)).await?)
}

pub(crate) async fn write_file(
    core: Rc<VaultCore>,
    rel_path: String,
    content: JsString,
) -> Result<(), AppError> {
    let text = content.to_string_lossy();
    let root = core.root_path.clone();
    let bytes = text.as_bytes().len() as f64;
    let abs =
        start(async move { prepare_safe_vault_write_path(&root, &rel_path, bytes).await }).await?;
    Ok(ready(node::write_file(&abs, text.as_bytes())).await?)
}
