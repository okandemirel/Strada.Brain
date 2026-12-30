//! `dashboard/server-settings-routes.ts`: the unified budget, the rate limits and the voice
//! settings.

use std::rc::Rc;

use sb_budget::budget::budget_config_store::{BudgetConfigUpdate, SubLimitsUpdate};
use sb_budget::budget::budget_types::NO_BUDGET_LIMIT;
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, parse_float, parse_int};
use sb_js::zod::{self, Schema, number};
use sb_records::daemon::daemon_storage::{DaemonStorage, DaemonStorageError};
use sb_rt::{Thrown, detach};
use sb_security::security::rate_limiter::{
    RATE_LIMIT_SETTINGS, RateLimitConfig, RateLimitSettingField, RateLimiter,
    parse_rate_limit_value,
};

use super::json_body::read_json_body;
use super::json_views;
use super::server_daemon_control_routes::COMMAND_BODY_MAX_BYTES;
use super::server_daemon_routes::{template, truthy};
use super::server_types::{RouteContext, object, search_params, send_json, send_json_error};
use crate::channels::web::transport::http::{Exchange, Response};

fn failed(error: impl std::fmt::Display) -> AppError {
    AppError::new(error.to_string())
}

fn range_error(message: String) -> AppError {
    let mut error = AppError::new(message);
    error.name = "RangeError".to_owned();
    error
}

/// `POST /api/budget/config`, validated as a whole before anything is stored.
fn budget_config_body() -> Schema {
    let usd_limit = |field: &str| {
        number()
            .min(NO_BUDGET_LIMIT)
            .message(format!(
                "{field} must be -1 (no limit) or a finite number >= 0"
            ))
            .optional()
    };
    let warn = "warnPct must be between 0.1 and 0.99";
    zod::object([
        ("dailyLimitUsd", usd_limit("dailyLimitUsd")),
        ("monthlyLimitUsd", usd_limit("monthlyLimitUsd")),
        (
            "warnPct",
            number()
                .min(0.1)
                .message(warn)
                .max(0.99)
                .message(warn)
                .optional(),
        ),
        (
            "subLimits",
            zod::object([
                ("daemonDailyUsd", number().min(0.0).optional()),
                ("agentDefaultUsd", number().min(0.0).optional()),
                ("verificationPct", number().min(0.0).max(1.0).optional()),
            ])
            .optional(),
        ),
        ("interactiveTokenBudget", number().min(-1.0).optional()),
        ("taskReservationUsd", number().min(0.0).optional()),
    ])
}

/// Boolean voice settings, as (body field, storage override key).
const VOICE_BOOL_FIELDS: [(&str, &str); 3] = [
    ("inputEnabled", "voice_input_enabled"),
    ("outputEnabled", "voice_output_enabled"),
    ("browserSttEnabled", "voice_browser_stt_enabled"),
];

/// The little of `DaemonStorage` these handlers need.
pub trait SettingsOverrideStore {
    fn get_settings_override(
        &self,
        key: &str,
        scope: Option<&str>,
    ) -> Result<Option<String>, AppError>;
    fn set_settings_override(
        &self,
        key: &str,
        value: &str,
        scope: Option<&str>,
    ) -> Result<(), AppError>;
    /// Runs `work` in one transaction; `None`, having run nothing, for a store without them.
    fn transaction(
        &self,
        _work: &dyn Fn() -> Result<(), AppError>,
    ) -> Option<Result<(), AppError>> {
        None
    }
}

enum Aborted {
    Work(AppError),
    Storage(DaemonStorageError),
}

impl From<DaemonStorageError> for Aborted {
    fn from(error: DaemonStorageError) -> Self {
        Self::Storage(error)
    }
}

impl SettingsOverrideStore for DaemonStorage {
    fn get_settings_override(
        &self,
        key: &str,
        scope: Option<&str>,
    ) -> Result<Option<String>, AppError> {
        DaemonStorage::get_settings_override(self, key, scope).map_err(failed)
    }

    fn set_settings_override(
        &self,
        key: &str,
        value: &str,
        scope: Option<&str>,
    ) -> Result<(), AppError> {
        DaemonStorage::set_settings_override(self, key, value, scope).map_err(failed)
    }

    fn transaction(&self, work: &dyn Fn() -> Result<(), AppError>) -> Option<Result<(), AppError>> {
        let done = self.budget_transaction(|| work().map_err(Aborted::Work));
        Some(done.map_err(|aborted| match aborted {
            Aborted::Work(error) => error,
            Aborted::Storage(error) => failed(error),
        }))
    }
}

