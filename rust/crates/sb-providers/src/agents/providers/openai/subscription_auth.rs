//! The ChatGPT/Codex subscription side: headers, the token and its refresh.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::Value;
use sb_log::{Meta, get_logger_safe};
use sb_rt::start;

use super::Inner;
use super::wire_types::{
    CODEX_OPENAI_BETA, CODEX_ORIGINATOR, ChatGptSubscriptionAuth, OpenAiProviderAuth,
};
use crate::agents::providers::http::{self, AuthFetch};
use crate::common::openai_codex_login::resolve_codex_cli_version;
use crate::common::openai_subscription_auth::{
    InspectOpenAiSubscriptionAuthOptions, OPENAI_CHATGPT_AUTH_DEFAULT_FILE, RefreshOptions,
    ensure_open_ai_subscription_auth, refresh_open_ai_subscription_token,
};

#[derive(Clone)]
pub(crate) struct ResolvedChatGptAuth {
    pub access_token: String,
    pub account_id: String,
}

impl Inner {
    pub(crate) fn is_subscription(&self) -> bool {
        matches!(self.auth, OpenAiProviderAuth::ChatGptSubscription(_))
    }

    pub(crate) fn subscription_auth(&self) -> Result<&ChatGptSubscriptionAuth, AppError> {
        match &self.auth {
            OpenAiProviderAuth::ChatGptSubscription(auth) => Ok(auth),
            OpenAiProviderAuth::ApiKey { .. } => Err(AppError::new(format!(
                "{} is not configured for ChatGPT/Codex subscription auth",
                self.name
            ))),
        }
    }

    /// The codex-shaped User-Agent, resolved on first use.
    fn codex_user_agent(&self) -> String {
        let mut cached = self.codex_user_agent.borrow_mut();
        cached
            .get_or_insert_with(|| {
                let version = resolve_codex_cli_version(Some(self.deps.spawn_sync.as_ref()), false);
                format!("{CODEX_ORIGINATOR}/{version}")
            })
            .clone()
    }

    /// `buildHeaders` of the base class; a vendor's additions come after it.
    pub(crate) async fn base_headers(self: Rc<Self>) -> Result<Vec<(String, String)>, AppError> {
        if let OpenAiProviderAuth::ApiKey { api_key } = &self.auth {
            return Ok(http::headers([
                ("Content-Type", "application/json"),
                ("Authorization", &format!("Bearer {api_key}")),
            ]));
        }
        let auth = start(self.clone().resolve_chat_gpt_auth()).await?;
        let user_agent = self.codex_user_agent();
        Ok(http::headers([
            ("Content-Type", "application/json"),
            ("Authorization", &format!("Bearer {}", auth.access_token)),
            ("ChatGPT-Account-Id", &auth.account_id),
            ("chatgpt-account-id", &auth.account_id),
            ("originator", CODEX_ORIGINATOR),
            ("User-Agent", &user_agent),
            ("OpenAI-Beta", CODEX_OPENAI_BETA),
            ("session_id", &self.session_id),
        ]))
    }

    async fn resolve_chat_gpt_auth(self: Rc<Self>) -> Result<ResolvedChatGptAuth, AppError> {
        let config = self.subscription_auth()?.clone();
        let access = config.access_token.filter(|t| !t.is_empty());
        let account = config.account_id.filter(|t| !t.is_empty());
        let options = match (&access, &account) {
            (Some(access), Some(account)) => InspectOpenAiSubscriptionAuthOptions {
                access_token: Some(access.as_str().into()),
                account_id: Some(account.as_str().into()),
                auth_file: config.auth_file.clone(),
                env: Some(self.deps.env.clone()),
                ..Default::default()
            },
            _ => InspectOpenAiSubscriptionAuthOptions {
                auth_file: Some(
                    config
                        .auth_file
                        .unwrap_or_else(|| OPENAI_CHATGPT_AUTH_DEFAULT_FILE.to_owned()),
                ),
                env: Some(self.deps.env.clone()),
                ..Default::default()
            },
        };
        let fetch = Rc::new(AuthFetch(self.deps.http.clone()));
        let inspection = start(ensure_open_ai_subscription_auth(options, fetch)).await?;
        let access = inspection
            .access_token
            .as_ref()
            .filter(|t| !t.is_empty())
            .map(sb_js::JsString::to_string_lossy);
        let account = inspection
            .account_id
            .as_ref()
            .filter(|v| crate::agents::providers::jsv::truthy(Some(v)))
            .map(|v| match v {
                Value::String(s) => s.to_string_lossy(),
                other => crate::agents::providers::jsv::text_of(other).to_string_lossy(),
            });
        match (inspection.ok, access, account) {
            (true, Some(access_token), Some(account_id)) => Ok(ResolvedChatGptAuth {
                access_token,
                account_id,
            }),
            _ => Err(AppError::new(format!(
                "{} {}",
                self.name, inspection.detail
            ))),
        }
    }

    /// Force-refreshes the token after a live 401/403; true when the caller can retry.
    pub(crate) async fn try_refresh_chat_gpt_token(self: Rc<Self>) -> Result<bool, AppError> {
        if !self.is_subscription() {
            return Ok(false);
        }
        let config = self.subscription_auth()?.clone();
        // An explicit in-memory token has nothing to refresh against.
        if config.access_token.is_some_and(|t| !t.is_empty()) {
            return Ok(false);
        }
        let refresh = refresh_open_ai_subscription_token(RefreshOptions {
            auth_file: Some(
                config
                    .auth_file
                    .unwrap_or_else(|| OPENAI_CHATGPT_AUTH_DEFAULT_FILE.to_owned()),
            ),
            env: Some(self.deps.env.clone()),
            fetch: Rc::new(AuthFetch(self.deps.http.clone())),
            now_ms: None,
        });
        match refresh.await {
            Ok(result) if result.ok => {
                let _ = get_logger_safe().info(
                    format!(
                        "{} subscription token refreshed after a 401; retrying once",
                        self.name
                    ),
                    None,
                );
                Ok(true)
            }
            Ok(result) => {
                let error = result.error.unwrap_or_else(|| "unknown error".to_owned());
                let _ = get_logger_safe().warn(
                    format!("{} subscription token refresh failed: {error}", self.name),
                    None,
                );
                Ok(false)
            }
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("error", error.message);
                let _ = get_logger_safe().warn(
                    format!("{} subscription token refresh threw", self.name),
                    Some(meta),
                );
                Ok(false)
            }
        }
    }
}
