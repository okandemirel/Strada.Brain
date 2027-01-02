//! AI provider initialization, embedding resolution and related helpers
//! (`core/bootstrap-providers.ts`).

use std::collections::HashSet;
use std::rc::Rc;

use sb_config::config::config_types::Config;
use sb_config::config::config_types::types::providers::{EmbeddingProvider, OpenAiAuthMode};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_js::json::Value;
use sb_js::{to_lower_case, trim};
use sb_log::{Meta, MetaValue, logger::Logger};
use sb_net::net::{Fetch, RequestInit};
use sb_providers::agents::providers::claude::{ClaudeAuth, ClaudeProvider};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_manager::{
    ProviderManager, ProviderManagerDeps, ProviderManagerOptions,
};
use sb_providers::agents::providers::provider_model_catalog::{
    ProviderModelCatalog, ProviderModelCatalogOptions,
};
use sb_providers::agents::providers::provider_model_catalog_store::create_provider_model_catalog_store;
use sb_providers::agents::providers::provider_outage::set_live_chain_member_names;
use sb_providers::agents::providers::provider_registry::{
    ChainOverrides, ProviderCredential, build_provider_chain,
};
use sb_providers::agents::providers::selection::model_pins::install_model_pins;
use sb_providers::agents::providers::selection::probe_seats::probe_seats;
use sb_providers::agents::providers::selection::served_list::load_served_lists;
use sb_providers::agents::providers::subscription_credential::{
    SubscriptionCredentialFields, seat_credential_secret,
};
use sb_providers::agents::providers::validate_configured_model::validate_configured_model;
use sb_retrieval::rag::embeddings::embedding_cache::{
    CachedEmbeddingProvider, CachedEmbeddingProviderOptions,
};
use sb_retrieval::rag::embeddings::embedding_resolver::{
    collect_api_keys, describe_embedding_resolution_failure, resolve_embedding_provider,
};
use sb_rt::{AbortSignal, start};
use sb_sqlite::Db;
use sb_values::common::cost_model::mark_provider_flat_fee;

use super::app_error::app_error;
use super::bootstrap_stages::bootstrap_stages_types::{
    BootstrapEmbeddingStatus, EmbeddingResolutionResult, EmbeddingState, ProviderInitResult,
    ServedModels,
};
use super::chain_readiness::{
    ChainReadinessState, ChainReadinessVerdict, evaluate_chain_readiness,
};
use super::provider_config::{
    ProviderCredentialMap, collect_provider_credentials, has_configured_anthropic_subscription,
    has_configured_openai_subscription, has_usable_provider_config, normalize_provider_names,
};
use super::response_provider_preflight::{
    Preflight, ResponseProviderPreflightResult, format_provider_preflight_failures,
};

/// The resolved embedding provider and where it came from.
pub struct EmbeddingSourceResult {
    pub provider: Rc<dyn IEmbeddingProvider>,
    pub source: String,
}

/// `resolveEmbeddingProvider(config)`; `Err` is what it throws.
pub type EmbeddingSource = Rc<dyn Fn(&Config) -> Result<Option<EmbeddingSourceResult>, String>>;

/// The resolver the product uses.
pub fn default_embedding_source(http: Rc<dyn Fetch>) -> EmbeddingSource {
    Rc::new(move |config| {
        Ok(
            resolve_embedding_provider(config, http.clone()).map(|resolution| {
                EmbeddingSourceResult {
                    source: resolution.source,
                    provider: resolution.provider.into_provider(),
                }
            }),
        )
    })
}

/// What initialization reaches that is not its own.
pub struct ProviderBootDeps {
    pub providers: ProviderDeps,
    pub health: ProviderHealthRegistry,
    pub db: Db,
    pub preflight: Preflight,
}

/// `provider-config` order of `collectProviderCredentials`.
const CREDENTIAL_ORDER: [&str; 16] = [
    "claude",
    "anthropic",
    "openai",
    "deepseek",
    "qwen",
    "kimi",
    "minimax",
    "groq",
    "mistral",
    "together",
    "fireworks",
    "gemini",
    "opencode",
    "opencode2",
    "opencode3",
    "openrouter",
];

pub(crate) fn ordered(credentials: &ProviderCredentialMap) -> Vec<(String, ProviderCredential)> {
    CREDENTIAL_ORDER
        .iter()
        .filter_map(|name| {
            credentials
                .get(*name)
                .map(|c| ((*name).to_owned(), c.clone()))
        })
        .collect()
}

