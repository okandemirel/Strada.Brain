//! `dashboard/server-provider-routes.ts`: the providers, their models and intelligence, the
//! embedding status, routing activity, the preset and the model scores.

use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_types::ProviderDescriptor;
use sb_contracts::learning::types::{RuntimeArtifact, RuntimeArtifactState};
use sb_js::json::{Object, Value};
use sb_js::{JsString, len16};
use sb_learning::learning::project_scope::project_scope_matches;
use sb_learning::learning::runtime_artifact_manager::RecentArtifactsOptions;
use sb_learning::learning::storage::json_records::artifact_stats_value;
use sb_providers::agents::providers::provider_behavioral_profiles::WORKLOAD_TYPES;
use sb_providers::agents::providers::provider_knowledge::{
    CapabilityView, build_provider_intelligence, get_provider_intelligence_snapshot,
};
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, AvailableProvider};
use sb_providers::agents::providers::selection::roster_view::read_roster_view;
use sb_providers::agents::providers::selection::routing_info::{SeatModels, decision_model};
use sb_rt::{Thrown, detach};

use super::json_body::read_json_body;
use super::json_views;
use super::server_daemon_control_routes::COMMAND_BODY_MAX_BYTES;
use super::server_daemon_routes::{template, truthy};
use super::server_types::{
    DASHBOARD_IDENTITY_MAX_LENGTH, DashboardProviderManager, RouteContext, VALID_ROUTING_PRESETS,
    answer, is_dashboard_identity_part_too_long, is_provider_name, object,
    resolve_dashboard_identity_key, search_params, send_json, send_json_error,
};
use crate::channels::web::transport::http::{Exchange, Response};

fn failed(error: impl std::fmt::Display) -> AppError {
    AppError::new(error.to_string())
}

fn thrown(error: AppError) -> Thrown {
    Thrown(error.message)
}

/// `^[a-zA-Z0-9._:\-/]{1,128}$`.
fn is_model_name(name: &JsString) -> bool {
    let units = name.units();
    (1..=128).contains(&units.len())
        && units.iter().all(|&u| {
            u8::try_from(u).is_ok_and(|b| b.is_ascii_alphanumeric() || b"._:-/".contains(&b))
        })
}

/// A member that is a string.
fn text<'a>(value: &'a Value, name: &str) -> Option<&'a JsString> {
    value
        .as_object()
        .and_then(|o| o.get(name))
        .and_then(Value::as_str)
}

fn utf8(value: &Value, name: &str) -> Option<String> {
    text(value, name).map(JsString::to_string_lossy)
}

fn too_long(res: &Response) {
    let error = format!("Identity values too long (max {DASHBOARD_IDENTITY_MAX_LENGTH} chars)");
    send_json_error(res, 400, &error);
}

fn listed(res: &Response, providers: Vec<Value>) {
    let body = object([("providers", Value::Array(providers))]);
    send_json(res, &body, 200);
}

/// The manager's entries that `?provider=` names, each with its catalog freshness.
fn with_freshness(
    manager: &dyn DashboardProviderManager,
    filter: Option<&str>,
    providers: Vec<Value>,
) -> Result<Vec<Value>, AppError> {
    let wanted = filter.filter(|f| !f.is_empty()).map(JsString::from);
    providers
        .into_iter()
        .filter(|entry| wanted.is_none() || text(entry, "name") == wanted.as_ref())
        .map(|mut entry| {
            let name = utf8(&entry, "name").unwrap_or_default();
            let freshness = manager.get_model_catalog_freshness(&name).transpose()?;
            if let (Some(Value::Object(ref fresh)), Value::Object(out)) =
                (freshness.flatten(), &mut entry)
            {
                for (key, value) in fresh.iter() {
                    out.insert(key.clone(), value.clone());
                }
            }
            Ok(entry)
        })
        .collect()
}

