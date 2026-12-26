//! Shared world of the W5-KRN2 router tests: the mock manager of `provider-router.test.ts`, the
//! tasks and the providers.
#![allow(dead_code, clippy::unwrap_used)]

use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_kernel::agent_core::routing::provider_router::*;
use sb_providers::agents::providers::provider_catalog::{
    ProviderCatalogEntry, ProviderCatalogSnapshot, ProviderCatalogSnapshotHealth,
};

pub fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as f64
}

pub fn capabilities(
    max_tokens: f64,
    vision: bool,
    context_window: f64,
    thinking: bool,
    features: &[&str],
) -> ProviderCapabilities {
    ProviderCapabilities {
        max_tokens,
        streaming: true,
        structured_streaming: false,
        tool_calling: true,
        vision,
        system_prompt: true,
        context_window: Some(context_window),
        thinking_supported: Some(thinking),
        structured_output: None,
        reasoning_effort: None,
        first_response_timeout_ms: None,
        special_features: Some(features.iter().map(|f| (*f).to_owned()).collect()),
    }
}

pub fn provider(
    name: &str,
    label: &str,
    model: &str,
    capabilities: Option<ProviderCapabilities>,
) -> AvailableProvider {
    AvailableProvider {
        name: name.to_owned(),
        label: label.to_owned(),
        default_model: model.to_owned(),
        capabilities,
        ..AvailableProvider::default()
    }
}

pub fn single_provider() -> Vec<AvailableProvider> {
    vec![provider(
        "ollama",
        "Ollama (Local)",
        "llama3.3",
        Some(capabilities(
            4096.0,
            false,
            8_000.0,
            false,
            &["local_inference"],
        )),
    )]
}

pub fn multi_providers() -> Vec<AvailableProvider> {
    let mut all = single_provider();
    all.extend([
        provider(
            "claude",
            "Anthropic Claude",
            "claude-sonnet-4-6-20250514",
            Some(capabilities(
                8192.0,
                true,
                1_000_000.0,
                true,
                &["prompt_caching", "adaptive_thinking"],
            )),
        ),
        provider(
            "groq",
            "Groq",
            "llama-3.3-70b-versatile",
            Some(capabilities(
                8192.0,
                false,
                128_000.0,
                false,
                &["fast_inference"],
            )),
        ),
        provider(
            "deepseek",
            "DeepSeek",
            "deepseek-chat",
            Some(capabilities(
                8192.0,
                false,
                128_000.0,
                true,
                &["reasoning", "context_caching"],
            )),
        ),
    ]);
    all
}

pub fn priced_providers() -> Vec<AvailableProvider> {
    multi_providers()
        .into_iter()
        .filter(|p| p.name != "ollama")
        .collect()
}

pub fn parity_providers() -> Vec<AvailableProvider> {
    let same = || Some(capabilities(8192.0, false, 128_000.0, true, &["reasoning"]));
    vec![
        provider("alpha", "Alpha", "alpha-model", same()),
        provider("beta", "Beta", "beta-model", same()),
    ]
}

pub struct MockManager {
    pub providers: Vec<AvailableProvider>,
    pub pools: Vec<(String, Vec<String>)>,
}