fn meta<const N: usize>(entries: [(&str, MetaValue); N]) -> Meta {
    entries.into_iter().collect()
}

fn strings(names: &[String]) -> MetaValue {
    names
        .iter()
        .map(|n| Value::from(n.as_str()))
        .collect::<Vec<_>>()
        .into()
}

fn set(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|v| !v.is_empty())
}

/// Names of providers with a key, but the two Claude aliases and the excluded; a configured
/// subscription puts `claude` or `openai` in front.
fn detect_available_provider_names(
    api_keys: &[(&str, Option<String>)],
    config: &Config,
    exclude: Option<&HashSet<String>>,
) -> Vec<String> {
    let excluded = |name: &str| exclude.is_some_and(|e| e.contains(name));
    let mut names: Vec<String> = api_keys
        .iter()
        .filter(|(name, key)| {
            *name != "claude" && *name != "anthropic" && set(key) && !excluded(name)
        })
        .map(|(name, _)| (*name).to_owned())
        .collect();
    if has_configured_anthropic_subscription(config)
        && !names.iter().any(|n| n == "claude")
        && !excluded("claude")
    {
        names.insert(0, "claude".to_owned());
    }
    if has_configured_openai_subscription(config)
        && !names.iter().any(|n| n == "openai")
        && !excluded("openai")
    {
        names.insert(0, "openai".to_owned());
    }
    names
}

/// Zeroes the metered rate of every provider with a flat-fee subscription and names them.
pub fn apply_flat_fee_rates(config: &Config, logger: &'static Logger) -> Vec<String> {
    let mut marked = Vec::new();
    if config.openai_auth_mode == OpenAiAuthMode::ChatgptSubscription {
        mark_provider_flat_fee("openai");
        marked.push("openai".to_owned());
    }
    if has_configured_anthropic_subscription(config) {
        mark_provider_flat_fee("claude");
        marked.push("claude".to_owned());
    }
    for name in &marked {
        let _ = logger.info(
            format!("{name} metered cost rate zeroed: subscription auth is flat-fee"),
            None,
        );
    }
    marked
}

struct Chain<'a> {
    credentials: &'a [(String, ProviderCredential)],
    config: &'a Config,
    base_urls: &'a [(String, String)],
    deps: &'a ProviderBootDeps,
}

impl Chain<'_> {
    fn build(&self, names: &[String]) -> Result<Rc<dyn IAIProvider>, AppError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(provider) = sb_providers::agents::providers::test_edges::whole() {
            return Ok(provider);
        }
        let overrides = ChainOverrides {
            models: self.config.provider_models.clone().unwrap_or_default(),
            base_urls: self.base_urls.to_vec(),
            attempt_timeout_ms: Some(self.config.llm_provider_first_response_timeout_ms),
            ..ChainOverrides::default()
        };
        let chain = build_provider_chain(
            names,
            self.credentials,
            overrides,
            &self.deps.providers,
            &self.deps.health,
        )?;
        Ok(chain)
    }
}

async fn preflight(
    deps: &ProviderBootDeps,
    names: Vec<String>,
    credentials: &ProviderCredentialMap,
    config: &Config,
    base_urls: &[(String, String)],
) -> Result<ResponseProviderPreflightResult, AppError> {
    start((deps.preflight)(
        names,
        credentials.clone(),
        config.provider_models.clone().unwrap_or_default(),
        base_urls.to_vec(),
    ))
    .await
}

fn model_override<'a>(list: Option<&'a [(String, String)]>, name: &str) -> Option<&'a str> {
    list?
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

