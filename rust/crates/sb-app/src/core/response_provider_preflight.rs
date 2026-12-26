//! `core/response-provider-preflight.ts`: a health probe of every provider of a chain.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use sb_config::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::{JsString, to_lower_case, trim};
use sb_providers::agents::providers::codex_model_rejection::codex_subscription_probe_failure_message;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_registry::{
    ProviderConfig, ProviderCredential, create_provider, provider_preset,
};
use sb_providers::common::claude_subscription_auth::{
    InspectClaudeSubscriptionAuthOptions, inspect_claude_subscription_auth,
};
use sb_providers::common::openai_subscription_auth::{
    InspectOpenAiSubscriptionAuthOptions, inspect_open_ai_subscription_auth,
};

use super::provider_config::ProviderCredentialMap;

/// One provider that did not pass: `providerId`, `providerName`, `detail`.
pub use sb_values::common::setup_contract::SetupProviderFailure as ResponseProviderPreflightFailure;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResponseProviderPreflightResult {
    pub passed_provider_ids: Vec<String>,
    pub failures: Vec<ResponseProviderPreflightFailure>,
}

/// `createProvider` as the preflight calls it.
pub type CreateProvider =
    Rc<dyn Fn(&ProviderConfig, &ProviderDeps) -> Result<Rc<dyn IAIProvider>, AppError>>;

/// What the probe builds providers with.
pub struct PreflightDeps {
    pub providers: ProviderDeps,
    pub create: CreateProvider,
}

impl PreflightDeps {
    pub fn new(providers: ProviderDeps) -> Self {
        Self {
            providers,
            create: Rc::new(create_provider),
        }
    }
}

/// `preflightResponseProviders` as setup and the doctor call it: names, credentials, models and
/// base URLs. A test hands in another.
pub type Preflight = Rc<
    dyn Fn(
        Vec<String>,
        ProviderCredentialMap,
        Vec<(String, String)>,
        Vec<(String, String)>,
    ) -> Pin<Box<dyn Future<Output = Result<ResponseProviderPreflightResult, AppError>>>>,
>;

/// [`preflight_response_providers`] over `deps`.
pub fn preflight_with(deps: Rc<PreflightDeps>) -> Preflight {
    Rc::new(move |names, credentials, models, base_urls| {
        let deps = deps.clone();
        Box::pin(async move {
            preflight_response_providers(
                &names,
                &credentials,
                Some(&models),
                Some(&base_urls),
                &deps,
            )
            .await
        })
    })
}

fn provider_label(provider_id: &str) -> String {
    match provider_id {
        "claude" | "anthropic" => "Claude".to_owned(),
        "ollama" => "Ollama".to_owned(),
        _ => provider_preset(provider_id)
            .map_or(provider_id, |p| p.label)
            .to_owned(),
    }
}

fn set(value: Option<&String>) -> bool {
    value.is_some_and(|v| !v.is_empty())
}

fn is_openai_subscription_credential(credential: Option<&ProviderCredential>) -> bool {
    credential.is_some_and(|c| {
        c.openai_auth_mode == Some(OpenAiAuthMode::ChatgptSubscription)
            || (set(c.openai_subscription_access_token.as_ref())
                && set(c.openai_subscription_account_id.as_ref()))
            || set(c.openai_chatgpt_auth_file.as_ref())
    })
}

fn is_claude_subscription_credential(credential: Option<&ProviderCredential>) -> bool {
    credential.is_some_and(|c| {
        c.anthropic_auth_mode == Some(AnthropicAuthMode::ClaudeSubscription)
            && set(c.anthropic_auth_token.as_ref())
    })
}

fn claude_subscription_failure_detail(
    credential: Option<&ProviderCredential>,
    deps: &ProviderDeps,
) -> Result<String, AppError> {
    let inspection = inspect_claude_subscription_auth(InspectClaudeSubscriptionAuthOptions {
        auth_token: credential.and_then(|c| c.anthropic_auth_token.clone()),
        env: Some(&deps.env),
        platform: None,
        spawn_sync: Some(deps.spawn_sync.as_ref()),
    })?;
    if !inspection.ok {
        return Ok(inspection.detail);
    }
    Ok("Claude subscription health probe failed. Generate a new Claude auth token or switch Claude to API-key mode.".to_owned())
}

