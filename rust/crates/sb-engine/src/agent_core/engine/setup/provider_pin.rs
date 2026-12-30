//! A supervisor-assigned provider pin, and the provider the run falls back to.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_log::Meta;
use sb_providers::agents::providers::provider_identity::canonicalize_provider_name;
use sb_providers::agents::providers::selection::model_selector::Substitution;
use sb_turn::agents::providers::selection::chosen_provider::assigned_run_provider;

use super::deps::SetupDeps;
use crate::agent_core::runner::orchestrator_port::AgentRunSetupInput;

pub struct ProviderPin {
    pub provider_name: Option<String>,
    pub model_id: Option<String>,
    /// The pinned provider, where it could be built and is not cooled.
    pub provider: Option<Rc<dyn IAIProvider>>,
    pub substitution: Option<Substitution>,
}

pub async fn resolve_provider_pin(
    deps: Rc<dyn SetupDeps>,
    request: &AgentRunSetupInput,
) -> Result<ProviderPin, AppError> {
    let chat_id = &request.chat_id;
    let assigned_name = request.assigned_provider.as_deref();
    let provider_name = canonicalize_provider_name(assigned_name)
        .or_else(|| assigned_name.map(|n| sb_js::to_lower_case(sb_js::trim(n))));
    let model_id = request
        .assigned_model
        .as_deref()
        .map(sb_js::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_owned);
    let name = provider_name.as_deref().filter(|n| !n.is_empty());
    let manager = deps.provider_manager();
    let mut provider = None;
    let mut substitution = None;
    if let Some(name) = name {
        // A run that was assigned a chosen model keeps what it stood in for behind it.
        let assigned = assigned_run_provider(
            manager.as_ref(),
            request.task_run_id.as_deref(),
            name,
            model_id.as_deref(),
        )?;
        provider = match assigned {
            Some((provider, stood_in_for)) => {
                substitution = Some(stood_in_for);
                Some(provider)
            }
            // Bare on purpose: a pin never falls over to a sibling.
            None => manager.get_primary_provider_by_name(name, model_id.as_deref())?,
        };
    }
    // A pinned provider in a cooldown would burn the run's attempts against a dead endpoint.
    if provider.is_some()
        && let Some(name) = name
    {
        // The await of the module's dynamic import.
        sb_rt::yield_now().await;
        if !deps.provider_health().is_available(name) {
            let mut meta = Meta::new();
            meta.insert("assignedProvider", sb_js::json::Value::from(name));
            meta.insert("chatId", sb_js::json::Value::from(chat_id.as_str()));
            // One `try` holds the warning and the drop: a warning that throws keeps the pin.
            let warned = super::warn(
                "Provider pin dropped: pinned provider is in cooldown — using the fallback chain",
                meta,
            );
            if warned.is_ok() {
                provider = None;
            }
        }
    }
    if let Some(assigned) = assigned_name.filter(|a| !a.is_empty())
        && let Some(name) = name
        && provider.is_none()
    {
        let mut meta = Meta::new();
        meta.insert("assignedProvider", sb_js::json::Value::from(assigned));
        meta.insert("canonicalProvider", sb_js::json::Value::from(name));
        if let Some(model) = &model_id {
            meta.insert("assignedModel", sb_js::json::Value::from(model.as_str()));
        }
        meta.insert("chatId", sb_js::json::Value::from(chat_id.as_str()));
        super::warn(
            "Delegated worker provider pin could not be materialized; using fallback provider",
            meta,
        )?;
    }
    Ok(ProviderPin {
        provider_name,
        model_id,
        provider,
        substitution,
    })
}