/// Tries to handle a provider-related route. True when it was handled.
pub fn handle_provider_routes(
    url: &str,
    method: &str,
    ex: &Exchange,
    ctx: &Rc<RouteContext>,
) -> Result<bool, AppError> {
    let res = &ex.res;
    let get = method == "GET";
    let post = method == "POST";
    let at = |path: &str| {
        url == path
            || url
                .strip_prefix(path)
                .is_some_and(|rest| rest.starts_with('?'))
    };

    if get && at("/api/providers/available") {
        available(url, res, ctx);
    } else if get && at("/api/providers/models") {
        models(url, res, ctx);
    } else if get && url.starts_with("/api/providers/active") {
        active(url, res, ctx);
    } else if get && url == "/api/rag/status" {
        let Some(provider) = &ctx.embedding_status_provider else {
            send_json_error(res, 501, "Embedding status is not available");
            return Ok(true);
        };
        match provider.get_status() {
            Ok(status) => send_json(res, &object([("status", status)]), 200),
            Err(error) => send_json_error(res, 500, &error.message),
        }
    } else if post && url == "/api/providers/switch" {
        switch(ex, ctx);
    } else if get && url.starts_with("/api/providers/intelligence") {
        intelligence(url, res, ctx);
    } else if get && url == "/api/providers/capabilities" {
        capabilities(res, ctx);
    } else if post && (url == "/api/models/refresh" || url == "/api/providers/models/refresh") {
        refresh(res, ctx)?;
    } else if get && at("/api/agent-activity") {
        agent_activity(url, ex, ctx)?;
    } else if post && url == "/api/routing/preset" {
        preset(ex, ctx);
    } else if get && at("/api/models/scores") {
        scores(url, ex, ctx)?;
    } else {
        return Ok(false);
    }
    Ok(true)
}

fn no_manager(res: &Response) {
    send_json_error(res, 501, "Provider manager not available");
}

fn available(url: &str, res: &Response, ctx: &RouteContext) {
    let Some(manager) = &ctx.provider_manager else {
        no_manager(res);
        return;
    };
    let with_models = search_params(url).get("withModels") == Some("true");
    if with_models && let Some(pending) = manager.list_available_with_models() {
        let res = res.clone();
        detach("providers with models", async move {
            match pending.await {
                Ok(providers) => listed(&res, providers),
                Err(error) => send_json_error(&res, 500, &error.message),
            }
            Ok(())
        });
        return;
    }
    match manager.list_available() {
        Ok(providers) => listed(res, providers),
        Err(error) => send_json_error(res, 500, &error.message),
    }
}

fn models(url: &str, res: &Response, ctx: &RouteContext) {
    let Some(manager) = ctx.provider_manager.clone() else {
        no_manager(res);
        return;
    };
    let filter = search_params(url).get("provider").map(str::to_owned);
    if let Some(pending) = manager.list_available_with_models() {
        let res = res.clone();
        detach("provider models", async move {
            let providers = match pending.await {
                Ok(providers) => with_freshness(manager.as_ref(), filter.as_deref(), providers),
                Err(error) => Err(error),
            };
            match providers {
                Ok(providers) => listed(&res, providers),
                Err(error) => send_json_error(&res, 500, &error.message),
            }
            Ok(())
        });
        return;
    }
    let providers = manager
        .list_available()
        .and_then(|providers| with_freshness(manager.as_ref(), filter.as_deref(), providers));
    match providers {
        Ok(providers) => listed(res, providers),
        Err(error) => send_json_error(res, 500, &error.message),
    }
}

/// The identity the query names, or `None` once the caller has been answered. The one reading
/// of `chatId`, `userId` and `conversationId` from a query.
pub(crate) fn query_identity(url: &str, res: &Response) -> Option<String> {
    let params = search_params(url);
    let user_id = params.get("userId");
    let conversation_id = params.get("conversationId");
    let Some(chat_id) = params.get("chatId").filter(|c| !c.is_empty()) else {
        send_json_error(res, 400, "Missing required query parameter: chatId");
        return None;
    };
    if len16(chat_id) > DASHBOARD_IDENTITY_MAX_LENGTH
        || is_dashboard_identity_part_too_long(user_id)
        || is_dashboard_identity_part_too_long(conversation_id)
    {
        too_long(res);
        return None;
    }
    Some(resolve_dashboard_identity_key(
        chat_id,
        user_id,
        conversation_id,
    ))
}

