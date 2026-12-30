//! The per-iteration context-window trim of a run.

use sb_contracts::AppError;
use sb_providers::agents::providers::provider_knowledge::{
    CapabilityView, get_recommended_max_messages,
};

use super::engine_deps::EngineRunContext;
use super::setup::SetupDeps;

/// Trims the session to the provider's recommended length and persists what was cut. A no-op
/// while the session is within bounds.
pub fn trim_context_window_for_run(
    deps: &dyn SetupDeps,
    session: &sb_session::agents::orchestrator_session_manager::SessionRef,
    run_ctx: &EngineRunContext,
) -> Result<(), AppError> {
    let providers = deps.provider_manager();
    let info = providers.get_active_info(&run_ctx.identity_key)?;
    let provider_name = match info.as_ref().and_then(|i| i.provider_name.clone()) {
        Some(name) => name,
        None => providers
            .get_provider(&run_ctx.identity_key)?
            .name()
            .to_owned(),
    };
    let model = info.and_then(|i| i.model);
    let intelligence = deps.model_intelligence();
    let capabilities = providers.get_provider_capabilities(&provider_name, model.as_deref())?;
    let max = get_recommended_max_messages(
        &provider_name,
        model.as_deref(),
        intelligence.as_deref(),
        capabilities.as_ref().map(CapabilityView::Full),
        Some(&provider_name),
    );
    let manager = deps.session_manager();
    let trimmed = manager
        .trim_session(session, max as usize)
        .map_err(|e| AppError::new(e.to_string()))?;
    if !trimmed.is_empty() {
        // Not awaited.
        manager
            .persist_session_to_memory(
                &run_ctx.chat_id,
                &trimmed,
                true,
                None,
                Some(run_ctx.memory_owner_id.clone()),
            )
            .map_err(|e| AppError::new(e.to_string()))?;
    }
    Ok(())
}
