//! `agents/orchestrator-phase-telemetry.ts`, the part that names who answered.

use sb_contracts::agents::providers::provider_core_interface::ProviderServedBy;

/// The provider and model a turn is attributed to: who the chain says served it, else the
/// assignment. A sibling with an unknown model is recorded with no model, never paired with
/// the assigned one.
pub fn resolve_served_identity(
    provider_name: &str,
    model_id: Option<&str>,
    served_by: Option<&ProviderServedBy>,
) -> (String, Option<String>) {
    let Some(served) = served_by else {
        return (provider_name.to_owned(), model_id.map(str::to_owned));
    };
    let model = served.model.clone().or_else(|| {
        model_id
            .filter(|_| served.provider == provider_name)
            .map(str::to_owned)
    });
    (served.provider.clone(), model)
}