fn active(url: &str, res: &Response, ctx: &RouteContext) {
    let Some(manager) = &ctx.provider_manager else {
        no_manager(res);
        return;
    };
    let Some(identity_key) = query_identity(url, res) else {
        return;
    };
    let read = manager.get_active_info(&identity_key).and_then(|active| {
        let pool = manager
            .list_execution_candidates(Some(&identity_key))
            .transpose()?;
        Ok((active, pool))
    });
    match read {
        Ok((active, pool)) => {
            let body = object([
                ("active", active.unwrap_or(Value::Null)),
                ("executionPool", pool.map_or(Value::Null, Value::Array)),
            ]);
            send_json(res, &body, 200);
        }
        Err(error) => send_json_error(res, 500, &error.message),
    }
}

// Owner list W10-05, from here: provider switch, intelligence and capabilities
// (server-provider-routes.ts lines 164-307). Removable with their three arms in the handler.

/// `<name>?.trim()` of a parsed body: only a string, or nothing, has it.
fn trimmable(name: &str, value: Option<&Value>) -> Result<Option<JsString>, Thrown> {
    match value {
        None | Some(Value::Null | Value::Undefined) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(Thrown(format!("{name}?.trim is not a function"))),
    }
}

fn switch(ex: &Exchange, ctx: &Rc<RouteContext>) {
    let Some(manager) = ctx.provider_manager.clone() else {
        no_manager(&ex.res);
        return;
    };
    let ex = ex.clone();
    detach("provider switch", async move {
        let res = &ex.res;
        let Some(parsed) = read_json_body(&ex.body, res, COMMAND_BODY_MAX_BYTES).await else {
            return Ok(());
        };
        if !truthy(&parsed) {
            return Ok(());
        }
        let field = |name: &str| parsed.as_object().and_then(|body| body.get(name));
        let given = |name: &str| field(name).filter(|v| truthy(v));
        let (Some(chat_id), Some(provider)) = (given("chatId"), given("provider")) else {
            send_json_error(
                res,
                400,
                "Missing required fields: chatId (string), provider (string)",
            );
            return Ok(());
        };
        let long = |v: Option<&Value>| {
            v.and_then(Value::as_str)
                .is_some_and(|s| s.len() > DASHBOARD_IDENTITY_MAX_LENGTH)
        };
        if long(Some(chat_id)) || long(field("userId")) || long(field("conversationId")) {
            too_long(res);
            return Ok(());
        }
        let model = given("model").map(template).transpose().map_err(thrown)?;
        if model.as_ref().is_some_and(|m| !is_model_name(m)) {
            send_json_error(res, 400, "Invalid model name");
            return Ok(());
        }
        let available = manager.list_available().map_err(thrown)?;
        let known = provider
            .as_str()
            .is_some_and(|wanted| available.iter().any(|p| text(p, "name") == Some(wanted)));
        if !known {
            let mut error = JsString::from("Provider \"");
            error.push(&template(provider).map_err(thrown)?);
            error.push_str("\" is not available");
            send_json(res, &object([("error", error.into())]), 400);
            return Ok(());
        }
        let hard = text(&parsed, "selectionMode").is_some_and(|m| {
            m.units()
                .iter()
                .copied()
                .eq("strada-hard-pin".encode_utf16())
        }) || field("hardPin") == Some(&Value::Bool(true));
        let selection_mode = if hard {
            "strada-hard-pin"
        } else {
            "strada-preference-bias"
        };
        let user_id = trimmable("userId", field("userId"))?;
        let conversation_id = if user_id
            .as_ref()
            .is_some_and(|u| !sb_js::trim_units(u.units()).is_empty())
        {
            None
        } else {
            trimmable("conversationId", field("conversationId"))?
        };
        // `userId?.trim() || conversationId?.trim() || chatId`.
        let identity_key = [user_id, conversation_id]
            .into_iter()
            .flatten()
            .map(|part| JsString::from_units(sb_js::trim_units(part.units()).to_vec()))
            .find(|part| !part.is_empty())
            .map_or_else(|| chat_id.clone(), Value::String);
        let set = manager.set_preference(
            identity_key,
            template(provider).map_err(thrown)?.to_string_lossy(),
            field("model").cloned().unwrap_or(Value::Undefined),
            Some(selection_mode.to_owned()),
        );
        let provider = template(provider).map_err(thrown)?;
        match set.await {
            Ok(()) => {
                let body = object([
                    ("success", Value::Bool(true)),
                    ("provider", provider.into()),
                    ("model", field("model").cloned().unwrap_or(Value::Null)),
                    ("selectionMode", selection_mode.into()),
                ]);
                send_json(res, &body, 200);
            }
            Err(error) => send_json_error(res, 500, &error.message),
        }
        Ok(())
    });
}

