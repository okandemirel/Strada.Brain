//! Which provider and model a delegation tier runs on, and the sub-agent's own provider
//! manager.

use std::rc::Rc;

use hashlink::LinkedHashSet;
use sb_contracts::AppError;
use sb_contracts::agents::multi::delegation::delegation_types::{DelegationTypeConfig, ModelTier};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_providers::agents::providers::claude::DEFAULT_CLAUDE_MODEL;
use sb_providers::agents::providers::provider_knowledge::{
    CapabilityView, ModelIntelligenceLookup, ProviderIntelligenceSnapshot, ProviderWorkload,
    get_provider_intelligence_snapshot,
};
use sb_providers::agents::providers::provider_manager::{
    ProviderManager, ProviderManagerDeps, ProviderManagerOptions,
};
use sb_providers::agents::providers::provider_registry::{
    ProviderConfig, ProviderCredential, create_provider, provider_preset,
};

use super::supervisor::DelegationManager;
use crate::agents::multi::delegation::delegation_error::DelegationError;
use crate::agents::multi::delegation::tier_router::TierRouter;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedDelegationProviderConfig {
    pub name: String,
    pub model: String,
}

struct Candidate {
    name: String,
    model: String,
    provider: Rc<dyn IAIProvider>,
}

fn normalized(name: &str) -> String {
    sb_js::to_lower_case(sb_js::trim(name))
}

fn set(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|v| !v.is_empty())
}

fn lookup<'a>(list: Option<&'a Vec<(String, String)>>, name: &str) -> Option<&'a String> {
    list?.iter().find(|(n, _)| n == name).map(|(_, v)| v)
}

impl DelegationManager {
    /// Wires (or refreshes) the live model-intelligence catalog used for scoring.
    pub fn set_model_intelligence(&self, lookup: Option<Rc<dyn ModelIntelligenceLookup>>) {
        *self.model_intelligence.borrow_mut() = lookup;
    }

    /// The tier router behind this manager.
    pub fn get_tier_router(&self) -> Rc<TierRouter> {
        self.opts.tier_router.clone()
    }

