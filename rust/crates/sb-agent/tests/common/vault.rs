//! A vault that only says what it is and lists its files.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::vault::vault_interface::{
    IVault, VaultFile, VaultFileKind, VaultFileLang, VaultKind, VaultQuery, VaultQueryResult,
    VaultStats, VaultSyncResult, VaultUpdate,
};
use sb_js::json::Value;
use sb_retrieval::vault::vault_registry::VaultRegistry;

use super::{list, text, truthy};

struct Vault(Value);

#[async_trait::async_trait(?Send)]
impl IVault for Vault {
    fn id(&self) -> String {
        text(&self.0, "id").unwrap()
    }
    fn kind(&self) -> VaultKind {
        VaultKind::UnityProject
    }
    fn root_path(&self) -> String {
        text(&self.0, "root").unwrap()
    }
    async fn init(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn sync(&self) -> Result<VaultSyncResult, AppError> {
        Err(AppError::new("unused"))
    }
    async fn query(&self, _: VaultQuery) -> Result<VaultQueryResult, AppError> {
        Err(AppError::new("unused"))
    }
    async fn stats(&self) -> Result<VaultStats, AppError> {
        Err(AppError::new("unused"))
    }
    async fn dispose(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn list_files(&self) -> Result<Vec<VaultFile>, AppError> {
        if truthy(&self.0, "unreadable") {
            return Err(AppError::new("unreadable"));
        }
        Ok(list(&self.0, "files")
            .iter()
            .map(|path| VaultFile {
                path: path.as_str().unwrap().to_string_lossy(),
                blob_hash: String::new(),
                mtime_ms: 0.0,
                size: 0.0,
                lang: VaultFileLang::Csharp,
                kind: VaultFileKind::Source,
                indexed_at: 0.0,
            })
            .collect())
    }
    async fn read_file(&self, _: &str) -> Result<String, AppError> {
        Err(AppError::new("unused"))
    }
    fn on_update(&self, _: Rc<dyn Fn(VaultUpdate)>) -> Result<Rc<dyn Fn()>, AppError> {
        Ok(Rc::new(|| {}))
    }
}

pub fn register(registry: &VaultRegistry, spec: &Value) {
    let vault: Rc<dyn IVault> = Rc::new(Vault(spec.clone()));
    registry
        .register(vault.clone(), text(spec, "name").as_deref())
        .unwrap();
    if truthy(spec, "indexing") {
        registry.track_init(&vault, sb_rt::Task::pending());
    }
}