pub async fn initialize_ai_provider(
    config: &Config,
    deps: &ProviderBootDeps,
    logger: &'static Logger,
) -> Result<ProviderInitResult, AppError> {
    // Before the first provider is built: MODEL_PINS holds with model selection off too.
    let _ = install_model_pins(Rc::new(config.model_selection.pins.clone()));
    let api_keys = collect_api_keys(config);
    let credentials = collect_provider_credentials(config);
    let credential_list = ordered(&credentials);
    let mut notices: Vec<String> = Vec::new();
    let mut health_check_passed: Option<bool> = None;
    let mut chain_readiness: Option<ChainReadinessVerdict> = None;
    let ollama_base_url = config
        .ollama_base_url
        .clone()
        .unwrap_or_else(|| "http://localhost:11434".to_owned());

    // The configured overrides, then ollama's, which replaces one of the same name in place.
    let mut base_urls: Vec<(String, String)> =
        config.provider_base_urls.clone().unwrap_or_default();
    match base_urls.iter_mut().find(|(k, _)| k == "ollama") {
        Some(entry) => entry.1.clone_from(&ollama_base_url),
        None => base_urls.push(("ollama".to_owned(), ollama_base_url.clone())),
    }
    let chain = Chain {
        credentials: &credential_list,
        config,
        base_urls: &base_urls,
        deps,
    };

    let default_provider: Rc<dyn IAIProvider>;
    let mut default_order: Vec<String>;

    let provider_chain = config.provider_chain.as_deref().filter(|c| !c.is_empty());
    let anthropic_key = config
        .anthropic_api_key
        .as_deref()
        .filter(|k| !k.is_empty());
    let claude_subscription = has_configured_anthropic_subscription(config);

    if let Some(requested) = provider_chain {
        // 1) Explicit provider chain
        let requested = normalize_provider_names(Some(requested));
        let configured: Vec<String> = requested
            .iter()
            .filter(|name| {
                (*name == "openai" && has_configured_openai_subscription(config))
                    || has_usable_provider_config(name, &api_keys, Some(config))
            })
            .cloned()
            .collect();
        let unavailable: Vec<String> = requested
            .iter()
            .filter(|name| !configured.contains(name))
            .cloned()
            .collect();
        if !unavailable.is_empty() {
            return Err(app_error(
                format!(
                    "Configured AI providers are missing usable credentials: {}.",
                    unavailable.join(", ")
                ),
                "NO_AI_PROVIDER",
            ));
        }

        let result = preflight(deps, configured.clone(), &credentials, config, &base_urls).await?;
        let verdict = evaluate_chain_readiness(&result, &configured);
        if verdict.state == ChainReadinessState::Unavailable {
            return Err(app_error(
                verdict
                    .error
                    .unwrap_or_else(|| "Configured AI providers failed preflight.".to_owned()),
                "NO_HEALTHY_AI_PROVIDER",
            ));
        }
        if verdict.state == ChainReadinessState::Degraded {
            let primary_failed = verdict.primary_failed;
            notices.push(verdict.warning.clone().unwrap_or_else(|| {
                "Some configured AI providers failed preflight and were skipped.".to_owned()
            }));
            let failed: Vec<String> = result
                .failures
                .iter()
                .map(|f| f.provider_id.clone())
                .collect();
            let mut details = meta([
                ("failed", strings(&failed)),
                ("healthy", strings(&result.passed_provider_ids)),
            ]);
            if primary_failed {
                details.insert(
                    "demotedPrimary",
                    verdict
                        .primary_provider_id
                        .clone()
                        .map_or(Value::Undefined, |id| Value::from(id.as_str())),
                );
            }
            let _ = logger.warn(
                if primary_failed {
                    "Primary AI provider failed preflight; falling back"
                } else {
                    "Some AI providers failed preflight; continuing with healthy providers"
                },
                Some(details),
            );
        }
        chain_readiness = Some(verdict);

        // Demote, don't drop: a configured provider that failed preflight stays at the tail.
        let demoted: Vec<String> = configured
            .iter()
            .map(|n| to_lower_case(trim(n)))
            .filter(|n| !n.is_empty() && !result.passed_provider_ids.contains(n))
            .collect();
        let mut chain_order = result.passed_provider_ids.clone();
        chain_order.extend(demoted.iter().cloned());
        default_order = chain_order.clone();
        let mut provider = chain.build(&chain_order)?;
        let mut details = meta([("chain", strings(&chain_order))]);
        if !demoted.is_empty() {
            details.insert("demotedTail", strings(&demoted));
        }
        let _ = logger.info("AI provider chain initialized", Some(details));

        // Additional providers with valid keys as silent fallbacks.
        let additional = detect_available_provider_names(
            &api_keys,
            config,
            Some(&configured.iter().cloned().collect()),
        );
        if !additional.is_empty() && config.provider_chain_strict {
            notices.push(format!(
                "PROVIDER_CHAIN is strict: not appending {} (credentials present, chain unchanged)",
                additional.join(", ")
            ));
        } else if !additional.is_empty() {
            let fallback = preflight(deps, additional, &credentials, config, &base_urls).await?;
            if !fallback.passed_provider_ids.is_empty() {
                let mut all = default_order.clone();
                all.extend(fallback.passed_provider_ids.iter().cloned());
                default_order = all.clone();
                provider = chain.build(&all)?;
                notices.push(format!(
                    "Auto-appended fallback providers: {}",
                    fallback.passed_provider_ids.join(", ")
                ));
                let _ = logger.warn(
                    "AI provider chain with auto-fallbacks",
                    Some(meta([("chain", strings(&all))])),
                );
            }
        }
        default_provider = provider;
    } else if anthropic_key.is_some() || claude_subscription {
        // 2) Anthropic key present: ClaudeProvider directly
        default_order = vec!["claude".to_owned()];
        let auth = if claude_subscription {
            ClaudeAuth::Subscription(config.anthropic_auth_token.clone().unwrap_or_default())
        } else {
            ClaudeAuth::ApiKey(anthropic_key.unwrap_or_default().to_owned())
        };
        default_provider = Rc::new(ClaudeProvider::new(
            auth,
            None,
            deps.providers.http.clone(),
            &deps.providers.env.now(),
        ));
        let _ = logger.info(
            "AI provider initialized",
            Some(meta([(
                "name",
                Value::from(default_provider.name()).into(),
            )])),
        );
    } else {
        // 3) Auto-detect from the keys there are
        let detected = detect_available_provider_names(&api_keys, config, None);
        if detected.is_empty() {
            return Err(app_error(
                "No AI provider configured. Please set at least one provider API key.",
                "NO_AI_PROVIDER",
            ));
        }
        let result = preflight(deps, detected.clone(), &credentials, config, &base_urls).await?;
        let verdict = evaluate_chain_readiness(&result, &detected);
        if verdict.state == ChainReadinessState::Unavailable {
            return Err(app_error(
                format!(
                    "No AI provider passed preflight. {}",
                    format_provider_preflight_failures(&result.failures)
                ),
                "NO_HEALTHY_AI_PROVIDER",
            ));
        }
        if verdict.state == ChainReadinessState::Degraded {
            notices.push(verdict.warning.clone().unwrap_or_else(|| {
                "Some configured AI providers failed preflight and were skipped.".to_owned()
            }));
            let failures: Vec<Value> = result
                .failures
                .iter()
                .map(|f| {
                    sb_js::json::Value::Object(
                        [
                            ("providerId", Value::from(f.provider_id.as_str())),
                            ("providerName", Value::from(f.provider_name.as_str())),
                            ("detail", Value::from(f.detail.as_str())),
                        ]
                        .into_iter()
                        .collect(),
                    )
                })
                .collect();
            let _ = logger.warn(
                "Configured AI providers failed preflight",
                Some(meta([("failedProviders", failures.into())])),
            );
        }
        chain_readiness = Some(verdict);
        default_order = result.passed_provider_ids.clone();
        default_provider = chain.build(&result.passed_provider_ids)?;
        let _ = logger.info(
            "AI provider auto-detected from available keys",
            Some(meta([("chain", strings(&result.passed_provider_ids))])),
        );
    }

    // The waits for a cooled chain measure the members of the chain that was built.
    set_live_chain_member_names(&default_order);

    // A bench belongs to the endpoint that earned it.
    {
        let mut identities: Vec<(String, String)> = Vec::new();
        for name in &default_order {
            if trim(name).is_empty() {
                continue;
            }
            let credential = credentials.get(name).map(|c| SubscriptionCredentialFields {
                api_key: c.api_key.clone(),
                anthropic_auth_mode: c.anthropic_auth_mode,
                anthropic_auth_token: c.anthropic_auth_token.clone(),
                openai_auth_mode: c.openai_auth_mode,
                openai_chatgpt_auth_file: c.openai_chatgpt_auth_file.clone(),
                openai_subscription_access_token: c.openai_subscription_access_token.clone(),
                openai_subscription_account_id: c.openai_subscription_account_id.clone(),
            });
            let api_key = api_keys
                .iter()
                .find(|(k, _)| k == name)
                .and_then(|(_, v)| v.as_deref());
            let secret = seat_credential_secret(name, credential.as_ref(), api_key)?
                .map(|s| s.to_string_lossy());
            let identity = ProviderHealthRegistry::seat_identity(
                model_override(Some(&base_urls), name),
                model_override(config.provider_models.as_deref(), name),
                secret.as_deref(),
            );
            match identities.iter_mut().find(|(k, _)| k == name) {
                Some(entry) => entry.1 = identity,
                None => identities.push((name.clone(), identity)),
            }
        }
        let cleared = deps.health.reconcile_seat_identities(&identities);
        if !cleared.is_empty() {
            let _ = logger.info(
                "Cleared provider health earned by a different endpoint/model",
                Some(meta([("providers", strings(&cleared))])),
            );
        }
    }

    // Health check: warn only.
    if default_provider.health_check().is_some() {
        let provider = default_provider.clone();
        let passed = start(async move {
            match provider.health_check() {
                Some(check) => check.await,
                None => Ok(false),
            }
        })
        .await?;
        health_check_passed = Some(passed);
        let details = Some(meta([(
            "name",
            Value::from(default_provider.name()).into(),
        )]));
        let _ = if passed {
            logger.info("AI provider health check passed", details)
        } else {
            logger.warn(
                "AI provider health check failed — API may be unreachable or key invalid",
                details,
            )
        };
    }

    let manager = ProviderManager::new(
        ProviderManagerOptions {
            default_provider: default_provider.clone(),
            credentials: credential_list.clone(),
            model_overrides: config.provider_models.clone(),
            preferences_db_path: Some(config.memory.db_path.clone()),
            default_provider_order: default_order.clone(),
            ollama_base_url: Some(ollama_base_url.clone()),
            base_url_overrides: config.provider_base_urls.clone(),
            provider_response_timeout_ms: Some(config.llm_provider_first_response_timeout_ms),
            chain_is_exhaustive: config.provider_chain_strict,
        },
        ProviderManagerDeps {
            db: deps.db.clone(),
            providers: deps.providers.clone(),
            health: deps.health.clone(),
        },
    )?;

    // Verify that Ollama is reachable before it is marked available for routing.
    let ollama_wanted = provider_chain.is_some_and(|c| {
        normalize_provider_names(Some(c))
            .iter()
            .any(|n| n == "ollama")
    }) || config.rag.provider == EmbeddingProvider::Ollama;
    let probed = match AbortSignal::timeout(3_000.0) {
        Ok(signal) => deps
            .providers
            .http
            .fetch(
                &format!("{ollama_base_url}/api/tags"),
                RequestInit {
                    method: None,
                    headers: Vec::new(),
                    body: None,
                    signal: Some(signal),
                    manual_redirect: false,
                },
            )
            .await
            .ok(),
        Err(_) => None,
    };
    match probed {
        Some(response) if response.ok() => {
            manager.set_ollama_verified(true);
            let _ = logger.info(
                "Ollama verified as reachable",
                Some(meta([(
                    "baseUrl",
                    Value::from(ollama_base_url.as_str()).into(),
                )])),
            );
        }
        Some(response) if ollama_wanted => {
            let notice = format!(
                "Ollama is configured but returned HTTP {} at {ollama_base_url}; excluding from routing. Check that Ollama is running.",
                response.status
            );
            notices.push(notice.clone());
            let _ = logger.warn(notice, None);
        }
        None if ollama_wanted => {
            let notice = format!(
                "Ollama is configured but unreachable at {ollama_base_url}; excluding from routing. Start Ollama ('ollama serve') or fix OLLAMA_BASE_URL."
            );
            notices.push(notice.clone());
            let _ = logger.warn(notice, None);
        }
        _ => {
            let _ = logger.debug("Ollama not reachable, excluding from routing", None);
        }
    }

    // Wire the served catalog: warm from the snapshot on disk, then refresh without blocking.
    const CATALOG_TTL_MS: f64 = 6.0 * 60.0 * 60.0 * 1000.0;
    const CATALOG_AUTO_REFRESH_MS: f64 = 30.0 * 60.0 * 1000.0;
    let store = create_provider_model_catalog_store(Some(&config.memory.db_path));
    let loader = manager.clone();
    let options = ProviderModelCatalogOptions {
        // Each seat's own list through its own bare provider, never a chain.
        load: Rc::new(move |is_due| {
            let manager = loader.clone();
            start(async move {
                let seats: Vec<String> = manager
                    .list_available()
                    .into_iter()
                    .map(|e| e.name)
                    .collect();
                let by_name = manager.clone();
                Ok(load_served_lists(
                    &seats,
                    Rc::new(move |seat| Ok(by_name.get_primary_provider_by_name(seat, None))),
                    |seat| is_due(seat),
                )
                .await)
            })
        }),
        now: Rc::new(sb_rt::date_now),
        ttl_ms: CATALOG_TTL_MS,
        persist: Some(Rc::new(store)),
        set_interval: None,
    };
    let catalog = start(ProviderModelCatalog::create(options)).await?;
    manager.set_model_catalog(Some(Rc::new(catalog.clone())));
    // Not awaited: must not block startup and must not break boot if it fails.
    let refreshing = manager.refresh_model_catalog();
    let validated = (manager.clone(), catalog.clone());
    let _ = start(async move {
        match refreshing.await {
            Ok(_) => {
                let (manager, catalog) = validated;
                for entry in manager.list_available() {
                    let live: Vec<String> = catalog
                        .get_provider_models(&entry.name)
                        .into_iter()
                        .map(|m| m.id)
                        .collect();
                    let result =
                        validate_configured_model(&entry.name, &entry.default_model, &live);
                    if !result.ok {
                        let mut details = meta([
                            ("provider", Value::from(entry.name.as_str()).into()),
                            (
                                "configuredModel",
                                Value::from(entry.default_model.as_str()).into(),
                            ),
                        ]);
                        details.insert(
                            "suggestion",
                            result
                                .corrected
                                .map_or(Value::Undefined, |c| Value::from(c.as_str())),
                        );
                        details.insert(
                            "reason",
                            result
                                .reason
                                .map_or(Value::Undefined, |c| Value::from(c.as_str())),
                        );
                        let _ = logger.warn(
                            "Configured model not offered by provider — it may fail; pick a current model",
                            Some(details),
                        );
                    }
                }
            }
            Err(error) => {
                let _ = logger.warn(
                    "Initial provider model catalog refresh failed",
                    Some(meta([(
                        "error",
                        Value::from(error.to_string().as_str()).into(),
                    )])),
                );
            }
        }
    });
    catalog.start_auto_refresh(CATALOG_AUTO_REFRESH_MS);

    let _ = logger.info(
        "ProviderManager initialized with per-chat switching support",
        None,
    );

    let seats = probe_seats(
        manager.clone(),
        credential_list,
        base_urls,
        deps.providers.clone(),
    );
    Ok(ProviderInitResult {
        manager,
        notices,
        health_check_passed,
        served: Some(ServedModels { catalog, seats }),
        chain_readiness,
    })
}

