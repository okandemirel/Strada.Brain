//! The provider routes: the live model lists and the two subscription sign-ins.

use sb_config::presets::{PROVIDER_MODEL_OPTIONS, get_preset};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::json::{self, Object, Value};
use sb_js::{to_lower_case, to_upper_case, trim};
use sb_providers::agents::providers::provider_registry::{
    ProviderConfig, ProviderCredential, provider_preset,
};
use sb_providers::common::claude_cli_login::{get_claude_install_hint, is_claude_cli_available};
use sb_providers::common::claude_subscription_auth::{
    InspectClaudeSubscriptionAuthOptions, inspect_claude_subscription_auth,
};
use sb_providers::common::openai_codex_login::{get_codex_install_hint, is_codex_cli_available};
use sb_providers::common::openai_subscription_auth::{
    InspectOpenAiSubscriptionAuthOptions, ensure_open_ai_subscription_auth,
};
use sb_rt::{Task, all, race, set_timeout, start};

use super::SetupWizard;
use super::env_lines::{chain_of, matches};
use super::env_schema::*;
use super::js::{Thrown, member, string_of, text, trimmed, truthy};
use super::server::{Answer, InternalError, RequestBody};

const PROBE_TIMEOUT_MS: f64 = 8_000.0;

fn providers_answer(found: Vec<(String, Vec<String>)>) -> Answer {
    let providers = found
        .into_iter()
        .map(|(name, models)| {
            let mut out = Object::new();
            out.insert("name", name.as_str());
            out.insert(
                "models",
                Value::Array(models.iter().map(|m| m.as_str().into()).collect()),
            );
            Value::Object(out)
        })
        .collect();
    let mut out = Object::new();
    out.insert("providers", Value::Array(providers));
    Answer::json(200, &Value::Object(out))
}

fn or_null(value: Option<Value>) -> Value {
    value.unwrap_or(Value::Null)
}

impl SetupWizard {
    /// The providers whose key is in the environment, never in the request.
    fn configured_provider_keys(&self) -> Vec<(&'static str, String, Option<String>)> {
        let env = &self.0.deps.env;
        let set = |key: &str| {
            env.get(key)
                .map(|v| trim(v))
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        };
        let base_url = set("OPENCODE_BASE_URL");
        PROVIDER_ID_TO_ENV_KEY
            .iter()
            .filter_map(|(provider, key)| {
                let base_url = base_url.clone().filter(|_| *provider == "opencode");
                Some((*provider, set(key)?, base_url))
            })
            .collect()
    }

    pub(super) async fn handle_setup_provider_models(&self) -> Result<Answer, InternalError> {
        let probes: Vec<Task<(String, Vec<String>)>> = self
            .configured_provider_keys()
            .into_iter()
            .map(|(provider, key, base_url)| {
                let wizard = self.clone();
                start(async move {
                    let models = wizard.probe_provider_models(provider, key, base_url).await;
                    (provider.to_owned(), models)
                })
            })
            .collect();
        let mut found = all(probes).await;
        found.retain(|(_, models)| !models.is_empty());
        Ok(providers_answer(found))
    }

    /// `POST`: the key travels in the body, never in the URL.
    pub(super) async fn handle_setup_provider_models_probe(
        &self,
        body: RequestBody,
    ) -> Result<Answer, InternalError> {
        // A body that cannot be read probes nothing.
        let body = body.read().await?;
        let payload = match json::parse(&body) {
            Ok(value) if !body.is_empty() => value,
            _ => Value::Object(Object::new()),
        };
        let text = |name: &str| {
            payload
                .as_object()
                .and_then(|o| o.get(name))
                .and_then(Value::as_str)
                .map(|s| s.to_string_lossy())
                .unwrap_or_default()
        };
        let provider = to_lower_case(trim(&text("provider")));
        let key = text("key");
        let base_url = Some(trim(&text("baseUrl")).to_owned()).filter(|u| !u.is_empty());

        let mut found = Vec::new();
        if KNOWN_PROVIDERS.contains(&provider.as_str()) && !key.is_empty() {
            let (wizard, probed) = (self.clone(), provider.clone());
            let models =
                start(async move { wizard.probe_provider_models(&probed, key, base_url).await })
                    .await;
            if !models.is_empty() {
                found.push((provider, models));
            }
        }
        Ok(providers_answer(found))
    }