/// The two calls of the running limiter.
pub trait LiveRateLimiter {
    fn get_config(&self) -> RateLimitConfig;
    fn update_config(&self, patch: &[(RateLimitSettingField, Value)]) -> Result<(), AppError>;
}

impl LiveRateLimiter for RateLimiter {
    fn get_config(&self) -> RateLimitConfig {
        RateLimiter::get_config(self)
    }

    fn update_config(&self, patch: &[(RateLimitSettingField, Value)]) -> Result<(), AppError> {
        // It throws nothing but the refusal of a number.
        RateLimiter::update_config(self, patch).map_err(|e| range_error(e.to_string()))
    }
}

fn configured(config: &RateLimitConfig, field: RateLimitSettingField) -> f64 {
    match field {
        RateLimitSettingField::MessagesPerMinute => config.messages_per_minute,
        RateLimitSettingField::MessagesPerHour => config.messages_per_hour,
        RateLimitSettingField::TokensPerDay => config.tokens_per_day,
    }
}

/// The limits in force: the running limiter's own, or without one what the next boot would
/// enforce from the stored overrides, 0 ("unlimited") otherwise.
pub fn effective_rate_limits(
    storage: &dyn SettingsOverrideStore,
    limiter: Option<&dyn LiveRateLimiter>,
) -> Result<Object, AppError> {
    let live = limiter.map(LiveRateLimiter::get_config);
    let mut out = Object::new();
    for setting in &RATE_LIMIT_SETTINGS {
        let value = match &live {
            Some(live) => configured(live, setting.field),
            None => {
                let raw = storage.get_settings_override(setting.storage_key, None)?;
                // A corrupt row is not a limit.
                raw.and_then(|raw| parse_rate_limit_value(setting.field, &Value::from(raw)).ok())
                    .unwrap_or(0.0)
            }
        };
        out.insert(setting.field.name(), value);
    }
    Ok(out)
}

/// Persist, then publish: every row or none, and the running limiter told only once they are
/// committed.
pub fn commit_rate_limit_patch(
    storage: &dyn SettingsOverrideStore,
    patch: &[(RateLimitSettingField, f64)],
    limiter: Option<&dyn LiveRateLimiter>,
) -> Result<(), AppError> {
    let fields: Vec<_> = RATE_LIMIT_SETTINGS
        .iter()
        .filter_map(|setting| {
            let (_, value) = patch.iter().find(|(field, _)| *field == setting.field)?;
            Some((setting, *value))
        })
        .collect();
    if fields.is_empty() {
        return Ok(());
    }
    let effective_before = limiter.map(LiveRateLimiter::get_config);
    // A row that did not exist cannot be deleted again, so its "before" is the value that was
    // in force.
    let mut before = Vec::new();
    for (setting, _) in &fields {
        let stored = storage.get_settings_override(setting.storage_key, None)?;
        let was = stored.unwrap_or_else(|| {
            let was = effective_before.map(|config| configured(&config, setting.field));
            number_to_string(was.unwrap_or(0.0))
        });
        before.push((setting.storage_key, was));
    }
    let write_all = || {
        for (setting, value) in &fields {
            storage.set_settings_override(setting.storage_key, &number_to_string(*value), None)?;
        }
        Ok(())
    };
    let restore = || {
        for (key, value) in &before {
            // Nothing further is possible; the thrown error is what the caller reports.
            let _ = storage.set_settings_override(key, value, None);
        }
    };

    match storage.transaction(&write_all) {
        Some(committed) => committed?,
        None => write_all().inspect_err(|_| restore())?,
    }

    if let Some(limiter) = limiter {
        let patch: Vec<_> = patch
            .iter()
            .map(|(field, value)| (*field, Value::Number(*value)))
            .collect();
        limiter.update_config(&patch).inspect_err(|_| restore())?;
    }
    Ok(())
}

fn no_budget(res: &Response) {
    send_json_error(res, 503, "Budget manager not available");
}

fn no_storage(res: &Response) {
    send_json_error(res, 503, "Storage not available");
}

fn at(url: &str, path: &str) -> bool {
    url == path
        || url
            .strip_prefix(path)
            .is_some_and(|rest| rest.starts_with('?'))
}