fn openai_subscription_failure_detail(
    credential: Option<&ProviderCredential>,
    provider: Option<&dyn IAIProvider>,
    deps: &ProviderDeps,
) -> Result<String, AppError> {
    // The reason the live probe captured, so that a model mismatch is not read as an auth
    // problem.
    if let Some(detail) = provider
        .and_then(IAIProvider::last_health_detail)
        .filter(|d| !d.is_empty())
    {
        return Ok(detail);
    }
    let text = |t: &String| JsString::from(t.as_str());
    let inspection = inspect_open_ai_subscription_auth(&InspectOpenAiSubscriptionAuthOptions {
        auth_file: credential.and_then(|c| c.openai_chatgpt_auth_file.clone()),
        access_token: credential
            .and_then(|c| c.openai_subscription_access_token.as_ref().map(text)),
        account_id: credential.and_then(|c| c.openai_subscription_account_id.as_ref().map(text)),
        env: Some(deps.env.clone()),
        now_ms: None,
        grace_ms: None,
    })?;
    if !inspection.ok {
        return Ok(format!(
            "{} Sign in again on this machine or switch OpenAI to API-key mode.",
            inspection.detail
        ));
    }
    Ok(codex_subscription_probe_failure_message())
}

fn generic_failure_detail(provider_id: &str, provider_name: &str) -> String {
    match provider_id {
        "claude" | "anthropic" => format!(
            "{provider_name} health check failed. Verify the API key or Claude auth token and network access."
        ),
        "openai" => format!(
            "{provider_name} health check failed. Verify the configured API key or subscription session."
        ),
        _ => format!(
            "{provider_name} health check failed. Verify the credential and network access."
        ),
    }
}

fn safe_failure_detail(
    provider_id: &str,
    provider_name: &str,
    credential: Option<&ProviderCredential>,
    provider: Option<&dyn IAIProvider>,
    deps: &ProviderDeps,
) -> Result<String, AppError> {
    if (provider_id == "claude" || provider_id == "anthropic")
        && is_claude_subscription_credential(credential)
    {
        return claude_subscription_failure_detail(credential, deps);
    }
    if provider_id == "openai" && is_openai_subscription_credential(credential) {
        return openai_subscription_failure_detail(credential, provider, deps);
    }
    Ok(generic_failure_detail(provider_id, provider_name))
}

pub fn format_provider_preflight_failures(failures: &[ResponseProviderPreflightFailure]) -> String {
    failures
        .iter()
        .map(|f| format!("{}: {}", f.provider_name, f.detail))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Probes each provider of `provider_names` in turn, once each.
///
/// The original then awaits the provider's `dispose()` or `close()`; no provider has either.
pub async fn preflight_response_providers(
    provider_names: &[String],
    credentials: &ProviderCredentialMap,
    models: Option<&[(String, String)]>,
    base_urls: Option<&[(String, String)]>,
    deps: &PreflightDeps,
) -> Result<ResponseProviderPreflightResult, AppError> {
    let mut seen = HashSet::new();
    let names: Vec<String> = provider_names
        .iter()
        .map(|p| to_lower_case(trim(p)))
        .filter(|p| !p.is_empty() && seen.insert(p.clone()))
        .collect();

    let lookup = |map: Option<&[(String, String)]>, id: &str| {
        map.and_then(|m| m.iter().find(|(k, _)| k == id))
            .map(|(_, v)| v.clone())
    };

    let mut out = ResponseProviderPreflightResult::default();
    for provider_id in names {
        let credential = credentials.get(&provider_id);
        let label = provider_label(&provider_id);
        let config = ProviderConfig {
            name: provider_id.clone(),
            credential: credential.cloned().unwrap_or_default(),
            model: lookup(models, &provider_id),
            base_url: lookup(base_urls, &provider_id),
            account_listed_model: None,
        };
        // What the original does inside its `try`; an error of it is a failed probe.
        let probed: Result<Option<(String, String)>, AppError> = async {
            let provider = (deps.create)(&config, &deps.providers)?;
            let healthy = match provider.health_check() {
                Some(check) => check.await?,
                None => true,
            };
            if healthy {
                return Ok(None);
            }
            let name = provider.name();
            let detail = safe_failure_detail(
                &provider_id,
                &name,
                credential,
                Some(provider.as_ref()),
                &deps.providers,
            )?;
            Ok(Some((name, detail)))
        }
        .await;
        let failed = match probed {
            Ok(None) => {
                out.passed_provider_ids.push(provider_id);
                continue;
            }
            Ok(Some(failed)) => failed,
            Err(_) => {
                let detail =
                    safe_failure_detail(&provider_id, &label, credential, None, &deps.providers)?;
                (label, detail)
            }
        };
        out.failures.push(ResponseProviderPreflightFailure {
            provider_id,
            provider_name: failed.0,
            detail: failed.1,
        });
    }
    Ok(out)
}
