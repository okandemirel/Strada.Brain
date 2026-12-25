//! The health check, the model lists and the wording of a subscription failure.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ServedModel;
use sb_js::json::Value;
use sb_js::{JsString, cmp16};
use sb_log::{Meta, get_logger_safe};
use sb_net::net::{RequestInit, Response};
use sb_rt::{AbortSignal, sleep, start, yield_now};

use super::Inner;
use crate::agents::providers::chatgpt_subscription_models::read_codex_cache_models;
use crate::agents::providers::codex_model_rejection::{
    codex_model_rejection_message, is_raw_codex_model_rejection,
};
use crate::agents::providers::http;
use crate::agents::providers::jsv::{self, opt};
use crate::agents::providers::selection::served_list::parse_model_list;
use crate::common::openai_subscription_auth::{
    InspectOpenAiSubscriptionAuthOptions, ensure_open_ai_subscription_auth,
};

pub(crate) fn timeout(ms: f64) -> Result<AbortSignal, AppError> {
    AbortSignal::timeout(ms).map_err(jsv::js_error)
}

fn health_warn(message: String, meta: Option<Meta>) {
    let _ = get_logger_safe().warn(message, meta);
}

pub(crate) fn error_meta(message: &str) -> Meta {
    let mut meta = Meta::new();
    meta.insert("error", message);
    meta
}

impl Inner {
    pub(crate) async fn health_check(self: Rc<Self>) -> Result<bool, AppError> {
        *self.last_health_detail.borrow_mut() = None;
        if self.dialect.health_by_completion() {
            return self.health_check_by_completion().await;
        }
        let checked = if self.is_subscription() {
            self.clone().health_check_subscription().await
        } else {
            self.clone().health_check_models().await
        };
        match checked {
            Ok(healthy) => Ok(healthy),
            Err(error) => {
                health_warn(
                    format!("{} health check failed", self.name),
                    Some(error_meta(&error.message)),
                );
                Ok(false)
            }
        }
    }

    async fn health_probe(self: Rc<Self>) -> Result<Response, AppError> {
        let headers = start(self.clone().headers()).await?;
        let body = jsv::json_stringify(&self.health_check_request())?;
        let init = http::post(headers, body, Some(timeout(10_000.0)?));
        let url = format!("{}/responses", self.base_url);
        http::fetch(&self.deps.http, &url, init).await
    }

    async fn health_check_subscription(self: Rc<Self>) -> Result<bool, AppError> {
        let config = self.subscription_auth()?.clone();
        let options = InspectOpenAiSubscriptionAuthOptions {
            auth_file: config.auth_file,
            access_token: config.access_token.map(|t| t.as_str().into()),
            account_id: config.account_id.map(|t| t.as_str().into()),
            env: Some(self.deps.env.clone()),
            ..Default::default()
        };
        let fetch = Rc::new(http::AuthFetch(self.deps.http.clone()));
        let inspection = start(ensure_open_ai_subscription_auth(options, fetch)).await?;
        if !inspection.ok {
            health_warn(
                format!("{} health check failed: {}", self.name, inspection.detail),
                None,
            );
            return Ok(false);
        }
        let mut response = self.clone().health_probe().await?;
        if (response.status == 401.0 || response.status == 403.0)
            && start(self.clone().try_refresh_chat_gpt_token()).await?
        {
            let _ = http::cancel_body(&response).await;
            // `.catch` adds a tick, and is skipped with the body it would follow.
            if response.body.is_some() {
                yield_now().await;
            }
            response = self.clone().health_probe().await?;
        }
        if !response.ok() {
            let detail = start(self.clone().describe_health_failure(response)).await?;
            health_warn(format!("{} health check failed: {detail}", self.name), None);
            *self.last_health_detail.borrow_mut() = Some(detail);
            return Ok(false);
        }
        http::cancel_body(&response).await?;
        Ok(true)
    }