/// Tries to handle a settings or budget route. True when it was handled.
pub fn handle_settings_routes(
    url: &str,
    method: &str,
    ex: &Exchange,
    ctx: &Rc<RouteContext>,
) -> Result<bool, AppError> {
    let res = &ex.res;
    let post = method == "POST";
    if at(url, "/api/budget") {
        let Some(manager) = &ctx.unified_budget_manager else {
            no_budget(res);
            return Ok(true);
        };
        match budget(manager) {
            Ok(body) => send_json(res, &body, 200),
            Err(error) => send_json_error(res, 500, &error.message),
        }
    } else if url.starts_with("/api/budget/history") {
        let Some(manager) = &ctx.unified_budget_manager else {
            no_budget(res);
            return Ok(true);
        };
        let params = search_params(url);
        let days = parse_int(params.get("days").unwrap_or("7"), 10);
        let days = sb_js::number::js_min(sb_js::number::js_max(days, 1.0), 30.0);
        let entries = manager.get_daily_history(days).map_err(failed)?;
        let body = object([("entries", json_views::daily_history(&entries))]);
        send_json(res, &body, 200);
    } else if url == "/api/budget/config" && post {
        match &ctx.unified_budget_manager {
            Some(manager) => update_budget(ex, manager.clone()),
            None => no_budget(res),
        }
    } else if at(url, "/api/settings/rate-limits") && (method == "GET" || method.is_empty()) {
        let Some(storage) = &ctx.daemon_storage else {
            no_storage(res);
            return Ok(true);
        };
        let limiter = ctx.rate_limiter.as_deref();
        let limits =
            effective_rate_limits(storage.as_ref(), limiter.map(|l| l as &dyn LiveRateLimiter))?;
        send_json(res, &Value::Object(limits), 200);
    } else if url == "/api/settings/rate-limits" && post {
        match &ctx.daemon_storage {
            Some(storage) => save_rate_limits(ex, storage.clone(), ctx.rate_limiter.clone()),
            None => no_storage(res),
        }
    } else if at(url, "/api/settings/voice") {
        voice(url, method, ex, ctx)?;
    } else {
        return Ok(false);
    }
    Ok(true)
}

fn budget(manager: &UnifiedBudgetManager) -> Result<Value, AppError> {
    let snapshot = manager.get_snapshot().map_err(failed)?;
    let config = manager.get_config().map_err(failed)?;
    let mut body = json_views::budget_snapshot(&snapshot);
    if let Value::Object(body) = &mut body {
        body.insert("config", json_views::budget_config(&config));
    }
    Ok(body)
}

/// Reads a body of at most 4 KiB and hands it on when it is truthy.
fn with_parsed(ex: &Exchange, then: impl FnOnce(Value, &Response) -> Result<(), Thrown> + 'static) {
    let ex = ex.clone();
    detach("settings body", async move {
        let parsed = read_json_body(&ex.body, &ex.res, COMMAND_BODY_MAX_BYTES).await;
        match parsed.filter(truthy) {
            Some(parsed) => then(parsed, &ex.res),
            None => Ok(()),
        }
    });
}

fn budget_update(data: &Value) -> BudgetConfigUpdate {
    let number = |object: Option<&Object>, name: &str| match object?.get(name) {
        Some(Value::Number(n)) => Some(*n),
        _ => None,
    };
    let body = data.as_object();
    let sub = body
        .and_then(|b| b.get("subLimits"))
        .and_then(Value::as_object);
    BudgetConfigUpdate {
        daily_limit_usd: number(body, "dailyLimitUsd"),
        monthly_limit_usd: number(body, "monthlyLimitUsd"),
        warn_pct: number(body, "warnPct"),
        sub_limits: sub.map(|sub| SubLimitsUpdate {
            daemon_daily_usd: number(Some(sub), "daemonDailyUsd"),
            agent_default_usd: number(Some(sub), "agentDefaultUsd"),
            verification_pct: number(Some(sub), "verificationPct"),
        }),
        interactive_token_budget: number(body, "interactiveTokenBudget"),
        task_reservation_usd: number(body, "taskReservationUsd"),
    }
}

