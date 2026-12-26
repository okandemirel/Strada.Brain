//! `POST /api/setup`: check the answers, merge them into `.env` and hand off.

use sb_config::common::setup_state::build_post_setup_bootstrap;
use sb_config::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};
use sb_config::env_file::{
    EffectiveBudget, PersistSetupOptions, describe_effective_budget, persist_setup,
    redact_effective_config,
};
use sb_js::json::{self, Object, Value};
use sb_js::number::number_to_string;
use sb_js::{path, to_lower_case, trim};
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::provider_registry::ProviderCredential;
use sb_values::common::setup_contract::PostSetupBootstrap;

use super::SetupWizard;
use super::env_lines::{
    build_setup_env_lines, chosen_unlimited_budget, has_configured_embedding_candidate, matches,
    read_existing_daemon_setting,
};
use super::env_schema::setup_owned_env_keys_for;
use super::env_schema::*;
use super::handoff::{Detail, bootstrap_value, provider_failures_value};
use super::js::{Thrown, is, member, number_of, string_of, text, trimmed, truthy};
use super::project::{TRAVERSAL, validate_project_path};
use super::providers::validate_provider_model_selection;
use super::server::{Answer, InternalError, RequestBody};
use crate::core::chain_readiness::{
    ChainReadinessState, ChainReadinessVerdict, evaluate_chain_readiness,
};
use crate::core::provider_config::ProviderCredentialMap;
use crate::core::response_provider_preflight::{
    ResponseProviderPreflightFailure, format_provider_preflight_failures,
};

impl From<Thrown> for InternalError {
    fn from(_: Thrown) -> Self {
        InternalError
    }
}

fn chain_names(config: &Object) -> Result<Vec<String>, Thrown> {
    Ok(string_of(member(config, "PROVIDER_CHAIN"))?
        .split(',')
        .map(|p| to_lower_case(trim(p)))
        .filter(|p| !p.is_empty())
        .collect())
}

/// The key of a provider that was given no text for one: it is taken for the provider's settings,
/// whose `apiKey` it then sends. `absent` gives what that is where there is none, or a `null`.
fn odd_key(value: &Value, absent: impl Fn(Option<&Value>) -> String) -> Result<String, Thrown> {
    match value
        .as_object()
        .and_then(|settings| member(settings, "apiKey"))
    {
        inner @ (None | Some(Value::Null)) => Ok(absent(inner)),
        inner => string_of(inner),
    }
}

/// What each provider of the chain signs in with, taken from the request.
fn request_credentials(config: &Object, env: &Env) -> Result<ProviderCredentialMap, Thrown> {
    let set = |key: &str| member(config, key).filter(|v| truthy(Some(v)));
    let string_set = |key: &str| set(key).map(|v| string_of(Some(v))).transpose();
    let key_of = |key: &str, absent: &dyn Fn(Option<&Value>) -> String| match set(key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.to_string_lossy())),
        Some(odd) => odd_key(odd, absent).map(Some),
    };
    // It goes into a template of the header.
    let api_key = |key: &str| {
        key_of(key, &|inner| {
            inner.map_or("undefined", |_| "null").to_owned()
        })
    };
    let mut out = ProviderCredentialMap::new();
    for provider in KNOWN_PROVIDERS {
        let key = PROVIDER_ID_TO_ENV_KEY.iter().find(|(p, _)| *p == provider);
        let api_key = match key {
            Some((_, key)) => api_key(key)?,
            None => None,
        };
        out.insert(
            provider.to_owned(),
            ProviderCredential {
                api_key,
                ..ProviderCredential::default()
            },
        );
    }
    let claude = ProviderCredential {
        // Its SDK reads the process's key in the place of a missing one, not of a `null`. A blank
        // one is as good as none to it: the probe then fails before it asks.
        api_key: key_of("ANTHROPIC_API_KEY", &|inner| {
            let own = env.get("ANTHROPIC_API_KEY").filter(|_| inner.is_none());
            own.map(|k| trim(k).to_owned())
                .filter(|k| !k.is_empty())
                .unwrap_or_else(|| " ".to_owned())
        })?,
        anthropic_auth_mode: Some(
            if is(member(config, "ANTHROPIC_AUTH_MODE"), "claude-subscription") {
                AnthropicAuthMode::ClaudeSubscription
            } else {
                AnthropicAuthMode::ApiKey
            },
        ),
        anthropic_auth_token: string_set("ANTHROPIC_AUTH_TOKEN")?,
        ..ProviderCredential::default()
    };
    out.insert("claude".to_owned(), claude.clone());
    out.insert("anthropic".to_owned(), claude);
    out.insert(
        "openai".to_owned(),
        ProviderCredential {
            // The one that gets it as a member of its settings.
            api_key: string_set("OPENAI_API_KEY")?,
            openai_auth_mode: Some(
                if is(member(config, "OPENAI_AUTH_MODE"), "chatgpt-subscription") {
                    OpenAiAuthMode::ChatgptSubscription
                } else {
                    OpenAiAuthMode::ApiKey
                },
            ),
            openai_chatgpt_auth_file: text(member(config, "OPENAI_CHATGPT_AUTH_FILE")),
            ..ProviderCredential::default()
        },
    );
    Ok(out)
}