/// `describeAvailable?.() ?? listAvailable().map(…)`.
fn described(ctx: &RouteContext) -> Result<Vec<ProviderDescriptor>, AppError> {
    let Some(manager) = &ctx.provider_manager else {
        return Ok(Vec::new());
    };
    if let Some(described) = manager.describe_available() {
        return described;
    }
    manager
        .list_available()?
        .iter()
        .map(|entry| {
            let name = utf8(entry, "name").unwrap_or_default();
            let default_model = utf8(entry, "defaultModel");
            let capabilities = manager
                .get_provider_capabilities(&name, default_model.as_deref())
                .transpose()?
                .flatten();
            Ok(ProviderDescriptor {
                label: utf8(entry, "label").unwrap_or_else(|| name.clone()),
                default_model: default_model.unwrap_or_else(|| "default".to_owned()),
                capabilities,
                official_snapshot: None,
                name,
            })
        })
        .collect()
}

fn snapshot(name: &str, descriptor: &ProviderDescriptor) -> Value {
    json_views::intelligence_snapshot(&get_provider_intelligence_snapshot(
        name,
        Some(&descriptor.default_model),
        None,
        descriptor.capabilities.as_ref().map(CapabilityView::Full),
        Some(&descriptor.label),
        None,
    ))
}

fn intelligence(url: &str, res: &Response, ctx: &Rc<RouteContext>) {
    let params = search_params(url);
    let Some(provider) = params.get("provider").filter(|p| !p.is_empty()) else {
        send_json_error(res, 400, "Missing required query parameter: provider");
        return;
    };
    // Arbitrary input is not reflected.
    if !is_provider_name(provider) {
        send_json_error(res, 400, "Invalid provider name format");
        return;
    }
    let (provider, res, ctx) = (provider.to_owned(), res.clone(), ctx.clone());
    detach("provider intelligence", async move {
        // The original imports the knowledge module first.
        sb_rt::yield_now().await;
        let available = match described(&ctx) {
            Ok(available) => available,
            Err(error) => {
                send_json_error(&res, 500, &error.message);
                return Ok(());
            }
        };
        let Some(descriptor) = available.iter().find(|entry| entry.name == provider) else {
            send_json_error(&res, 404, &format!("Unknown provider: {provider}"));
            return Ok(());
        };
        let text = build_provider_intelligence(
            &provider,
            Some(&descriptor.default_model),
            None,
            descriptor.capabilities.as_ref().map(CapabilityView::Full),
            Some(&descriptor.label),
        );
        let official = descriptor
            .official_snapshot
            .as_ref()
            .map_or(Value::Null, json_views::official_snapshot);
        let body = object([
            ("provider", provider.clone().into()),
            ("snapshot", snapshot(&provider, descriptor)),
            ("intelligence", text.into()),
            ("officialSnapshot", official),
        ]);
        send_json(&res, &body, 200);
        Ok(())
    });
}