    /// The live list of one provider; empty on an error, a timeout or a provider without one.
    async fn probe_provider_models(
        &self,
        name: &str,
        api_key: String,
        base_url: Option<String>,
    ) -> Vec<String> {
        let config = ProviderConfig {
            name: name.to_owned(),
            credential: ProviderCredential {
                api_key: Some(api_key),
                ..ProviderCredential::default()
            },
            base_url,
            ..ProviderConfig::default()
        };
        let Ok(provider) = (self.0.deps.probe_factory)(&config) else {
            return Vec::new();
        };
        if provider.list_models().is_none() {
            return Vec::new();
        }
        let timeout: Task<Vec<String>> = Task::pending();
        let late = timeout.clone();
        set_timeout(PROBE_TIMEOUT_MS, move || late.settle(Vec::new())).unref();
        // A rejection, also one after the timeout has won, is an empty list.
        let listing = start(async move { list_models(provider.as_ref()).await });
        let ids = race(vec![listing, timeout]).await.value;
        self.remember_live_models(name, &ids);
        ids
    }

    /// Ids from a live listing, so that Save accepts what the wizard offered.
    fn remember_live_models(&self, provider: &str, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        self.0
            .live_model_ids
            .borrow_mut()
            .entry(provider.to_owned())
            .or_default()
            .extend(ids.iter().map(|id| trim(id).to_owned()));
    }

    /// Whether a usable ChatGPT/Codex session is there; an expired one is refreshed first.
    pub(super) async fn handle_openai_subscription_status(&self) -> Result<Answer, InternalError> {
        let inspection = ensure_open_ai_subscription_auth(
            InspectOpenAiSubscriptionAuthOptions {
                env: Some(self.0.deps.env.clone()),
                ..InspectOpenAiSubscriptionAuthOptions::default()
            },
            self.0.deps.auth_fetch.clone(),
        )
        .await
        .map_err(|_| InternalError::Thrown)?;
        let available =
            is_codex_cli_available(self.0.deps.spawn_sync.as_ref(), &self.0.deps.platform);
        let mut out = Object::new();
        out.insert("ok", Value::Bool(inspection.ok));
        out.insert(
            "issue",
            or_null(inspection.issue.map(|i| i.as_str().into())),
        );
        out.insert("detail", inspection.detail.as_str());
        out.insert(
            "expiresAt",
            or_null(inspection.expires_at.as_deref().map(Value::from)),
        );
        out.insert("authFile", inspection.auth_file.as_str());
        out.insert("codexAvailable", Value::Bool(available));
        Ok(Answer::json(200, &Value::Object(out)))
    }

    /// The official `codex login` browser flow.
    pub(super) async fn handle_openai_subscription_signin(&self) -> Result<Answer, InternalError> {
        let deps = &self.0.deps;
        let mut out = Object::new();
        if !is_codex_cli_available(deps.spawn_sync.as_ref(), &deps.platform) {
            out.insert("started", Value::Bool(false));
            out.insert("codexAvailable", Value::Bool(false));
            out.insert("error", get_codex_install_hint(&deps.platform).as_str());
            return Ok(Answer::json(200, &Value::Object(out)));
        }
        let result = (deps.start_codex_login)().await;
        out.insert("started", Value::Bool(result.started));
        out.insert("codexAvailable", Value::Bool(true));
        out.insert("url", or_null(result.url.map(Value::from)));
        out.insert("error", or_null(result.error.map(Value::from)));
        Ok(Answer::json(200, &Value::Object(out)))
    }

    /// The token the inspection may carry is never echoed.
    pub(super) fn handle_claude_subscription_status(&self) -> Result<Answer, InternalError> {
        let deps = &self.0.deps;
        let inspection = inspect_claude_subscription_auth(InspectClaudeSubscriptionAuthOptions {
            auth_token: None,
            env: Some(&deps.env),
            platform: Some(deps.platform.clone()),
            spawn_sync: Some(deps.spawn_sync.as_ref()),
        })
        .map_err(|_| InternalError::Thrown)?;
        let available = is_claude_cli_available(deps.spawn_sync.as_ref(), &deps.platform);
        let mut out = Object::new();
        out.insert("ok", Value::Bool(inspection.ok));
        out.insert(
            "issue",
            or_null(inspection.issue.map(|i| i.as_str().into())),
        );
        out.insert("detail", inspection.detail.as_str());
        out.insert("loggedIn", or_null(inspection.logged_in.map(Value::Bool)));
        out.insert("claudeAvailable", Value::Bool(available));
        Ok(Answer::json(200, &Value::Object(out)))
    }