/// `message` is the thrown error's, or the value as a string.
pub fn is_transient_embedding_verification_error(message: &str) -> bool {
    let message = to_lower_case(message);
    [
        "fetch failed",
        "network",
        "timed out",
        "timeout",
        "aborted",
        "econnreset",
        "econnrefused",
        "enotfound",
        "eai_again",
        "etimedout",
        "rate-limited",
        "429",
        "api error 500",
        "api error 502",
        "api error 503",
        "api error 504",
    ]
    .iter()
    .any(|token| message.contains(token))
}

pub fn describe_embedding_consumers(config: &Config) -> Vec<String> {
    let mut consumers = Vec::new();
    if config.rag.enabled {
        consumers.push("RAG".to_owned());
    }
    if config.memory.enabled {
        consumers.push("memory/learning".to_owned());
    }
    consumers
}

fn status(
    config: &Config,
    state: EmbeddingState,
    notice: Option<String>,
) -> BootstrapEmbeddingStatus {
    BootstrapEmbeddingStatus {
        state,
        rag_enabled: config.rag.enabled,
        configured_provider: config.rag.provider.as_str().to_owned(),
        configured_model: config.rag.model.clone(),
        configured_dimensions: config.rag.dimensions,
        resolved_provider_name: None,
        resolution_source: None,
        active_dimensions: None,
        verified: false,
        using_hash_fallback: true,
        notice,
    }
}