fn capabilities(res: &Response, ctx: &Rc<RouteContext>) {
    let (res, ctx) = (res.clone(), ctx.clone());
    detach("provider capabilities", async move {
        sb_rt::yield_now().await;
        let available = match described(&ctx) {
            Ok(available) => available,
            Err(error) => {
                send_json_error(&res, 500, &error.message);
                return Ok(());
            }
        };
        let capabilities = available
            .iter()
            .map(|entry| snapshot(&entry.name, entry))
            .collect();
        let official = available.iter().filter_map(|entry| {
            let official = entry.official_snapshot.as_ref()?;
            Some(object([
                ("provider", entry.name.clone().into()),
                ("snapshot", json_views::official_snapshot(official)),
            ]))
        });
        let body = object([
            ("capabilities", Value::Array(capabilities)),
            ("officialSnapshots", Value::Array(official.collect())),
        ]);
        send_json(&res, &body, 200);
        Ok(())
    });
}

// Owner list W10-05, to here.

fn refresh(res: &Response, ctx: &RouteContext) -> Result<(), AppError> {
    const UNAVAILABLE: &str = "Provider catalog refresh not available";
    let now = super::clock::now();
    let last = ctx.last_model_refresh_ms.get();
    if last != 0.0 && !last.is_nan() && now - last < 60_000.0 {
        let retry_after = ((60_000.0 - (now - last)) / 1000.0).ceil();
        let header = sb_js::number::number_to_string(retry_after);
        let body = object([
            (
                "error",
                "Rate limit: model refresh allowed once per 60 seconds".into(),
            ),
            ("retryAfterSeconds", retry_after.into()),
        ]);
        let headers = [
            ("Content-Type", "application/json"),
            ("Retry-After", header.as_str()),
        ];
        return answer(res, 429, &headers, &body).map_err(failed);
    }
    ctx.last_model_refresh_ms.set(now);

    let Some(pending) = ctx
        .provider_manager
        .as_ref()
        .and_then(|manager| manager.refresh_catalog())
    else {
        send_json_error(res, 501, UNAVAILABLE);
        return Ok(());
    };
    let res = res.clone();
    detach("model refresh", async move {
        match pending.await {
            Ok(result) if !truthy(&result) => send_json_error(&res, 501, UNAVAILABLE),
            Ok(result) => {
                let body = object([("success", Value::Bool(true)), ("result", result)]);
                send_json(&res, &body, 200);
            }
            Err(error) => send_json_error(&res, 500, &error.message),
        }
        Ok(())
    });
    Ok(())
}

/// The provider manager as `decisionModel` asks it.
struct Seats<'a>(&'a dyn DashboardProviderManager);

impl SeatModels for Seats<'_> {
    fn get_active_info(&self, identity_key: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(self
            .0
            .get_active_info(identity_key)?
            .map(|active| ActiveInfo {
                provider_name: utf8(&active, "providerName"),
                model: utf8(&active, "model"),
                selection_mode: utf8(&active, "selectionMode"),
            }))
    }

    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(self
            .0
            .list_available()?
            .iter()
            .map(|entry| AvailableProvider {
                name: utf8(entry, "name").unwrap_or_default(),
                default_model: utf8(entry, "defaultModel"),
            })
            .collect())
    }
}

fn artifact(a: RuntimeArtifact) -> Value {
    let mut out = Object::new();
    out.insert("id", a.id.to_string());
    out.insert("kind", a.kind.as_str());
    out.insert("state", a.state.as_str());
    out.insert("name", a.name);
    out.insert("description", a.description);
    if let Some(fingerprint) = a.project_world_fingerprint {
        out.insert("projectWorldFingerprint", fingerprint);
    }
    out.insert("stats", artifact_stats_value(&a.stats));
    if let Some(reason) = a.last_state_reason {
        out.insert("lastStateReason", reason);
    }
    out.insert("updatedAt", a.updated_at);
    Value::Object(out)
}

