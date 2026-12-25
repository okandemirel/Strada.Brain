//! `agents/providers/subscription-credential.ts`.

use sb_config::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};
use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::Value;

use crate::common::openai_subscription_auth::{
    InspectOpenAiSubscriptionAuthOptions, inspect_open_ai_subscription_auth, template,
};

/// The credential fields that decide whether a seat runs on a subscription.
#[derive(Clone, Debug, Default)]
pub struct SubscriptionCredentialFields {
    pub api_key: Option<String>,
    pub anthropic_auth_mode: Option<AnthropicAuthMode>,
    pub anthropic_auth_token: Option<String>,
    pub openai_auth_mode: Option<OpenAiAuthMode>,
    pub openai_chatgpt_auth_file: Option<String>,
    pub openai_subscription_access_token: Option<String>,
    pub openai_subscription_account_id: Option<String>,
}

fn set(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|v| !v.is_empty())
}

pub fn has_open_ai_subscription_credential(config: &SubscriptionCredentialFields) -> bool {
    config.openai_auth_mode == Some(OpenAiAuthMode::ChatgptSubscription)
        || (set(&config.openai_subscription_access_token)
            && set(&config.openai_subscription_account_id))
        || set(&config.openai_chatgpt_auth_file)
}

pub fn has_anthropic_subscription_credential(config: &SubscriptionCredentialFields) -> bool {
    config.anthropic_auth_mode == Some(AnthropicAuthMode::ClaudeSubscription)
        && set(&config.anthropic_auth_token)
}

fn js(text: &str) -> JsString {
    let mut out = JsString::new();
    out.push_str(text);
    out
}

/// The secret a seat authenticates with, for its health-identity fingerprint: the API key, or
/// the subscription's token. An `Err` is what reading the codex auth file throws.
pub fn seat_credential_secret(
    name: &str,
    credential: Option<&SubscriptionCredentialFields>,
    api_key: Option<&str>,
) -> Result<Option<JsString>, AppError> {
    let mut config = credential.cloned().unwrap_or_default();
    if let Some(api_key) = api_key {
        config.api_key = Some(api_key.to_owned());
    }
    if (name == "claude" || name == "anthropic") && has_anthropic_subscription_credential(&config) {
        let token = config.anthropic_auth_token.unwrap_or_default();
        return Ok(Some(js(&format!("claude-subscription:{token}"))));
    }
    if name == "openai" && has_open_ai_subscription_credential(&config) {
        let auth = inspect_open_ai_subscription_auth(&InspectOpenAiSubscriptionAuthOptions {
            access_token: config.openai_subscription_access_token.as_deref().map(js),
            account_id: config.openai_subscription_account_id.as_deref().map(js),
            auth_file: config.openai_chatgpt_auth_file,
            ..InspectOpenAiSubscriptionAuthOptions::default()
        })?;
        let Some(access_token) = auth.access_token.filter(|t| !t.is_empty()) else {
            return Ok(None);
        };
        let account = match &auth.account_id {
            None | Some(Value::Null) => JsString::new(),
            Some(Value::String(account)) => account.clone(),
            Some(other) => js(&template(other)?),
        };
        let mut secret = js("chatgpt-subscription:");
        secret.push(&account);
        secret.push_str(":");
        secret.push(&access_token);
        return Ok(Some(secret));
    }
    Ok(config.api_key.as_deref().map(js))
}