/// Whether the preflight of `openai` throws: a sign-in file that is no text is no path.
fn odd_auth_file(config: &Object) -> bool {
    let file = member(config, "OPENAI_CHATGPT_AUTH_FILE");
    let subscription = is(member(config, "OPENAI_AUTH_MODE"), "chatgpt-subscription");
    match file {
        None | Some(Value::Null | Value::String(_)) => false,
        file => subscription || truthy(file),
    }
}

/// `buildPostSetupBootstrap(config)`.
fn post_setup_bootstrap(config: &Object) -> Result<PostSetupBootstrap, Thrown> {
    let mut env = Env::new();
    if let Some(language) = trimmed(
        member(config, "LANGUAGE_PREFERENCE"),
        "config.LANGUAGE_PREFERENCE?.trim",
    )? {
        env.insert("LANGUAGE_PREFERENCE".to_owned(), language);
    }
    if let Some(enabled) = text(member(config, "AUTONOMOUS_DEFAULT_ENABLED")) {
        env.insert("AUTONOMOUS_DEFAULT_ENABLED".to_owned(), enabled);
    }
    let hours = number_of(member(config, "AUTONOMOUS_DEFAULT_HOURS"))?;
    env.insert(
        "AUTONOMOUS_DEFAULT_HOURS".to_owned(),
        number_to_string(hours),
    );
    Ok(build_post_setup_bootstrap(&env))
}

fn refuse(error: impl AsRef<str>) -> Result<Answer, InternalError> {
    Ok(Answer::refusal(400, error.as_ref()))
}

fn budget_value(budget: &EffectiveBudget) -> Value {
    let mut out = Object::new();
    out.insert(
        "dailyUsd",
        budget.daily_usd.map_or(Value::Null, Value::Number),
    );
    out.insert("unlimited", Value::Bool(budget.unlimited));
    out.insert("display", budget.display.as_str());
    Value::Object(out)
}

/// The body as the object the handler reads and writes. `Err` for what reading or writing a
/// member of throws.
fn request_config(body: Value, daemon_opted_out: bool) -> Result<Object, InternalError> {
    match &body {
        Value::Object(object) => Ok(object.clone()),
        Value::Array(_) => Ok(Object::new()),
        Value::Null => Err(InternalError),
        // A primitive takes no new member.
        _ if daemon_opted_out => Err(InternalError),
        _ => Ok(Object::new()),
    }
}

/// What the two provider checks of a save found.
#[derive(Default)]
struct Readiness {
    verdict: Option<ChainReadinessVerdict>,
    warnings: Option<Vec<ResponseProviderPreflightFailure>>,
}

