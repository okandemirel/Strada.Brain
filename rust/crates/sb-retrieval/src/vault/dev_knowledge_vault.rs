//! `vault/dev-knowledge-vault.ts`: the per-project knowledge vault, rooted at
//! `<projectRoot>/.strada/knowledge/`. The Unity engine under the kind `knowledge`, so that the
//! code write hook, which takes the first `unity-project` vault, never takes this one.

use sb_contracts::AppError;

use super::unity_project_vault::{UnityProjectVault, UnityVaultDeps, Variant};

pub struct DevKnowledgeVault;

impl DevKnowledgeVault {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(deps: UnityVaultDeps) -> Result<UnityProjectVault, AppError> {
        UnityProjectVault::with_variant(deps, Variant::Knowledge)
    }
}