    /// The official `claude auth login --claudeai` browser flow.
    pub(super) async fn handle_claude_subscription_signin(&self) -> Result<Answer, InternalError> {
        let deps = &self.0.deps;
        let mut out = Object::new();
        if !is_claude_cli_available(deps.spawn_sync.as_ref(), &deps.platform) {
            out.insert("started", Value::Bool(false));
            out.insert("claudeAvailable", Value::Bool(false));
            out.insert("error", get_claude_install_hint(&deps.platform).as_str());
            return Ok(Answer::json(200, &Value::Object(out)));
        }
        let result = (deps.start_claude_login)().await;
        out.insert("started", Value::Bool(result.started));
        out.insert("claudeAvailable", Value::Bool(true));
        out.insert("url", or_null(result.url.as_deref().map(Value::from)));
        out.insert("error", or_null(result.error.as_deref().map(Value::from)));
        Ok(Answer::json(200, &Value::Object(out)))
    }
}

async fn list_models(provider: &dyn IAIProvider) -> Vec<String> {
    match provider.list_models() {
        Some(listing) => listing.await.unwrap_or_default(),
        None => Vec::new(),
    }
}

/// Each provider that has a model, in `KNOWN_PROVIDER_MODEL_ORDER`: the preset's, what the
/// request names over it, then the default of each provider of the chain.
pub(super) fn provider_model_defaults(
    config: &Object,
) -> Result<Vec<(&'static str, String)>, Thrown> {
    let mut resolved: Vec<(String, String)> = Vec::new();
    let set = |resolved: &mut Vec<(String, String)>, provider: &str, model: String| match resolved
        .iter_mut()
        .find(|(p, _)| p == provider)
    {
        Some(entry) => entry.1 = model,
        None => resolved.push((provider.to_owned(), model)),
    };
    let preset_name = member(config, "SYSTEM_PRESET");
    if truthy(preset_name)
        && let Some(preset) = get_preset(&string_of(preset_name)?)
    {
        for (provider, model) in preset.provider_models {
            set(&mut resolved, provider, (*model).to_owned());
        }
    }

    for provider in KNOWN_PROVIDER_MODEL_ORDER {
        let explicit = member(config, &format!("{}_MODEL", to_upper_case(provider)));
        if truthy(explicit) {
            let Some(explicit) = text(explicit) else {
                return Err(Thrown("explicit.trim is not a function".to_owned()));
            };
            if !trim(&explicit).is_empty() {
                set(&mut resolved, provider, trim(&explicit).to_owned());
            }
        }
    }

    for provider in chain_of(config) {
        if resolved.iter().any(|(p, _)| *p == provider) {
            continue;
        }
        let fallback = provider_preset(&provider)
            .map(|p| p.default_model)
            .or_else(|| default_provider_model(&provider));
        if let Some(fallback) = fallback {
            set(&mut resolved, &provider, fallback.to_owned());
        }
    }

    Ok(KNOWN_PROVIDER_MODEL_ORDER
        .into_iter()
        .filter_map(|provider| {
            resolved
                .iter()
                .find(|(p, model)| p == provider && !model.is_empty())
                .map(|(_, model)| (provider, model.clone()))
        })
        .collect())
}

fn is_known_provider_model(provider: &str, model: &str) -> bool {
    PROVIDER_MODEL_OPTIONS
        .iter()
        .find(|(p, _)| *p == provider)
        .is_some_and(|(_, models)| models.iter().any(|option| option.model == model))
}

/// Model ids this wizard served from a live listing, per provider.
pub type LiveModelIds = std::collections::HashMap<String, std::collections::HashSet<String>>;

/// Why the `<PROVIDER>_MODEL` of the request is refused, or nothing: a model is valid when it is
/// on the curated catalog or on a live listing this wizard served.
pub fn validate_provider_model_selection(
    config: &Object,
    provider: &str,
    live_model_ids: Option<&LiveModelIds>,
) -> Result<Option<String>, Thrown> {
    let key = format!("{}_MODEL", to_upper_case(provider));
    let model = trimmed(member(config, &key), "config[modelKey]?.trim")?;
    let Some(model) = model.filter(|m| !m.is_empty()) else {
        return Ok(None);
    };
    if !matches(MODEL_NAME_RE, &model) {
        return Ok(Some(format!("Invalid {key} value")));
    }
    if live_model_ids
        .and_then(|ids| ids.get(provider))
        .is_some_and(|ids| ids.contains(&model))
    {
        return Ok(None);
    }
    let has_catalog = PROVIDER_MODEL_OPTIONS
        .iter()
        .any(|(p, models)| *p == provider && !models.is_empty());
    if has_catalog && !is_known_provider_model(provider, &model) {
        return Ok(Some(format!("Unsupported {key} selection")));
    }
    Ok(None)
}
