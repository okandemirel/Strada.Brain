//! The vault block of the prompt.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::JsString;
use sb_log::Meta;
use sb_prompt::agents::context::strada_knowledge::prompt_sections::vault::{
    VaultProjectContextInput, build_vault_project_context,
};
use sb_rt::start;

use super::deps::SetupDeps;

/// Tokens of vault context per turn: `VAULT_CONTEXT_BUDGET_TOKENS`, at least 500; else 4000.
pub fn vault_context_budget_tokens(raw: Option<&str>) -> f64 {
    let raw = raw.map_or(f64::NAN, sb_js::number::to_number).floor();
    if raw.is_finite() && raw >= 500.0 {
        raw
    } else {
        4_000.0
    }
}

pub async fn compute_vault_context(
    deps: Rc<dyn SetupDeps>,
    user_message: JsString,
) -> Result<JsString, AppError> {
    let Some(vaults) = deps.vault_registry() else {
        return Ok(JsString::new());
    };
    let env = sb_log::runtime_paths::env_var("VAULT_CONTEXT_BUDGET_TOKENS");
    let built = start(build_vault_project_context(VaultProjectContextInput {
        vaults: Box::new(move || vaults()),
        user_message,
        context_budget: Some(vault_context_budget_tokens(env.as_deref())),
        focus_files: None,
    }))
    .await;
    match built {
        Ok(context) => Ok(context),
        Err(error) => {
            let mut meta = Meta::new();
            meta.insert("err", sb_js::json::Value::from(error.to_string()));
            super::warn("Vault context enrichment failed", meta)?;
            Ok(JsString::new())
        }
    }
}