impl SetupWizard {
    /// Refuses a chain nothing of which can answer; `Ok(Err)` is that answer.
    async fn check_chain(
        &self,
        config: &Object,
    ) -> Result<Result<Readiness, Answer>, InternalError> {
        let names = chain_names(config)?;
        if names.iter().any(|n| !KNOWN_PROVIDERS.contains(&n.as_str())) {
            return Ok(Err(Answer::refusal(
                400,
                "Invalid provider name in PROVIDER_CHAIN",
            )));
        }

        for provider in KNOWN_PROVIDER_MODEL_ORDER {
            let error = validate_provider_model_selection(
                config,
                provider,
                Some(&self.0.live_model_ids.borrow()),
            )?;
            if let Some(error) = error {
                return Ok(Err(Answer::refusal(400, &error)));
            }
        }

        // The preflight probes the configured models, not the providers' defaults.
        let mut models: Vec<(String, String)> = KNOWN_PROVIDER_MODEL_ORDER
            .into_iter()
            .filter_map(|provider| {
                let key = format!("{}_MODEL", sb_js::to_upper_case(provider));
                let model = text(member(config, &key))?;
                let model = trim(&model);
                (!model.is_empty()).then(|| (provider.to_owned(), model.to_owned()))
            })
            .collect();
        // OpenCode's model and endpoint have keys of their own.
        let model = trimmed(
            member(config, "OPENCODE_DEFAULT_MODEL"),
            "config.OPENCODE_DEFAULT_MODEL?.trim",
        )?;
        if let Some(model) = model.filter(|m| !m.is_empty()) {
            models.push(("opencode".to_owned(), model));
        }
        let base_url = trimmed(
            member(config, "OPENCODE_BASE_URL"),
            "config.OPENCODE_BASE_URL?.trim",
        )?;
        let base_urls = base_url
            .filter(|u| !u.is_empty())
            .map(|u| vec![("opencode".to_owned(), u)])
            .unwrap_or_default();

        // The providers before the one that throws are still asked.
        let thrower = names.iter().position(|n| n == "openai");
        let thrower = thrower.filter(|_| odd_auth_file(config));
        let preflight = (self.0.deps.preflight)(
            names
                .iter()
                .take(thrower.unwrap_or(usize::MAX))
                .cloned()
                .collect(),
            request_credentials(config, &self.0.deps.env)?,
            models,
            base_urls,
        )
        .await
        .map_err(|_| InternalError)?;
        if thrower.is_some() {
            return Err(InternalError);
        }

        // One readiness policy for save, doctor and boot.
        let verdict = evaluate_chain_readiness(&preflight, &names);
        if verdict.state == ChainReadinessState::Unavailable {
            let mut out = Object::new();
            out.insert("success", Value::Bool(false));
            out.insert(
                "error",
                format!(
                    "Provider preflight failed. {}",
                    format_provider_preflight_failures(&preflight.failures)
                )
                .as_str(),
            );
            out.insert("readiness", verdict.to_value());
            return Ok(Err(Answer::json(400, &Value::Object(out))));
        }
        let warnings =
            (verdict.state == ChainReadinessState::Degraded).then_some(preflight.failures);
        Ok(Ok(Readiness {
            verdict: Some(verdict),
            warnings,
        }))
    }