impl ProviderManagerRef for MockManager {
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(self
            .providers
            .iter()
            .cloned()
            .map(|p| AvailableProvider {
                capabilities: None,
                ..p
            })
            .collect())
    }

    fn list_execution_candidates(
        &self,
        identity_key: Option<&str>,
    ) -> Option<Result<Vec<AvailableProvider>, AppError>> {
        let allowed = identity_key
            .and_then(|key| self.pools.iter().find(|(k, _)| k == key))
            .map(|(_, names)| names);
        Some(Ok(self
            .providers
            .iter()
            .filter(|p| allowed.is_none_or(|names| names.contains(&p.name)))
            .cloned()
            .collect()))
    }

    fn describe_available(&self) -> Option<Result<Vec<AvailableProvider>, AppError>> {
        Some(Ok(self.providers.clone()))
    }

    fn get_catalog_snapshot(
        &self,
        identity_key: Option<&str>,
    ) -> Option<Result<ProviderCatalogSnapshot, AppError>> {
        let first = identity_key == Some("user-1");
        Some(Ok(ProviderCatalogSnapshot {
            generated_at: 123.0,
            assignment_version: if first { 7.0 } else { 3.0 },
            stale: false,
            degraded: false,
            health: ProviderCatalogSnapshotHealth {
                stale: false,
                degraded: false,
                freshness_score: 0.91,
                alignment_score: 0.88,
                updated_at: Some(123.0),
            },
            active_provider: Some(if first { "beta" } else { "alpha" }.to_owned()),
            active_model: Some(if first { "beta-model" } else { "alpha-model" }.to_owned()),
            providers: self
                .providers
                .iter()
                .map(|p| ProviderCatalogEntry {
                    name: p.name.clone(),
                    label: p.label.clone(),
                    default_model: p.default_model.clone(),
                    model: p.default_model.clone(),
                    catalog_updated_at: p.catalog_updated_at,
                    catalog_freshness_score: p.catalog_freshness_score,
                    catalog_stale: p.catalog_stale,
                    official_alignment_score: p.official_alignment_score,
                    ..Default::default()
                })
                .collect(),
        }))
    }
}

pub fn manager(providers: Vec<AvailableProvider>) -> Rc<MockManager> {
    Rc::new(MockManager {
        providers,
        pools: Vec::new(),
    })
}

pub fn router(providers: Vec<AvailableProvider>, preset: RoutingPreset) -> ProviderRouter {
    router_with(providers, preset, ProviderRouterOptions::default())
}

pub fn router_with(
    providers: Vec<AvailableProvider>,
    preset: RoutingPreset,
    options: ProviderRouterOptions,
) -> ProviderRouter {
    ProviderRouter::new(manager(providers), preset, options)
}

pub struct Health<F: Fn(&str) -> bool>(pub F);

impl<F: Fn(&str) -> bool> ProviderHealthRef for Health<F> {
    fn is_available(&self, name: &str) -> bool {
        (self.0)(name)
    }
}

pub fn classified(
    kind: TaskType,
    complexity: TaskComplexity,
    criticality: TaskCriticality,
) -> TaskClassification {
    TaskClassification {
        r#type: kind,
        complexity,
        criticality,
    }
}

pub fn planning_task() -> TaskClassification {
    classified(
        TaskType::Planning,
        TaskComplexity::Complex,
        TaskCriticality::High,
    )
}

pub fn simple_task() -> TaskClassification {
    classified(
        TaskType::SimpleQuestion,
        TaskComplexity::Trivial,
        TaskCriticality::Low,
    )
}

pub fn code_task() -> TaskClassification {
    classified(
        TaskType::CodeGeneration,
        TaskComplexity::Moderate,
        TaskCriticality::Medium,
    )
}

pub fn none() -> ResolveOptions<'static> {
    ResolveOptions::default()
}

pub fn identity(key: &str) -> ResolveOptions<'_> {
    ResolveOptions {
        identity_key: Some(key),
        ..ResolveOptions::default()
    }
}

/// `resolve(task, phase, { identityKey })`; an empty key stands for no options.
pub fn resolve(
    router: &ProviderRouter,
    task: TaskClassification,
    phase: Option<&str>,
    key: &str,
) -> RoutingDecision {
    let options = if key.is_empty() {
        none()
    } else {
        identity(key)
    };
    router.resolve(task, phase, &options).unwrap()
}

#[allow(clippy::too_many_arguments)]
pub fn outcome(
    provider: &str,
    role: ExecutionRole,
    phase: ExecutionPhase,
    source: ExecutionTraceSource,
    status: PhaseOutcomeStatus,
    reason: &str,
    task: TaskClassification,
    timestamp: f64,
    identity_key: Option<&str>,
) -> PhaseOutcome {
    PhaseOutcome {
        provider: provider.to_owned(),
        model: None,
        model_unconfirmed: None,
        role,
        phase,
        source,
        status,
        reason: reason.into(),
        task,
        timestamp,
        identity_key: identity_key.map(str::to_owned),
        chat_id: None,
        task_run_id: None,
        telemetry: None,
        awaits_owner: None,
    }
}