    pub(super) fn resolve_type_config(
        &self,
        r#type: &str,
    ) -> Result<DelegationTypeConfig, AppError> {
        self.opts
            .config
            .types
            .iter()
            .find(|t| t.name == r#type)
            .cloned()
            .ok_or_else(|| DelegationError::UnknownType(r#type.to_owned()).into())
    }

    fn credential(&self, name: &str) -> Option<&ProviderCredential> {
        self.opts
            .provider_credentials
            .as_ref()?
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, c)| c)
    }

    /// The one `createProvider` config of a delegated provider, always with the base URL and
    /// the credential.
    fn build_delegation_provider_config(&self, name: &str, model: &str) -> ProviderConfig {
        let mut credential = self
            .credential(name)
            .map_or_else(ProviderCredential::default, |c| ProviderCredential {
                api_key: c.api_key.clone(),
                openai_auth_mode: c.openai_auth_mode,
                openai_chatgpt_auth_file: c.openai_chatgpt_auth_file.clone(),
                openai_subscription_access_token: c.openai_subscription_access_token.clone(),
                openai_subscription_account_id: c.openai_subscription_account_id.clone(),
                // The original passes no Anthropic subscription fields on.
                anthropic_auth_mode: None,
                anthropic_auth_token: None,
            });
        credential.api_key = credential
            .api_key
            .or_else(|| self.opts.api_keys.get(name).cloned());
        ProviderConfig {
            name: name.to_owned(),
            credential,
            model: Some(model.to_owned()),
            base_url: lookup(self.opts.provider_base_urls.as_ref(), name).cloned(),
            account_listed_model: None,
        }
    }

    pub(super) fn resolve_delegation_provider_config(
        &self,
        tier: ModelTier,
        type_config: &DelegationTypeConfig,
    ) -> Result<ResolvedDelegationProviderConfig, AppError> {
        let configured = self.opts.tier_router.resolve_provider_config(tier)?;
        let name = normalized(&configured.name);

        // The tier map is not above the chain.
        if !name.is_empty() && !self.provider_allowed_by_chain(&name) {
            if let Some(dynamic) = self.resolve_dynamic_provider_config(tier, type_config)? {
                return Ok(dynamic);
            }
            return Err(DelegationError::OutsideChain {
                tier: tier.as_str(),
                provider: name,
            }
            .into());
        }

        let named = |manager: &Self, name: String| {
            let model = if configured.model.is_empty() {
                manager.get_default_model_for_provider(&name)?
            } else {
                configured.model.clone()
            };
            Ok(ResolvedDelegationProviderConfig { name, model })
        };

        if !name.is_empty() && name != "auto" && self.is_delegation_provider_available(&name) {
            return named(self, name);
        }
        if let Some(dynamic) = self.resolve_dynamic_provider_config(tier, type_config)? {
            return Ok(dynamic);
        }
        if name.is_empty() || name == "auto" {
            return Err(DelegationError::UnresolvedTier(tier.as_str()).into());
        }
        named(self, name)
    }

    fn resolve_dynamic_provider_config(
        &self,
        tier: ModelTier,
        type_config: &DelegationTypeConfig,
    ) -> Result<Option<ResolvedDelegationProviderConfig>, AppError> {
        let candidates = self.build_delegation_candidates();
        if candidates.is_empty() {
            return Ok(None);
        }
        let workload = infer_delegation_workload(&type_config.name, tier);
        let mut ranked: Vec<(f64, Candidate)> = candidates
            .into_iter()
            .map(|c| (self.score_delegation_candidate(tier, workload, &c), c))
            .collect();
        ranked.sort_by(|a, b| {
            (b.0 - a.0)
                .partial_cmp(&0.0)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok(ranked
            .into_iter()
            .next()
            .map(|(_, top)| ResolvedDelegationProviderConfig {
                name: top.name,
                model: top.model,
            }))
    }

    fn chain(&self) -> LinkedHashSet<String> {
        let mut chain = LinkedHashSet::new();
        for name in &self.opts.provider_chain {
            let name = normalized(name);
            if !name.is_empty() && !chain.contains(&name) {
                chain.insert(name);
            }
        }
        chain
    }

    /// The sub-agent's own provider manager, over the deployment's preferences database. Under
    /// a strict chain it gets that chain, headed by the tier's provider.
    pub(super) fn build_sub_agent_provider_manager(
        &self,
        provider: Rc<dyn IAIProvider>,
        provider_name: &str,
    ) -> Result<Rc<ProviderManager>, AppError> {
        let chain: Vec<String> = self.chain().into_iter().collect();
        let strict = self.opts.chain_is_exhaustive && !chain.is_empty();
        let head = normalized(provider_name);
        let order = if !strict {
            Vec::new()
        } else if chain.contains(&head) {
            std::iter::once(head.clone())
                .chain(chain.iter().filter(|n| **n != head).cloned())
                .collect()
        } else {
            chain
        };
        ProviderManager::new(
            ProviderManagerOptions {
                default_provider: provider,
                credentials: self.opts.provider_credentials.clone().unwrap_or_default(),
                model_overrides: self.opts.provider_models.clone(),
                preferences_db_path: self.opts.preferences_db_path.clone(),
                default_provider_order: order,
                ollama_base_url: lookup(self.opts.provider_base_urls.as_ref(), "ollama").cloned(),
                base_url_overrides: self.opts.provider_base_urls.clone(),
                provider_response_timeout_ms: self.opts.provider_response_timeout_ms,
                chain_is_exhaustive: strict,
            },
            ProviderManagerDeps {
                db: self.opts.provider_db.clone(),
                providers: self.opts.provider_deps.clone(),
                health: self.opts.provider_health.clone(),
            },
        )
    }

    /// `buildSubAgentProviderManager` as a sub-agent's orchestrator gets it, as the ported
    /// tests reach it.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn sub_agent_providers_for_tests(
        &self,
        provider: Rc<dyn IAIProvider>,
        provider_name: &str,
    ) -> Result<Rc<dyn sb_engine::agent_core::engine::synthesis::EngineProviderManager>, AppError>
    {
        let built = self.build_sub_agent_provider_manager(provider, provider_name)?;
        Ok(Rc::new(super::sub_agent_providers::SubAgentProviders(
            built,
        )))
    }

    /// Is this provider inside the operator's chain, when that chain is exhaustive?
    fn provider_allowed_by_chain(&self, name: &str) -> bool {
        let chain = self.chain();
        if !self.opts.chain_is_exhaustive || chain.is_empty() {
            return true;
        }
        let name = normalized(name);
        chain.contains(&name) || name == "auto"
    }

    fn build_delegation_candidates(&self) -> Vec<Candidate> {
        let mut names: LinkedHashSet<String> = LinkedHashSet::new();
        let chain = self.chain();
        let restricted = self.opts.chain_is_exhaustive && !chain.is_empty();
        let mut add = |name: String| {
            if !names.contains(&name) {
                names.insert(name);
            }
        };
        // A verified local provider is still a provider, and filtered by the chain.
        for name in &self.opts.verified_local_providers {
            let name = normalized(name);
            if name.is_empty() || (restricted && !chain.contains(&name)) {
                continue;
            }
            add(name);
        }
        // A strict chain is the whole pool.
        for (name, _) in self.opts.provider_credentials.iter().flatten() {
            let name = normalized(name);
            if name.is_empty() || name == "anthropic" || (restricted && !chain.contains(&name)) {
                continue;
            }
            if self.is_delegation_provider_available(&name) {
                add(name);
            }
        }

        let mut candidates = Vec::new();
        for name in names {
            // An unusable candidate is skipped.
            let Ok(model) = self.get_default_model_for_provider(&name) else {
                continue;
            };
            let config = self.build_delegation_provider_config(&name, &model);
            let Ok(provider) = create_provider(&config, &self.opts.provider_deps) else {
                continue;
            };
            candidates.push(Candidate {
                name,
                model,
                provider,
            });
        }
        candidates
    }

    /// The sub-agent's provider, built from the resolved tier.
    pub(super) fn create_delegation_provider(
        &self,
        resolved: &ResolvedDelegationProviderConfig,
    ) -> Result<Rc<dyn IAIProvider>, AppError> {
        create_provider(
            &self.build_delegation_provider_config(&resolved.name, &resolved.model),
            &self.opts.provider_deps,
        )
    }

    fn get_default_model_for_provider(&self, name: &str) -> Result<String, AppError> {
        for (_, spec) in &self.opts.config.tiers {
            let spec = sb_js::trim(spec);
            let Some((provider, model)) = spec.split_once(':') else {
                continue;
            };
            let model = sb_js::trim(model);
            if normalized(provider) == name && !model.is_empty() {
                return Ok(model.to_owned());
            }
        }
        // The deployment's configured model wins over any preset.
        if let Some(model) =
            lookup(self.opts.provider_models.as_ref(), name).filter(|m| !m.is_empty())
        {
            return Ok(model.clone());
        }
        if name == "claude" || name == "anthropic" {
            return Ok(DEFAULT_CLAUDE_MODEL.to_owned());
        }
        if let Some(preset) = provider_preset(name).filter(|p| !p.default_model.is_empty()) {
            return Ok(preset.default_model.to_owned());
        }
        Err(DelegationError::NoModel(name.to_owned()).into())
    }

    fn is_verified_local_provider(&self, name: &str) -> bool {
        let name = normalized(name);
        self.opts
            .verified_local_providers
            .iter()
            .any(|provider| normalized(provider) == name)
    }

    fn is_delegation_provider_available(&self, name: &str) -> bool {
        if self.is_verified_local_provider(name) {
            return true;
        }
        // Providers in health cooldown are skipped.
        if !self.opts.provider_health.is_available(name) {
            return false;
        }
        let has_key = |name: &str| self.opts.api_keys.get(name).is_some_and(|k| !k.is_empty());
        if name == "claude" || name == "anthropic" {
            let claude = self.credential("claude");
            let anthropic = self.credential("anthropic");
            let subscription = |c: Option<&ProviderCredential>| {
                c.is_some_and(|c| {
                    c.anthropic_auth_mode
                        == Some(sb_config::config::config_types::types::providers::AnthropicAuthMode::ClaudeSubscription)
                        && set(&c.anthropic_auth_token)
                })
            };
            return claude.is_some_and(|c| set(&c.api_key))
                || anthropic.is_some_and(|c| set(&c.api_key))
                || subscription(claude)
                || subscription(anthropic)
                || has_key("claude")
                || has_key("anthropic");
        }
        if name == "openai" {
            let subscribed = self.credential("openai").is_some_and(|c| {
                set(&c.api_key)
                    || c.openai_auth_mode
                        == Some(sb_config::config::config_types::types::providers::OpenAiAuthMode::ChatgptSubscription)
                    || set(&c.openai_chatgpt_auth_file)
                    || (set(&c.openai_subscription_access_token)
                        && set(&c.openai_subscription_account_id))
            });
            return subscribed || has_key("openai");
        }
        self.credential(name).is_some_and(|c| set(&c.api_key)) || has_key(name)
    }

    fn score_delegation_candidate(
        &self,
        tier: ModelTier,
        workload: ProviderWorkload,
        candidate: &Candidate,
    ) -> f64 {
        let capabilities = candidate.provider.capabilities();
        let lookup = self.model_intelligence.borrow().clone();
        let label = candidate.provider.name();
        let snapshot = get_provider_intelligence_snapshot(
            &candidate.name,
            Some(&candidate.model),
            lookup.as_deref(),
            Some(CapabilityView::Full(&capabilities)),
            Some(&label),
            None,
        );
        let workload_score = snapshot.workload_score(workload);
        let context_score = (snapshot.context_window / 1_000_000.0).min(1.0);
        let reasoning_score = if snapshot.capabilities.supports_thinking {
            1.0
        } else {
            0.45
        };
        let tool_score = if snapshot.capabilities.supports_tool_calling {
            1.0
        } else {
            0.25
        };
        let cheapness = self.get_cheapness_score(&snapshot, &candidate.name);
        let max_output_score = (capabilities.max_tokens / 64_000.0).min(1.0);

        match tier {
            ModelTier::Local => {
                let bonus = if self.is_verified_local_provider(&candidate.name) {
                    1.0
                } else {
                    0.0
                };
                (bonus * 0.7) + (cheapness * 0.2) + (workload_score * 0.1)
            }
            ModelTier::Cheap => (cheapness * 0.45) + (workload_score * 0.35) + (tool_score * 0.2),
            ModelTier::Premium => {
                (workload_score * 0.35)
                    + (reasoning_score * 0.2)
                    + (context_score * 0.15)
                    + (tool_score * 0.1)
                    + (max_output_score * 0.2)
            }
            ModelTier::Standard => {
                (workload_score * 0.4)
                    + (reasoning_score * 0.2)
                    + (tool_score * 0.2)
                    + (cheapness * 0.2)
            }
        }
    }

    fn get_cheapness_score(
        &self,
        snapshot: &ProviderIntelligenceSnapshot,
        provider_name: &str,
    ) -> f64 {
        if self.is_verified_local_provider(provider_name) {
            return 1.0;
        }
        let input = snapshot.economics.input_price_per_million;
        let output = snapshot.economics.output_price_per_million;
        if input.is_none() && output.is_none() {
            return 0.5;
        }
        match input.unwrap_or(0.0) + output.unwrap_or(0.0) {
            total if total <= 1.0 => 1.0,
            total if total <= 4.0 => 0.8,
            total if total <= 10.0 => 0.6,
            total if total <= 20.0 => 0.35,
            _ => 0.2,
        }
    }
}

#[cfg(test)]
impl DelegationManager {
    /// The names in the candidate pool, for [`super::chain_scope_tests`].
    pub(super) fn delegation_candidate_names(&self) -> Vec<String> {
        self.build_delegation_candidates()
            .into_iter()
            .map(|c| c.name)
            .collect()
    }
}

fn infer_delegation_workload(type_name: &str, tier: ModelTier) -> ProviderWorkload {
    let name = normalized(type_name);
    for (part, workload) in [
        ("review", ProviderWorkload::Review),
        ("analysis", ProviderWorkload::Analysis),
        ("document", ProviderWorkload::Documentation),
        ("implement", ProviderWorkload::Implementation),
        ("code", ProviderWorkload::Implementation),
        ("debug", ProviderWorkload::Debugging),
        ("plan", ProviderWorkload::Planning),
    ] {
        if name.contains(part) {
            return workload;
        }
    }
    match tier {
        ModelTier::Cheap => ProviderWorkload::Documentation,
        ModelTier::Standard => ProviderWorkload::Implementation,
        ModelTier::Premium => ProviderWorkload::Planning,
        ModelTier::Local => ProviderWorkload::Coordination,
    }
}