fn update_budget(ex: &Exchange, manager: Rc<UnifiedBudgetManager>) {
    with_parsed(ex, move |parsed, res| {
        let data = match budget_config_body().safe_parse(parsed) {
            Ok(data) => data,
            Err(issues) => {
                let error = match issues.message_of(0) {
                    Some(message) => {
                        let path = issues.path_of(0);
                        let path = if path.is_empty() {
                            "body".to_owned()
                        } else {
                            path.to_string_lossy()
                        };
                        format!("{path}: {}", message.to_string_lossy())
                    }
                    None => "Invalid budget configuration".to_owned(),
                };
                send_json_error(res, 400, &error);
                return Ok(());
            }
        };
        let updated = manager
            .update_config(&budget_update(&data))
            .and_then(|()| manager.get_config());
        match updated {
            Ok(config) => {
                let body = object([
                    ("success", Value::Bool(true)),
                    ("config", json_views::budget_config(&config)),
                ]);
                send_json(res, &body, 200);
            }
            Err(error) => send_json_error(res, 400, &error.to_string()),
        }
        Ok(())
    });
}

fn save_rate_limits(ex: &Exchange, storage: Rc<DaemonStorage>, limiter: Option<Rc<RateLimiter>>) {
    with_parsed(ex, move |parsed, res| {
        // The whole body is validated first: nothing is written until every submitted field
        // has passed.
        let mut patch = Vec::new();
        for setting in &RATE_LIMIT_SETTINGS {
            let field = setting.field;
            let Some(raw) = parsed.as_object().and_then(|b| b.get(field.name())) else {
                continue;
            };
            match parse_rate_limit_value(field, raw) {
                Ok(value) => patch.push((field, value)),
                Err(why) => {
                    send_json_error(res, 400, &format!("Invalid rate limit — {why}"));
                    return Ok(());
                }
            }
        }
        let limiter = limiter.as_deref().map(|l| l as &dyn LiveRateLimiter);
        match commit_rate_limit_patch(storage.as_ref(), &patch, limiter) {
            Ok(()) => send_json(res, &object([("success", Value::Bool(true))]), 200),
            // A refused number is the client's fault; a store that could not commit is ours.
            // Nothing changed in either case.
            Err(error) => {
                let status = if error.name == "RangeError" { 400 } else { 500 };
                send_json_error(res, status, &error.message);
            }
        }
        Ok(())
    });
}

fn voice(url: &str, method: &str, ex: &Exchange, ctx: &Rc<RouteContext>) -> Result<(), AppError> {
    let res = &ex.res;
    let Some(storage) = ctx.daemon_storage.clone() else {
        no_storage(res);
        return Ok(());
    };
    let chat_id = search_params(url)
        .get("chatId")
        .unwrap_or("global")
        .to_owned();

    if method == "GET" || method == "HEAD" {
        let get = |key: &str| {
            storage
                .get_settings_override(key, Some(&chat_id))
                .map_err(failed)
        };
        let enabled = get("voice_enabled")?;
        let language = get("voice_language")?;
        let speed = get("voice_speed")?;
        let boolean =
            |raw: Option<String>| raw.map_or(Value::Null, |raw| Value::Bool(raw == "true"));
        let mut body = Object::new();
        body.insert("enabled", boolean(enabled));
        body.insert("language", language.map_or(Value::Null, Value::from));
        body.insert(
            "speed",
            speed.map_or(Value::Null, |s| Value::Number(parse_float(&s))),
        );
        for (field, key) in VOICE_BOOL_FIELDS {
            body.insert(field, boolean(get(key)?));
        }
        body.insert("chatId", chat_id.clone());
        send_json(res, &Value::Object(body), 200);
    } else if method == "POST" {
        with_parsed(ex, move |parsed, res| {
            match save_voice(&storage, &chat_id, &parsed) {
                Ok(()) => send_json(res, &object([("success", Value::Bool(true))]), 200),
                Err(error) => send_json_error(res, 400, &error.message),
            }
            Ok(())
        });
    } else {
        send_json_error(res, 405, "Method not allowed");
    }
    Ok(())
}

fn save_voice(storage: &DaemonStorage, chat_id: &str, parsed: &Value) -> Result<(), AppError> {
    let field = |name: &str| parsed.as_object().and_then(|body| body.get(name));
    let set = |key: &str, value: &str| {
        storage
            .set_settings_override(key, value, Some(chat_id))
            .map_err(failed)
    };
    if let Some(enabled) = field("enabled") {
        set(
            "voice_enabled",
            if truthy(enabled) { "true" } else { "false" },
        )?;
    }
    for (name, key) in [("language", "voice_language"), ("speed", "voice_speed")] {
        if let Some(value) = field(name) {
            set(key, &template(value)?.to_string_lossy())?;
        }
    }
    for (name, key) in VOICE_BOOL_FIELDS {
        if let Some(Value::Bool(value)) = field(name) {
            set(key, if *value { "true" } else { "false" })?;
        }
    }
    Ok(())
}