fn degraded(config: &Config, notice: String) -> EmbeddingResolutionResult<CachedEmbeddingProvider> {
    EmbeddingResolutionResult {
        cached_provider: None,
        status: status(config, EmbeddingState::Degraded, Some(notice.clone())),
        notice: Some(notice),
    }
}

/// Resolves and caches the embedding provider apart from the RAG pipeline, so that memory and
/// learning share it.
pub async fn resolve_and_cache_embeddings(
    config: &Config,
    source: &EmbeddingSource,
    http: &Rc<dyn Fetch>,
    logger: &'static Logger,
) -> EmbeddingResolutionResult<CachedEmbeddingProvider> {
    let consumers = describe_embedding_consumers(config);
    if consumers.is_empty() {
        let _ = logger.info(
            "Embeddings: semantic subsystems disabled by configuration, no embedding provider resolved",
            None,
        );
        return EmbeddingResolutionResult {
            cached_provider: None,
            notice: None,
            status: status(
                config,
                EmbeddingState::Disabled,
                Some("RAG and semantic memory are disabled by configuration".to_owned()),
            ),
        };
    }
    if !config.rag.enabled {
        let _ = logger.info(
            "Embeddings: RAG disabled, but keeping embeddings active for memory/learning",
            None,
        );
    }
    let label = consumers.join(" and ");
    match resolve(config, source, http, &consumers, &label, logger).await {
        Ok(result) => result,
        Err(error) => {
            let notice = format!("Embeddings unavailable: initialization failed for {label}.");
            let _ = logger.warn(
                "Embedding resolution failed",
                Some(meta([
                    ("error", Value::from(error.as_str()).into()),
                    ("consumers", strings(&consumers)),
                ])),
            );
            degraded(config, notice)
        }
    }
}