    pub(super) async fn handle_save_config(
        &self,
        body: RequestBody,
    ) -> Result<Answer, InternalError> {
        let body = body.read().await?;
        let Ok(body) = json::parse(&body) else {
            return refuse("Invalid JSON");
        };

        // A client that does not send the daemon key must not flip an existing opt-out.
        let stated = body
            .as_object()
            .is_some_and(|o| member(o, "STRADA_DAEMON_ENABLED").is_some());
        let opted_out = !stated
            && !matches!(body, Value::Null)
            && read_existing_daemon_setting(&self.dotenv_place()) == Some(false);
        let mut config = request_config(body, opted_out)?;
        if opted_out {
            config.insert("STRADA_DAEMON_ENABLED", "false");
        }

        if truthy(member(&config, "PROVIDER_CHAIN")) {
            let chain = chain_names(&config)?.join(",");
            config.insert("PROVIDER_CHAIN", chain.as_str());
        }

        if !truthy(member(&config, "UNITY_PROJECT_PATH")) {
            return refuse("UNITY_PROJECT_PATH is required");
        }
        let raw_path = match member(&config, "UNITY_PROJECT_PATH") {
            Some(Value::String(path)) => path.to_string_lossy(),
            // An array has `includes` of its own; what is no text then throws as no path.
            Some(Value::Array(items)) if items.iter().any(|i| is(Some(i), "..")) => {
                return refuse(TRAVERSAL);
            }
            _ => return Err(InternalError),
        };
        let project = match validate_project_path(&raw_path) {
            Ok(project) => project,
            Err(error) => return refuse(error),
        };

        // Ollama needs no key.
        let has_provider = PROVIDER_ENV_KEYS
            .iter()
            .any(|key| truthy(member(&config, key)))
            || match member(&config, "PROVIDER_CHAIN") {
                None | Some(Value::Null) => false,
                Some(Value::String(chain)) => chain.to_string_lossy().contains("ollama"),
                // `false`, `0` and `NaN` have no `includes`.
                Some(_) => return Err(InternalError),
            }
            || is(member(&config, "OPENAI_AUTH_MODE"), "chatgpt-subscription");
        if !has_provider {
            return refuse("At least one AI provider key is required");
        }

        let unknown = |key: &str, known: &[&str]| -> Result<bool, Thrown> {
            let value = member(&config, key);
            Ok(truthy(value) && !known.contains(&string_of(value)?.as_str()))
        };
        if unknown("ANTHROPIC_AUTH_MODE", &KNOWN_ANTHROPIC_AUTH_MODES)? {
            return refuse("Invalid ANTHROPIC_AUTH_MODE value");
        }
        if is(
            member(&config, "ANTHROPIC_AUTH_MODE"),
            "claude-subscription",
        ) && !truthy(member(&config, "ANTHROPIC_AUTH_TOKEN"))
        {
            return refuse("ANTHROPIC_AUTH_TOKEN is required for Claude subscription mode");
        }
        if unknown("OPENAI_AUTH_MODE", &KNOWN_OPENAI_AUTH_MODES)? {
            return refuse("Invalid OPENAI_AUTH_MODE value");
        }
        if unknown("LANGUAGE_PREFERENCE", &KNOWN_LANGUAGES)? {
            return refuse("Invalid LANGUAGE_PREFERENCE value");
        }

        // Budget fields are written verbatim, so an unusable one is refused.
        if !chosen_unlimited_budget(&config)?
            && member(&config, "STRADA_BUDGET_DAILY_USD").is_some()
        {
            let budget = number_of(member(&config, "STRADA_BUDGET_DAILY_USD"))?;
            if !budget.is_finite() || !(0.0..=10000.0).contains(&budget) {
                return refuse(
                    "Invalid STRADA_BUDGET_DAILY_USD value (0-10000, or choose unlimited)",
                );
            }
        }
        if !is(member(&config, "STRADA_DAEMON_ENABLED"), "false")
            && member(&config, "STRADA_DAEMON_DAILY_BUDGET").is_some()
        {
            let budget = number_of(member(&config, "STRADA_DAEMON_DAILY_BUDGET"))?;
            if !budget.is_finite() || !(0.01..=1000.0).contains(&budget) {
                return refuse("Invalid STRADA_DAEMON_DAILY_BUDGET value (0.01-1000)");
            }
        }
        let obsidian = member(&config, "OBSIDIAN_ENABLED");
        if obsidian.is_some() && !is(obsidian, "true") && !is(obsidian, "false") {
            return refuse("Invalid OBSIDIAN_ENABLED value");
        }

        let mut readiness = Readiness::default();
        if truthy(member(&config, "PROVIDER_CHAIN")) {
            readiness = match self.check_chain(&config).await? {
                Ok(readiness) => readiness,
                Err(answer) => return Ok(answer),
            };
        }

        let embedding = member(&config, "EMBEDDING_PROVIDER");
        if truthy(embedding)
            && !is(embedding, "auto")
            && !KNOWN_EMBEDDING_PROVIDERS.contains(&string_of(embedding)?.as_str())
        {
            return refuse("Invalid EMBEDDING_PROVIDER value");
        }
        let model = text(member(&config, "EMBEDDING_MODEL")).unwrap_or_default();
        let model = trim(&model);
        if !model.is_empty() && !matches(MODEL_NAME_RE, model) {
            return refuse("Invalid EMBEDDING_MODEL value");
        }
        if !is(member(&config, "RAG_ENABLED"), "false")
            && !has_configured_embedding_candidate(&config)
        {
            return refuse(
                "RAG requires an embedding-capable provider with a usable credential (or Ollama).",
            );
        }
        if member(&config, "STRADA_MCP_ALLOW_PROJECT_LOCAL").is_none()
            && self.0.mcp_installed_in_project.borrow().contains(&project)
        {
            config.insert("STRADA_MCP_ALLOW_PROJECT_LOCAL", "true");
        }
        // A value `.env` could not give back unchanged is refused.
        let lines = match build_setup_env_lines(&config, &project, f64::from(self.0.port)) {
            Ok(lines) => lines,
            Err(error) => return refuse(error.0),
        };

        self.persist(&config, lines, readiness).await
    }