    async fn health_check_models(self: Rc<Self>) -> Result<bool, AppError> {
        for attempt in 0..2 {
            let probe = self.clone().get_models().await;
            match probe {
                Ok(response) => {
                    if response.ok() {
                        return Ok(true);
                    }
                    if response.status == 429.0 && attempt == 0 {
                        sleep(2000.0).await;
                        continue;
                    }
                    health_warn(
                        format!(
                            "{} health check failed: HTTP {}",
                            self.name,
                            sb_js::number::number_to_string(response.status)
                        ),
                        None,
                    );
                    return Ok(false);
                }
                Err(_) => {
                    if attempt == 0 {
                        sleep(2000.0).await;
                        continue;
                    }
                    return Ok(false);
                }
            }
        }
        Ok(false)
    }

    /// `GET /models` with the provider's headers.
    async fn get_models(self: Rc<Self>) -> Result<Response, AppError> {
        let headers = start(self.clone().headers()).await?;
        let init: RequestInit = http::get(headers, Some(timeout(10_000.0)?));
        let url = format!("{}/models", self.base_url);
        http::fetch(&self.deps.http, &url, init).await
    }

    /// MiniMax: a one-token completion.
    async fn health_check_by_completion(self: Rc<Self>) -> Result<bool, AppError> {
        let checked = async {
            let headers = start(self.clone().headers()).await?;
            let body = jsv::json_stringify(&jsv::value([
                ("model", self.model.clone().into()),
                (
                    "messages",
                    Value::Array(vec![jsv::value([
                        ("role", "user".into()),
                        ("content", "ping".into()),
                    ])]),
                ),
                ("max_tokens", 1.0.into()),
            ]))?;
            let init = http::post(headers, body, Some(timeout(10_000.0)?));
            let url = format!("{}/chat/completions", self.base_url);
            let response = http::fetch(&self.deps.http, &url, init).await?;
            if response.ok() {
                http::cancel_body(&response).await?;
                return Ok::<_, AppError>(true);
            }
            health_warn(
                format!(
                    "{} health check failed: HTTP {}",
                    self.name,
                    sb_js::number::number_to_string(response.status)
                ),
                None,
            );
            Ok(false)
        };
        match checked.await {
            Ok(healthy) => Ok(healthy),
            Err(error) => {
                health_warn(
                    format!("{} health check failed", self.name),
                    Some(error_meta(&error.message)),
                );
                Ok(false)
            }
        }
    }

    pub(crate) async fn list_served_models(self: Rc<Self>) -> Result<Vec<ServedModel>, AppError> {
        if self.is_subscription() {
            let auth_file = self.subscription_auth()?.auth_file.clone();
            return Ok(read_codex_cache_models(auth_file.as_deref())?
                .into_iter()
                .map(|id| ServedModel {
                    id: id.to_string_lossy(),
                    r#type: None,
                    created_at: None,
                    context_window: None,
                    max_output: None,
                    status: None,
                })
                .collect());
        }
        let response = self.clone().get_models().await?;
        if !response.ok() {
            return Err(AppError::new(format!(
                "{} API error {}: model list refused",
                self.name,
                sb_js::number::number_to_string(response.status)
            )));
        }
        parse_model_list(&http::json(&response).await?)
    }

    /// `listServedModels` as the class has it: a vendor's change on top of the base's.
    pub(crate) async fn served_models(self: Rc<Self>) -> Result<Vec<ServedModel>, AppError> {
        if !self.dialect.overrides_served_models() {
            return self.list_served_models().await;
        }
        let mut models = start(self.clone().list_served_models()).await?;
        self.dialect.adapt_served_models(&mut models);
        Ok(models)
    }