async fn resolve(
    config: &Config,
    source: &EmbeddingSource,
    http: &Rc<dyn Fetch>,
    consumers: &[String],
    label: &str,
    logger: &'static Logger,
) -> Result<EmbeddingResolutionResult<CachedEmbeddingProvider>, String> {
    let Some(resolution) = source(config)? else {
        let notice = describe_embedding_resolution_failure(config, label);
        let _ = logger.warn(
            "Embeddings: no compatible embedding provider found",
            Some(meta([("consumers", strings(consumers))])),
        );
        return Ok(degraded(config, notice));
    };
    let name = resolution.provider.name();
    let dimensions = resolution.provider.dimensions();
    let _ = logger.info(
        format!("Embeddings: using {name}"),
        Some(meta([
            ("source", Value::from(resolution.source.as_str()).into()),
            ("dimensions", Value::from(dimensions).into()),
        ])),
    );

    // A local endpoint that is not reachable would fail every embed call: check it first.
    if to_lower_case(&name).starts_with("ollama") {
        let base_url = config
            .rag
            .base_url
            .clone()
            .or_else(|| config.ollama_base_url.clone())
            .unwrap_or_else(|| "http://localhost:11434".to_owned());
        let mut reachable = false;
        if let Ok(signal) = AbortSignal::timeout(3_000.0)
            && let Ok(response) = http
                .fetch(
                    &format!("{base_url}/api/tags"),
                    RequestInit {
                        method: None,
                        headers: Vec::new(),
                        body: None,
                        signal: Some(signal),
                        manual_redirect: false,
                    },
                )
                .await
        {
            reachable = response.ok();
        }
        if !reachable {
            let notice = format!(
                "Embeddings unavailable for {label}: the local Ollama embedding endpoint at {base_url} is not reachable. \
                 Start Ollama and pull an embedding model (e.g. `ollama pull nomic-embed-text`), or set OPENAI_API_KEY / GEMINI_API_KEY. \
                 Falling back to low-quality hash embeddings for now."
            );
            let _ = logger.warn(
                "Embeddings: Ollama selected but unreachable; using hash fallback",
                Some(meta([
                    ("provider", Value::from(name.as_str()).into()),
                    ("baseUrl", Value::from(base_url.as_str()).into()),
                    ("consumers", strings(consumers)),
                ])),
            );
            return Ok(degraded(config, notice));
        }
    }

    let cached = Rc::new(CachedEmbeddingProvider::new(
        resolution.provider,
        CachedEmbeddingProviderOptions {
            persist_path: Some(sb_js::path::join(&[&config.memory.db_path, "cache"])),
            ..CachedEmbeddingProviderOptions::default()
        },
    ));
    let initialized = cached.clone();
    start(async move { initialized.initialize().await })
        .await
        .map_err(|e| e.to_string())?;

    Ok(EmbeddingResolutionResult {
        cached_provider: Some(cached),
        notice: None,
        status: BootstrapEmbeddingStatus {
            resolved_provider_name: Some(name),
            resolution_source: Some(resolution.source),
            active_dimensions: Some(dimensions),
            using_hash_fallback: false,
            ..status(config, EmbeddingState::Active, None)
        },
    })
}