/// `new URL(url, "http://<Host header>").searchParams`, which a host no URL can have fails.
fn hosted_params(url: &str, ex: &Exchange) -> Result<sb_js::uri::SearchParams, AppError> {
    let host = ex.req.header("host");
    let base = format!("http://{}", host.as_deref().unwrap_or("127.0.0.1"));
    if sb_js::whatwg_url::parse_url(url, Some(&base)).is_none() {
        let mut error = AppError::new("Invalid URL");
        error.name = "TypeError".to_owned();
        return Err(error);
    }
    Ok(search_params(url))
}

fn agent_activity(url: &str, ex: &Exchange, ctx: &RouteContext) -> Result<(), AppError> {
    let res = &ex.res;
    let query = hosted_params(url, ex)?;
    let identity_key = resolve_dashboard_identity_key(
        query.get("chatId").unwrap_or("default"),
        query.get("userId"),
        query.get("conversationId"),
    );
    let router = ctx.provider_router.as_ref();
    let key = Some(identity_key.as_str());

    let decisions = match router {
        Some(router) => router.get_recent_decisions(20.0, key)?,
        None => Vec::new(),
    };
    let seats = ctx.provider_manager.as_deref().map(Seats);
    let mut routing = Vec::new();
    for mut decision in decisions {
        let provider = utf8(&decision, "provider").unwrap_or_default();
        let identity = utf8(&decision, "identityKey");
        if let Value::Object(members) = &mut decision
            && !members.get("model").is_some_and(truthy)
        {
            let model = decision_model(
                &provider,
                None,
                identity.as_deref(),
                seats.as_ref().map(|s| s as &dyn SeatModels),
                &identity_key,
            )?;
            members.insert("model", model.map_or(Value::Undefined, Value::from));
        }
        routing.push(decision);
    }
    let execution = router.and_then(|r| r.get_recent_execution_traces(20.0, key));
    let execution = execution.transpose()?.unwrap_or_default();
    let outcomes = router.and_then(|r| r.get_recent_phase_outcomes(20.0, key));
    let outcomes = outcomes.transpose()?.unwrap_or_default();
    let phase_scores = router.and_then(|r| r.get_phase_scoreboard(12.0, key));
    let phase_scores = phase_scores.transpose()?.unwrap_or_default();

    let artifacts = match &ctx.runtime_artifact_manager {
        Some(manager) => manager
            .get_recent_artifacts_for_identity(
                &identity_key,
                &RecentArtifactsOptions {
                    states: Some(vec![
                        RuntimeArtifactState::Active,
                        RuntimeArtifactState::Shadow,
                        RuntimeArtifactState::Retired,
                        RuntimeArtifactState::Rejected,
                    ]),
                    limit: Some(12.0),
                },
            )
            .map_err(failed)?,
        None => Vec::new(),
    };
    let scope = ctx.project_scope_fingerprint.clone().map(JsString::from);
    let artifacts = artifacts
        .into_iter()
        .filter(|a| {
            let own = a.project_world_fingerprint.clone().map(JsString::from);
            project_scope_matches(own.as_ref(), scope.as_ref())
        })
        .map(artifact)
        .collect();
    let preset = match router {
        Some(router) => router.get_preset()?,
        None => "balanced".to_owned(),
    };
    let body = object([
        ("routing", Value::Array(routing)),
        ("execution", Value::Array(execution)),
        ("outcomes", Value::Array(outcomes)),
        ("phaseScores", Value::Array(phase_scores)),
        ("artifacts", Value::Array(artifacts)),
        ("preset", preset.into()),
    ]);
    send_json(res, &body, 200);
    Ok(())
}