    /// For display: the served list, else the configured model.
    async fn base_list_models(self: Rc<Self>) -> Result<Vec<String>, AppError> {
        match start(self.clone().served_models()).await {
            Ok(models) => {
                let ids = models.into_iter().map(|m| m.id);
                if self.is_subscription() {
                    let mut out = vec![self.model.clone()];
                    for id in ids {
                        if !out.contains(&id) {
                            out.push(id);
                        }
                    }
                    Ok(out)
                } else {
                    let mut ids: Vec<String> = ids.collect();
                    ids.sort_by(|a, b| cmp16(a, b));
                    Ok(ids)
                }
            }
            Err(_) => Ok(vec![self.model.clone()]),
        }
    }

    pub(crate) async fn list_models(self: Rc<Self>) -> Result<Vec<String>, AppError> {
        let Some(fallback) = self.dialect.fallback_models() else {
            return self.base_list_models().await;
        };
        if let Ok(models) = start(self.clone().base_list_models()).await
            && models.len() > 1
        {
            return Ok(models);
        }
        Ok(fallback.iter().map(|m| (*m).to_owned()).collect())
    }

    /// Why a subscription `/responses` request failed, worded for the operator.
    pub(crate) async fn describe_health_failure(
        self: Rc<Self>,
        response: Response,
    ) -> Result<String, AppError> {
        let mut backend = JsString::new();
        if let Ok(text) = http::text(&response).await {
            match sb_js::json::parse(&text) {
                // `parsed.detail` of `null` throws, which the inner catch takes.
                Ok(parsed) if !matches!(parsed, Value::Null) => {
                    if let Some(Value::String(detail)) = opt(Some(&parsed), "detail") {
                        backend = detail.clone();
                    } else if let Some(Value::String(message)) =
                        opt(opt(Some(&parsed), "error"), "message")
                    {
                        backend = message.clone();
                    }
                }
                _ => {
                    let cut = JsString::from(text.as_str()).slice(0, Some(200));
                    backend = JsString::from_units(sb_js::trim_units(cut.units()).to_vec());
                }
            }
        }
        let backend = backend.to_string_lossy();
        let status = response.status;
        let suffix = if backend.is_empty() {
            String::new()
        } else {
            format!(" {backend}")
        };
        let shown = sb_js::number::number_to_string(status);
        if status == 401.0 || status == 403.0 {
            return Ok(format!(
                "ChatGPT/Codex subscription was rejected (HTTP {shown}). This most likely means the codex token needs refreshing \u{2014} re-run `codex login` to renew it \u{2014} or that the codex wire protocol changed (the client-identity headers Strada sends to match the codex CLI may be out of date). API-key mode remains a stable alternative if the subscription path keeps failing.{suffix}"
            ));
        }
        if status == 400.0 || status == 404.0 {
            return Ok(codex_model_rejection_message(
                &self.chat_gpt_model,
                Some(status),
                (!backend.is_empty()).then_some(backend.as_str()),
            ));
        }
        Ok(format!(
            "ChatGPT/Codex subscription health probe failed (HTTP {shown}).{suffix}"
        ))
    }

    /// A raw Codex model rejection, reworded; any other error as it is.
    pub(crate) fn rewrite_model_rejection(&self, error: AppError) -> Result<AppError, AppError> {
        if !is_raw_codex_model_rejection(&error.message).map_err(jsv::js_error)? {
            return Ok(error);
        }
        let reworded =
            codex_model_rejection_message(&self.chat_gpt_model, None, Some(&error.message));
        Ok(AppError::new(format!("{} {reworded}", self.name)))
    }

    fn health_check_request(&self) -> Value {
        jsv::value([
            ("model", self.chat_gpt_model.clone().into()),
            (
                "instructions",
                "Connectivity health check. Reply with OK.".into(),
            ),
            (
                "input",
                Value::Array(vec![jsv::value([
                    ("role", "user".into()),
                    (
                        "content",
                        Value::Array(vec![jsv::value([
                            ("type", "input_text".into()),
                            ("text", "ping".into()),
                        ])]),
                    ),
                ])]),
            ),
            ("store", false.into()),
            ("stream", true.into()),
        ])
    }
}