    /// Merges the lines into `.env` and answers with what will run.
    async fn persist(
        &self,
        config: &Object,
        lines: Vec<String>,
        readiness: Readiness,
    ) -> Result<Answer, InternalError> {
        let failed =
            |message: String| Answer::refusal(500, &format!("Failed to write .env: {message}"));
        let env_path = path::resolve(&[&self.dotenv_place().path()], || {
            self.0.deps.deps_host.cwd.clone()
        });
        let env_path_shown = self.dotenv_place().path();
        // Ownership is per request: a save that states no budget keeps the one in the file.
        let owned = match setup_owned_env_keys_for(config) {
            Ok(owned) => owned,
            Err(error) => return Ok(failed(error.0)),
        };
        let options = PersistSetupOptions {
            owned_keys: owned.iter().map(|k| (*k).to_owned()).collect(),
            default_keys: SETUP_DEFAULT_ENV_KEYS
                .iter()
                .map(|k| (*k).to_owned())
                .collect(),
            ..PersistSetupOptions::default()
        };
        let persisted = match persist_setup(&env_path, &lines, &options).await {
            Ok(persisted) => persisted,
            Err(error) => return Ok(failed(error.to_string())),
        };
        let shown: Vec<&str> = SETUP_OWNED_ENV_KEYS
            .into_iter()
            .chain(SETUP_DEFAULT_ENV_KEYS)
            .collect();
        let effective = match redact_effective_config(&persisted.effective, Some(&shown)) {
            Ok(effective) => effective,
            Err(error) => return Ok(failed(error.message)),
        };
        let budget = match describe_effective_budget(&persisted.effective) {
            Ok(budget) => budget,
            Err(error) => return Ok(failed(error.message)),
        };
        {
            let mut removed = self.0.removed_env_keys.borrow_mut();
            for key in &persisted.merge.removed {
                if !removed.contains(key) {
                    removed.push(key.clone());
                }
            }
            // A key written again by a later save is no longer removed.
            removed.retain(|key| persisted.effective.get(key.as_str()).is_none());
        }
        let preserved = persisted.merge.preserved;

        let bootstrap = post_setup_bootstrap(config)?;
        self.config_saved(readiness.warnings.clone(), bootstrap);
        let mut out = Object::new();
        out.insert("success", Value::Bool(true));
        out.insert("readyUrl", self.0.ready_url.as_str());
        if let Some(warnings) = &readiness.warnings {
            out.insert("providerWarnings", provider_failures_value(warnings));
        }
        let pending = self.get_pending_post_setup_bootstrap();
        if let Some(bootstrap) = &pending {
            out.insert("postSetupBootstrap", bootstrap_value(bootstrap));
        }
        if let Some(verdict) = &readiness.verdict {
            out.insert("readiness", verdict.to_value());
        }
        out.insert("effectiveConfig", Value::Object(effective));
        out.insert("effectiveBudget", budget_value(&budget));
        out.insert(
            "preservedKeys",
            Value::Array(preserved.iter().map(|k| k.as_str().into()).collect()),
        );
        let answer = Answer::json(200, &Value::Object(out));

        let warnings = readiness.warnings.as_ref().map_or(0, Vec::len);
        let state = readiness
            .verdict
            .as_ref()
            .map_or("not-measured", |v| v.state.as_str());
        self.log_lifecycle(
            "config_saved",
            &[
                ("envPath", Detail::Text(Some(&env_path_shown))),
                ("port", Detail::Number(f64::from(self.0.port))),
                ("readyUrl", Detail::Text(Some(&self.0.ready_url))),
                ("providerWarnings", Detail::Number(warnings as f64)),
                ("readiness", Detail::Text(Some(state))),
                ("preservedKeys", Detail::Number(preserved.len() as f64)),
            ],
        );
        self.signal_completion();
        Ok(answer)
    }
}