fn preset(ex: &Exchange, ctx: &Rc<RouteContext>) {
    let Some(router) = ctx.provider_router.clone() else {
        send_json_error(&ex.res, 501, "Provider router not available");
        return;
    };
    let ex = ex.clone();
    detach("routing preset", async move {
        let res = &ex.res;
        let Some(parsed) = read_json_body(&ex.body, res, COMMAND_BODY_MAX_BYTES).await else {
            return Ok(());
        };
        if !truthy(&parsed) {
            return Ok(());
        }
        let preset = utf8(&parsed, "preset").unwrap_or_default();
        let preset = sb_js::trim(&preset);
        if !VALID_ROUTING_PRESETS.contains(&preset) {
            let error = "Invalid preset. Must be one of: budget, balanced, performance";
            send_json_error(res, 400, error);
            return Ok(());
        }
        router.set_preset(preset).map_err(thrown)?;
        let body = object([("success", Value::Bool(true)), ("preset", preset.into())]);
        send_json(res, &body, 200);
        Ok(())
    });
}

/// `roster: readRosterView()`, left out when there is none.
fn put_roster(body: &mut Object) -> Result<(), AppError> {
    if let Some(roster) = read_roster_view()? {
        body.insert("roster", json_views::roster(&roster));
    }
    Ok(())
}

/// Provider to its supported model ids, so de-supported models leave the leaderboards.
fn live_models(entries: &[Value]) -> Option<HashMap<String, Vec<String>>> {
    let mut live = HashMap::new();
    for entry in entries {
        let name = sb_js::to_lower_case(&utf8(entry, "name")?);
        let models = match entry.as_object().and_then(|e| e.get("models")) {
            None | Some(Value::Null | Value::Undefined) => Vec::new(),
            Some(Value::Array(models)) => models
                .iter()
                .map(|m| {
                    m.as_str()
                        .map(|m| sb_js::trim(&m.to_string_lossy()).to_owned())
                })
                .collect::<Option<Vec<_>>>()?,
            Some(_) => return None,
        };
        live.insert(sb_js::trim(&name).to_owned(), models);
    }
    Some(live)
}

fn scores(url: &str, ex: &Exchange, ctx: &Rc<RouteContext>) -> Result<(), AppError> {
    let res = &ex.res;
    let router = ctx.provider_router.clone();
    let Some(router) = router.filter(|r| r.has_dynamic_scores()) else {
        let mut body = Object::new();
        body.insert("available", Value::Bool(false));
        body.insert("workloads", Value::Object(Object::new()));
        body.insert("profiles", Value::Array(Vec::new()));
        put_roster(&mut body)?;
        send_json(res, &Value::Object(body), 200);
        return Ok(());
    };
    let requested = hosted_params(url, ex)?.get("workload").map(str::to_owned);
    let all: Vec<&'static str> = WORKLOAD_TYPES.iter().map(|w| w.as_str()).collect();
    let workloads = requested
        .and_then(|wanted| all.iter().find(|w| **w == wanted).map(|w| vec![*w]))
        .unwrap_or(all);

    let pending = ctx
        .provider_manager
        .as_ref()
        .and_then(|manager| manager.list_available_with_models())
        .map(sb_rt::start);
    let res = res.clone();
    detach("model scores", async move {
        // A failed discovery prunes nothing.
        let live = match pending {
            Some(pending) => pending.await.ok().and_then(|entries| live_models(&entries)),
            None => None,
        };
        sb_rt::yield_now().await;
        let mut grouped = Object::new();
        for workload in workloads {
            let ranked = router.get_dynamic_model_rankings(workload, live.as_ref());
            let ranked = ranked.transpose().map_err(thrown)?.unwrap_or_default();
            grouped.insert(workload, Value::Array(ranked));
        }
        let profiles = router.get_dynamic_profile_snapshots();
        let profiles = profiles.transpose().map_err(thrown)?.unwrap_or_default();
        let mut body = Object::new();
        body.insert("available", Value::Bool(true));
        body.insert("workloads", Value::Object(grouped));
        body.insert("profiles", Value::Array(profiles));
        put_roster(&mut body).map_err(thrown)?;
        send_json(&res, &Value::Object(body), 200);
        Ok(())
    });
    Ok(())
}
